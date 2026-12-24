//! The `Http` service: which requests a script may make.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use reqwest::header::{
    AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HOST, HeaderMap, HeaderName, HeaderValue,
    LOCATION, PROXY_AUTHORIZATION,
};
use reqwest::{Method, Url};
use rnote_client::script::{ExtError, HttpRequest, HttpResponse};

const MAX_HTTP_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HTTP_REDIRECTS: usize = 3;

fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
    let is_this_net = o[0] == 0;
    let is_ietf_protocol = o[0] == 192 && o[1] == 0 && o[2] == 0;
    let is_doc = (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113);
    let is_reserved = o[0] >= 240;
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || is_cgnat
        || is_this_net
        || is_ietf_protocol
        || is_doc
        || is_reserved
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_ipv4(mapped);
            }
            let seg = v6.segments();
            let is_unique_local = (seg[0] & 0xfe00) == 0xfc00;
            let is_link_local = (seg[0] & 0xffc0) == 0xfe80;
            let is_site_local = (seg[0] & 0xffc0) == 0xfec0;
            let is_doc = seg[0] == 0x2001 && seg[1] == 0x0db8;
            let is_teredo = seg[0] == 0x2001 && seg[1] == 0x0000;
            let is_6to4 = seg[0] == 0x2002;
            let is_nat64_well_known = seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2..6] == [0; 4];
            let is_nat64_local = seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0x0001;
            let is_ipv4_compat = seg[..6] == [0; 6];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_unique_local
                || is_link_local
                || is_site_local
                || is_doc
                || is_teredo
                || is_6to4
                || is_nat64_well_known
                || is_nat64_local
                || is_ipv4_compat
        }
    }
}

fn validate_http_url(raw: &str) -> Result<Url, ExtError> {
    let url = Url::parse(raw).map_err(|e| ExtError::Host(format!("invalid URL: {e}")))?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(ExtError::Security(format!(
                "disallowed URL scheme: {scheme}"
            )));
        }
    }
    if url.host().is_none() {
        return Err(ExtError::Host("URL has no host".into()));
    }
    Ok(url)
}

fn parse_http_method(raw: &str) -> Result<Method, ExtError> {
    match raw.to_ascii_uppercase().as_str() {
        "GET" => Ok(Method::GET),
        "POST" => Ok(Method::POST),
        "PUT" => Ok(Method::PUT),
        "PATCH" => Ok(Method::PATCH),
        "DELETE" => Ok(Method::DELETE),
        "HEAD" => Ok(Method::HEAD),
        other => Err(ExtError::Host(format!("disallowed HTTP method: {other}"))),
    }
}

fn build_headers(raw: &BTreeMap<String, String>) -> Result<HeaderMap, ExtError> {
    let mut headers = HeaderMap::new();
    for (k, v) in raw {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| ExtError::Host(format!("invalid header name {k}: {e}")))?;
        if name == HOST {
            return Err(ExtError::Security(
                "custom Host header is not allowed".into(),
            ));
        }
        let value = HeaderValue::from_str(v)
            .map_err(|e| ExtError::Host(format!("invalid header value for {k}: {e}")))?;
        headers.insert(name, value);
    }
    Ok(headers)
}

async fn resolve_and_validate(
    url: &Url,
    allow_private_ips: bool,
) -> Result<(Option<String>, Vec<SocketAddr>), ExtError> {
    let port = url
        .port_or_known_default()
        .ok_or_else(|| ExtError::Host("URL has no valid port".into()))?;
    let host_str = url
        .host_str()
        .ok_or_else(|| ExtError::Host("URL has no host".into()))?;
    let unbracketed = host_str
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host_str);
    let (pin_domain, addrs) = if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        (None, vec![SocketAddr::new(ip, port)])
    } else {
        let resolved: Vec<SocketAddr> = tokio::net::lookup_host((unbracketed, port))
            .await
            .map_err(|e| ExtError::Host(format!("DNS lookup failed for {unbracketed}: {e}")))?
            .collect();
        (Some(unbracketed.to_string()), resolved)
    };
    if addrs.is_empty() {
        return Err(ExtError::Host("DNS lookup returned no addresses".into()));
    }
    if !allow_private_ips {
        for addr in &addrs {
            if is_forbidden_ip(addr.ip()) {
                return Err(ExtError::Security(format!(
                    "blocked disallowed IP address: {}",
                    addr.ip()
                )));
            }
        }
    }
    Ok((pin_domain, addrs))
}

fn origin_key(url: &Url) -> (&str, Option<&str>, Option<u16>) {
    (url.scheme(), url.host_str(), url.port_or_known_default())
}

/// Network policy applied to extension HTTP requests.
#[derive(Debug, Clone, Default)]
pub struct HttpPolicy {
    pub enabled: bool,
    pub allow_private_ips: bool,
}

fn remaining_timeout(deadline: Instant) -> Result<Duration, ExtError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(ExtError::Timeout("HTTP request timed out".into()));
    }
    Ok(remaining)
}

