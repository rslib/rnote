//! Asks GitHub for the newest release, for the app, which has no code for the network.

use std::time::Duration;

use rnote_client::release::{Channel, MAX_BYTES, Release};

use crate::download::download;

const TIME: Duration = Duration::from_secs(20);

/// The newest release of `channel`, or `None` when it has none.
pub(crate) fn latest(channel: Channel, url: &str) -> Result<Option<Release>, String> {
    let Some(bytes) = download(url, TIME, MAX_BYTES)? else {
        return Ok(None);
    };
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(Release::read)
        .filter(|release| release.channel == channel)
        .map(Some)
        .ok_or_else(|| "the answer is not of a release".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::serve;

    const TEXT: &str =
        r#"{"channel":"stable","version":"0.2.0","commit":"abc","date":"2026-12-30","time":7}"#;

    #[test]
    fn it_reads_the_newest_release() {
        let url = serve("200 OK", TEXT.into());
        let release = latest(Channel::Stable, &url).unwrap().unwrap();
        assert_eq!((release.version.as_str(), release.time), ("0.2.0", 7));
        let url = serve("404 Not Found", "Not Found".into());
        assert_eq!(latest(Channel::Stable, &url), Ok(None));
    }

    #[test]
    fn an_answer_of_something_else_is_refused() {
        let url = serve("200 OK", TEXT.into());
        assert!(latest(Channel::Nightly, &url).is_err());
        let url = serve("200 OK", vec![b' '; MAX_BYTES + 1]);
        assert_eq!(
            latest(Channel::Stable, &url),
            Err("it is too large".to_string())
        );
        let url = serve("500 Internal Server Error", Vec::new());
        assert!(latest(Channel::Stable, &url).is_err());
    }
}
