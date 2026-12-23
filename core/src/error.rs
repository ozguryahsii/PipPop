use thiserror::Error;

/// Every error the PipPop core can report.
///
/// Messages are deliberately coarse: decryption failures never say *why*
/// they failed, so an attacker probing with forged packets learns nothing.
#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid contact card")]
    InvalidCard,
    #[error("contact card signature does not verify")]
    BadSignature,
    #[error("contact card from an older PipPop version")]
    OldCard,
    #[error("unknown contact")]
    UnknownContact,
    #[error("unknown group")]
    UnknownGroup,
    #[error("you are not allowed to change this group")]
    NotGroupAdmin,
    #[error("cannot add yourself as a contact")]
    SelfContact,
    #[error("malformed data")]
    Malformed,
    #[error("decryption failed")]
    Decrypt,
    #[error("encryption failed")]
    Encrypt,
    #[error("wrong passphrase or corrupted vault")]
    Vault,
    #[error("payload too large")]
    TooLarge,
    #[error("attachment is incomplete or corrupted")]
    Attachment,
    #[error("unsupported or corrupted image")]
    Image,
    #[error("recovery words are not valid")]
    InvalidWords,
    #[error("random number generator failure")]
    Rng,
}

pub type Result<T> = std::result::Result<T, Error>;
