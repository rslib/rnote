//! Gets one file from the internet.

use std::time::Duration;

/// The file at `url`, or `None` when the server does not have it.
#[tokio::main(flavor = "current_thread")]
pub(crate) async fn download(
    url: &str,
    time: Duration,
    most: usize,
) -> Result<Option<Vec<u8>>, String> {
    let host = || {
        let url = reqwest::Url::parse(url).ok();
        url.and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default()
    };
    let reason = |e: reqwest::Error| match e.is_timeout() {
        true => "it took too long".to_string(),
        false if e.is_connect() => format!("there is no connection to {}", host()),
        false => e.without_url().to_string(),
    };
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(time)
        .build()
        .map_err(reason)?;
    let answer = client.get(url).send().await.map_err(reason)?;
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let mut answer = answer.error_for_status().map_err(reason)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(reason)? {
        if bytes.len() + chunk.len() > most {
            return Err("it is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some(bytes))
}

/// Answers one request with `status` and `bytes`, and gives its address.
#[cfg(test)]
pub(crate) fn serve(status: &'static str, bytes: Vec<u8>) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
            bytes.len()
        );
        let _ = stream.write_all(&[head.as_bytes(), &bytes].concat());
    });
    url
}
