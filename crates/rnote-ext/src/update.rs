//! Gets the newest package and puts its files beside this copy of rnote, for the app, which has
//! no code for the network. The app changes the two later.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use rnote_client::install::{Lock, Place, make_program};
use rnote_client::release::{Channel, FILE, MAX_BYTES, Release};
use sha2::{Digest, Sha256};

use crate::download::download;

const SUMS: &str = "SHA256SUMS";
const SHORT: Duration = Duration::from_secs(20);
/// For the package, on a slow line.
const LONG: Duration = Duration::from_secs(20 * 60);
/// For all of it. A program of the system that hangs must not keep the lock.
pub(crate) const LIMIT: Duration = Duration::from_secs(30 * 60);
const MAX_PACKAGE: usize = 400 << 20;

/// Leaves the newest release of `channel` ready beside `place`. It must be newer than the time
/// `than`. `folder` is where its files are.
pub(crate) fn update(
    place: &Place,
    than: u64,
    channel: Channel,
    folder: &str,
    lock: &Lock,
) -> Result<Release, String> {
    let get = |name: &str, time, most| {
        let file = download(&format!("{folder}/{name}"), time, most)?;
        file.ok_or_else(|| format!("GitHub does not have {name}"))
    };
    let sums = get(SUMS, SHORT, 1 << 16)?;
    let sums = String::from_utf8(sums).map_err(|_| "the list of files is not text")?;
    let checked = |name: &str, time, most| {
        let bytes = get(name, time, most)?;
        match sum_of(&sums, name).is_some_and(|sum| sum == hash(&bytes)) {
            true => Ok(bytes),
            false => Err(format!("{name} is not the file that was published")),
        }
    };
    let text = checked(FILE, SHORT, MAX_BYTES)?;
    let release = String::from_utf8(text).ok();
    let release = release
        .and_then(|text| Release::read(&text))
        .filter(|release| release.channel == channel)
        .ok_or("the answer is not of a release")?;
    if release.time <= than {
        return Err("GitHub has no newer version now".into());
    }
    // Another copy of the app can have got it.
    if let Some(ready) = place.ready().filter(|ready| *ready == release) {
        return Ok(ready);
    }
    let end = place.package();
    let name = names(&sums)
        .find(|name| name.ends_with(&end) && !name.contains('/'))
        .ok_or("the release has no package for this computer")?;
    let package = checked(name, LONG, MAX_PACKAGE)?;

    let no_write = |e: io::Error| format!("the files did not go on the disk: {e}");
    place.begin(lock).map_err(no_write)?;
    let done = unpack(place, &package).and_then(|()| {
        starts(place, &release)?;
        place.finish(&release, lock).map_err(no_write)
    });
    if done.is_err() {
        let _ = place.clear(lock);
    }
    done.map(|()| release)
}

fn names(sums: &str) -> impl Iterator<Item = &str> {
    sums.lines()
        .filter_map(|line| line.split_whitespace().nth(1))
}

fn sum_of<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = sums.lines().map(str::split_whitespace);
    lines.find_map(|mut words| {
        let sum = words.next()?;
        (words.next()? == name).then_some(sum)
    })
}

