//! A minimal HTTP/1.1 client for the relay's four pairing routes.
//!
//! The relay answers every request with `Content-Length` and `Connection: close`
//! (`docs/protocol.md`), so this client writes one request per TCP connection and reads to
//! end of stream. It speaks plain HTTP only: the relay is reached over Tailscale, which
//! already encrypts the path. The [`HttpClient`] trait is the seam that lets the auth tests
//! script responses, as Swift's `HTTPClientFacade` does.

use std::fmt;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::auth::BearerToken;
use crate::util::BoxFuture;

/// Largest response the client reads. The relay's JSON answers are a few hundred bytes.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// How long the client waits for the connection or for more data: URLSession's default
/// `timeoutIntervalForRequest`, which the Swift app never changes. It is an idle limit, so a
/// slow but moving response is not cut off.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// The methods the relay routes use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `GET`
    Get,
    /// `POST`
    Post,
    /// `DELETE`
    Delete,
}

impl Method {
    /// The method token.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Delete => "DELETE",
        }
    }
}

/// One request to the relay.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// The method.
    pub method: Method,
    /// Relay host name or address.
    pub host: String,
    /// Relay port.
    pub port: u16,
    /// Absolute path, such as `/v1/devices/me`.
    pub path: String,
    /// Bearer token for the `Authorization` header, when the route needs one.
    pub bearer: Option<BearerToken>,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("path", &self.path)
            .field("bearer", &self.bearer.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// A response from the relay. Its `Debug` output gives the body's length only, since the
/// registration response carries the bearer token.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// Header names and values in arrival order.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .finish()
    }
}

impl HttpResponse {
    /// A response with a status and body and no headers.
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    /// Adds a header.
    #[must_use]
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// The first header named `name`, compared without case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Why a request failed before a status code arrived.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    /// Connecting, writing, or reading failed.
    #[error("transport error: {0}")]
    Transport(String),
    /// The request did not finish within the deadline.
    #[error("request timed out")]
    Timeout,
    /// The response was not a parseable HTTP/1.x response.
    #[error("invalid HTTP response: {0}")]
    InvalidResponse(&'static str),
    /// The request contained a byte that cannot appear in a request line or header.
    #[error("invalid request: {0}")]
    InvalidRequest(&'static str),
    /// A well-formed response this client refuses: a body over the 1 MiB cap or a transfer
    /// encoding it does not speak. Linux only; URLSession accepts both.
    #[error("unsupported response: {0}")]
    Unsupported(&'static str),
}

/// Sends one request and returns the response, the counterpart of `HTTPClientFacade`.
pub trait HttpClient: Send + Sync {
    /// Sends `request`.
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>>;
}

/// The real client: one TCP connection per request.
#[derive(Debug, Clone, Copy, Default)]
pub struct TcpHttpClient;

impl HttpClient for TcpHttpClient {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
        Box::pin(send_once(request, IDLE_TIMEOUT))
    }
}

async fn idle<T>(
    limit: Duration,
    step: impl Future<Output = std::io::Result<T>>,
) -> Result<T, HttpError> {
    tokio::time::timeout(limit, step)
        .await
        .map_err(|_| HttpError::Timeout)?
        .map_err(|e| HttpError::Transport(e.kind().to_string()))
}

async fn send_once(request: HttpRequest, limit: Duration) -> Result<HttpResponse, HttpError> {
    let head = encode_request(&request)?;
    let mut stream = idle(
        limit,
        TcpStream::connect((request.host.as_str(), request.port)),
    )
    .await?;
    idle(limit, stream.write_all(head.as_bytes())).await?;
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let read = idle(limit, stream.read(&mut chunk)).await?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(chunk.get(..read).unwrap_or_default());
        if raw.len() > MAX_RESPONSE_BYTES {
            return Err(HttpError::Unsupported("response too large"));
        }
        if let Some(response) = complete_response(&raw)? {
            return Ok(response);
        }
    }
    parse_response(&raw, true)
}

/// Whether `value` can sit in a request or header line: no control bytes and no spaces.
pub(crate) fn is_header_token(value: &str) -> bool {
    !value.bytes().any(|b| b.is_ascii_control() || b == b' ')
}

/// Serializes the request head. Refuses control bytes so a hostile value cannot inject a
/// header line.
pub(crate) fn encode_request(request: &HttpRequest) -> Result<String, HttpError> {
    if !is_header_token(&request.host) {
        return Err(HttpError::InvalidRequest("host"));
    }
    if !request.path.starts_with('/') || !is_header_token(&request.path) {
        return Err(HttpError::InvalidRequest("path"));
    }
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nAccept: application/json\r\n",
        request.method.as_str(),
        request.path,
        request.host,
        request.port
    );
    if let Some(bearer) = &request.bearer {
        if !bearer.is_header_safe() {
            return Err(HttpError::InvalidRequest("bearer"));
        }
        head.push_str("Authorization: ");
        head.push_str(&bearer.authorization());
        head.push_str("\r\n");
    }
    if matches!(request.method, Method::Post | Method::Delete) {
        head.push_str("Content-Length: 0\r\n");
    }
    head.push_str("\r\n");
    Ok(head)
}

