//! The type checker of TypeScript. rnote gets it from npm the first time that somebody checks
//! types, and keeps it in the data folder.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha512};

/// The path of an own `tsc`, for a machine with no internet. It is the native program, because
/// the check of a draft gives it no environment.
const OWN: &str = "RNOTE_TSC";
const VERSION: &str = "7.1.2";
/// The most bytes of a package.
const MAX_PACKAGE: usize = 32 * 1024 * 1024;

/// A package of npm and the SHA-512 of its file.
struct Package {
    url: String,
    sha512: &'static str,
}

/// For a new `VERSION`, `npm view @typescript/typescript-<name>@<version> dist.integrity` has
/// the hash in Base64.
fn package() -> Option<Package> {
    let (name, sha512) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => (
            "darwin-arm64",
            "44e56087c76d8a9a1910f17ff624f42978e649862a12f264134959d38842397b8933b69a664fdcaa8ae48d34f14e0e5f94d3668139229c830a2eca3bc6ca9000",
        ),
        ("macos", "x86_64") => (
            "darwin-x64",
            "33a958a8ffd1464fd1eea842d7fd70e76f536bd8fec4f98f0b4ed556a25f7cf443712795ea06a916edf3ea4a63bfca6de43dee9238e89c6ece67eea569ae00f5",
        ),
        ("linux", "x86_64") => (
            "linux-x64",
            "2d2bff26d3793961426e9b51381525aa019a605d5fee817c8c30afad988621440965911f09623a40f5735772ffa3c6add0f6af3d2ceb8d585f50f76926f83472",
        ),
        ("linux", "aarch64") => (
            "linux-arm64",
            "cead246047890b6dc37e01aa87c9aec4e2440213716d6a6c1e98f3d6249ec7bb0eee65f9b4666c2cf9881903bb22424f41834bc524115f8147a6f1f4f78b93d7",
        ),
        _ => return None,
    };
    let file = format!("typescript-{name}");
    Some(Package {
        url: format!("https://registry.npmjs.org/@typescript/{file}/-/{file}-{VERSION}.tgz"),
        sha512,
    })
}

/// The path of `tsc`. `tell` runs before a download, which can take `time`.
pub(crate) fn find(time: Duration, tell: impl FnOnce()) -> Result<PathBuf, String> {
    if let Some(own) = std::env::var_os(OWN) {
        return Ok(own.into());
    }
    let package = package().ok_or("there is no type checker for this kind of machine")?;
    find_in(
        &rnote_client::paths::data_dir().join("tsc"),
        &package,
        time,
        tell,
    )
}

