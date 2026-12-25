// PipPop – Secure Messenger UI.
// Security rule: text that came from other people is only ever written with
// textContent, never as HTML.
"use strict";

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (id) => document.getElementById(id);

const state = {
  current: null, // Conversation, e.g. {Direct:"PIP-…"} or {Group:"ab12…"}
  contacts: [],
  groups: [],
  convs: [],
  progress: {}, // message id -> "3/10"
  imageCache: {}, // attachment id -> data URL
};

// iPhone / iPad: files are saved to the Files app, Tor bridges are not
// available (iOS apps may not start helper programs).
const IOS = /iPhone|iPad|iPod/.test(navigator.userAgent) ||
  (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
document.documentElement.classList.toggle("ios", IOS);

// iPhone (test builds): an unexpected error is shown on screen, since there
// is no console to read it from.
if (IOS) {
  const show = (msg) => {
    let bar = document.getElementById("ios-error");
    if (!bar) {
      bar = document.createElement("pre");
      bar.id = "ios-error";
      bar.style.cssText = "position:fixed;left:8px;right:8px;bottom:8px;z-index:99;margin:0;padding:8px;" +
        "background:#b91c1c;color:#fff;font-size:11px;white-space:pre-wrap;border-radius:6px;pointer-events:none";
      document.body.appendChild(bar);
    }
    bar.textContent = (bar.textContent + "\n" + msg).trim().slice(-600);
  };
  window.addEventListener("error", (e) => show("Hata: " + e.message + " (" + (e.filename || "").split("/").pop() + ":" + e.lineno + ")"));
  window.addEventListener("unhandledrejection", (e) => show("Hata: " + (e.reason && (e.reason.message || e.reason))));
}

// iPhone screenshot guard (see desktop/src/ios_privacy.rs). Always on;
// there is no switch. Apple does not document the trick it uses, so it must
// prove that taps still arrive: a start with the guard on counts as a miss
// only when the page was in front for a while and got no tap, and only
// after three such starts in a row does this iPhone leave the guard off (an
// app that cannot be tapped would be useless). Even then it is tried again
// every few starts, so starting the app a few times without touching it
// cannot switch it off for good. Typing alone does not count: the keyboard
// is not part of the page.
const SHOT_MISSES = "shotGuardMisses";
const SHOT_STARTS_OFF = "shotGuardStartsOff";
const SHOT_MISS_AFTER_MS = 8000;
const SHOT_RETRY_EVERY = 5;
const shotMisses = () => Number(localStorage.getItem(SHOT_MISSES) || 0);
const shotGuard = {
  on: () => IOS && shotMisses() < 3,
  failed: () => IOS && !shotGuard.on(),
  // `start`: the first switch-on of this start, the one that is counted.
  async apply(on, start) {
    if (on && start) {
      let timer = null;
      let shown = 0;
      const arm = () => {
        clearTimeout(timer);
        if (document.visibilityState !== "visible") return;
        timer = setTimeout(() => {
          localStorage.setItem(SHOT_MISSES, String(shotMisses() + 1));
          stop();
        }, SHOT_MISS_AFTER_MS - shown);
      };
      const since = { t: Date.now() };
      const vis = () => {
        if (document.visibilityState === "visible") { since.t = Date.now(); arm(); }
        else { shown += Date.now() - since.t; clearTimeout(timer); }
      };
      const tapped = () => {
        localStorage.setItem(SHOT_MISSES, "0");
        stop();
      };
      const stop = () => {
        clearTimeout(timer);
        document.removeEventListener("visibilitychange", vis);
        for (const ev of ["touchstart", "pointerdown"]) document.removeEventListener(ev, tapped, true);
      };
      for (const ev of ["touchstart", "pointerdown"]) document.addEventListener(ev, tapped, true);
      document.addEventListener("visibilitychange", vis);
      arm();
    }
    return invoke("set_screen_guard", { on }).catch(() => false);
  },
};
if (IOS) {
  // 0.6 kept a switch here, and 0.7.0 still obeyed an "off" it had left
  // behind: forget it, the guard is no longer optional.
  localStorage.removeItem("shotGuard");
  localStorage.removeItem("shotGuardPending");
  if (!shotGuard.on()) {
    // Off after three misses: try again every few starts (one more miss
    // turns it off again).
    const n = Number(localStorage.getItem(SHOT_STARTS_OFF) || 0) + 1;
    if (n >= SHOT_RETRY_EVERY) {
      localStorage.setItem(SHOT_STARTS_OFF, "0");
      localStorage.setItem(SHOT_MISSES, "2");
    } else {
      localStorage.setItem(SHOT_STARTS_OFF, String(n));
    }
  }
  window.addEventListener("load", () => setTimeout(() => { if (shotGuard.on()) shotGuard.apply(true, true); }, 300));
}

// iOS tells the app when the screen is recorded or mirrored: the content
// is hidden meanwhile.
if (IOS) {
  setInterval(async () => {
    const on = await invoke("screen_captured").catch(() => false);
    document.body.classList.toggle("captured", !!on);
  }, 1000);
}

const key = (c) => JSON.stringify(c);
const same = (a, b) => a && b && key(a) === key(b);

// Phones: a field gets the focus only when it is tapped, so the keyboard
// never opens by itself over a screen or a dialog.
function focusField(e) {
  if (!TOUCH && e) e.focus();
}

function el(tag, opts = {}, ...children) {
  const e = document.createElement(tag);
  if (opts.id) e.id = opts.id;
  if (opts.cls) e.className = opts.cls;
  if (opts.text !== undefined) e.textContent = opts.text;
  if (opts.title) e.title = opts.title;
  if (opts.label) e.setAttribute("aria-label", opts.label);
  if (opts.onclick) e.addEventListener("click", opts.onclick);
  for (const c of children) if (c) e.append(c);
  return e;
}

function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.classList.remove("hidden");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => t.classList.add("hidden"), 3000);
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    // "cancelled": the user said no in a question the app asked.
    if (String(e) !== "cancelled") toast(String(e));
    throw e;
  }
}

const TIMER_LABELS = {
  0: L("kapalı"), 30: L("30 saniye"), 300: L("5 dakika"), 3600: L("1 saat"), 28800: L("8 saat"),
  86400: "1 gün", 604800: "1 hafta", 2419200: "4 hafta",
};
const timerLabel = (s) => (TIMER_LABELS[s] ? L(TIMER_LABELS[s]) : L("{s} saniye", { s }));

