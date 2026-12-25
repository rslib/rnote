use rnote_seal::{Error, SecretString, open, seal};

// C2SP age test vectors, https://github.com/C2SP/CCTV/tree/main/age (CC0).
const FIXTURE: &str = include_str!("armor_scrypt.txt");

#[test]
fn standard_passphrase_file() {
    let password = SecretString::from("password");
    assert_eq!(*open(FIXTURE, &password).unwrap(), "age");
    assert_eq!(open(FIXTURE, &"wrong".into()), Err(Error::WrongPassphrase));
    assert_eq!(
        open(include_str!("armor_x25519.txt"), &password),
        Err(Error::NotPassphrase)
    );
    assert_eq!(open("not age", &password), Err(Error::NotPassphrase));
    assert_eq!(
        open(&FIXTURE.replace("IDEw", "IDIz"), &password),
        Err(Error::TooMuchWork)
    );
}

#[test]
fn fresh_armor_and_authenticated_eof() {
    let password = SecretString::from("test passphrase");
    let text = "abcdefghij".repeat(524288);
    for note in ["", "# Diary\r\n\u{e9}", &text] {
        let start = std::time::Instant::now();
        let armor = seal(note, &password).unwrap();
        eprintln!("sealed {} bytes in {:?}", note.len(), start.elapsed());
        assert!(armor.is_ascii());
        assert!(armor.starts_with("-----BEGIN AGE ENCRYPTED FILE-----"));
        assert_eq!(*open(&armor, &password).unwrap(), note);
        assert_ne!(armor, seal(note, &password).unwrap());
    }
    let mut armor = seal(&text, &password).unwrap();
    assert_eq!(
        open(&armor[..armor.len() - 100], &password),
        Err(Error::Damaged)
    );
    let i = armor[..armor.len() - 100]
        .rfind(|c: char| c.is_ascii_alphanumeric())
        .unwrap();
    let replacement = if armor.as_bytes()[i] == b'A' {
        "B"
    } else {
        "A"
    };
    armor.replace_range(i..=i, replacement);
    assert_eq!(open(&armor, &password), Err(Error::Damaged));
}

#[test]
fn size_and_encoding_limits() {
    use age::armor::{ArmoredWriter, Format};
    use std::io::Write;

    let password = SecretString::from("password");
    let large = "x".repeat((16 << 20) + 1);
    assert_eq!(seal(&large, &password), Err(Error::TooLarge));
    assert_eq!(
        open(&"x".repeat((24 << 20) + 1), &password),
        Err(Error::TooLarge)
    );
    for (bytes, error) in [
        (large.as_bytes(), Error::TooLarge),
        (&[255], Error::NotUtf8),
    ] {
        let mut recipient = age::scrypt::Recipient::new(password.clone());
        recipient.set_work_factor(10);
        let encryptor = age::Encryptor::with_recipients(std::iter::once(&recipient as _)).unwrap();
        let output = ArmoredWriter::wrap_output(Vec::new(), Format::AsciiArmor).unwrap();
        let mut writer = encryptor.wrap_output(output).unwrap();
        writer.write_all(bytes).unwrap();
        let armor = String::from_utf8(writer.finish().unwrap().finish().unwrap()).unwrap();
        assert_eq!(open(&armor, &password), Err(error));
    }
}