fn find_in(
    folder: &Path,
    package: &Package,
    time: Duration,
    tell: impl FnOnce(),
) -> Result<PathBuf, String> {
    let home = folder.join(VERSION);
    let tsc = home.join("lib/tsc");
    if tsc.is_file() {
        return Ok(tsc);
    }
    let no_write = |e: io::Error| format!("cannot write in {}: {e}", folder.display());
    fs::create_dir_all(folder).map_err(no_write)?;
    // Only one program downloads. The others wait, and then find the file.
    let end = Instant::now() + time;
    let lock = File::create(folder.join("lock")).map_err(no_write)?;
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let why = io::Error::last_os_error();
        if why.kind() != io::ErrorKind::WouldBlock {
            return Err(no_write(why));
        }
        if Instant::now() >= end {
            return Err("another rnote still downloads the type checker, so try it again".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if tsc.is_file() {
        return Ok(tsc);
    }
    tell();
    let left = end.saturating_duration_since(Instant::now());
    let bytes = download(&package.url, left)
        .map_err(|e| format!("cannot download the type checker: {e}"))?;
    let hash: String = Sha512::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hash != package.sha512 {
        return Err("the download of the type checker is not the file that rnote knows".into());
    }
    let new = folder.join("new");
    let install = || {
        remove_others(folder)?;
        unpack(&bytes, &new)?;
        fs::rename(new.join("package"), &home)?;
        fs::remove_dir(&new)?;
        File::open(folder)?.sync_all()
    };
    install().map_err(no_write)?;
    Ok(tsc)
}

/// Removes old versions and what a download that stopped left.
fn remove_others(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn download(url: &str, time: Duration) -> Result<Vec<u8>, String> {
    let reason = |e: reqwest::Error| match e.is_timeout() {
        true => "it took too long".to_string(),
        false if e.is_connect() => "there is no connection to registry.npmjs.org".into(),
        false => e.without_url().to_string(),
    };
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(time)
        .build()
        .map_err(reason)?;
    let answer = client.get(url).send().await.map_err(reason)?;
    let mut answer = answer.error_for_status().map_err(reason)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(reason)? {
        if bytes.len() + chunk.len() > MAX_PACKAGE {
            return Err("it is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn unpack(bytes: &[u8], to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    let mut folders = BTreeSet::new();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = to.join(entry.path()?);
        // After a power cut, a file with no bytes or no name would stay for ever.
        if entry.unpack_in(to)? && path.is_file() {
            File::open(&path)?.sync_all()?;
            let above = path.ancestors().skip(1);
            folders.extend(above.take_while(|p| *p != to).map(Path::to_path_buf));
        }
    }
    let mut folders = folders.iter();
    folders.try_for_each(|folder| File::open(folder)?.sync_all())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    const HOUR: Duration = Duration::from_secs(3600);

    fn packed() -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, mode, text) in [
            ("package/lib/tsc", 0o755, "#!/bin/sh\n"),
            ("package/LICENSE", 0o644, "Apache"),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(mode);
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    /// Answers one request with `bytes`.
    fn serve(bytes: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/tsc.tgz", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", bytes.len());
            let _ = stream.write_all(&[head.as_bytes(), &bytes].concat());
        });
        url
    }

    fn package_of(bytes: Vec<u8>) -> Package {
        let hash: String = Sha512::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Package {
            url: serve(bytes),
            sha512: hash.leak(),
        }
    }

    #[test]
    fn it_downloads_one_time_and_removes_the_old_version() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("tsc");
        fs::create_dir_all(folder.join("7.0.0/lib")).unwrap();
        fs::create_dir_all(folder.join("new/package/lib")).unwrap();
        let package = package_of(packed());
        let mut told = 0;
        let tsc = find_in(&folder, &package, HOUR, || told += 1).unwrap();
        assert_eq!(tsc, folder.join(VERSION).join("lib/tsc"));
        assert_ne!(fs::metadata(&tsc).unwrap().permissions().mode() & 0o100, 0);
        assert!(folder.join(VERSION).join("LICENSE").is_file());
        assert!(!folder.join("7.0.0").exists() && !folder.join("new").exists());
        // The server is gone, so this one takes the file on the disk.
        assert_eq!(find_in(&folder, &package, HOUR, || told += 1).unwrap(), tsc);
        assert_eq!(told, 1);
    }

    #[test]
    fn a_file_with_another_hash_never_gets_on_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut package = package_of(packed());
        package.sha512 = "00";
        let why = find_in(dir.path(), &package, HOUR, || {}).unwrap_err();
        assert!(why.contains("not the file that rnote knows"), "{why}");
        let names = fs::read_dir(dir.path()).unwrap();
        let names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["lock"]);
    }

    #[test]
    fn it_does_not_wait_for_ever_for_another_download() {
        let dir = tempfile::tempdir().unwrap();
        let other = File::create(dir.path().join("lock")).unwrap();
        assert_eq!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX) }, 0);
        let package = package_of(packed());
        let short = Duration::from_millis(150);
        let why = find_in(dir.path(), &package, short, || panic!("no download")).unwrap_err();
        assert!(why.starts_with("another rnote still downloads"), "{why}");
        drop(other);
        assert!(find_in(dir.path(), &package, HOUR, || {}).is_ok());
    }

    #[test]
    fn no_internet_is_a_plain_reason() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        drop(listener);
        let package = Package { url, sha512: "" };
        let why = find_in(dir.path(), &package, HOUR, || {}).unwrap_err();
        assert!(why.contains("there is no connection"), "{why}");
    }

    #[test]
    fn this_machine_has_a_package() {
        let package = package().unwrap();
        assert!(package.url.starts_with("https://") && package.sha512.len() == 128);
    }
}