function fmtTime(secs) {
  const d = new Date(secs * 1000);
  const now = new Date();
  const hm = d.toLocaleTimeString(LOCALE(), { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === now.toDateString() ? hm : `${d.toLocaleDateString(LOCALE())} ${hm}`;
}

function fmtSize(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

function bytesToDataUrl(bytes, mime) {
  let bin = "";
  const arr = new Uint8Array(bytes);
  for (let i = 0; i < arr.length; i++) bin += String.fromCharCode(arr[i]);
  return `data:${mime};base64,${btoa(bin)}`;
}

function contactName(token) {
  const c = state.contacts.find((x) => x.token === token);
  return c && c.nickname ? c.nickname : token;
}

// Dark (default) / light / follow the system; stored in config.json so the
// lock screen uses it too.
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
function applyTheme(theme) {
  state.theme = theme || "dark";
  const dark = state.theme === "dark" || (state.theme === "system" && darkQuery.matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}
darkQuery.addEventListener("change", () => applyTheme(state.theme));

// Interface language (Türkçe / English). Stored in config.json; on first
// start it follows the computer's language.
function setLang(lang) {
  LANG = lang === "en" ? "en" : "tr";
  document.documentElement.lang = LANG;
  for (const e of document.querySelectorAll("[data-t]")) e.textContent = L(e.dataset.t);
  for (const e of document.querySelectorAll("[data-t-ph]")) e.placeholder = L(e.dataset.tPh);
  for (const e of document.querySelectorAll("[data-t-title]")) e.title = L(e.dataset.tTitle);
  labelIconButtons();
  if (state.net) renderNet(state.net);
  if (!$("main").classList.contains("hidden") || !$("settings").classList.contains("hidden")) {
    refreshSidebar().catch(() => {});
    if (state.current) reloadMessages();
  }
}
async function initLang(lang) {
  if (!lang) {
    lang = (navigator.language || "").toLowerCase().startsWith("tr") ? "tr" : "en";
    await invoke("set_lang", { lang }).catch(() => {});
  }
  if (lang !== LANG || document.documentElement.lang !== lang) setLang(lang);
  else labelIconButtons();
}
// Icon-only buttons: screen readers read the title as the button's name.
function labelIconButtons() {
  for (const e of document.querySelectorAll("button[data-t-title]")) e.setAttribute("aria-label", e.title);
}

function initials(name) {
  const t = (name || "?").replace(/^PIP-/, "").trim();
  return (t[0] || "?").toLocaleUpperCase(LOCALE());
}

function shortTime(secs) {
  const d = new Date(secs * 1000);
  const now = new Date();
  if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString(LOCALE(), { hour: "2-digit", minute: "2-digit" });
  const y = new Date(now);
  y.setDate(now.getDate() - 1);
  if (d.toDateString() === y.toDateString()) return L("Dün");
  if (now - d < 6 * 86400000) return d.toLocaleDateString(LOCALE(), { weekday: "short" });
  return d.toLocaleDateString(LOCALE(), { day: "numeric", month: "short" });
}

// ─────────────────────────────── lock screen ───────────────────────────────

// Removes every message and name from the window (lock).
function clearSensitive() {
  closeModal();
  for (const n of document.querySelectorAll(".once-layer")) n.remove();
  if (rec.on) stopRecording(false);
  closeChat();
  state.contacts = state.groups = state.convs = [];
  state.imageCache = {};
  $("messages").replaceChildren();
  $("conv-list").replaceChildren();
  $("requests").replaceChildren();
  $("set-pane").replaceChildren();
  state.archiveOpen = false;
}

// Back to the list (on a phone the list and the chat take turns).
function closeChat() {
  state.current = null;
  $("chat-view").classList.add("hidden");
  $("empty").classList.remove("hidden");
  $("main").classList.remove("in-chat");
}

function showScreen(id) {
  for (const s of ["lock", "main", "settings"]) $(s).classList.toggle("hidden", s !== id);
}

async function showLock(keepError) {
  const st = await invoke("status");
  applyTheme(st.config.theme);
  await initLang(st.config.lang);
  $("lock-foot").textContent = L("Uçtan uca şifreli · sunucusuz · Sürüm {v}", { v: st.version });
  if (st.unlocked) return showMain();
  clearSensitive();
  document.body.classList.remove("blurred");
  showScreen("lock");
  $("create-form").classList.toggle("hidden", st.has_account);
  $("unlock-form").classList.toggle("hidden", !st.has_account);
  $("restore-links").classList.toggle("hidden", st.has_account);
  $("lock-lead").textContent = !st.has_account
    ? L("Hiçbir bilgi istemiyoruz. Hesabın sadece bu cihazda, şifreli olarak tutulur.")
    : st.screen_locked
      ? L("Kullanılmadığı için kilitlendi. Mesajlar arka planda gelmeye devam ediyor.")
      : L("Kilitli. Devam etmek için parolanı gir.");
  if (!keepError) $("lock-error").textContent = "";
  lockCountdown(st.wait_secs);
  focusField(st.has_account ? $("unlock-pass") : $("create-pass"));
}

// After too many wrong passwords the button waits; this shows how long.
function lockCountdown(secs) {
  clearInterval(lockCountdown.timer);
  const btn = $("unlock-btn");
  const until = Date.now() + secs * 1000;
  const tick = () => {
    const left = Math.ceil((until - Date.now()) / 1000);
    if (left <= 0) {
      clearInterval(lockCountdown.timer);
      btn.disabled = false;
      btn.textContent = L("Kilidi aç");
      return;
    }
    btn.disabled = true;
    const h = Math.floor(left / 3600), m = Math.floor((left % 3600) / 60), sec = left % 60;
    btn.textContent = L("Bekle: {h}{m} dk {s} sn", { h: h ? L("{h} sa ", { h }) : "", m, s: String(sec).padStart(2, "0") });
  };
  tick();
  if (secs > 0) lockCountdown.timer = setInterval(tick, 1000);
}

// Strength bar under a new-password field.
function meter(input) {
  const fill = el("span");
  const hint = el("span", { cls: "hint" });
  const box = el("div", { cls: "meter" }, el("div", { cls: "bar" }, fill), hint);
  let seq = 0;
  input.addEventListener("input", async () => {
    const mine = ++seq;
    if (!input.value) {
      fill.style.width = "0";
      hint.textContent = "";
      return;
    }
    const r = await invoke("password_strength", { password: input.value });
    if (mine !== seq) return;
    fill.className = `s${r.score}`;
    fill.style.width = `${(r.score + 1) * 20}%`;
    const label = L(r.ok ? L("Güçlü") : r.score >= 2 ? L("Orta") : L("Zayıf"));
    hint.textContent = `${label}. ${r.ok ? "" : r.hint}`;
  });
  return box;
}

async function withBusy(fn) {
  $("lock-busy").classList.remove("hidden");
  $("lock-error").textContent = "";
  try {
    await fn();
    await showMain();
  } catch (e) {
    // The account may be gone (wipe after too many wrong passwords), or a
    // wait may have started: show the screen as it is now.
    await showLock(true);
    $("lock-error").textContent = String(e);
  } finally {
    $("lock-busy").classList.add("hidden");
  }
}

$("create-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  const p1 = $("create-pass").value;
  if (p1 !== $("create-pass2").value) {
    $("lock-error").textContent = L("Parolalar aynı değil.");
    return;
  }
  withBusy(async () => {
    await invoke("create_account", { passphrase: p1 });
    // Show the recovery words once, right away (screenshots allowed here only).
    setTimeout(() => showWords(p1, true), 300);
  });
});

function passInput(placeholder, auto = "new-password") {
  const i = el("input");
  i.type = "password";
  i.placeholder = placeholder;
  i.autocomplete = auto;
  return i;
}

// Shared by both restore paths: the new password for this device.
function newPassFields() {
  const p1 = passInput(L("Bu cihaz için yeni parola (en az 12 karakter)"));
  const p2 = passInput(L("Yeni parolayı tekrar yaz"));
  return { p1, p2, meter: meter(p1), ok: () => p1.value === p2.value };
}
$("create-meter").replaceWith(meter($("create-pass")));

$("restore-backup-btn").addEventListener("click", () => {
  let path = null;
  const fileLabel = el("span", { cls: "hint", text: L("Dosya seçilmedi") });
  const pick = el("button", { text: L("Yedek dosyasını seç"), onclick: async () => {
    try {
      path = await invoke("pick_backup");
    } catch (e) {
      path = null;
    }
    fileLabel.textContent = path || L("Dosya seçilmedi");
  } });
  const bpw = passInput(L("Yedek parolası"), "off");
  const np = newPassFields();
  const err = el("p", { cls: "error" });
  const go = el("button", { cls: "primary", text: L("Geri yükle"), onclick: async () => {
    if (!path) return (err.textContent = L("Önce yedek dosyasını seç."));
    if (!np.ok()) return (err.textContent = L("Parolalar aynı değil."));
    go.disabled = true;
    err.textContent = "";
    try {
      await invoke("restore_backup", { backupPassword: bpw.value, passphrase: np.p1.value });
      closeModal();
      await showMain();
      toast(L("Yedek geri yüklendi. Şifreli oturumlar kişilerin bağlanınca kendiliğinden yenilenir."));
    } catch (e) {
      err.textContent = String(e);
    } finally {
      go.disabled = false;
    }
  } });
  showModal(L("Yedekten geri yükle"),
    el("p", { cls: "hint", text: L("Kişilerin, grupların ve mesajların geri gelir. Token'ın ve Tor adresin aynı kalır.") }),
    el("div", { cls: "row" }, pick, fileLabel), bpw, np.p1, np.meter, np.p2, err, go);
});

$("restore-words-btn").addEventListener("click", () => {
  const words = el("textarea");
  words.rows = 4;
  words.placeholder = L("24 kurtarma kelimesini sırasıyla, aralarında boşluk bırakarak yaz");
  words.autocomplete = "off";
  words.spellcheck = false;
  const np = newPassFields();
  const err = el("p", { cls: "error" });
  const go = el("button", { cls: "primary", text: L("Hesabımı geri getir"), onclick: async () => {
    if (!np.ok()) return (err.textContent = L("Parolalar aynı değil."));
    go.disabled = true;
    err.textContent = "";
    try {
      await invoke("restore_words", { words: words.value, passphrase: np.p1.value });
      closeModal();
      await showMain();
      toast(L("Hesabın geri geldi. Kişilerini kartlarıyla yeniden ekle."));
    } catch (e) {
      err.textContent = String(e);
    } finally {
      go.disabled = false;
    }
  } });
  showModal(L("Kurtarma kelimeleriyle geri yükle"),
    el("p", { cls: "hint", text: L("Aynı token ve aynı Tor adresi geri gelir. Kişiler ve mesajlar kelimelerde yoktur: kişilerini kartlarıyla yeniden ekle (seni tanımaya devam ederler). Hepsini geri almak için şifreli yedek kullan.") }),
    words, np.p1, np.meter, np.p2, err, go);
  focusField(words);
});

$("unlock-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  withBusy(() => invoke("unlock", { passphrase: $("unlock-pass").value }));
  $("unlock-pass").value = "";
});

// ─────────────────────────────── main screen ───────────────────────────────

async function showMain() {
  showScreen("main");
  $("create-pass").value = $("create-pass2").value = "";
  const st = await invoke("status");
  if (!st.unlocked) return showLock();
  applyTheme(st.config.theme);
  await initLang(st.config.lang);
  $("me-token").textContent = st.token;
  setPresenceUi(st.presence || "online");
  renderNet(st.net);
  await refreshSidebar();
  offerPendingCard();
  // Ask for notification permission once (iPhone and macOS show a prompt).
  if ((st.config.notify || "generic") !== "off" && !localStorage.getItem("notifyAsked")) {
    localStorage.setItem("notifyAsked", "1");
    invoke("notify_permission").catch(() => {});
  }
}

let netSeq = -1;
function renderNet(net) {
  // Live updates and status replies can arrive out of order; keep the newest.
  if (net.seq < netSeq) return;
  netSeq = net.seq;
  state.net = net;
  const lan = $("net-lan");
  lan.querySelector("span").textContent = L("Yerel ağ · {n}", { n: net.lan_peers });
  lan.classList.toggle("on", net.lan_peers > 0);
  const tor = $("net-tor");
  const torText = { off: L("kapalı"), starting: L("başlıyor"), bootstrapping: L("bağlanıyor"), blocked: L("engelli"), ready: net.tor_peers ? L("hazır · {n}", { n: net.tor_peers }) : L("hazır"), error: L("hata") };
  tor.querySelector("span").textContent = L("Tor · {s}", { s: torText[net.tor] || net.tor });
  tor.title = net.tor_detail || "";
  tor.classList.toggle("on", net.tor === "ready");
  // When Tor looks blocked, a click on the pill opens the bridge settings.
  tor.classList.toggle("warn", net.tor === "blocked" || net.tor === "error");
}
// Your own status: the coloured dot changes at once, before the reply.
function setPresenceUi(v) {
  state.presence = v;
  $("my-presence").value = v;
  $("presence-pill").className = `presence-pill ${v}`;
}
$("my-presence").addEventListener("change", async (ev) => {
  const v = ev.target.value;
  const before = state.presence || "online";
  setPresenceUi(v);
  try {
    await call("set_presence", { presence: v });
  } catch {
    return setPresenceUi(before);
  }
  const msg = { online: "Durumun: Çevrimiçi", busy: "Durumun: Meşgul", invisible: "Görünmezsin: birkaç dakika içinde kişilerin seni çevrimdışı görür ve ✓✓ almaz." };
  toast(L(msg[v]));
});

const PRESENCE_TEXT = { online: "Çevrimiçi", busy: "Meşgul", offline: "Çevrimdışı" };
function presenceOf(token) {
  const c = state.contacts.find((x) => x.token === token);
  return c && c.status === "Accepted" ? c.presence : null;
}
function dot(presence) {
  const d = el("span", { cls: "dot" + (presence ? ` ${presence}` : "") });
  if (presence) {
    d.title = L(PRESENCE_TEXT[presence]);
    d.setAttribute("role", "img");
    d.setAttribute("aria-label", d.title);
  }
  return d;
}
function avatar(conv, title) {
  if (conv.Group !== undefined) return el("div", { cls: "av group" }, icon("users", 16));
  const p = presenceOf(conv.Direct);
  return el("div", { cls: "av", text: initials(title) }, p ? dot(p) : null);
}
function badge() {
  const b = el("span", { cls: "verified", title: L("Doğrulandı") }, icon("badge-check", 14));
  return b;
}

$("net-tor").addEventListener("click", () => {
  if ($("net-tor").classList.contains("warn")) openSettings("network");
});

async function refreshSidebar() {
  [state.contacts, state.groups, state.convs, state.invites] = await Promise.all([
    invoke("contacts"), invoke("groups"), invoke("conversations"), invoke("group_invites").catch(() => []),
  ]);
  renderRequests();
  renderConversations();
  if (state.current) renderChatHeader();
}

function isVerified(token) {
  const c = state.contacts.find((x) => x.token === token);
  return !!(c && c.verified);
}

function renderRequests() {
  const box = $("requests");
  box.replaceChildren();
  for (const c of state.contacts.filter((x) => x.status === "Request")) {
    box.append(
      el("div", { cls: "request" },
        el("strong", { text: L("Seni kişilerine eklemek istiyor") }),
        el("span", { cls: "mono muted", text: c.token }),
        el("span", { cls: "muted small", text: L("Doğrulanmamış. Tanıdığın biri gibi görünüyorsa token'ını ondan yüz yüze teyit et; anahtarı değişen biri de yeni kişi olarak gelir.") }),
        el("div", { cls: "row" },
          el("button", { cls: "primary", text: L("Kabul et"), onclick: () => contactAction(c.token, "accept") }),
          el("button", { text: L("Reddet"), onclick: () => contactAction(c.token, "remove") }),
          // Messages that came with the request can be read before saying yes.
          state.convs.some((v) => v.conversation.Direct === c.token && v.last)
            ? el("button", { text: L("Aç"), onclick: () => openConversation({ Direct: c.token }) })
            : null,
          el("button", { cls: "danger", text: L("Engelle"), onclick: () => contactAction(c.token, "block") }),
          el("button", { cls: "danger", text: L("Şikayet et"), onclick: () => reportContact(c.token) }),
        ),
      ),
    );
  }
  // Group invitations from people we have not accepted wait here.
  for (const g of state.invites || []) {
    const answer = async (accept) => {
      await call("answer_group_invite", { groupId: g.group_id, accept }).catch(() => {});
      await refreshSidebar();
    };
    box.append(
      el("div", { cls: "request" },
        el("strong", { text: L("Grup daveti: \"{name}\"", { name: g.name }) }),
        el("span", { cls: "muted small", text: L("Davet eden (kişilerinde değil):") }),
        el("span", { cls: "mono muted", text: g.from }),
        el("span", { cls: "muted small", text: L("{n} üye. Katılırsan üyeler seni görür ve sana yazabilir.", { n: g.members }) }),
        el("div", { cls: "row" },
          el("button", { cls: "primary", text: L("Katıl"), onclick: () => answer(true) }),
          el("button", { cls: "danger", text: L("Reddet"), onclick: () => answer(false) }),
        ),
      ),
    );
  }
}

// A location is sent as a plain text message holding a geo: URI (RFC 5870),
// e.g. "geo:41.0082376,28.9783589;u=5". Older PipPop versions simply show
// the text; newer ones draw a location card.
function parseGeo(text) {
  const m = /^geo:(-?\d{1,2}(?:\.\d{1,10})?),(-?\d{1,3}(?:\.\d{1,10})?)(?:;u=(\d{1,7}(?:\.\d{1,3})?))?$/.exec(text);
  if (!m) return null;
  const lat = Number(m[1]), lon = Number(m[2]);
  if (Math.abs(lat) > 90 || Math.abs(lon) > 180) return null;
  return { lat, lon, accuracy: m[3] === undefined ? null : Number(m[3]), text: m[1] + ", " + m[2] };
}

function renderLocation(g) {
  const card = el("div", { cls: "loc" },
    el("div", { cls: "loc-head" }, icon("map-pin", 16), el("b", { text: L("Konum") })),
    el("div", { cls: "loc-coords", text: g.text }),
    g.accuracy === null ? null : el("div", { cls: "muted small", text: L("Doğruluk: ±{m} m", { m: Math.round(g.accuracy) }) }),
    el("div", { cls: "loc-actions" },
      el("button", { text: L("Haritada aç"), onclick: () => call("open_map", { lat: g.lat, lon: g.lon }) }),
      el("button", { text: L("Kopyala"), onclick: async () => {
        await navigator.clipboard.writeText(g.text);
        toast(L("Koordinatlar kopyalandı."));
      } })));
  return card;
}

function previewOf(m) {
  if (!m) return L("Henüz mesaj yok");
  const who = m.from ? "" : L("Sen: ");
  const c = m.content;
  if (c.Text !== undefined && parseGeo(c.Text)) return who + "📍 " + L("Konum");
  if (c.Text !== undefined) return who + c.Text;
  if (c.Attachment) {
    const a = c.Attachment;
    if (a.view_once) return who + "👁 " + L("Tek gösterimlik fotoğraf");
    if (a.mime.startsWith("audio/")) return who + "🎙 " + L("Sesli mesaj");
    return who + (a.mime.startsWith("image/") ? L("Fotoğraf") : a.name);
  }
  if (c.TimerChanged) return L("Kaybolan mesajlar: {t}", { t: timerLabel(c.TimerChanged.secs) });
  return "";
}

function renderConversations() {
  const list = $("conv-list");
  list.replaceChildren();
  const q = $("search").value.trim().toLocaleLowerCase(LOCALE());
  // Archived chats live under Settings → Privacy → Archived chats.
  for (const s of state.convs.filter((x) => !x.archived)) {
    if (q && !s.title.toLocaleLowerCase(LOCALE()).includes(q)) continue;
    const li = convItem(s);
    if (same(s.conversation, state.current)) li.classList.add("active");
    list.append(li);
  }
}

function convItem(s, onOpen) {
  const isGroup = s.conversation.Group !== undefined;
  const open = onOpen || (() => openConversation(s.conversation));
  const li = el("li", {},
    avatar(s.conversation, s.title),
    el("div", { cls: "conv-main" },
      el("div", { cls: "conv-name" },
        el("span", { text: s.title }),
        !isGroup && isVerified(s.conversation.Direct) ? badge() : null,
        s.muted ? el("span", { cls: "muted-ic", title: L("Sessizde") }, icon("bell-off", 13)) : null),
      el("div", { cls: "preview", text: previewOf(s.last) })),
    el("div", { cls: "conv-side" },
      el("span", { cls: "time", text: s.last ? shortTime(s.last.sent_at) : "" }),
      s.unread ? el("span", { cls: "unread", text: s.unread > 99 ? "99+" : String(s.unread) }) : null),
  );
  if (s.unread) li.classList.add("has-unread");
  onPress(li, open, () => convMenu(s));
  return li;
}

// Click opens; a long press (phones) or a right click (computers) opens the
// conversation's menu instead.
function onPress(node, onClick, onMenu) {
  let timer = null;
  let fired = false;
  let start = null;
  node.addEventListener("touchstart", (ev) => {
    fired = false;
    start = ev.touches[0] && { x: ev.touches[0].clientX, y: ev.touches[0].clientY };
    timer = setTimeout(() => {
      fired = true;
      timer = null;
      // The finger is still down: keep iOS from selecting the menu's text.
      const sel = window.getSelection();
      if (sel) sel.removeAllRanges();
      onMenu();
    }, 480);
  }, { passive: true });
  const cancel = () => { clearTimeout(timer); timer = null; };
  node.addEventListener("touchmove", (ev) => {
    const t = ev.touches[0];
    if (start && t && Math.hypot(t.clientX - start.x, t.clientY - start.y) > 10) cancel();
  }, { passive: true });
  node.addEventListener("touchend", (ev) => {
    cancel();
    if (fired && ev.cancelable) ev.preventDefault();
  });
  node.addEventListener("touchcancel", cancel);
  node.addEventListener("click", (ev) => {
    if (fired) {
      fired = false;
      ev.preventDefault();
      return;
    }
    onClick();
  });
  node.addEventListener("contextmenu", (ev) => {
    ev.preventDefault();
    if (!fired) onMenu();
  });
  // Keyboard: Tab reaches it, Enter or Space opens it, the menu key or
  // Shift+F10 shows its menu.
  node.tabIndex = 0;
  node.addEventListener("keydown", (ev) => {
    if (ev.target !== node) return;
    if (ev.key === "Enter" || ev.key === " ") {
      ev.preventDefault();
      onClick();
    } else if (ev.key === "ContextMenu" || (ev.key === "F10" && ev.shiftKey)) {
      ev.preventDefault();
      onMenu();
    }
  });
}

function convMenu(s) {
  const conv = s.conversation;
  const act = async (action, done) => {
    closeModal();
    await call("conversation_action", { conversation: conv, action });
    await refreshSidebar();
    if (done) toast(done);
    if (state.settings && !$("settings").classList.contains("hidden")) renderSettings(state.section || "privacy");
  };
  const item = (ic, label, fn, cls) => el("button", { cls: "sheet-btn" + (cls ? " " + cls : ""), onclick: fn }, icon(ic, 17), el("span", { text: label }));
  showModal(s.title,
    el("div", { cls: "sheet" },
      s.archived
        ? item("archive", L("Arşivden çıkar"), () => act("unarchive", L("Sohbet arşivden çıkarıldı.")))
        : item("archive", L("Arşivle"), () => {
            if (same(conv, state.current)) closeChat();
            act("archive", L("Arşivlendi. Ayarlar → Gizlilik → Arşivlenmiş sohbetler altında."));
          }),
      s.muted
        ? item("bell", L("Sesi aç"), () => act("unmute", L("Bildirimler açıldı.")))
        : item("bell-off", L("Sessize al"), () => act("mute", L("Bu sohbetten bildirim gelmeyecek."))),
      s.unread
        ? item("circle-dot", L("Okundu olarak işaretle"), () => act("read"))
        : item("circle-dot", L("Okunmadı olarak işaretle"), () => act("unread")),
      item("trash-2", L("Sohbeti sil"), async () => {
        closeModal();
        const ok = await T.dialog.ask(
          L("Bu sohbetin tüm mesajları bu cihazdan silinsin mi? Karşı taraftaki mesajlar silinmez."),
          { title: L("Sohbeti sil"), kind: "warning" });
        if (!ok) return;
        await call("clear_conversation", { conversation: conv });
        if (same(conv, state.current)) openConversation(conv);
        await refreshSidebar();
        toast(L("Sohbet silindi."));
      }, "danger")));
}

// ─────────────────────────────── conversation ───────────────────────────────

async function openConversation(conv) {
  state.current = conv;
  $("empty").classList.add("hidden");
  $("chat-view").classList.remove("hidden");
  $("main").classList.add("in-chat");
  renderConversations();
  renderChatHeader();
  const msgs = await call("messages", { conversation: conv });
  const box = $("messages");
  renderMessages(msgs);
  box.scrollTop = box.scrollHeight;
  // Phones: the keyboard opens only when the text field is tapped.
  if (!TOUCH) $("text").focus();
  markRead(conv);
}

async function markRead(conv) {
  const s = state.convs.find((x) => same(x.conversation, conv));
  if (s && !s.unread) return;
  await invoke("conversation_action", { conversation: conv, action: "read" }).catch(() => {});
  refreshSidebar();
}

function renderChatHeader() {
  const conv = state.current;
  const summary = state.convs.find((s) => same(s.conversation, conv));
  if (conv.Direct) {
    const name = contactName(conv.Direct);
    $("chat-name").textContent = name;
    const p = presenceOf(conv.Direct);
    const v = isVerified(conv.Direct);
    $("chat-badge").replaceChildren(v ? badge() : "");
    $("chat-avatar").replaceWith(Object.assign(avatar(conv, name), { id: "chat-avatar" }));
    // The token is long: it stays in the tooltip and in the chat menu.
    $("chat-sub").textContent = [p ? L(PRESENCE_TEXT[p]) : null, v ? L("doğrulandı") : L("doğrulanmadı")].filter(Boolean).join(" · ");
    $("chat-sub").title = conv.Direct;
  } else {
    const g = state.groups.find((x) => x.id === conv.Group);
    $("chat-name").textContent = g ? g.name : L("Grup");
    $("chat-badge").replaceChildren();
    $("chat-avatar").replaceWith(Object.assign(avatar(conv, ""), { id: "chat-avatar" }));
    $("chat-sub").textContent = g ? L("{n} üye", { n: g.members.length }) : "";
  }
  $("timer-select").value = String(summary ? summary.timer : 0);
}

function renderMessage(m) {
  const c = m.content;
  if (c.TimerChanged) {
    const who = m.from ? contactName(m.from) : L("Sen");
    const t = c.TimerChanged.secs;
    return el("div", { cls: "system" }, icon("timer", 13),
      el("span", { text: t ? L("{who} kaybolan mesaj süresini {t} yaptı", { who, t: timerLabel(t) }) : L("{who} kaybolan mesajları kapattı", { who }) }));
  }
  const box = el("div", { cls: "msg" + (m.from ? "" : " mine") });
  box.dataset.id = m.id;
  if (m.from && state.current && state.current.Group) box.append(el("div", { cls: "from", text: contactName(m.from) }));
  const geo = c.Text !== undefined ? parseGeo(c.Text) : null;
  if (geo) box.append(renderLocation(geo));
  else if (c.Text !== undefined) box.append(document.createTextNode(c.Text));
  if (c.Attachment) box.append(renderAttachment(m, c.Attachment));
  const meta = [new Date(m.sent_at * 1000).toLocaleTimeString(LOCALE(), { hour: "2-digit", minute: "2-digit" })];
  const metaEl = el("div", { cls: "meta", text: meta.join(" · ") },
    el("span", { cls: "prog", text: state.progress[m.id] ? ` · ${state.progress[m.id]}` : "" }));
  if (!m.from) metaEl.append(" ", el("span", { cls: "ticks", text: m.status === "Delivered" ? "✓✓" : "✓" }));
  box.append(metaEl);
  box.addEventListener("contextmenu", (ev) => {
    ev.preventDefault();
    confirmDelete(m);
  });
  return box;
}

function renderAttachment(m, a) {
  if (a.view_once) return renderViewOnce(m, a);
  if (a.mime.startsWith("audio/")) return renderVoice(m, a);
  const wrap = el("div");
  const isImage = a.mime.startsWith("image/");
  if (isImage) {
    const img = el("img", { cls: "photo" });
    img.alt = L("Fotoğraf");
    if (a.thumbnail) img.src = bytesToDataUrl(a.thumbnail, "image/jpeg");
    if (a.complete) loadImage(a.attachment_id, a.mime).then((url) => url && (img.src = url));
    img.addEventListener("click", () => openPhoto(a));
    wrap.append(img);
  } else {
    wrap.append(el("div", { cls: "file" },
      icon("file", 18),
      el("span", { text: `${a.name} (${fmtSize(a.size)})` }),
      a.complete ? el("button", { text: L("Kaydet"), onclick: () => saveAttachment(a) }) : el("span", { cls: "hint", text: m.from ? L("iniyor…") : "" }),
    ));
  }
  if (!a.complete && m.from && isImage) wrap.append(el("div", { cls: "hint", text: L("Önizleme · tam fotoğraf iniyor…") }));
  if (a.caption) wrap.append(el("div", { text: a.caption }));
  return wrap;
}

// A view-once photo: never shown in the chat, opened full screen for ten
// seconds, then gone on both sides.
function renderViewOnce(m, a) {
  const label = (t) => el("div", { cls: "once" }, icon("eye", 16), el("span", { text: t }));
  if (!m.from) {
    return label(a.opened ? L("Tek gösterimlik fotoğraf · açıldı") : L("Tek gösterimlik fotoğraf"));
  }
  if (a.opened) return label(L("Tek gösterimlik fotoğraf · açıldı"));
  if (!a.complete) return label(L("Tek gösterimlik fotoğraf · iniyor…"));
  const btn = el("button", { cls: "once-btn" }, icon("eye", 16), el("span", { text: L("Fotoğrafı aç (10 sn, tek sefer)") }));
  btn.addEventListener("click", () => openViewOnce(m));
  return btn;
}

async function openViewOnce(m) {
  const conversation = state.current;
  let b64;
  try {
    b64 = await call("open_view_once", { conversation, id: m.id });
  } catch {
    return reloadMessages();
  }
  const url = URL.createObjectURL(new Blob([base64ToBytes(b64)], { type: "image/jpeg" }));
  b64 = null;
  const img = el("img", { cls: "once-img" });
  img.src = url;
  img.draggable = false;
  img.addEventListener("contextmenu", (ev) => ev.preventDefault());
  const count = el("div", { cls: "once-count" });
  const close = el("button", { cls: "once-close", text: L("Kapat") });
  const layer = el("div", { cls: "once-layer" }, img, el("div", { cls: "once-bar" }, count, close));
  document.body.append(layer);
  let left = 10;
  let done = false;
  const gone = () => document.hidden && end();
  const end = () => {
    if (done) return;
    done = true;
    clearInterval(timer);
    document.removeEventListener("visibilitychange", gone);
    img.removeAttribute("src");
    URL.revokeObjectURL(url);
    layer.remove();
    reloadMessages();
    refreshSidebar();
  };
  const tick = () => {
    count.textContent = L("{s} sn", { s: left });
    if (left-- <= 0) end();
  };
  const timer = setInterval(tick, 1000);
  tick();
  close.addEventListener("click", end);
  // Leaving the app or locking ends it at once.
  document.addEventListener("visibilitychange", gone);
}

function base64ToBytes(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

// A voice message: loaded and played on request.
function renderVoice(m, a) {
  const secs = Math.max(1, Math.round((a.size - 44) / 32000));
  const dur = `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;
  const wrap = el("div", { cls: "voice" });
  if (!a.complete) {
    wrap.append(icon("mic", 16), el("span", { text: L("Sesli mesaj · iniyor…") }));
    return wrap;
  }
  // Play/pause, a bar to follow and move through the message, the time.
  const fmt = (t) => `${Math.floor(t / 60)}:${String(Math.floor(t % 60)).padStart(2, "0")}`;
  const play = el("button", { cls: "voice-play", label: L("Sesli mesajı oynat") }, icon("play", 16));
  const bar = el("input", { cls: "voice-bar", label: L("Sesli mesajda konum") });
  bar.type = "range";
  bar.min = "0";
  bar.max = String(secs);
  bar.step = "any";
  bar.value = "0";
  const time = el("span", { cls: "voice-time", text: `0:00 / ${dur}` });
  let audio = null;
  const setPlaying = (on) => {
    play.replaceChildren(icon(on ? "pause" : "play", 16));
    play.setAttribute("aria-label", on ? L("Duraklat") : L("Sesli mesajı oynat"));
  };
  async function load() {
    if (audio) return audio;
    const b64 = await invoke("attachment_data", { attachmentId: a.attachment_id }).catch(() => null);
    if (!b64) {
      toast(L("Ses dosyası bulunamadı."));
      return null;
    }
    audio = new Audio(URL.createObjectURL(new Blob([base64ToBytes(b64)], { type: a.mime })));
    audio.addEventListener("loadedmetadata", () => {
      if (Number.isFinite(audio.duration)) bar.max = String(audio.duration);
    });
    audio.addEventListener("timeupdate", () => {
      bar.value = String(audio.currentTime);
      time.textContent = `${fmt(audio.currentTime)} / ${dur}`;
    });
    audio.addEventListener("ended", () => {
      setPlaying(false);
      bar.value = "0";
      time.textContent = `0:00 / ${dur}`;
    });
    return audio;
  }
  play.addEventListener("click", async () => {
    const au = await load();
    if (!au) return;
    if (au.paused) {
      au.play().catch(() => {});
      setPlaying(true);
    } else {
      au.pause();
      setPlaying(false);
    }
  });
  bar.addEventListener("input", async () => {
    const au = await load();
    if (au) au.currentTime = Number(bar.value);
  });
  wrap.append(play, bar, time);
  return wrap;
}

async function loadImage(id, mime) {
  if (state.imageCache[id]) return state.imageCache[id];
  const b64 = await invoke("attachment_data", { attachmentId: id }).catch(() => null);
  if (!b64) return null;
  return (state.imageCache[id] = `data:${mime};base64,${b64}`);
}

async function openPhoto(a) {
  const url = a.complete ? await loadImage(a.attachment_id, a.mime) : null;
  if (!url) return;
  const img = el("img", { cls: "photo-full" });
  img.src = url;
  showModal(L("Fotoğraf"), img, el("button", { text: L("Kaydet"), onclick: () => saveAttachment(a) }));
}

async function saveAttachment(a) {
  const saved = await call("save_attachment", { attachmentId: a.attachment_id, name: a.name });
  if (saved) toast(IOS ? L("Kaydedildi: Dosyalar → iPhone'umda → PipPop.") : L("Kaydedildi."));
}

async function confirmDelete(m) {
  const ok = await T.dialog.ask(L("Bu mesaj sadece bu cihazdan silinsin mi?"), { title: L("Mesajı sil"), kind: "warning" });
  if (!ok) return;
  await call("delete_message", { conversation: state.current, id: m.id });
  document.querySelector(`.msg[data-id="${m.id}"]`)?.remove();
  refreshSidebar();
}

async function reloadMessages() {
  const conv = state.current;
  const msgs = await invoke("messages", { conversation: conv }).catch(() => null);
  if (!msgs || !same(conv, state.current)) return;
  const box = $("messages");
  const top = box.scrollTop;
  renderMessages(msgs);
  box.scrollTop = top;
}

// Messages are grouped by day: "Bugün", "Dün", then the date.
const dayKey = (secs) => new Date(secs * 1000).toDateString();
function dayLabel(secs) {
  const d = new Date(secs * 1000);
  const now = new Date();
  const y = new Date(now);
  y.setDate(now.getDate() - 1);
  if (d.toDateString() === now.toDateString()) return L("Bugün");
  if (d.toDateString() === y.toDateString()) return L("Dün");
  const opts = { day: "numeric", month: "long" };
  if (d.getFullYear() !== now.getFullYear()) opts.year = "numeric";
  return d.toLocaleDateString(LOCALE(), opts);
}
function daySep(secs) {
  const sep = el("div", { cls: "day-sep" }, el("span", { text: dayLabel(secs) }));
  sep.dataset.day = dayKey(secs);
  return sep;
}
function renderMessages(msgs) {
  const out = [];
  let day = null;
  for (const m of msgs) {
    if (dayKey(m.sent_at) !== day) {
      day = dayKey(m.sent_at);
      out.push(daySep(m.sent_at));
    }
    out.push(renderMessage(m));
  }
  const box = $("messages");
  // The history is not read out as "new" when a chat opens.
  box.setAttribute("aria-busy", "true");
  box.replaceChildren(...out);
  box.removeAttribute("aria-busy");
}

function appendMessage(m) {
  if (!same(m.conversation, state.current)) return;
  const box = $("messages");
  const near = box.scrollHeight - box.scrollTop - box.clientHeight < 120;
  const seps = box.querySelectorAll(".day-sep");
  const lastSep = seps[seps.length - 1];
  if (!lastSep || lastSep.dataset.day !== dayKey(m.sent_at)) box.append(daySep(m.sent_at));
  box.append(renderMessage(m));
  if (near || !m.from) box.scrollTop = box.scrollHeight;
}

// composer
// Phones: Enter starts a new line; only the send button sends. Computers:
// Enter sends, Shift+Enter starts a new line.
const TOUCH = IOS || window.matchMedia("(pointer: coarse)").matches;
const text = $("text");
text.enterKeyHint = TOUCH ? "enter" : "send";
text.addEventListener("keydown", (ev) => {
  if (!TOUCH && ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
    ev.preventDefault();
    $("composer").requestSubmit();
  }
});
// Tapping the composer's buttons must not take the focus from the text
// field: otherwise the keyboard closes and opens again on every send.
for (const id of ["send-btn", "attach-btn", "loc-btn", "mic-btn"]) {
  $(id).addEventListener("pointerdown", (ev) => {
    if (document.activeElement === text) ev.preventDefault();
  });
}
text.addEventListener("input", () => {
  text.style.height = "auto";
  text.style.height = Math.min(text.scrollHeight, 160) + "px";
});
$("composer").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const value = text.value.trim();
  if (!value || !state.current) return;
  const m = await call("send_text", { conversation: state.current, text: value });
  text.value = "";
  text.style.height = "auto";
  appendMessage(m);
  refreshSidebar();
});
// iPhone: keep the chat exactly the size of the part of the screen the
// keyboard leaves free, so nothing jumps while it opens or closes.
if (IOS && window.visualViewport) {
  // The chat stays at its last message when the keyboard opens or closes.
  let atEnd = true;
  $("messages").addEventListener("scroll", () => {
    const box = $("messages");
    atEnd = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  }, { passive: true });
  // Dragging the messages puts the keyboard away, as in other messengers.
  $("messages").addEventListener("touchmove", () => {
    if (document.activeElement === text) text.blur();
  }, { passive: true });
  const fit = () => {
    const vv = window.visualViewport;
    const keep = atEnd;
    document.documentElement.style.setProperty("--vvh", `${vv.height}px`);
    if (keep) requestAnimationFrame(() => { $("messages").scrollTop = $("messages").scrollHeight; });
    document.documentElement.classList.toggle("kb", vv.height < window.innerHeight - 120);
    if (window.scrollY) window.scrollTo(0, 0);
  };
  window.visualViewport.addEventListener("resize", () => {
    fit();
    reveal();
  });
  window.visualViewport.addEventListener("scroll", fit);
  fit();
  // The field being typed into scrolls into the free part of the screen,
  // once the keyboard is up (it comes up with an animation).
  const reveal = () => {
    const f = document.activeElement;
    if (!f || f.id === "text" || !/INPUT|TEXTAREA|SELECT/.test(f.tagName)) return;
    f.scrollIntoView({ block: "center" });
    if (window.scrollY) window.scrollTo(0, 0);
  };
  document.addEventListener("focusin", () => {
    setTimeout(reveal, 50);
    setTimeout(reveal, 400);
  });
}
// Attach: gallery, camera (phones), file, or a view-once photo.
$("attach-btn").addEventListener("click", () => {
  if (!state.current) return;
  const conversation = state.current;
  const item = (ic, label, fn) => el("button", { cls: "sheet-btn", onclick: () => { closeModal(); fn(); } }, icon(ic, 17), el("span", { text: label }));
  showModal(L("Gönder"),
    el("div", { cls: "sheet" },
      item("image", L("Galeriden fotoğraf"), () => pickPhoto(conversation, { viewOnce: false })),
      TOUCH ? item("camera", L("Kamerayla çek"), () => pickPhoto(conversation, { viewOnce: false, camera: true })) : null,
      item("file", L("Dosya"), async () => {
        const m = await call("send_file", { conversation, caption: "" }).catch(() => null);
        if (!m) return;
        if (same(conversation, state.current)) appendMessage(m);
        refreshSidebar();
      }),
      item("eye", L("Tek gösterimlik fotoğraf"), () => pickPhoto(conversation, { viewOnce: true })),
      el("p", { cls: "hint", text: L("Tek gösterimlik fotoğraf bir kez, 10 saniye görünür; sonra iki taraftan da silinir. Sen de tekrar açamazsın. Karşı taraf ekranı başka bir telefonla fotoğraflayabilir.") })));
});

// Photos come from the system's own picker (on iPhone: Photos, Camera or
// Files). Only the chosen picture reaches the page, never a path.
function pickPhoto(conversation, { viewOnce, camera }) {
  const input = el("input");
  input.type = "file";
  input.accept = "image/*";
  if (camera) input.setAttribute("capture", "environment");
  input.style.display = "none";
  input.addEventListener("change", async () => {
    const file = input.files && input.files[0];
    input.remove();
    if (!file) return;
    if (file.size > 25 * 1024 * 1024) return toast(L("Dosya en fazla 25 MB olabilir."));
    toast(L("Gönderiliyor…"));
    const data = await new Promise((ok, fail) => {
      const r = new FileReader();
      r.onload = () => ok(String(r.result).split(",")[1] || "");
      r.onerror = () => fail(r.error);
      r.readAsDataURL(file);
    }).catch(() => null);
    if (data === null) return toast(L("Dosya okunamadı."));
    try {
      const m = await call("send_picked", { conversation, name: file.name || "photo.jpg", data, viewOnce: !!viewOnce });
      if (same(conversation, state.current)) appendMessage(m);
      refreshSidebar();
    } catch (_) {
      // call() showed the error.
    }
  });
  document.body.append(input);
  input.click();
}
// ─────────────────────────────── voice messages ───────────────────────────────
// Recorded here as plain samples; PipPop turns them into the robot voice
// (Settings → Privacy → Hide my voice) before anything is stored or sent.
const VOICE_RATE = 16000;
const VOICE_MAX_SECS = 300;
const rec = { on: false };

$("mic-btn").addEventListener("click", () => (rec.on ? null : startRecording()));
$("rec-cancel").addEventListener("click", () => stopRecording(false));
$("rec-send").addEventListener("click", () => stopRecording(true));

async function startRecording() {
  if (!state.current || rec.on) return;
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
    return toast(L("Bu cihazda ses kaydı yapılamıyor."));
  }
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, channelCount: 1 } });
  } catch {
    return toast(L("Mikrofon izni yok. Sistem ayarlarından PipPop'a mikrofon izni ver."));
  }
  const ctx = new (window.AudioContext || window.webkitAudioContext)();
  const source = ctx.createMediaStreamSource(stream);
  const node = ctx.createScriptProcessor(4096, 1, 1);
  const chunks = [];
  let samples = 0;
  node.onaudioprocess = (ev) => {
    const d = ev.inputBuffer.getChannelData(0);
    chunks.push(new Float32Array(d));
    samples += d.length;
    if (samples / ctx.sampleRate >= VOICE_MAX_SECS) stopRecording(true);
  };
  source.connect(node);
  node.connect(ctx.destination);
  Object.assign(rec, { on: true, stream, ctx, source, node, chunks, conversation: state.current, started: Date.now() });
  $("composer").classList.add("recording");
  const tick = () => {
    const s = Math.floor((Date.now() - rec.started) / 1000);
    $("rec-time").textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  };
  tick();
  rec.timer = setInterval(tick, 500);
}

async function stopRecording(send) {
  if (!rec.on) return;
  rec.on = false;
  clearInterval(rec.timer);
  $("composer").classList.remove("recording");
  const { stream, ctx, source, node, chunks, conversation } = rec;
  node.onaudioprocess = null;
  try { source.disconnect(); node.disconnect(); } catch (_) { /* already */ }
  for (const t of stream.getTracks()) t.stop();
  const rate = ctx.sampleRate;
  ctx.close().catch(() => {});
  rec.chunks = null;
  if (!send) return;
  const pcm = toPcm16(chunks, rate);
  for (const c of chunks) c.fill(0);
  if (pcm.length < VOICE_RATE / 2) return toast(L("Ses kaydı çok kısa."));
  toast(L("Gönderiliyor…"));
  const bytes = new Uint8Array(pcm.buffer);
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
  pcm.fill(0);
  try {
    const m = await call("send_voice", { conversation, pcm: btoa(bin) });
    if (same(conversation, state.current)) appendMessage(m);
    refreshSidebar();
  } catch (_) {
    // call() showed the error.
  }
}

// Down to 16 kHz (averaging) and 16-bit little-endian samples.
function toPcm16(chunks, rate) {
  const total = chunks.reduce((n, c) => n + c.length, 0);
  const step = rate / VOICE_RATE;
  const out = new Int16Array(Math.floor(total / step));
  let ci = 0, off = 0, pos = 0;
  const next = () => {
    while (ci < chunks.length && off >= chunks[ci].length) { ci++; off = 0; }
    return ci < chunks.length ? chunks[ci][off++] : 0;
  };
  for (let i = 0; i < out.length; i++) {
    const end = (i + 1) * step;
    let sum = 0, n = 0;
    while (pos < end) { sum += next(); n++; pos++; }
    const v = Math.max(-1, Math.min(1, n ? sum / n : 0));
    out[i] = v < 0 ? v * 32768 : v * 32767;
  }
  return out;
}

$("loc-btn").addEventListener("click", async () => {
  if (!state.current) return;
  const conversation = state.current;
  const ok = await T.dialog.ask(
    L("Şu anki konumun, en hassas koordinatlarıyla bu sohbete gönderilsin mi? Konumu bulmak için cihazın konum servisi kullanılır."),
    { title: L("Konum gönder") });
  if (!ok) return;
  const btn = $("loc-btn");
  btn.disabled = true;
  toast(L("Konum alınıyor…"));
  try {
    const p = await call("current_location");
    const text = `geo:${p.lat.toFixed(7)},${p.lon.toFixed(7)};u=${Math.max(0, Math.round(p.accuracy * 10) / 10)}`;
    const m = await call("send_text", { conversation, text });
    if (same(conversation, state.current)) appendMessage(m);
    refreshSidebar();
  } catch (_) {
    // call() already showed the error.
  } finally {
    btn.disabled = false;
  }
});
$("timer-select").addEventListener("change", async (ev) => {
  const secs = Number(ev.target.value);
  const m = await call("set_timer", { conversation: state.current, secs });
  appendMessage(m);
  refreshSidebar();
});

// ─────────────────────────────── modals ───────────────────────────────

// The element that had the focus before the dialog opened gets it back.
let modalOpener = null;
const FOCUSABLE = "button, [href], input, select, textarea, [tabindex]:not([tabindex='-1'])";
function modalFocusables() {
  return [...$("modal").querySelectorAll(FOCUSABLE)].filter((e) => !e.disabled && e.offsetParent !== null);
}
function showModal(title, ...content) {
  if (modalClosed) closeModal();
  const wasOpen = !$("modal").classList.contains("hidden");
  if (!wasOpen) modalOpener = document.activeElement;
  $("modal-title").textContent = title;
  $("modal-body").replaceChildren(...content.filter(Boolean));
  $("modal").classList.remove("hidden");
  // Keyboard users land inside the dialog (phones: no keyboard pops up).
  if (!TOUCH) {
    const first = modalFocusables().find((e) => e.id !== "modal-close") || $("modal-close");
    first.focus();
  }
}
let modalClosed = null;
function closeModal() {
  const wasOpen = !$("modal").classList.contains("hidden");
  $("modal").classList.add("hidden");
  const f = modalClosed;
  modalClosed = null;
  if (f) f();
  if (!TOUCH && wasOpen && $("modal").classList.contains("hidden") && modalOpener && document.contains(modalOpener)) {
    modalOpener.focus();
  }
  if ($("modal").classList.contains("hidden")) modalOpener = null;
}
// Tab and Shift+Tab stay inside an open dialog.
document.addEventListener("keydown", (ev) => {
  if (ev.key !== "Tab" || $("modal").classList.contains("hidden")) return;
  const list = modalFocusables();
  if (!list.length) return;
  const first = list[0], last = list[list.length - 1];
  if (!$("modal").contains(document.activeElement)) {
    ev.preventDefault();
    first.focus();
  } else if (ev.shiftKey && document.activeElement === first) {
    ev.preventDefault();
    last.focus();
  } else if (!ev.shiftKey && document.activeElement === last) {
    ev.preventDefault();
    first.focus();
  }
});
// Run `f` once when the current modal closes (any way it closes).
function onModalClose(f) {
  modalClosed = f;
}
$("modal-close").addEventListener("click", closeModal);
$("modal").addEventListener("click", (ev) => ev.target === $("modal") && closeModal());
document.addEventListener("keydown", (ev) => ev.key === "Escape" && closeModal());

async function showProfile() {
  const p = await call("profile");
  const qr = el("div", { cls: "qr" });
  // The QR SVG is generated locally from our own card – not from others.
  qr.innerHTML = p.qr_svg;
  const copy = el("button", { cls: "primary", text: L("Kartımı kopyala"), onclick: async () => {
    await navigator.clipboard.writeText(p.card);
    toast(L("Kartın kopyalandı. Sadece güvendiğin kişilerle paylaş."));
  } });
  showModal(L("Profilim"),
    el("p", { cls: "hint", text: L("Token kullanıcı adın. Arkadaşınla yüz yüze ya da telefonda karşılaştırarak doğru kişiyi eklediğinizden emin olun.") }),
    el("div", { cls: "token-big mono", text: p.token }),
    qr,
    el("p", { cls: "hint", text: L("Arkadaşın bu QR kodu PipPop'ta \"Kişi ekle → QR kodu okut\" ile ya da telefonunun kamerasıyla okutabilir. Uzaktaysa aşağıdaki kartı gönder; o da kendi PipPop'una yapıştırsın.") }),
    el("div", { cls: "card-text mono", text: p.card }),
    copy,
    el("p", { cls: "hint", text: p.onion ? L("✓ Kartında Tor adresin var: arkadaşların seni farklı şehirlerden de bulabilir.") : L("Tor adresin henüz hazır değil. Hazır olunca kartın otomatik güncellenir ve kişilerine iletilir.") }),
  );
}
$("me-token").addEventListener("click", showProfile);

$("add-contact-btn").addEventListener("click", () => showAddContact());

function showAddContact(prefill) {
  const card = el("textarea");
  card.rows = 5;
  card.placeholder = L("Arkadaşının kişi kartını buraya yapıştır (pippop2.… ile başlar)");
  const nick = el("input");
  nick.placeholder = L("Takma ad (sadece sende görünür)");
  const err = el("p", { cls: "error" });
  const add = el("button", { cls: "primary", text: L("Ekle"), onclick: async () => {
    try {
      const token = await invoke("add_contact", { card: card.value, nickname: nick.value });
      closeModal();
      await refreshSidebar();
      openConversation({ Direct: token });
      toast(L("{token} eklendi ve ona istek gitti. Token'ı arkadaşınla karşılaştırmayı unutma.", { token }));
    } catch (e) {
      err.textContent = String(e);
    }
  } });
  if (prefill) card.value = prefill;
  const scan = TOUCH ? el("button", { onclick: async () => {
    const text = await scanQr();
    if (text) {
      showAddContact(text);
    } else {
      showAddContact(card.value);
    }
  } }, icon("scan-line", 16), L("QR kodu okut")) : null;
  showModal(L("Kişi ekle"), scan, card, nick, err, add,
    prefill ? el("p", { cls: "hint", text: L("Kart okundu. Doğru kişi olduğundan eminsen \"Ekle\"ye bas.") }) : null,
    el("p", { cls: "hint", text: L("Sadece bir tarafın eklemesi yeterli: eklediğin anda ona istek gider, kabul edince yazışırsınız.") }));
  if (!TOUCH) card.focus();
}

// The phone's camera reads a contact's QR code. The camera picture lies
// under the (now see-through) page; the page draws a frame and "Cancel".
async function scanQr() {
  closeModal();
  const P = "plugin:barcode-scanner|";
  try {
    let perm = await invoke(P + "check_permissions");
    if (perm && perm.camera !== "granted") perm = await invoke(P + "request_permissions");
    if (perm && perm.camera !== "granted") {
      toast(L("Kamera izni yok. Sistem ayarlarından PipPop'a kamera izni ver."));
      return null;
    }
  } catch (_) {
    toast(L("Bu cihazda QR okunamıyor. Kartı yapıştır."));
    return null;
  }
  document.documentElement.classList.add("scanning");
  const ui = el("div", { id: "scan-ui" },
    el("div", { cls: "scan-frame" }),
    el("p", { text: L("Arkadaşının PipPop QR kodunu çerçeveye getir.") }),
    el("button", { text: L("Vazgeç"), onclick: () => invoke(P + "cancel").catch(() => {}) }));
  document.body.append(ui);
  try {
    const r = await invoke(P + "scan", { windowed: true, formats: ["QR_CODE"] });
    return r && r.content ? String(r.content) : null;
  } catch (_) {
    return null;
  } finally {
    ui.remove();
    document.documentElement.classList.remove("scanning");
  }
}

// A pippop:// link (a QR code read with the Camera app) brought a card.
async function offerPendingCard() {
  const card = await invoke("take_pending_card").catch(() => null);
  if (card) showAddContact(card);
}

$("new-group-btn").addEventListener("click", () => {
  const name = el("input");
  name.placeholder = L("Grup adı");
  const accepted = state.contacts.filter((c) => c.status === "Accepted");
  const boxes = accepted.map((c) => {
    const cb = el("input");
    cb.type = "checkbox";
    cb.value = c.token;
    return el("label", { cls: "check" }, cb, el("span", { text: contactName(c.token) }));
  });
  const create = el("button", { cls: "primary", text: L("Grubu oluştur"), onclick: async () => {
    const members = boxes.map((b) => b.querySelector("input")).filter((i) => i.checked).map((i) => i.value);
    const g = await call("create_group", { name: name.value, members });
    closeModal();
    await refreshSidebar();
    openConversation({ Group: g.id });
  } });
  showModal(L("Yeni grup"), name,
    accepted.length ? el("div", {}, ...boxes) : el("p", { cls: "hint", text: L("Önce kişi eklemelisin.") }),
    create,
    el("p", { cls: "hint", text: L("Yönetici sensin. Üye listesi senin imzanla korunur; en fazla 32 üye.") }));
  focusField(name);
});

$("chat-menu-btn").addEventListener("click", () => {
  const conv = state.current;
  if (!conv) return;
  if (conv.Direct) {
    const c = state.contacts.find((x) => x.token === conv.Direct);
    const nick = el("input");
    nick.value = c ? c.nickname : "";
    nick.placeholder = L("Takma ad");
    showModal(L("Kişi"),
      el("div", { cls: "token-big mono", text: conv.Direct }),
      el("p", { cls: "hint", text: L("Bu token'ı arkadaşının kendi uygulamasında gördüğüyle yüz yüze (ya da sesini tanıdığın bir telefon görüşmesinde) karşılaştır. Aynıysa aradaki kimse yok demektir; kişiyi \"doğrulandı\" olarak işaretle.") }),
      c && c.verified
        ? el("div", { cls: "row" },
            el("span", { cls: "verified" }, icon("badge-check", 16), L(" Doğrulandı")),
            el("button", { text: L("Doğrulamayı kaldır"), onclick: () => contactAction(conv.Direct, "unverify").then(closeModal) }))
        : el("button", { cls: "primary", text: L("Token aynı, doğrulandı olarak işaretle"), onclick: () => contactAction(conv.Direct, "verify").then(() => { closeModal(); toast(L("Kişi doğrulandı.")); }) }),
      nick,
      el("div", { cls: "row" },
        el("button", { text: L("Adı kaydet"), onclick: () => contactAction(conv.Direct, "rename", nick.value).then(closeModal) }),
        c && c.status !== "Accepted" ? el("button", { text: L("Kabul et"), onclick: () => contactAction(conv.Direct, "accept").then(closeModal) }) : null,
        el("button", { text: L("Sohbeti temizle"), onclick: () => clearConversation() }),
        el("button", { cls: "danger", text: L("Engelle"), onclick: () => contactAction(conv.Direct, "block").then(closeModal) }),
        el("button", { cls: "danger", text: L("Şikayet et"), onclick: () => reportContact(conv.Direct) }),
        el("button", { cls: "danger", text: L("Kişiyi sil"), onclick: () => removeContact(conv.Direct) }),
      ));
  } else {
    showGroupInfo(conv.Group);
  }
});

function showGroupInfo(id) {
  const g = state.groups.find((x) => x.id === id);
  if (!g) return;
  const rows = g.members.map((t) => el("div", { cls: "member" },
    el("span", { text: (t === g.admin ? "★ " : "") + contactName(t) + (t === $("me-token").textContent ? L(" (sen)") : "") }),
    g.i_am_admin && t !== g.admin ? el("button", { cls: "danger", text: L("Çıkar"), onclick: async () => {
      await call("update_group", { groupId: id, add: [], remove: [t] });
      closeModal();
      refreshSidebar();
    } }) : null));
  const addable = state.contacts.filter((c) => c.status === "Accepted" && !g.members.includes(c.token));
  const select = el("select");
  for (const c of addable) {
    const o = el("option", { text: contactName(c.token) });
    o.value = c.token;
    select.append(o);
  }
  showModal(g.name,
    el("p", { cls: "hint", text: L("{n} üye · ★ yönetici", { n: g.members.length }) }),
    ...rows,
    g.i_am_admin && addable.length ? el("div", { cls: "row" }, select, el("button", { text: L("Üye ekle"), onclick: async () => {
      await call("update_group", { groupId: id, add: [select.value], remove: [] });
      closeModal();
      refreshSidebar();
    } })) : null,
    el("div", { cls: "row" },
      el("button", { text: L("Sohbeti temizle"), onclick: () => clearConversation() }),
      el("button", { cls: "danger", text: L("Gruptan çık"), onclick: async () => {
        if (!(await T.dialog.ask(L("Gruptan çıkmak istiyor musun?"), { kind: "warning" }))) return;
        await call("leave_group", { groupId: id });
        closeModal();
        closeChat();
        refreshSidebar();
      } })));
}

// A report blocks the person and opens a ready e-mail to the support
// address with their token and the reason. No message content is sent.
function reportContact(token) {
  const reasons = [["spam", L("Spam")], ["harassment", L("Taciz")], ["illegal", L("Yasa dışı içerik")], ["other", L("Diğer")]];
  const pick = el("select", { label: L("Neden") });
  for (const [v, t] of reasons) { const o = el("option", { text: t }); o.value = v; pick.append(o); }
  showModal(L("Şikayet et"),
    el("p", { cls: "hint", text: L("Kişi engellenir; ondan artık mesaj gelmez. Sonra e-posta uygulaman, kişinin token'ı ve seçtiğin nedenle hazır bir şikayet açar. Mesajların gönderilmez; istersen açıklama ekleyebilirsin.") }),
    el("div", { cls: "mono muted", text: token }),
    pick,
    el("div", { cls: "row" },
      el("button", { text: L("Vazgeç"), onclick: closeModal }),
      el("button", { cls: "danger", text: L("Engelle ve şikayet et"), onclick: async () => {
        await contactAction(token, "block");
        closeModal();
        try { await call("report_contact", { tokenStr: token, reason: pick.value }); }
        catch (e) { toast(String(e)); return; }
        toast(L("Kişi engellendi. Şikayeti e-posta uygulamandan gönder."));
      } })));
}

async function contactAction(token, action, nickname) {
  await call("contact_action", { tokenStr: token, action, nickname: nickname ?? null });
  await refreshSidebar();
}

async function removeContact(token) {
  if (!(await T.dialog.ask(L("Kişi ve tüm sohbet bu cihazdan silinsin mi?"), { kind: "warning" }))) return;
  await contactAction(token, "remove");
  closeModal();
  closeChat();
}

async function clearConversation() {
  if (!(await T.dialog.ask(L("Bu sohbetin tüm mesajları bu cihazdan silinsin mi?"), { kind: "warning" }))) return;
  await call("clear_conversation", { conversation: state.current });
  closeModal();
  openConversation(state.current);
  refreshSidebar();
}

// ─────────────────────────────── settings ───────────────────────────────

const SECTIONS = [
  ["privacy", "shield", "Gizlilik"],
  ["lock", "lock", "Kilit"],
  ["appearance", "moon", "Görünüm"],
  ["network", "network", "Ağ"],
  ["backup", "hard-drive", "Yedek ve kurtarma"],
  ["about", "info", "Hakkında"],
];

$("settings-btn").addEventListener("click", () => openSettings("lock"));
$("settings-back").append(icon("chevron-left", 20), el("span", { text: L("Sohbetlere dön") }));
$("settings-back").lastChild.dataset.t = "Sohbetlere dön";
$("settings-back").addEventListener("click", () => {
  state.archiveOpen = false;
  $("set-pane").replaceChildren();
  showScreen("main");
});

async function openSettings(section) {
  const [st, receipts] = await Promise.all([invoke("status"), invoke("receipts_enabled")]);
  if (!st.unlocked) return showLock();
  await refreshSidebar();
  state.settings = { st, receipts };
  showScreen("settings");
  renderSettings(section);
}

function renderSettings(section) {
  // The archive opens only after the password; leaving it locks it again.
  if (section !== "archive") state.archiveOpen = false;
  else if (!state.archiveOpen) section = "privacy";
  state.section = section;
  const tab = section === "archive" ? "privacy" : section;
  $("set-links").replaceChildren(...SECTIONS.map(([id, ic, label]) =>
    el("button", { cls: id === tab ? "on" : "", onclick: () => renderSettings(id) }, icon(ic, 17), L(label))));
  const pane = $("set-pane");
  pane.replaceChildren(...PANES[section](state.settings).filter(Boolean));
  $("set-pane").parentElement.scrollTop = 0;
}

// The archived chats are behind the account password. The panic password
// empties the archive (on the Rust side) and it opens as if it had always
// been empty.
function openArchive() {
  askPassword(L("Arşivlenmiş sohbetler"), async (pw) => {
    await invoke("unlock_archive", { passphrase: pw });
    closeModal();
    await refreshSidebar();
    state.archiveOpen = true;
    renderSettings("archive");
  }, L("Arşivi açmak için hesap parolanı gir."));
}

// Archived chats: open one, or move it back to the list (long press or
// right click for the other choices).
function archivedList() {
  const archived = state.convs.filter((s) => s.archived);
  if (!archived.length) {
    return el("p", { cls: "note", text: L("Arşivlenmiş sohbet yok. Bir sohbeti arşivlemek için listede üstüne basılı tut (bilgisayarda sağ tıkla). Arşivdeki sohbetlere mesaj gelmeye devam eder ama bildirim gelmez.") });
  }
  const list = el("ul", { cls: "archived" });
  for (const s of archived) {
    const li = convItem(s, () => {
      showScreen("main");
      openConversation(s.conversation);
    });
    li.append(el("button", { cls: "unarchive", text: L("Arşivden çıkar"), onclick: async (ev) => {
      ev.stopPropagation();
      await call("conversation_action", { conversation: s.conversation, action: "unarchive" });
      await refreshSidebar();
      renderSettings("archive");
      toast(L("Sohbet arşivden çıkarıldı."));
    } }));
    list.append(li);
  }
  return el("div", { cls: "grp" }, list,
    el("p", { cls: "note in", text: L("Arşivdeki sohbetlere mesaj gelmeye devam eder ama bildirim gelmez.") }));
}

// Small building blocks for the settings pages.
const row = (title, help, ctl) => el("div", { cls: "r" },
  el("div", { cls: "t" }, el("b", { text: L(title) }), help ? el("span", { text: L(help) }) : null), ctl);
const group = (...rows) => el("div", { cls: "grp" }, ...rows);
const head = (title, lead) => [el("h1", { text: L(title) }), el("p", { cls: "lead", text: L(lead) })];
function toggle(checked, onchange) {
  const t = el("input", { cls: "tg" });
  t.type = "checkbox";
  t.checked = checked;
  t.addEventListener("change", () => onchange(t.checked, t));
  return t;
}
function choice(items, value, onchange) {
  const sel = el("select");
  for (const [v, t] of items) {
    const o = el("option", { text: L(t) });
    o.value = String(v);
    sel.append(o);
  }
  sel.value = String(value);
  sel.addEventListener("change", () => onchange(sel.value, sel));
  return sel;
}
async function saveSecurity(patch) {
  const c = state.settings.st.config;
  Object.assign(c, patch);
  await call("set_security", { autoLockMins: c.auto_lock_mins, wipeAfter: c.wipe_after });
}

const PANES = {
  archive: () => [
    el("button", { cls: "link back", onclick: () => renderSettings("privacy") }, icon("chevron-left", 20), el("span", { text: L("Gizlilik") })),
    ...head(L("Arşivlenmiş sohbetler"), L("Bir sohbete dokunarak aç; arşivde kalır. Listeye geri almak için \"Arşivden çıkar\".")),
    archivedList(),
  ],

  privacy: ({ st, receipts }) => [
    ...head(L("Gizlilik"), L("Bildirimler, okundu bilgisi, sesin ve arşivlenmiş sohbetler.")),
    group(
      row(L("Bildirimler"), L("Mesajın kendisi hiçbir zaman gösterilmez; bildirim kilit ekranında da okunabilir."),
        choice([["generic", L("Yalnızca \"Yeni mesaj\"")], ["sender", L("Gönderenin adıyla")], ["off", L("Kapalı")]],
          st.config.notify || "generic", async (v) => {
            const allowed = await call("set_notify", { mode: v });
            st.config.notify = v;
            if (!allowed) toast(L("Bildirim izni yok. Sistem ayarlarından PipPop'a bildirim izni ver."));
          })),
      row(L("Okundu / iletildi bilgisi"), L("Mesaj sana ulaşınca göndericiye ✓✓ gider."),
        toggle(receipts, async (on) => {
          await call("set_receipts", { on });
          state.settings.receipts = on;
        })),
      row(L("Sesimi gizle"), L("Sesli mesajların robot sesiyle gider: söylediklerin anlaşılır ama sesin tanınmaz. Kelime seçimin ve konuşma tarzın yine de seni ele verebilir."),
        toggle(st.config.voice_mask !== false, async (on) => {
          await call("set_voice_mask", { on });
          st.config.voice_mask = on;
        })),
    ),
    el("div", { cls: "lbl", text: L("Arşivlenmiş sohbetler") }),
    group(row(L("Arşivlenmiş sohbetler"), L("Listeden kaldırdığın sohbetler. Açmak için hesap parolan sorulur."),
      el("button", { id: "archive-open", text: L("Aç"), onclick: openArchive }))),
    el("p", { cls: "note", text: L("Telefon, e-posta ya da isim istenmez. Kişilerin seni yalnızca token'ınla tanır.") }),
  ],

  lock: ({ st }) => {
    const c = st.config;
    const wipeNote = el("p", { cls: "warn" });
    const syncNote = () => {
      wipeNote.textContent = c.wipe_after
        ? L("Art arda {n} yanlış parolada bu cihazdaki tüm PipPop verileri geri dönülmez şekilde silinir; parolanı unutursan ya da biri bilerek yanlış girerse de. Yedeğin veya kurtarma kelimelerin yoksa hiçbir şey geri gelmez.", { n: c.wipe_after })
        : "";
      wipeNote.classList.toggle("hidden", !c.wipe_after);
    };
    syncNote();
    return [
      ...head(L("Kilit"), L("Bu cihazdaki PipPop'u başkalarından nasıl koruyacağın.")),
      group(
        row(L("Otomatik kilit"), L("Mesajlar kilitliyken de gelmeye devam eder."),
          choice([[5, L("5 dakika")], [15, L("15 dakika")], [60, L("1 saat")], [0, L("Kapalı")]], c.auto_lock_mins,
            (v) => saveSecurity({ auto_lock_mins: Number(v) }))),
        row(L("Şimdi kilitle"), L("Ağ durur, anahtarlar bellekten silinir."),
          el("button", { onclick: async () => { await invoke("lock"); showLock(); } }, icon("lock", 14), L("Kilitle")))),
      el("p", { cls: "note", text: L("Yanlış parolalarda bekleme süresi artar: 3 denemede 5 dakika, 12 denemeden sonra 24 saat.") }),
      el("p", { cls: "note", text: L("Ekran görüntüsü ve ekran kaydı engeli ile başka pencereye geçince bulanıklaştırma her zaman açıktır.") }),
      shotGuard.failed()
        ? el("p", { cls: "warn", text: L("Bu iPhone'da ekran görüntüsü engeli dokunmaları bozduğu için kapatıldı. Ekran kaydı ve yansıtma yine gizlenir.") })
        : null,
      el("div", { cls: "lbl", text: L("Acil durum") }),
      group(
        row(L("Yanlış parolada her şeyi sil"), L("Geri alınamaz."),
          choice([[0, L("Kapalı")], [5, L("5 yanlışta")], [10, L("10 yanlışta")], [20, L("20 yanlışta")]], c.wipe_after, async (v) => {
            await saveSecurity({ wipe_after: Number(v) });
            syncNote();
          })),
        row(L("Panik parolası"), L("Açılışta girilirse her şey sessizce silinir."), el("button", { text: L("Ayarla"), onclick: showPanic })),
        el("div", { cls: "r" },
          el("div", { cls: "t" }, el("b", { cls: "danger", text: L("Her şeyi sil") }), el("span", { text: L("Hesap, kişiler, mesajlar ve dosyalar.") })),
          el("button", { cls: "danger", onclick: showWipe }, icon("trash-2", 14), L("Sil")))),
      wipeNote,
    ];
  },

  appearance: ({ st }) => {
    const seg = el("div", { cls: "seg" });
    const opts = [["dark", "moon", "Koyu"], ["light", "sun", "Açık"], ["system", "monitor", "Sistem"]];
    const paint = () => seg.replaceChildren(...opts.map(([v, ic, label]) =>
      el("button", { cls: state.theme === v ? "on" : "", onclick: async () => {
        await call("set_theme", { theme: v });
        st.config.theme = v;
        applyTheme(v);
        paint();
      } }, icon(ic, 14), L(label))));
    paint();
    return [
      ...head(L("Görünüm"), L("Seçimin bu cihazda hatırlanır.")),
      group(
        row(L("Tema"), null, seg),
        row(L("Dil"), null, choice([["tr", "Türkçe"], ["en", "English"]], LANG, async (v) => {
          await call("set_lang", { lang: v });
          st.config.lang = v;
          setLang(v);
          renderSettings("appearance");
        }))),
      el("p", { cls: "note", text: L("Varsayılan koyu. \"Sistem\" seçilirse bilgisayarının ayarını izler.") }),
    ];
  },

  network: ({ st }) => {
    const c = st.config;
    const lan = toggle(c.lan, () => {});
    const tor = toggle(c.tor, () => {});
    const bridges = el("textarea");
    bridges.rows = 3;
    bridges.placeholder = "webtunnel [2001:db8::1]:443 ABCD… url=https://… ver=0.0.1";
    bridges.value = (c.bridges || []).join("\n");
    const err = el("p", { cls: "error" });
    const save = el("button", { cls: "primary", text: L("Kaydet ve yeniden bağlan"), onclick: async () => {
      err.textContent = "";
      save.disabled = true;
      try {
        await invoke("set_config", { lan: lan.checked, tor: tor.checked, receipts: state.settings.receipts, bridges: IOS ? "" : bridges.value });
        Object.assign(c, { lan: lan.checked, tor: tor.checked });
        toast(L("Ağ ayarları kaydedildi."));
      } catch (e) {
        err.textContent = String(e);
      } finally {
        save.disabled = false;
      }
    } });
    return [
      ...head(L("Ağ"), L("Mesajların hangi yollardan gideceği.")),
      group(
        row(L("Yerel ağ"), L("Aynı Wi-Fi ya da kablodaki PipPop'larla doğrudan konuş. Ağdaki herkes PipPop kullandığını görebilir; güvenmediğin ağlarda kapat."), lan),
        row(L("Tor"), L("Uzaktaki kişilerine IP adresin gizli kalarak ulaş."), tor),
        IOS ? null : el("div", { cls: "r block bridges" },
          el("div", { cls: "t" }, el("b", { text: L("Tor köprüleri") }),
            el("span", { text: L("Tor'a bağlanamıyorsan WebTunnel köprüsü ekle; trafiğin sıradan bir web sitesi ziyareti gibi görünür. Köprü almak için bridges.torproject.org (\"webtunnel\") ya da Telegram'da @GetBridgesBot. Her satıra bir köprü.") })),
          bridges)),
      err,
      el("div", { cls: "row" }, save),
      el("p", { cls: "note mono", text: st.net.onion ? L("Tor adresin: {a}", { a: st.net.onion }) : "" }),
    ];
  },

  backup: () => [
    ...head(L("Yedek ve kurtarma"), L("Bilgisayarın bozulursa ya da format atarsan geri dönebilmen için.")),
    group(
      row(L("Şifreli yedek"), L("Kişiler, gruplar, mesajlar ve anahtarlar tek bir şifreli dosyada."), el("button", { text: L("Yedek al"), onclick: showBackup })),
      row(L("Kurtarma kelimeleri"), L("24 kelime: aynı token ve aynı Tor adresi. Kişiler ve mesajlar içinde yok."),
        el("button", { text: L("Göster"), onclick: () => askPassword(L("Kurtarma kelimeleri"), showWords) }))),
    el("p", { cls: "note", text: L("Parolanı, kurtarma kelimelerini ve yedek parolanı unutursan hesabın geri getirilemez. Bunları bilen bir sunucu yok.") }),
  ],

  about: ({ st }) => [
    el("h1", { text: "PipPop – Secure Messenger" }),
    el("p", { cls: "lead", text: L("Sürüm {v}", { v: st.version }) }),
    aboutBody(),
  ],
};

// ─────────────────────────── account & safety ───────────────────────────

// Ask for the account password, then run `fn(password)`; errors stay in the dialog.
function askPassword(title, fn, hint) {
  const pw = passInput(L("Hesap parolan"), "current-password");
  const err = el("p", { cls: "error" });
  const ok = el("button", { cls: "primary", text: L("Devam"), onclick: async () => {
    ok.disabled = true;
    err.textContent = "";
    try {
      await fn(pw.value);
    } catch (e) {
      err.textContent = String(e);
    } finally {
      ok.disabled = false;
    }
  } });
  pw.addEventListener("keydown", (ev) => ev.key === "Enter" && ok.click());
  showModal(title, hint ? el("p", { cls: "hint", text: hint }) : null, pw, err, ok);
  focusField(pw);
}

// Screenshots: allowed only on the first showing of the recovery words.
async function allowCapture(on) {
  if (IOS) {
    if (shotGuard.on()) await shotGuard.apply(!on);
  } else {
    await invoke("allow_capture", { allowed: on }).catch(() => {});
  }
}

async function showWords(password, first) {
  const words = (await invoke("recovery_words", { passphrase: password })).split(" ");
  const grid = el("div", { cls: "words mono" },
    ...words.map((w, i) => el("span", {}, el("b", { text: `${i + 1}.` }), w)));
  if (first) await allowCapture(true);
  showModal(L("Kurtarma kelimelerin"),
    el("p", { cls: "hint", text: L("Bu 24 kelimeyi kâğıda yaz ve güvenli bir yerde sakla. Bilgisayarın bozulursa ya da format atarsan aynı token ve aynı Tor adresiyle geri dönersin.") }),
    grid,
    first
      ? el("p", { cls: "warn", text: L("Ekran görüntüsünü şimdi alabilirsin: bu ekran kapandıktan sonra PipPop'ta ekran görüntüsü alınamaz ve kelimelerin ekran görüntüsünü bir daha uygulamadan alamazsın. Dikkat: fotoğrafların iCloud'a ya da başka bir buluta yedekleniyorsa ekran görüntüsü de oraya gider. En güvenlisi kâğıda yazmak.") })
      : null,
    el("p", { cls: "warn", text: L("Kelimeleri bilen herkes senin yerine geçebilir. Kimseyle paylaşma. Kişilerin ve mesajların kelimelerde yoktur; onlar için şifreli yedek al.") }),
    el("button", { cls: "primary", text: L("Yazdım"), onclick: closeModal }));
  if (first) onModalClose(() => allowCapture(false));
}

function showBackup() {
  // The backup holds the whole account: whoever makes one must know the
  // account password, as for the recovery words.
  const acct = passInput(L("Hesap parolan"), "current-password");
  const bp = newPassFields();
  bp.p1.placeholder = L("Yedek parolası (en az 12 karakter)");
  bp.p2.placeholder = L("Yedek parolasını tekrar yaz");
  const filesBox = el("input");
  filesBox.type = "checkbox";
  filesBox.checked = true;
  const err = el("p", { cls: "error" });
  const go = el("button", { cls: "primary", text: L("Yedeği kaydet"), onclick: async () => {
    if (!bp.ok()) return (err.textContent = L("Parolalar aynı değil."));
    const strength = await invoke("password_strength", { password: bp.p1.value });
    if (!strength.ok) return (err.textContent = L("Parola yeterince güçlü değil. {h}", { h: strength.hint }));
    const d = new Date().toISOString().slice(0, 10);
    go.disabled = true;
    err.textContent = "";
    try {
      const saved = await invoke("export_backup", { passphrase: acct.value, fileName: L("pippop-yedek-{d}.pipbackup", { d }), backupPassword: bp.p1.value, includeFiles: filesBox.checked });
      if (!saved) return;
      closeModal();
      toast(IOS ? L("Şifreli yedek kaydedildi: Dosyalar → iPhone'umda → PipPop.") : L("Şifreli yedek kaydedildi."));
    } catch (e) {
      err.textContent = String(e);
    } finally {
      go.disabled = false;
    }
  } });
  showModal(L("Şifreli yedek"),
    el("p", { cls: "hint", text: L("Kişilerin, grupların, mesajların ve anahtarların tek bir şifreli dosyaya yazılır. Dosyayı USB belleğe ya da istediğin yere koyabilirsin: yedek parolası olmadan kimse açamaz.") }),
    acct, bp.p1, bp.meter, bp.p2,
    el("label", { cls: "check" }, filesBox, el("span", { text: L("Fotoğrafları ve dosyaları da ekle") })),
    el("p", { cls: "warn", text: L("Yedek parolasını unutursan yedek açılamaz. Yedeği geri yükleyince şifreli oturumlar kendiliğinden yenilenir; eski yedek de güvenle kullanılabilir, ama yedekten sonraki mesajlar gelmez.") }),
    err, go);
  focusField(acct);
}

function showPanic() {
  const acc = passInput(L("Hesap parolan"), "current-password");
  const pp = newPassFields();
  pp.p1.placeholder = L("Panik parolası (hesap parolasından farklı)");
  pp.p2.placeholder = L("Panik parolasını tekrar yaz");
  const err = el("p", { cls: "error" });
  const run = async (btn, fn) => {
    btn.disabled = true;
    err.textContent = "";
    try {
      await fn();
    } catch (e) {
      err.textContent = String(e);
    } finally {
      btn.disabled = false;
    }
  };
  const set = el("button", { cls: "primary", text: L("Panik parolasını kaydet"), onclick: () => run(set, async () => {
    if (!pp.ok()) throw L("Panik parolaları aynı değil.");
    await invoke("set_panic_password", { passphrase: acc.value, panic: pp.p1.value });
    closeModal();
    toast(L("Panik parolası kaydedildi."));
  }) });
  const clear = el("button", { text: L("Panik parolasını kaldır"), onclick: () => run(clear, async () => {
    await invoke("clear_panic_password", { passphrase: acc.value });
    closeModal();
    toast(L("Panik parolası kaldırıldı."));
  }) });
  showModal(L("Panik parolası"),
    el("p", { cls: "hint", text: L("Açılışta parola yerine panik parolası yazılırsa PipPop her şeyi sessizce siler ve bu parolayla boş, yeni bir hesap açar. Hiçbir uyarı göstermez; uygulama hiç kullanılmamış gibi görünür.") }),
    el("p", { cls: "warn", text: L("Silinen veriler geri gelmez (şifreli yedeğin ya da kurtarma kelimelerin yoksa). Panik parolasının ayarlanıp ayarlanmadığı dışarıdan anlaşılmaz.") }),
    acc, pp.p1, pp.meter, pp.p2, err, el("div", { cls: "row" }, set, clear));
  focusField(acc);
}

function showWipe() {
  askPassword(L("Her şeyi sil"), async (pw) => {
    if (!(await T.dialog.ask(L("Hesabın, kişilerin, mesajların ve dosyaların bu cihazdan kalıcı olarak silinecek. Emin misin?"), { kind: "warning", okLabel: L("Her şeyi sil"), cancelLabel: L("Vazgeç") }))) return;
    await invoke("wipe_everything", { passphrase: pw });
  }, L("Hesap parolanı yazınca bu cihazdaki tüm PipPop verileri silinir ve uygulama yeniden başlar. Kişilerin seni hâlâ ekli görür ama mesajları sana ulaşmaz."));
}

function aboutBody() {
  const p = (b, t) => el("p", {}, el("strong", { text: L(b) }), t ? " " + L(t) : "");
  const ul = (...items) => el("ul", {}, ...items.map((t) => el("li", { text: L(t) })));
  const box = el("div", { cls: "about" },
    p("Mesajlarını sadece sen ve karşı taraf okuyabilirsiniz.", L("Her mesaj ayrı bir anahtarla uçtan uca şifrelenir; anahtar kullanıldıktan sonra silinir. Yol üstündeki hiç kimse, biz dahil, mesajlarını okuyamaz. Bir anahtar bir gün çalınsa bile eski mesajların güvende kalır.")),
    p("Kuantum bilgisayarlara karşı ek koruma.", L("Mesajların iki kez şifrelenir: bugünün güvenilir yöntemiyle ve gelecekteki kuantum bilgisayarlara dayanıklı yeni standartla. Bugün kaydedilen trafiği ileride çözmek isteyen biri ikisini birden kırmak zorunda kalır.")),
    p("Sunucu yok, kimlik bilgisi yok.", L("Telefon, e-posta, isim istemiyoruz. Mesajlar cihazdan cihaza, yerel ağ ve Tor üzerinden gider. IP adresin gizli kalır, kimin kiminle konuştuğu görünmez.")),
    p("Mesajın kaybolmaz.", L("Karşı taraf alana kadar mesajın cihazında bekler ve fırsat bulunca tekrar gönderilir. Diğer PipPop kullanıcıları mesajını taşıyabilir ama açamaz.")),
    p("Cihazın da korunur."),
    ul("Tüm verilerin güçlü parolanla şifreli; parola tahmin denemeleri kasıtlı olarak yavaşlatılır.",
      L("Yanlış parolalarda uygulama giderek daha uzun süre kilitlenir. İstersen belirli sayıda yanlış denemede her şeyi silebilir."),
      L("Kullanmadığında kendini kilitler."),
      L("Çoğu ekran görüntüsü, ekran kaydı ve ekran paylaşımında pencere görünmez."),
      L("Panik parolası her şeyi sessizce siler.")),
    p("Doğru kişiyle konuştuğundan emin ol.", L("Arkadaşının token'ını yüz yüze karşılaştırıp kişiyi \"doğrulandı\" olarak işaretle. Token, anahtarının parmak izidir: anahtarı bir gün değişirse karşına yeni ve doğrulanmamış bir kişi olarak çıkar, seni uyarırız.")),
    p("Açık kaynak (GPL-3.0).", L("Nasıl çalıştığını herkes inceleyebilir.")),
    el("h2", { text: L("Bilmen gerekenler") }),
    ul("Bağımsız güvenlik denetimi henüz yapılmadı.",
      L("Virüslü veya ele geçirilmiş bir cihazı hiçbir uygulama koruyamaz."),
      L("Karşı taraf ekranı telefonla fotoğraflayabilir veya mesajı başka yere yazabilir. Kime güvendiğine dikkat et."),
      L("Parolanı, kurtarma kelimelerini ve yedek parolanı unutursan hesabın geri getirilemez. Bunları bilen bir sunucu yok.")),
  );
  const contact = p("Destek ve şikayet:");
  invoke("support_email").then((mail) => {
    if (mail) { contact.append(" " + mail); box.append(contact); }
  }).catch(() => {});
  return box;
}

// ─────────────────────── auto lock & background blur ───────────────────────

// Any use of the window restarts the idle timer (at most every 15 s).
let lastTouch = 0;
for (const ev of ["mousemove", "mousedown", "keydown", "wheel", "touchstart"]) {
  document.addEventListener(ev, () => {
    if (!$("lock").classList.contains("hidden")) return;
    const now = Date.now();
    if (now - lastTouch < 15000) return;
    lastTouch = now;
    invoke("touch").catch(() => {});
  }, { passive: true });
}

// The content is always hidden while the window is in the background, so
// the app switcher and other windows show nothing readable.
function setBlurred(on) {
  document.body.classList.toggle("blurred", on && $("lock").classList.contains("hidden"));
}
window.addEventListener("blur", () => setBlurred(true));
window.addEventListener("focus", () => setBlurred(false));
document.addEventListener("visibilitychange", () => setBlurred(document.hidden));
window.addEventListener("pagehide", () => setBlurred(true));

// ─────────────────────────────── live events ───────────────────────────────

async function onEvent(e) {
  switch (e.type) {
    case "message":
      appendMessage(e);
      if (e.from && same(e.conversation, state.current) && !document.hidden) {
        await invoke("conversation_action", { conversation: e.conversation, action: "read" }).catch(() => {});
      }
      break;
    case "delivered":
      if (same(e.conversation, state.current)) {
        for (const id of e.ids) {
          const ticks = document.querySelector(`.msg[data-id="${id}"] .ticks`);
          if (ticks) ticks.textContent = "✓✓";
        }
      }
      break;
    case "attachment_progress":
      state.progress[e.message_id] = `${e.received}/${e.total}`;
      if (same(e.conversation, state.current)) {
        const prog = document.querySelector(`.msg[data-id="${e.message_id}"] .prog`);
        if (prog) prog.textContent = ` · ${e.received}/${e.total}`;
      }
      break;
    case "attachment_complete":
      delete state.progress[e.message_id];
      if (same(e.conversation, state.current)) reloadMessages();
      break;
    case "viewed":
      if (same(e.conversation, state.current)) reloadMessages();
      break;
    case "contact_request":
      toast(L("Yeni kişi isteği geldi."));
      break;
    case "group_invite":
      toast(L("Yeni grup daveti geldi."));
      break;
    case "group_joined":
      toast(L("\"{name}\" grubuna eklendin.", { name: e.name }));
      break;
    case "group_removed":
      toast(L("Bir gruptan çıkarıldın."));
      break;
  }
  refreshSidebar();
}

$("search").addEventListener("input", renderConversations);
$("search-ic").replaceWith(icon("search", 15));
$("add-contact-btn").append(icon("user-plus", 18));
$("new-group-btn").append(icon("users", 18));
$("settings-btn").append(icon("settings", 18));
$("chat-menu-btn").append(icon("ellipsis", 18));
$("chat-back").append(icon("chevron-left", 38));
$("chat-back").addEventListener("click", () => {
  closeChat();
  renderConversations();
});
$("attach-btn").append(icon("paperclip", 18));
$("mic-btn").append(icon("mic", 18));
$("rec-send").prepend(icon("send", 15));
$("loc-btn").append(icon("map-pin", 18));
$("send-btn").prepend(icon("send", 15));
$("timer-ic").replaceWith(icon("timer", 14));
$("modal-close").append(icon("x", 22));

async function boot() {
  await T.event.listen("pippop://event", (ev) => onEvent(ev.payload));
  await T.event.listen("pippop://status", (ev) => renderNet(ev.payload));
  await T.event.listen("pippop://locked", () => showLock());
  await T.event.listen("pippop://add-card", () => {
    if (!$("main").classList.contains("hidden")) offerPendingCard();
  });
  await T.event.listen("pippop://removed", (ev) => {
    for (const r of ev.payload) document.querySelector(`.msg[data-id="${r.id}"]`)?.remove();
    refreshSidebar();
  });
  const st = await invoke("status");
  await initLang(st.config.lang);
  if (st.unlocked) showMain();
  else showLock();
}

boot();