/// Returns the response once the head and a `Content-Length` body have fully arrived.
fn complete_response(raw: &[u8]) -> Result<Option<HttpResponse>, HttpError> {
    let Some(head_end) = find_head_end(raw) else {
        return Ok(None);
    };
    let (status, headers) = parse_head(raw.get(..head_end).unwrap_or_default())?;
    let Some(length) = content_length(&headers)? else {
        return Ok(None);
    };
    let body = raw.get(head_end + 4..).unwrap_or_default();
    if body.len() < length {
        return Ok(None);
    }
    Ok(Some(HttpResponse {
        status,
        headers,
        body: body.get(..length).unwrap_or_default().to_vec(),
    }))
}

/// Parses a response read to end of stream.
pub(crate) fn parse_response(raw: &[u8], at_eof: bool) -> Result<HttpResponse, HttpError> {
    let head_end = find_head_end(raw).ok_or(HttpError::InvalidResponse("incomplete head"))?;
    let (status, headers) = parse_head(raw.get(..head_end).unwrap_or_default())?;
    let body = raw.get(head_end + 4..).unwrap_or_default();
    let body = match content_length(&headers)? {
        Some(length) if body.len() >= length => body.get(..length).unwrap_or_default(),
        Some(_) => {
            return Err(HttpError::InvalidResponse(
                "body shorter than Content-Length",
            ));
        }
        None if at_eof => body,
        None => return Err(HttpError::InvalidResponse("incomplete body")),
    };
    Ok(HttpResponse {
        status,
        headers,
        body: body.to_vec(),
    })
}

fn find_head_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_head(head: &[u8]) -> Result<(u16, Vec<(String, String)>), HttpError> {
    let head =
        std::str::from_utf8(head).map_err(|_| HttpError::InvalidResponse("head not UTF-8"))?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(HttpError::InvalidResponse("status line"));
    }
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|code| (100..=999).contains(code))
        .ok_or(HttpError::InvalidResponse("status code"))?;
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or(HttpError::InvalidResponse("header line"))?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    if headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding") && !value.eq_ignore_ascii_case("identity")
    }) {
        return Err(HttpError::Unsupported("transfer-encoding is not supported"));
    }
    Ok((status, headers))
}