fn hash(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn unpack(place: &Place, package: &[u8]) -> Result<(), String> {
    let next = place.next();
    let done = match place {
        Place::App(_) => return open_disk(package, &next),
        Place::Image(_) => fs::write(&next, package).and_then(|()| make_program(&next)),
        Place::Tree(_) => open_archive(package, &next),
    };
    done.map_err(|e| format!("the package does not open: {e}"))
}

/// The files of a `.tar.gz`, without the one folder that holds them all.
fn open_archive(package: &[u8], to: &Path) -> io::Result<()> {
    let outer = to.with_extension("tar");
    fs::create_dir(&outer)?;
    tar::Archive::new(flate2::read::GzDecoder::new(package)).unpack(&outer)?;
    let mut inner = fs::read_dir(&outer)?;
    let first = inner.next().ok_or(io::ErrorKind::UnexpectedEof)??;
    fs::rename(first.path(), to)?;
    fs::remove_dir_all(outer)
}

/// The app in a disk image.
fn open_disk(package: &[u8], to: &Path) -> Result<(), String> {
    let run = |command: &mut Command| {
        let done = command.output();
        let done = done.map_err(|e| format!("{}: {e}", command.get_program().display()))?;
        match done.status.success() {
            true => Ok(()),
            false => {
                let said = String::from_utf8_lossy(&done.stderr);
                // hdiutil also says each time that it is old.
                let why = said.lines().find(|line| !line.contains("WARNING"));
                Err(why.unwrap_or("it gave no reason").to_string())
            }
        }
    };
    let image = to.with_extension("dmg");
    // macOS does not open an image in a folder of each kind of disk.
    let disk = PathBuf::from(format!("/tmp/rnote-update-{}", std::process::id()));
    let mut private = fs::DirBuilder::new();
    let private = private.mode(0o700);
    let written = fs::write(&image, package).and_then(|()| private.create(&disk));
    written.map_err(|e| format!("the files did not go on the disk: {e}"))?;
    let mut mount = Command::new("/usr/bin/hdiutil");
    mount.args(["attach", "-nobrowse", "-readonly", "-mountpoint"]);
    if let Err(e) = run(mount.arg(&disk).arg(&image)) {
        let _ = fs::remove_dir(&disk);
        return Err(format!("the package does not open: {e}"));
    }
    // What the Finder can add to a folder breaks the check below.
    let copied = run(Command::new("/usr/bin/ditto")
        .args(["--norsrc", "--noextattr"])
        .arg(disk.join("rnote.app"))
        .arg(to));
    let mut unmount = Command::new("/usr/bin/hdiutil");
    let unmounted = run(unmount.args(["detach", "-force"]).arg(&disk));
    let _ = fs::remove_dir(disk);
    copied.map_err(|e| format!("the app did not go on the disk: {e}"))?;
    unmounted.map_err(|e| format!("the package does not close: {e}"))?;
    let mut check = Command::new("/usr/bin/codesign");
    run(check.args(["--verify", "--deep", "--strict"]).arg(to))
        .map_err(|e| format!("the app in the package is damaged: {e}"))?;
    fs::remove_file(image).map_err(|e| format!("the package does not go away: {e}"))
}

/// A program that does not start here must not take the place of one that does.
fn starts(place: &Place, release: &Release) -> Result<(), String> {
    let next = place.next();
    let program = match place {
        Place::App(_) => next.join("Contents/MacOS/rnote"),
        Place::Tree(_) => next.join("bin/rnote"),
        Place::Image(_) => next,
    };
    let said = Command::new(program).arg("--version").output();
    let said = said.map_err(|e| format!("the new version does not start: {e}"))?;
    let text = String::from_utf8_lossy(&said.stdout);
    match text.trim() == format!("rnote {}", release.name()) {
        true => Ok(()),
        false => {
            let why = String::from_utf8_lossy(&said.stderr);
            let why = why.lines().next().unwrap_or("it has another name");
            Err(format!("the new version does not start: {why}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};

    const TEXT: &str = r#"{"channel":"nightly","version":"0.2.0","commit":"abc1234","date":"2026-12-31","time":9}"#;
    const SAYS: &str = "#!/bin/sh\necho 'rnote 0.2.0, nightly 2026-12-31 (abc1234)'\n";

    /// Gives `files` until the test ends.
    fn site(files: HashMap<String, Vec<u8>>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                let mut head = BufReader::new(&stream);
                head.read_line(&mut line).unwrap();
                loop {
                    let mut rest = String::new();
                    if head.read_line(&mut rest).unwrap() <= 2 {
                        break;
                    }
                }
                let name = line.split(' ').nth(1).unwrap().trim_start_matches('/');
                let (status, bytes) = match files.get(name) {
                    Some(bytes) => ("200 OK", bytes.as_slice()),
                    None => ("404 Not Found", &[][..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    bytes.len()
                );
                let _ = stream.write_all(&[head.as_bytes(), bytes].concat());
            }
        });
        url
    }

    /// A release with one package for `place`.
    fn publish(place: &Place, package: Vec<u8>) -> HashMap<String, Vec<u8>> {
        let mut files = HashMap::from([
            (format!("rnote-nightly{}", place.package()), package),
            (FILE.to_string(), TEXT.as_bytes().to_vec()),
        ]);
        let line = |(name, bytes): (&String, &Vec<u8>)| format!("{}  {name}\n", hash(bytes));
        let sums: String = files.iter().map(line).collect();
        files.insert(SUMS.into(), sums.into_bytes());
        files
    }

    fn archive(program: &str) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(program.len() as u64);
        header.set_mode(0o755);
        let name = "rnote-nightly-linux/bin/rnote";
        tar.append_data(&mut header, name, program.as_bytes())
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    struct Home {
        _dir: tempfile::TempDir,
        root: PathBuf,
        lock: Lock,
    }

    fn home() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("local");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/rnote"), "old").unwrap();
        let lock = Lock::take(dir.path()).unwrap().unwrap();
        Home {
            _dir: dir,
            root,
            lock,
        }
    }

    fn get(place: &Place, files: HashMap<String, Vec<u8>>, lock: &Lock) -> Result<Release, String> {
        update(place, 8, Channel::Nightly, &site(files), lock)
    }

    #[test]
    fn a_newer_tree_waits_beside_the_old_one() {
        let home = home();
        let place = Place::Tree(home.root.clone());
        let release = get(&place, publish(&place, archive(SAYS)), &home.lock).unwrap();
        assert_eq!(release.time, 9);
        assert_eq!(place.ready(), Some(release.clone()));
        let mut only_text = publish(&place, Vec::new());
        only_text.retain(|name, _| [SUMS, FILE].contains(&name.as_str()));
        let again = get(&place, only_text, &home.lock);
        assert_eq!(again, Ok(release.clone()), "it does not get it two times");
        let rnote = home.root.join("bin/rnote");
        assert_eq!(fs::read_to_string(&rnote).unwrap(), "old");
        place.change_to(&release, &home.lock).unwrap();
        assert_eq!(fs::read_to_string(&rnote).unwrap(), SAYS);
    }

    #[test]
    fn a_newer_image_waits_beside_the_old_one() {
        let home = home();
        let place = Place::Image(home.root.join("rnote.AppImage"));
        get(&place, publish(&place, SAYS.into()), &home.lock).unwrap();
        assert!(place.ready().is_some());
    }

    #[test]
    fn a_wrong_package_leaves_nothing() {
        let home = home();
        let place = Place::Tree(home.root.clone());
        let good = || publish(&place, archive(SAYS));
        let name = format!("rnote-nightly{}", place.package());
        let mut other = good();
        other.insert(name.clone(), archive("#!/bin/sh\necho evil\n"));
        let mut old_text = good();
        old_text.insert(FILE.into(), TEXT.replace("9}", "10}").into());
        let mut gone = good();
        gone.remove(&name);
        let mut no_line = good();
        no_line.insert(
            SUMS.into(),
            format!("{}  {FILE}\n", hash(TEXT.as_bytes())).into(),
        );
        for (files, reason) in [
            (other, "is not the file that was published"),
            (old_text, "latest.json is not the file"),
            (gone, "GitHub does not have rnote-nightly"),
            (no_line, "no package for this computer"),
            (HashMap::new(), "GitHub does not have SHA256SUMS"),
            (
                publish(&place, archive("#!/bin/sh\necho rnote 0.1.0\n")),
                "does not start",
            ),
            (
                publish(&place, archive("#!/bin/sh\necho no library >&2\nexit 1\n")),
                "does not start: no library",
            ),
            (publish(&place, b"no archive".into()), "does not open"),
        ] {
            let why = get(&place, files, &home.lock).unwrap_err();
            assert!(why.contains(reason), "{why}");
            assert_eq!(place.ready(), None, "{reason}");
            assert!(!place.next().exists(), "{reason}");
        }
        let site = site(good());
        assert!(update(&place, 8, Channel::Stable, &site, &home.lock).is_err());
        let why = update(&place, 9, Channel::Nightly, &site, &home.lock).unwrap_err();
        assert!(why.contains("no newer version"), "{why}");
        assert!(!place.next().exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_newer_app_comes_out_of_its_disk_image() {
        let home = home();
        let from = home.root.join("dmg");
        let programs = from.join("rnote.app/Contents/MacOS");
        fs::create_dir_all(&programs).unwrap();
        fs::write(programs.join("rnote"), SAYS).unwrap();
        make_program(&programs.join("rnote")).unwrap();
        let info = r#"<plist version="1.0"><dict><key>CFBundleExecutable</key><string>rnote</string><key>CFBundleIdentifier</key><string>rnote.test</string></dict></plist>"#;
        fs::write(from.join("rnote.app/Contents/Info.plist"), info).unwrap();
        let pack = |name: &str| {
            let image = home.root.join(name);
            let mut pack = Command::new("/usr/bin/hdiutil");
            let pack = pack.args(["makehybrid", "-quiet", "-hfs", "-o"]);
            assert!(pack.arg(&image).arg(&from).status().unwrap().success());
            fs::read(image).unwrap()
        };
        let place = Place::App(home.root.join("rnote.app"));
        let why = get(&place, publish(&place, pack("a.dmg")), &home.lock).unwrap_err();
        assert!(why.contains("damaged"), "{why}");

        let mut sign = Command::new("/usr/bin/codesign");
        let sign = sign.args(["--force", "--sign", "-"]);
        assert!(
            sign.arg(from.join("rnote.app"))
                .output()
                .unwrap()
                .status
                .success()
        );
        get(&place, publish(&place, pack("b.dmg")), &home.lock).unwrap();
        assert!(place.ready().is_some());
        assert!(place.next().join("Contents/MacOS/rnote").is_file());
        let left = fs::read_dir(place.next().parent().unwrap()).unwrap();
        assert_eq!(left.count(), 2, "only the app and its text");
    }
}
