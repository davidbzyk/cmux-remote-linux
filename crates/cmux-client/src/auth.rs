//! Pairing with the relay: the port of `Network/AuthClient.swift`.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::credentials::{
    CredentialError, CredentialStore, KEY_BEARER, KEY_DEVICE_ID, KEY_RELAY_HOST,
};
use crate::endpoint::is_allowed_relay_host;
use crate::http::{HttpClient, HttpError, HttpRequest, HttpResponse, Method};
use crate::util::BoxFuture;

/// `Retry-After` value used when a 503 carries none, or a non-finite one.
const DEFAULT_RETRY_AFTER_SECS: f64 = 5.0;

/// The relay's bearer token. Debug output is redacted and there is no `Display`; the raw
/// value only leaves through [`authorization`](Self::authorization), for the header. Tokens
/// come from registration or the credential store (or [`AuthCredentials::new`]).
#[derive(Clone, PartialEq, Eq)]
pub struct BearerToken(String);

impl BearerToken {
    pub(crate) fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// The `Authorization` header value, `Bearer <token>`.
    pub fn authorization(&self) -> String {
        format!("Bearer {}", self.0)
    }

    /// Whether the token can sit in a header line: no control bytes and no spaces.
    pub(crate) fn is_header_safe(&self) -> bool {
        !self.0.bytes().any(|b| b.is_ascii_control() || b == b' ')
    }
}

impl fmt::Debug for BearerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BearerToken(<redacted>)")
    }
}

/// A device id and the bearer token that authenticates it.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthCredentials {
    /// The relay-assigned device id.
    pub device_id: String,
    /// The bearer token.
    pub bearer: BearerToken,
}

impl AuthCredentials {
    /// Builds credentials.
    pub fn new(device_id: impl Into<String>, bearer: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
            bearer: BearerToken::new(bearer),
        }
    }
}

impl fmt::Debug for AuthCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthCredentials")
            .field("device_id", &self.device_id)
            .field("bearer", &"<redacted>")
            .finish()
    }
}

/// Why pairing or the credential preflight failed: Swift's `AuthError`.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AuthError {
    /// The relay answered something that is not the documented JSON, or a response this
    /// client refuses (Linux: a body over the 1 MiB cap, a transfer encoding it does not
    /// speak, a value that cannot go in a request head). The text names the cause, never
    /// payload content.
    #[error("the relay returned an invalid response ({0})")]
    InvalidRelayResponse(String),
    /// No host is configured.
    #[error("no relay host is configured")]
    MissingHost,
    /// The host is not a Tailscale or loopback address.
    #[error("the relay host is not a Tailscale address")]
    DisallowedHost,
    /// There is no stored pairing for this host.
    #[error("no stored pairing for this host")]
    MissingBearer,
    /// The relay no longer knows this device (`401`).
    #[error("the pairing was removed on the Mac")]
    PairingRemoved,
    /// The relay's Tailscale policy refused this device (`403`).
    #[error("the relay denied registration")]
    RegistrationDenied,
    /// The relay is up but cannot serve yet (`5xx`); `retry_after` is set for `503`.
    #[error("the relay is unavailable (HTTP {status})")]
    RelayUnavailable {
        /// The status code.
        status: u16,
        /// The clamped `Retry-After` hint.
        retry_after: Option<Duration>,
    },
    /// Any other status.
    #[error("the relay rejected the request (HTTP {0})")]
    RelayRejected(u16),
    /// Connecting or reading failed.
    #[error("transport error: {0}")]
    Transport(String),
    /// The credential store failed.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
}

impl AuthError {
    /// Whether retrying without user input can succeed: Swift's
    /// `RelayCredentialRetrier.isRetryable`.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            AuthError::RelayUnavailable { .. } | AuthError::Transport(_)
        )
    }
}

impl From<HttpError> for AuthError {
    /// Refusals unique to the Linux client are terminal: retrying gets the same answer.
    /// Timeouts, connection errors and malformed responses stay retryable, as URLSession's
    /// `URLError` is in Swift.
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Unsupported(cause) => AuthError::InvalidRelayResponse(cause.to_owned()),
            HttpError::InvalidRequest(field) => {
                AuthError::InvalidRelayResponse(format!("request refused: {field}"))
            }
            HttpError::Timeout | HttpError::Transport(_) | HttpError::InvalidResponse(_) => {
                AuthError::Transport(error.to_string())
            }
        }
    }
}