fn content_length(headers: &[(String, String)]) -> Result<Option<usize>, HttpError> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| {
            value
                .parse::<usize>()
                .map_err(|_| HttpError::InvalidResponse("Content-Length"))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn response_debug_never_shows_the_body() {
        let response = HttpResponse::new(200, r#"{"bearer":"tok-secret"}"#)
            .with_header("Content-Type", "application/json");
        let debug = format!("{response:?}");
        assert!(!debug.contains("tok-secret"), "{debug}");
        assert!(
            debug.contains("200") && debug.contains("23 bytes"),
            "{debug}"
        );
        assert!(debug.contains("application/json"), "{debug}");
    }

    fn request(method: Method, path: &str, bearer: Option<&str>) -> HttpRequest {
        HttpRequest {
            method,
            host: "127.0.0.1".into(),
            port: 4399,
            path: path.into(),
            bearer: bearer.map(BearerToken::new),
        }
    }

    #[test]
    fn encodes_the_relay_request_shapes() {
        let head = encode_request(&request(Method::Post, "/v1/devices/me/register", None)).unwrap();
        assert_eq!(
            head,
            "POST /v1/devices/me/register HTTP/1.1\r\nHost: 127.0.0.1:4399\r\nConnection: close\r\n\
             Accept: application/json\r\nContent-Length: 0\r\n\r\n"
        );
        let head = encode_request(&request(Method::Get, "/v1/devices/me", Some("abc"))).unwrap();
        assert!(head.contains("Authorization: Bearer abc\r\n"));
        assert!(!head.contains("Content-Length"));
    }

    #[test]
    fn refuses_header_injection() {
        assert_eq!(
            encode_request(&request(
                Method::Get,
                "/v1/devices/me",
                Some("a\r\nX-Evil: 1")
            )),
            Err(HttpError::InvalidRequest("bearer"))
        );
        let mut bad_host = request(Method::Get, "/", None);
        bad_host.host = "my-mac\r\nX: y".into();
        assert_eq!(
            encode_request(&bad_host),
            Err(HttpError::InvalidRequest("host"))
        );
        assert_eq!(
            encode_request(&request(Method::Get, "relative", None)),
            Err(HttpError::InvalidRequest("path"))
        );
    }

    #[test]
    fn parses_content_length_bodies_and_headers() {
        let raw = b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 7\r\nContent-Length: 2\r\n\r\n{}extra";
        let response = parse_response(raw, true).unwrap();
        assert_eq!(response.status, 503);
        assert_eq!(response.header("retry-after"), Some("7"));
        assert_eq!(response.body, b"{}");
    }

    #[test]
    fn rejects_chunked_and_malformed_responses() {
        assert_eq!(
            parse_response(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
                true
            ),
            Err(HttpError::Unsupported("transfer-encoding is not supported"))
        );
        assert!(parse_response(b"SSH-2.0\r\n\r\n", true).is_err());
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{}", true).is_err());
        assert!(parse_response(b"HTTP/1.1 200", true).is_err());
    }

    #[tokio::test]
    async fn round_trips_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 17\r\nConnection: close\r\n\r\n{\"device_id\":\"d\"}")
                .await
                .unwrap();
            head
        });
        let mut req = request(Method::Get, "/v1/devices/me", Some("tok"));
        req.port = port;
        let response = TcpHttpClient.send(req).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, br#"{"device_id":"d"}"#);
        let head = server.await.unwrap();
        assert!(head.starts_with("GET /v1/devices/me HTTP/1.1\r\n"));
        assert!(head.contains("Authorization: Bearer tok"));
    }

    #[test]
    fn debug_redacts_the_bearer() {
        let text = format!("{:?}", request(Method::Get, "/", Some("secret-token")));
        assert!(!text.contains("secret-token"));
    }

    #[tokio::test]
    async fn a_silent_server_hits_the_idle_limit_but_a_slow_one_does_not() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (_silent, _) = listener.accept().await.unwrap();
            let (mut slow, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 1024];
            let _ = slow.read(&mut buf).await;
            // Each gap is a sixth of the idle limit, so a busy test machine has room.
            for part in ["HTTP/1.1 200 OK\r\n", "Content-Length: 2\r\n\r\n", "{}"] {
                tokio::time::sleep(Duration::from_millis(50)).await;
                slow.write_all(part.as_bytes()).await.unwrap();
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let mut req = request(Method::Get, "/v1/health", None);
        req.port = port;
        let idle_limit = Duration::from_millis(300);

        let silent = send_once(req.clone(), idle_limit).await;
        assert_eq!(silent.unwrap_err(), HttpError::Timeout);

        let slow = send_once(req, idle_limit).await.unwrap();
        assert_eq!(slow.status, 200);
        assert_eq!(slow.body, b"{}");
    }
}