impl HttpPolicy {
    pub async fn execute(&self, req: HttpRequest) -> Result<HttpResponse, ExtError> {
        if !self.enabled {
            return Err(ExtError::Host(
                "denied: network access disabled for this vault".into(),
            ));
        }
        let mut method = parse_http_method(&req.method)?;
        if req
            .body
            .as_ref()
            .is_some_and(|b| b.len() > MAX_HTTP_REQUEST_BYTES)
        {
            return Err(ExtError::Host(format!(
                "request body exceeds {MAX_HTTP_REQUEST_BYTES} bytes"
            )));
        }
        let mut headers = build_headers(&req.headers)?;
        let mut body = req.body;
        let timeout = req
            .timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_HTTP_TIMEOUT)
            .clamp(Duration::from_millis(1), MAX_HTTP_TIMEOUT);
        let deadline = Instant::now() + timeout;
        let mut current_url = validate_http_url(&req.url)?;

        for hop in 0..=MAX_HTTP_REDIRECTS {
            let remaining = remaining_timeout(deadline)?;
            let (pin_domain, addrs) = tokio::time::timeout(
                remaining,
                resolve_and_validate(&current_url, self.allow_private_ips),
            )
            .await
            .map_err(|_| ExtError::Timeout("HTTP request timed out".into()))??;
            let remaining = remaining_timeout(deadline)?;
            let mut builder = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(remaining);
            if let Some(domain) = pin_domain {
                builder = builder.resolve_to_addrs(&domain, &addrs);
            }
            let client = builder
                .build()
                .map_err(|e| ExtError::Host(format!("failed to build HTTP client: {e}")))?;
            let mut req_builder = client
                .request(method.clone(), current_url.clone())
                .headers(headers.clone());
            if let Some(ref b) = body {
                req_builder = req_builder.body(b.clone());
            }
            let remaining = remaining_timeout(deadline)?;
            let mut resp = tokio::time::timeout(remaining, req_builder.send())
                .await
                .map_err(|_| ExtError::Timeout("HTTP request timed out".into()))?
                .map_err(|e| {
                    if e.is_timeout() {
                        ExtError::Timeout(e.to_string())
                    } else {
                        ExtError::Host(e.to_string())
                    }
                })?;
            let status = resp.status();
            if status.is_redirection()
                && let Some(loc_val) = resp.headers().get(LOCATION)
            {
                if hop == MAX_HTTP_REDIRECTS {
                    return Err(ExtError::Host("too many redirects".into()));
                }
                let loc = loc_val
                    .to_str()
                    .map_err(|e| ExtError::Host(format!("invalid Location header: {e}")))?;
                let next_url = current_url
                    .join(loc)
                    .map_err(|e| ExtError::Host(format!("invalid redirect URL: {e}")))?;
                let next_url = validate_http_url(next_url.as_str())?;
                if origin_key(&current_url) != origin_key(&next_url) {
                    headers.remove(AUTHORIZATION);
                    headers.remove(PROXY_AUTHORIZATION);
                    headers.remove(COOKIE);
                }
                let switch_to_get = (status == reqwest::StatusCode::SEE_OTHER
                    && method != Method::GET
                    && method != Method::HEAD)
                    || ((status == reqwest::StatusCode::MOVED_PERMANENTLY
                        || status == reqwest::StatusCode::FOUND)
                        && method == Method::POST);
                if switch_to_get {
                    method = Method::GET;
                    body = None;
                    headers.remove(CONTENT_TYPE);
                    headers.remove(CONTENT_LENGTH);
                }
                current_url = next_url;
                continue;
            }

            let resp_headers = resp
                .headers()
                .iter()
                .filter_map(|(k, v)| {
                    v.to_str()
                        .ok()
                        .map(|s| (k.as_str().to_string(), s.to_string()))
                })
                .collect::<BTreeMap<_, _>>();
            let mut buf = Vec::new();
            loop {
                let remaining = remaining_timeout(deadline)?;
                let chunk = tokio::time::timeout(remaining, resp.chunk())
                    .await
                    .map_err(|_| ExtError::Timeout("HTTP request timed out".into()))?
                    .map_err(|e| {
                        if e.is_timeout() {
                            ExtError::Timeout(e.to_string())
                        } else {
                            ExtError::Host(e.to_string())
                        }
                    })?;
                let Some(chunk) = chunk else {
                    break;
                };
                if buf.len().saturating_add(chunk.len()) > MAX_HTTP_RESPONSE_BYTES {
                    return Err(ExtError::Host(format!(
                        "response body exceeds {MAX_HTTP_RESPONSE_BYTES} bytes"
                    )));
                }
                buf.extend_from_slice(&chunk);
            }
            return Ok(HttpResponse {
                status: status.as_u16(),
                headers: resp_headers,
                body: String::from_utf8_lossy(&buf).into_owned(),
            });
        }