/// Clamps a `Retry-After` hint: a zero, negative or non-finite value must not spin the retry
/// loop or trap a sleep.
pub fn bounded_retry_after(seconds: f64) -> Duration {
    if !seconds.is_finite() {
        return Duration::from_secs_f64(DEFAULT_RETRY_AFTER_SECS);
    }
    Duration::from_secs_f64(seconds.clamp(1.0, 60.0))
}

/// Anything that can produce credentials, so the retrier and session tests can script it.
pub trait CredentialPreparer: Send + Sync {
    /// Checks the stored pairing or registers a new one.
    fn prepare_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>>;
    /// Checks the stored pairing; never registers.
    fn validate_stored_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>>;
}

/// Talks to the relay's pairing routes and keeps the result in a [`CredentialStore`].
#[derive(Clone)]
pub struct AuthClient {
    host: String,
    port: u16,
    store: Arc<dyn CredentialStore>,
    http: Arc<dyn HttpClient>,
}

impl fmt::Debug for AuthClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthClient")
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct RegisterResponse {
    device_id: String,
    token: String,
}

#[derive(Deserialize)]
struct DeviceStatusResponse {
    device_id: String,
}

impl AuthClient {
    /// A client for the relay at `host:port`.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        store: Arc<dyn CredentialStore>,
        http: Arc<dyn HttpClient>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            store,
            http,
        }
    }

    /// The relay host.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The relay port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The credential store.
    pub fn store(&self) -> &Arc<dyn CredentialStore> {
        &self.store
    }

    /// Validates the stored pairing for this host, or registers when there is none. A
    /// pairing stored for a different host is wiped first.
    ///
    /// # Errors
    ///
    /// See [`AuthError`]; nothing is sent when the host is not allowed.
    pub async fn prepare_credentials(&self) -> Result<AuthCredentials, AuthError> {
        if !is_allowed_relay_host(&self.host) {
            return Err(AuthError::DisallowedHost);
        }
        if let Some(stored_host) = self.store.get(KEY_RELAY_HOST).await?
            && stored_host != self.host
        {
            self.store.wipe().await?;
        }
        if let Some(stored) = self.stored_credentials().await?
            && self.store.get(KEY_RELAY_HOST).await?.as_deref() == Some(self.host.as_str())
        {
            return self.validate(stored).await;
        }
        self.register().await
    }

    /// Validates the stored pairing for this host without registering.
    ///
    /// # Errors
    ///
    /// [`AuthError::MissingBearer`] when nothing is stored for this host.
    pub async fn validate_stored_credentials(&self) -> Result<AuthCredentials, AuthError> {
        let Some(credentials) = self.stored_credentials().await? else {
            return Err(AuthError::MissingBearer);
        };
        if self.store.get(KEY_RELAY_HOST).await?.as_deref() != Some(self.host.as_str()) {
            return Err(AuthError::MissingBearer);
        }
        self.validate(credentials).await
    }

    /// The stored pairing, when both the device id and the bearer are present.
    ///
    /// # Errors
    ///
    /// Fails when the credential store fails.
    pub async fn stored_credentials(&self) -> Result<Option<AuthCredentials>, AuthError> {
        let Some(bearer) = self.store.get(KEY_BEARER).await? else {
            return Ok(None);
        };
        let Some(device_id) = self.store.get(KEY_DEVICE_ID).await? else {
            return Ok(None);
        };
        Ok(Some(AuthCredentials::new(device_id, bearer)))
    }

    /// Deletes the device id and bearer, as Swift's `AuthClient.wipe` does.
    ///
    /// # Errors
    ///
    /// Fails when the credential store fails.
    pub async fn wipe(&self) -> Result<(), AuthError> {
        self.store.delete(KEY_DEVICE_ID).await?;
        self.store.delete(KEY_BEARER).await?;
        Ok(())
    }

    /// Revokes `credentials` on the relay with `DELETE /v1/devices/me`. New for Linux: iOS
    /// only forgets the pairing locally. A `401` counts as success, since the relay no
    /// longer knows the device either way.
    ///
    /// # Errors
    ///
    /// See [`AuthError`].
    pub async fn unregister(&self, credentials: &AuthCredentials) -> Result<(), AuthError> {
        if !is_allowed_relay_host(&self.host) {
            return Err(AuthError::DisallowedHost);
        }
        let response = self
            .http
            .send(self.request(Method::Delete, "/v1/devices/me", Some(&credentials.bearer)))
            .await?;
        match response.status {
            200 | 204 | 401 => Ok(()),
            _ => Err(classified_error(&response)),
        }
    }

    async fn register(&self) -> Result<AuthCredentials, AuthError> {
        let response = self
            .http
            .send(self.request(Method::Post, "/v1/devices/me/register", None))
            .await?;
        if response.status != 200 {
            return Err(classified_error(&response));
        }
        let payload: RegisterResponse = serde_json::from_slice(&response.body)
            .map_err(|_| AuthError::InvalidRelayResponse("undecodable register response".into()))?;
        self.store.set(KEY_DEVICE_ID, &payload.device_id).await?;
        self.store.set(KEY_BEARER, &payload.token).await?;
        self.store.set(KEY_RELAY_HOST, &self.host).await?;
        Ok(AuthCredentials::new(payload.device_id, payload.token))
    }

    async fn validate(&self, credentials: AuthCredentials) -> Result<AuthCredentials, AuthError> {
        let response = self
            .http
            .send(self.request(Method::Get, "/v1/devices/me", Some(&credentials.bearer)))
            .await?;
        match response.status {
            200 => {
                let payload: DeviceStatusResponse = serde_json::from_slice(&response.body)
                    .map_err(|_| {
                        AuthError::InvalidRelayResponse("undecodable device status".into())
                    })?;
                if payload.device_id != credentials.device_id {
                    self.store.set(KEY_DEVICE_ID, &payload.device_id).await?;
                }
                Ok(AuthCredentials {
                    device_id: payload.device_id,
                    bearer: credentials.bearer,
                })
            }
            401 => Err(AuthError::PairingRemoved),
            // Relays older than the preflight route still accept the bearer on WebSocket.
            404 => Ok(credentials),
            _ => Err(classified_error(&response)),
        }
    }

    fn request(&self, method: Method, path: &str, bearer: Option<&BearerToken>) -> HttpRequest {
        HttpRequest {
            method,
            host: self.host.clone(),
            port: self.port,
            path: path.to_owned(),
            bearer: bearer.cloned(),
        }
    }
}

