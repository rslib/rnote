//! Which package of rnote this program is from, and which one is the newest.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

/// The most bytes of the text of a release.
pub const MAX_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Each version with a tag.
    Stable,
    /// The newest code of each day.
    Nightly,
}

impl Channel {
    pub const ALL: [Self; 2] = [Self::Stable, Self::Nightly];

    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        }
    }

    /// The page with the packages.
    pub fn page(self) -> &'static str {
        match self {
            Self::Stable => concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest"),
            Self::Nightly => concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/tag/nightly"),
        }
    }

    /// The text of the newest release.
    pub fn url(self) -> &'static str {
        match self {
            Self::Stable => concat!(
                env!("CARGO_PKG_REPOSITORY"),
                "/releases/latest/download/latest.json"
            ),
            Self::Nightly => concat!(
                env!("CARGO_PKG_REPOSITORY"),
                "/releases/download/nightly/latest.json"
            ),
        }
    }
}

/// The text that `packaging/release.sh` makes. A package has it in its programs and beside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub channel: Channel,
    pub version: String,
    pub commit: String,
    pub date: String,
    /// When the commit was made, in seconds. A larger one is a newer release, in both channels.
    pub time: u64,
}

impl Release {
    /// `None` when `text` is not of a release, or has a word that is not fit to show.
    pub fn read(text: &str) -> Option<Self> {
        let release: Self = serde_json::from_str(text).ok()?;
        let is_word = |text: &String| {
            (1..=40).contains(&text.len())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
        };
        let is_good = [&release.version, &release.commit, &release.date]
            .into_iter()
            .all(is_word);
        is_good.then_some(release)
    }

    /// Such as `0.2.0`, or `0.2.0, nightly 2026-12-30 (5181e31)`.
    pub fn name(&self) -> String {
        match self.channel {
            Channel::Stable => self.short(),
            Channel::Nightly => format!("{}, nightly {}", self.version, self.short()),
        }
    }

    /// What tells it from the others of its channel, such as `0.2.0` or `2026-12-30 (5181e31)`.
    pub fn short(&self) -> String {
        match self.channel {
            Channel::Stable => self.version.clone(),
            Channel::Nightly => format!("{} ({})", self.date, self.commit),
        }
    }
}

/// The package that this program is from. `None` when somebody built it from the source.
pub fn this() -> Option<&'static Release> {
    static THIS: LazyLock<Option<Release>> =
        LazyLock::new(|| Release::read(option_env!("RNOTE_RELEASE")?));
    THIS.as_ref()
}

/// The time of this program, to tell the older one of two. It is 0 for a build from the source.
pub fn time() -> u64 {
    this().map_or(0, |release| release.time)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"{"channel":"nightly","version":"0.1.0","commit":"5181e31","date":"2026-12-30","time":1798600000}"#;

    #[test]
    fn a_release_has_a_name() {
        let mut release = Release::read(TEXT).unwrap();
        assert_eq!(release.name(), "0.1.0, nightly 2026-12-30 (5181e31)");
        release.channel = Channel::Stable;
        assert_eq!(release.name(), "0.1.0");
        let text = serde_json::to_string(&release).unwrap();
        assert_eq!(Release::read(&text), Some(release));
    }

    #[test]
    fn a_text_that_is_not_of_a_release_is_nothing() {
        for (from, to) in [
            ("nightly", "beta"),
            ("0.1.0", ""),
            ("5181e31", "5181e31 now get this one"),
            ("2026-12-30", "2026-12-30\\u202e"),
            ("1798600000", "-1"),
        ] {
            assert_eq!(Release::read(&TEXT.replace(from, to)), None, "{to}");
        }
        assert_eq!(Release::read("Not Found"), None);
    }
}