        Err(ExtError::Host("too many redirects".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_http_server(
        status: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_string();
        let content_type = content_type.to_string();
        let task = tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut req_buf = [0u8; 4096];
            let _ = stream.read(&mut req_buf).await;
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        });
        (format!("http://{addr}"), task)
    }

    fn make_req(url: &str) -> HttpRequest {
        HttpRequest {
            url: url.into(),
            method: "GET".into(),
            headers: Default::default(),
            body: None,
            timeout_ms: Some(5000),
        }
    }

    #[tokio::test]
    async fn http_denied_when_untrusted_and_blocks_private_and_ipv4_mapped_ips() {
        let denied_policy = HttpPolicy {
            enabled: false,
            allow_private_ips: true,
        };
        let err = denied_policy
            .execute(make_req("http://127.0.0.1:8080/"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("denied"), "got: {err}");

        let policy = HttpPolicy {
            enabled: true,
            allow_private_ips: false,
        };
        for url in [
            "http://127.0.0.1:8080/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/",
            "http://[::ffff:127.0.0.1]:8080/",
            "http://[64:ff9b::a9fe:a9fe]/",
            "http://[64:ff9b:1::1]/",
            "http://[2002:7f00:1::]/",
            "http://[fec0::1]/",
            "http://[2001::1]/",
            "http://[::127.0.0.1]/",
            "http://240.0.0.1/",
            "http://192.0.0.1/",
            "file:///etc/passwd",
        ] {
            let err = policy.execute(make_req(url)).await.unwrap_err();
            assert!(
                matches!(err, ExtError::Security(_)),
                "expected ExtError::Security for {url}, got: {err:?}"
            );
        }
    }

    #[test]
    fn is_forbidden_ip_blocks_special_ranges_and_allows_public() {
        for addr in [
            "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::1",
            "2002:7f00:1::",
            "fec0::1",
            "2001::1",
            "::127.0.0.1",
            "::ffff:127.0.0.1",
            "240.0.0.1",
            "192.0.0.1",
        ] {
            let ip: IpAddr = addr.parse().unwrap();
            assert!(is_forbidden_ip(ip), "expected {ip} to be forbidden");
        }
        for addr in ["1.1.1.1", "2606:4700::1111"] {
            let ip: IpAddr = addr.parse().unwrap();
            assert!(!is_forbidden_ip(ip), "expected {ip} to be allowed");
        }
    }

    #[tokio::test]
    async fn http_303_preserves_head_and_blocks_file_redirect() {
        let policy = HttpPolicy {
            enabled: true,
            allow_private_ips: true,
        };

        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        let (method_tx, method_rx) = tokio::sync::oneshot::channel();
        let target_task = tokio::spawn(async move {
            let (mut stream, _) = target_listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            let req_line = String::from_utf8_lossy(&buf[..n])
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            let _ = method_tx.send(req_line);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        });

        let redir_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redir_addr = redir_listener.local_addr().unwrap();
        let redir_task = tokio::spawn(async move {
            let (mut stream, _) = redir_listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 303 See Other\r\nLocation: http://{target_addr}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let mut head_req = make_req(&format!("http://{redir_addr}/start"));
        head_req.method = "HEAD".into();
        let resp = policy.execute(head_req).await.unwrap();
        assert_eq!(resp.status, 200);
        redir_task.await.unwrap();
        target_task.await.unwrap();
        let req_line = method_rx.await.unwrap();
        assert!(
            req_line.starts_with("HEAD /final"),
            "expected HEAD preserved on 303, got: {req_line}"
        );

        let file_redir_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let file_redir_addr = file_redir_listener.local_addr().unwrap();
        let file_redir_task = tokio::spawn(async move {
            let (mut stream, _) = file_redir_listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let resp = "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let err = policy
            .execute(make_req(&format!("http://{file_redir_addr}/start")))
            .await
            .unwrap_err();
        file_redir_task.await.unwrap();
        assert!(
            matches!(err, ExtError::Security(_)),
            "expected Security error for file:// redirect, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn http_streams_localhost_response_and_enforces_body_cap() {
        let (ok_url, ok_task) = spawn_http_server(
            "200 OK",
            "application/json",
            br#"{"ok":true,"value":42}"#.to_vec(),
        )
        .await;
        let (big_url, big_task) = spawn_http_server(
            "200 OK",
            "text/plain",
            vec![b'x'; MAX_HTTP_RESPONSE_BYTES + 1024],
        )
        .await;

        let policy = HttpPolicy {
            enabled: true,
            allow_private_ips: true,
        };
        let ok = policy.execute(make_req(&ok_url)).await.unwrap();
        ok_task.await.unwrap();
        assert_eq!(
            (ok.status, ok.body.as_str()),
            (200, r#"{"ok":true,"value":42}"#)
        );

        let err = policy.execute(make_req(&big_url)).await.unwrap_err();
        big_task.await.unwrap();
        assert!(
            err.to_string().contains("exceeds") || err.to_string().contains("limit"),
            "got: {err}"
        );
    }
}
