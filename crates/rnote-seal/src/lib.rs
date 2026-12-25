use std::io::{Read, Write};

pub use age::secrecy::{ExposeSecret, SecretString};
use age::{
    DecryptError, Decryptor, Encryptor,
    armor::{ArmoredReader, ArmoredWriter, Format},
    scrypt,
};
use zeroize::Zeroize;
pub use zeroize::Zeroizing;

const WORK_FACTOR: u8 = 18;
const MAX_WORK_FACTOR: u8 = 19;
const HEADER: &str = "-----BEGIN AGE ENCRYPTED FILE-----";
const MAX_TEXT: usize = 16 << 20;
const MAX_ARMOR: usize = 24 << 20;

/// The key check cannot distinguish a damaged wrapped key from a wrong passphrase.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Wrong passphrase or damaged file.")]
    WrongPassphrase,
    #[error("rnote cannot open this file.")]
    NotPassphrase,
    #[error("Damaged encrypted file.")]
    Damaged,
    #[error("This file requires too much memory to unlock.")]
    TooMuchWork,
    #[error("The note is not UTF-8.")]
    NotUtf8,
    #[error("The note is too large.")]
    TooLarge,
    #[error("Could not encrypt the note.")]
    Encryption,
}

/// Encrypts up to 16 MiB of UTF-8 as a fresh age passphrase file.
pub fn seal(text: &str, passphrase: &SecretString) -> Result<String, Error> {
    if text.len() > MAX_TEXT {
        return Err(Error::TooLarge);
    }
    let mut recipient = scrypt::Recipient::new(passphrase.clone());
    recipient.set_work_factor(WORK_FACTOR);
    let encryptor = Encryptor::with_recipients(std::iter::once(&recipient as _))
        .map_err(|_| Error::Encryption)?;
    let armor = ArmoredWriter::wrap_output(Vec::new(), Format::AsciiArmor)
        .map_err(|_| Error::Encryption)?;
    let mut writer = encryptor
        .wrap_output(armor)
        .map_err(|_| Error::Encryption)?;
    writer
        .write_all(text.as_bytes())
        .map_err(|_| Error::Encryption)?;
    let bytes = writer
        .finish()
        .and_then(|armor| armor.finish())
        .map_err(|_| Error::Encryption)?;
    String::from_utf8(bytes).map_err(|_| Error::Encryption)
}

/// Returns text only after authenticated EOF. Accepts up to 24 MiB of armor.
pub fn open(armor: &str, passphrase: &SecretString) -> Result<Zeroizing<String>, Error> {
    if armor.len() > MAX_ARMOR {
        return Err(Error::TooLarge);
    }
    if !armor.trim_start().starts_with(HEADER) {
        return Err(Error::NotPassphrase);
    }
    let decryptor = Decryptor::new_buffered(ArmoredReader::new(armor.as_bytes()))
        .map_err(|_| Error::Damaged)?;
    if !decryptor.is_scrypt() {
        return Err(Error::NotPassphrase);
    }
    let mut identity = scrypt::Identity::new(passphrase.clone());
    identity.set_max_work_factor(MAX_WORK_FACTOR);
    let reader = decryptor
        .decrypt(std::iter::once(&identity as _))
        .map_err(|e| match e {
            DecryptError::ExcessiveWork { .. } => Error::TooMuchWork,
            DecryptError::DecryptionFailed | DecryptError::KeyDecryptionFailed => {
                Error::WrongPassphrase
            }
            _ => Error::Damaged,
        })?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(armor.len().min(MAX_TEXT + 1)));
    reader
        .take(MAX_TEXT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Damaged)?;
    if bytes.len() > MAX_TEXT {
        return Err(Error::TooLarge);
    }
    String::from_utf8(std::mem::take(&mut bytes))
        .map(Zeroizing::new)
        .map_err(|err| {
            err.into_bytes().zeroize();
            Error::NotUtf8
        })
}
