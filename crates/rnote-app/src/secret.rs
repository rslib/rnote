use std::path::Path;
use std::sync::Mutex;

use rnote_client::safe_fs::{
    open_rnote_dir_nofollow, read_file_capped_in_dir, write_file_atomic_in_dir,
};
use rnote_seal::SecretString;

const CHECK: &str = "secret-check.age";

pub(crate) fn read_check(root: &Path) -> Option<String> {
    let dir = open_rnote_dir_nofollow(root, false).ok()??;
    let bytes = read_file_capped_in_dir(&dir, CHECK, CHECK, 4096).ok()??;
    String::from_utf8(bytes).ok()
}

pub(crate) fn serial<T>(work: impl FnOnce() -> T) -> T {
    static SCRYPT: Mutex<()> = Mutex::new(());
    let _guard = SCRYPT.lock().unwrap_or_else(|e| e.into_inner());
    work()
}

#[cfg(not(test))]
pub(crate) use rnote_seal::seal;
#[cfg(test)]
pub(super) fn seal(text: &str, password: &SecretString) -> Result<String, rnote_seal::Error> {
    use age::armor::{ArmoredWriter, Format};
    use std::io::Write;
    let mut recipient = age::scrypt::Recipient::new(password.clone());
    recipient.set_work_factor(10);
    let encryptor = age::Encryptor::with_recipients(std::iter::once(&recipient as _)).unwrap();
    let output = ArmoredWriter::wrap_output(Vec::new(), Format::AsciiArmor).unwrap();
    let mut writer = encryptor.wrap_output(output).unwrap();
    writer.write_all(text.as_bytes()).unwrap();
    Ok(String::from_utf8(writer.finish().unwrap().finish().unwrap()).unwrap())
}

pub struct MainPassword {
    check: String,
    password: SecretString,
}

impl MainPassword {
    pub(crate) fn verify(root: &Path, password: SecretString) -> Option<Self> {
        let check = read_check(root)?;
        serial(|| rnote_seal::open(&check, &password)).ok()?;
        Some(Self { check, password })
    }

    pub(crate) fn current(&self, root: &Path) -> Option<SecretString> {
        (read_check(root).as_ref() == Some(&self.check)).then(|| self.password.clone())
    }

    /// Run on a worker after the owner confirms setup.
    pub fn setup(root: &Path, password: SecretString) -> Result<Self, &'static str> {
        let error = "Could not set up the main password.";
        let random = format!("{:032x}", rand::random::<u128>());
        let check = serial(|| seal(&random, &password)).map_err(|_| error)?;
        let dir = open_rnote_dir_nofollow(root, true)
            .map_err(|_| error)?
            .ok_or(error)?;
        write_file_atomic_in_dir(&dir, CHECK, "secret-check", check.as_bytes())
            .map_err(|_| error)?;
        Ok(Self { check, password })
    }

    /// Run on a worker with the same vault root used at setup.
    pub fn seal_new(&self, root: &Path, text: &str) -> Result<String, &'static str> {
        serial(|| {
            let password = self
                .current(root)
                .ok_or("Check your main password again.")?;
            seal(text, &password).map_err(|_| "Could not encrypt the note.")
        })
    }
}