impl CredentialPreparer for AuthClient {
    fn prepare_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>> {
        Box::pin(AuthClient::prepare_credentials(self))
    }

    fn validate_stored_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>> {
        Box::pin(AuthClient::validate_stored_credentials(self))
    }
}

fn classified_error(response: &HttpResponse) -> AuthError {
    match response.status {
        403 => AuthError::RegistrationDenied,
        503 => {
            let retry_after = response
                .header("Retry-After")
                .and_then(|value| value.parse::<f64>().ok())
                .map_or_else(
                    || Duration::from_secs_f64(DEFAULT_RETRY_AFTER_SECS),
                    bounded_retry_after,
                );
            AuthError::RelayUnavailable {
                status: 503,
                retry_after: Some(retry_after),
            }
        }
        status @ 500..=599 => AuthError::RelayUnavailable {
            status,
            retry_after: None,
        },
        status => AuthError::RelayRejected(status),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::credentials::MemoryStore;
    use std::sync::Mutex;

    type Handler = dyn Fn(&HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync;

    /// Swift's `MockHTTPClient`: a scripted response per request, with a request log.
    pub(crate) struct MockHttp {
        handler: Box<Handler>,
        pub(crate) requests: Mutex<Vec<HttpRequest>>,
    }

    impl MockHttp {
        pub(crate) fn new(
            handler: impl Fn(&HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                handler: Box::new(handler),
                requests: Mutex::new(Vec::new()),
            })
        }
    }

    impl HttpClient for MockHttp {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
            let result = (self.handler)(&request);
            crate::util::lock(&self.requests).push(request);
            Box::pin(async move { result })
        }
    }

    fn client(host: &str, store: &MemoryStore, http: Arc<MockHttp>) -> AuthClient {
        AuthClient::new(host, 4399, Arc::new(store.clone()), http)
    }

    async fn seed(store: &MemoryStore, host: &str) {
        store.set(KEY_DEVICE_ID, "d1").await.unwrap();
        store.set(KEY_BEARER, "abc").await.unwrap();
        store.set(KEY_RELAY_HOST, host).await.unwrap();
    }

    const HOST: &str = "mac.tailnet.ts.net";

    #[tokio::test]
    async fn register_stores_bearer() {
        let store = MemoryStore::new();
        let http = MockHttp::new(|request| {
            assert_eq!(request.path, "/v1/devices/me/register");
            assert_eq!(request.method, Method::Post);
            Ok(HttpResponse::new(
                200,
                r#"{"device_id":"d1","token":"abc"}"#,
            ))
        });
        let credentials = client(HOST, &store, http)
            .prepare_credentials()
            .await
            .unwrap();
        assert_eq!(credentials, AuthCredentials::new("d1", "abc"));
        assert_eq!(
            store.get(KEY_DEVICE_ID).await.unwrap().as_deref(),
            Some("d1")
        );
        assert_eq!(store.get(KEY_BEARER).await.unwrap().as_deref(), Some("abc"));
        assert_eq!(
            store.get(KEY_RELAY_HOST).await.unwrap().as_deref(),
            Some(HOST)
        );
    }

    #[tokio::test]
    async fn stored_bearer_is_preflighted_before_use() {
        let store = MemoryStore::new();
        seed(&store, HOST).await;
        let http = MockHttp::new(|request| {
            assert_eq!(request.path, "/v1/devices/me");
            assert_eq!(request.method, Method::Get);
            assert_eq!(
                request.bearer.as_ref().map(BearerToken::authorization),
                Some("Bearer abc".to_owned())
            );
            Ok(HttpResponse::new(200, r#"{"device_id":"d1"}"#))
        });
        let credentials = client(HOST, &store, http)
            .prepare_credentials()
            .await
            .unwrap();
        assert_eq!(credentials, AuthCredentials::new("d1", "abc"));
    }

    #[tokio::test]
    async fn preflight_adopts_a_changed_device_id() {
        let store = MemoryStore::new();
        seed(&store, HOST).await;
        let http = MockHttp::new(|_| Ok(HttpResponse::new(200, r#"{"device_id":"d2"}"#)));
        let credentials = client(HOST, &store, http)
            .prepare_credentials()
            .await
            .unwrap();
        assert_eq!(credentials, AuthCredentials::new("d2", "abc"));
        assert_eq!(
            store.get(KEY_DEVICE_ID).await.unwrap().as_deref(),
            Some("d2")
        );
    }

    #[tokio::test]
    async fn legacy_relay_without_preflight_still_uses_stored_bearer() {
        let store = MemoryStore::new();
        seed(&store, HOST).await;
        let http = MockHttp::new(|_| Ok(HttpResponse::new(404, "")));
        let credentials = client(HOST, &store, http)
            .prepare_credentials()
            .await
            .unwrap();
        assert_eq!(credentials, AuthCredentials::new("d1", "abc"));
    }

    #[tokio::test]
    async fn revoked_stored_bearer_is_terminal_and_preserved_for_explicit_repair() {
        let store = MemoryStore::new();
        seed(&store, HOST).await;
        let http = MockHttp::new(|_| Ok(HttpResponse::new(401, "")));
        let error = client(HOST, &store, http)
            .prepare_credentials()
            .await
            .unwrap_err();
        assert_eq!(error, AuthError::PairingRemoved);
        assert_eq!(store.get(KEY_BEARER).await.unwrap().as_deref(), Some("abc"));
    }

    #[tokio::test]
    async fn registration_503_preserves_retry_after() {
        let http =
            MockHttp::new(|_| Ok(HttpResponse::new(503, "").with_header("Retry-After", "7")));
        let error = client(HOST, &MemoryStore::new(), http)
            .prepare_credentials()
            .await
            .unwrap_err();
        assert_eq!(
            error,
            AuthError::RelayUnavailable {
                status: 503,
                retry_after: Some(Duration::from_secs(7))
            }
        );
    }

    #[tokio::test]
    async fn registration_503_bounds_hostile_retry_after() {
        for (header, expected) in [
            ("-3", 1.0),
            ("0", 1.0),
            ("nan", 5.0),
            ("86400", 60.0),
            ("soon", 5.0),
        ] {
            let http = MockHttp::new(move |_| {
                Ok(HttpResponse::new(503, "").with_header("retry-after", header))
            });
            let error = client(HOST, &MemoryStore::new(), http)
                .prepare_credentials()
                .await
                .unwrap_err();
            let AuthError::RelayUnavailable { retry_after, .. } = error else {
                panic!("expected relay unavailable for {header}")
            };
            assert_eq!(
                retry_after,
                Some(Duration::from_secs_f64(expected)),
                "{header}"
            );
        }
    }

    #[tokio::test]
    async fn other_server_errors_carry_no_retry_hint() {
        let http = MockHttp::new(|_| Ok(HttpResponse::new(502, "")));
        let error = client(HOST, &MemoryStore::new(), http)
            .prepare_credentials()
            .await
            .unwrap_err();
        assert_eq!(
            error,
            AuthError::RelayUnavailable {
                status: 502,
                retry_after: None
            }
        );
        assert!(error.is_retryable());
    }

    #[tokio::test]
    async fn registration_403_is_permanent_policy_denial() {
        let http = MockHttp::new(|_| Ok(HttpResponse::new(403, "")));
        let error = client(HOST, &MemoryStore::new(), http)
            .prepare_credentials()
            .await
            .unwrap_err();
        assert_eq!(error, AuthError::RegistrationDenied);
        assert!(!error.is_retryable());
    }

    #[tokio::test]
    async fn host_change_clears_and_registers_against_new_host() {
        let store = MemoryStore::new();
        seed(&store, "old.ts.net").await;
        let http = MockHttp::new(|request| {
            assert_eq!(request.host, "new.ts.net");
            assert_eq!(request.path, "/v1/devices/me/register");
            Ok(HttpResponse::new(
                200,
                r#"{"device_id":"new","token":"new-token"}"#,
            ))
        });
        client("new.ts.net", &store, http)
            .prepare_credentials()
            .await
            .unwrap();
        assert_eq!(
            store.get(KEY_DEVICE_ID).await.unwrap().as_deref(),
            Some("new")
        );
        assert_eq!(
            store.get(KEY_BEARER).await.unwrap().as_deref(),
            Some("new-token")
        );
        assert_eq!(
            store.get(KEY_RELAY_HOST).await.unwrap().as_deref(),
            Some("new.ts.net")
        );
    }

    #[tokio::test]
    async fn rejects_non_tailscale_host_before_network() {
        let http = MockHttp::new(|_| panic!("network should not be hit"));
        let error = client("example.com", &MemoryStore::new(), http.clone())
            .prepare_credentials()
            .await
            .unwrap_err();
        assert_eq!(error, AuthError::DisallowedHost);
        assert!(crate::util::lock(&http.requests).is_empty());
    }

    #[tokio::test]
    async fn invalid_register_body_is_an_invalid_relay_response() {
        let http = MockHttp::new(|_| Ok(HttpResponse::new(200, "{}")));
        let error = client(HOST, &MemoryStore::new(), http)
            .prepare_credentials()
            .await
            .unwrap_err();
        assert!(
            matches!(error, AuthError::InvalidRelayResponse(_)),
            "{error:?}"
        );
        assert!(!error.is_retryable());
    }

    #[tokio::test]
    async fn responses_only_linux_refuses_are_terminal_and_name_the_cause() {
        for refusal in [
            HttpError::Unsupported("transfer-encoding is not supported"),
            HttpError::Unsupported("response too large"),
            HttpError::InvalidRequest("bearer"),
        ] {
            let http = MockHttp::new(move |_| Err(refusal.clone()));
            let error = client(HOST, &MemoryStore::new(), http)
                .prepare_credentials()
                .await
                .unwrap_err();
            assert!(!error.is_retryable(), "{error:?}");
            let AuthError::InvalidRelayResponse(cause) = &error else {
                panic!("{error:?}");
            };
            assert!(!cause.is_empty());
        }
        for retryable in [
            HttpError::Timeout,
            HttpError::Transport("connection refused".into()),
            HttpError::InvalidResponse("status line"),
        ] {
            let http = MockHttp::new(move |_| Err(retryable.clone()));
            let error = client(HOST, &MemoryStore::new(), http)
                .prepare_credentials()
                .await
                .unwrap_err();
            assert!(error.is_retryable(), "{error:?}");
        }
    }

    #[tokio::test]
    async fn a_chunked_registration_response_over_tcp_is_terminal() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0_u8; 4096];
            let _ = socket.read(&mut buf).await.unwrap();
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
                )
                .await
                .unwrap();
        });
        let auth = AuthClient::new(
            "127.0.0.1",
            port,
            Arc::new(MemoryStore::new()),
            Arc::new(crate::http::TcpHttpClient),
        );
        let error = auth.prepare_credentials().await.unwrap_err();
        assert_eq!(
            error,
            AuthError::InvalidRelayResponse("transfer-encoding is not supported".into())
        );
        assert!(!error.is_retryable());
    }

    #[tokio::test]
    async fn a_host_change_whose_registration_fails_leaves_no_old_bearer() {
        let store = MemoryStore::new();
        seed(&store, "old-mac.tailnet.ts.net").await;
        let http = MockHttp::new(|_| Ok(HttpResponse::new(500, "")));
        let error = client(HOST, &store, http)
            .prepare_credentials()
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AuthError::RelayUnavailable { status: 500, .. }
        ));
        assert_eq!(store.get(KEY_BEARER).await.unwrap(), None);
        assert_eq!(store.get(KEY_DEVICE_ID).await.unwrap(), None);
    }

    #[tokio::test]
    async fn transport_failures_are_retryable() {
        let http = MockHttp::new(|_| Err(HttpError::Timeout));
        let error = client(HOST, &MemoryStore::new(), http)
            .prepare_credentials()
            .await
            .unwrap_err();
        assert!(matches!(error, AuthError::Transport(_)));
        assert!(error.is_retryable());
    }

    #[tokio::test]
    async fn validate_stored_credentials_never_registers() {
        let http = MockHttp::new(|_| panic!("network should not be hit"));
        let store = MemoryStore::new();
        seed(&store, "other.ts.net").await;
        let error = client(HOST, &store, http)
            .validate_stored_credentials()
            .await
            .unwrap_err();
        assert_eq!(error, AuthError::MissingBearer);
    }

    #[tokio::test]
    async fn unregister_sends_delete_with_the_bearer() {
        let http = MockHttp::new(|request| {
            assert_eq!(request.method, Method::Delete);
            assert_eq!(request.path, "/v1/devices/me");
            assert_eq!(
                request.bearer.as_ref().map(BearerToken::authorization),
                Some("Bearer abc".to_owned())
            );
            Ok(HttpResponse::new(204, ""))
        });
        let auth = client(HOST, &MemoryStore::new(), http);
        auth.unregister(&AuthCredentials::new("d1", "abc"))
            .await
            .unwrap();

        let gone = client(
            HOST,
            &MemoryStore::new(),
            MockHttp::new(|_| Ok(HttpResponse::new(401, ""))),
        );
        gone.unregister(&AuthCredentials::new("d1", "abc"))
            .await
            .unwrap();

        let broken = client(
            HOST,
            &MemoryStore::new(),
            MockHttp::new(|_| Ok(HttpResponse::new(500, ""))),
        );
        assert!(
            broken
                .unregister(&AuthCredentials::new("d1", "abc"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn wipe_removes_device_and_bearer() {
        let store = MemoryStore::new();
        seed(&store, HOST).await;
        client(
            HOST,
            &store,
            MockHttp::new(|_| Ok(HttpResponse::new(200, ""))),
        )
        .wipe()
        .await
        .unwrap();
        assert_eq!(store.keys(), vec![KEY_RELAY_HOST.to_owned()]);
    }

    #[test]
    fn debug_never_prints_the_bearer() {
        let text = format!("{:?}", AuthCredentials::new("d1", "very-secret"));
        assert!(!text.contains("very-secret"));
        let token = BearerToken::new("very-secret");
        assert_eq!(format!("{token:?}"), "BearerToken(<redacted>)");
        assert_eq!(token.authorization(), "Bearer very-secret");
    }
}
