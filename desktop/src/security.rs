//! Password rules and the wrong-password counter.
//!
//! The counter lives in a small plain file next to the vault. It slows down
//! someone guessing at the app's own lock screen. It cannot stop someone who
//! copies the encrypted files and guesses elsewhere: against that, only a
//! strong password (and Argon2's cost per guess) helps. That is why strong
//! passwords are required.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::i18n::{en, t};

pub const MIN_LEN: usize = 12;
const ATTEMPTS_FILE: &str = "attempts.json";

#[derive(Serialize)]
pub struct Strength {
    /// 0 (very weak) – 4 (very strong).
    pub score: u8,
    /// Good enough to be accepted.
    pub ok: bool,
    pub hint: String,
}

pub fn strength(password: &str) -> Strength {
    let len = password.chars().count();
    let score = if password.is_empty() {
        0
    } else {
        zxcvbn::zxcvbn(password, &[]).score() as u8
    };
    let ok = len >= MIN_LEN && score >= 3;
    let hint = if len < MIN_LEN {
        if en() {
            format!("At least {MIN_LEN} characters ({len}/{MIN_LEN}).")
        } else {
            format!("En az {MIN_LEN} karakter olmalı ({len}/{MIN_LEN}).")
        }
    } else if score < 3 {
        t(
            "Tahmin edilmesi kolay. Birbiriyle ilgisiz birkaç kelime kullan \
             (ör. \"mavi kedi bulut çay\").",
            "Easy to guess. Use a few unrelated words \
             (e.g. \"blue cat cloud tea\").",
        )
    } else if score == 3 {
        t("Güçlü.", "Strong.")
    } else {
        t("Çok güçlü.", "Very strong.")
    };
    Strength { score, ok, hint }
}

pub fn require_strong(password: &str) -> Result<(), String> {
    let s = strength(password);
    if s.ok {
        Ok(())
    } else {
        Err(format!(
            "{} {}",
            t(
                "Parola yeterince güçlü değil.",
                "The password isn't strong enough."
            ),
            s.hint
        ))
    }
}

/// How long to wait after the `failures`-th wrong password in a row.
fn lock_secs(failures: u32) -> u64 {
    match failures {
        3 => 5 * 60,
        6 => 30 * 60,
        9 => 2 * 3600,
        f if f >= 12 => 24 * 3600,
        _ => 0,
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Attempts {
    pub failures: u32,
    last_failure: u64,
    locked_until: u64,
}

impl Attempts {
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(ATTEMPTS_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        let _ = crate::state::write_atomic(
            &dir.join(ATTEMPTS_FILE),
            &serde_json::to_vec(self).expect("serialises"),
        );
    }

    pub fn clear(dir: &Path) {
        let _ = std::fs::remove_file(dir.join(ATTEMPTS_FILE));
    }

    /// Seconds until the next try is allowed. Turning the clock back does
    /// not shorten the wait.
    pub fn wait_secs(&self, now: u64) -> u64 {
        self.locked_until.saturating_sub(now.max(self.last_failure))
    }

    pub fn record_failure(&mut self, now: u64) {
        self.failures += 1;
        self.last_failure = now.max(self.last_failure);
        let wait = lock_secs(self.failures);
        if wait > 0 {
            self.locked_until = self.last_failure + wait;
        }
    }
}

pub fn wait_text(secs: u64) -> String {
    let (n, hours) = if secs >= 3600 {
        (secs.div_ceil(3600), true)
    } else {
        (secs.div_ceil(60), false)
    };
    if en() {
        let unit = match (hours, n) {
            (true, 1) => "hour",
            (true, _) => "hours",
            (false, 1) => "minute",
            (false, _) => "minutes",
        };
        format!("Too many wrong passwords. Try again in {n} {unit}.")
    } else {
        let unit = if hours { "saat" } else { "dakika" };
        format!("Çok fazla yanlış deneme. {n} {unit} sonra tekrar deneyebilirsin.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weak_and_strong_passwords() {
        assert!(!strength("kisa").ok);
        assert!(!strength("123456789012").ok, "long but trivial");
        assert!(!strength("Ankara2024!").ok, "rules alone are not enough");
        assert!(strength("mavi kedi bulut çay").ok);
        assert!(strength("Gx7#pL2!vQ9@wE4z").ok);
        assert!(require_strong("parola123456").is_err());
    }

    #[test]
    fn waits_grow_with_wrong_passwords() {
        let mut a = Attempts::default();
        let t = 1_800_000_000;
        a.record_failure(t);
        a.record_failure(t);
        assert_eq!(a.wait_secs(t), 0, "two mistakes are free");
        a.record_failure(t);
        assert_eq!(a.wait_secs(t), 5 * 60);
        // The clock turned back does not help.
        assert_eq!(a.wait_secs(t - 10_000), 5 * 60);
        let t = t + 5 * 60;
        assert_eq!(a.wait_secs(t), 0);
        for _ in 0..3 {
            a.record_failure(t);
        }
        assert_eq!(a.wait_secs(t), 30 * 60);
        let t = t + 30 * 60;
        for _ in 0..3 {
            a.record_failure(t);
        }
        assert_eq!(a.wait_secs(t), 2 * 3600);
        let t = t + 2 * 3600;
        for _ in 0..3 {
            a.record_failure(t);
        }
        assert_eq!(a.wait_secs(t), 24 * 3600, "12th mistake");
        let t = t + 24 * 3600;
        a.record_failure(t);
        assert_eq!(a.wait_secs(t), 24 * 3600, "and every one after it");
        assert_eq!(
            wait_text(299),
            "Çok fazla yanlış deneme. 5 dakika sonra tekrar deneyebilirsin."
        );
        assert_eq!(
            wait_text(7200),
            "Çok fazla yanlış deneme. 2 saat sonra tekrar deneyebilirsin."
        );
    }
}
