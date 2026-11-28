//! Where the pairing lives between runs: the port of `Storage/Keychain.swift`.
//!
//! iOS keeps `device_id`, `bearer` and `relay_host` in the Keychain under one service. On
//! Linux the [`AutoStore`] uses the desktop Secret Service (GNOME Keyring, KWallet) over
//! D-Bus and falls back to a `0600` JSON file in `$XDG_STATE_HOME/cmux-remote/` when no
//! Secret Service answers. The choice is made once per process so the three keys never
//! split across two backends; a pairing left in the file by an earlier fallback moves into
//! the keyring when it answers again.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::OnceCell;

use crate::util::{BoxFuture, lock};

/// The service name every credential is stored under; the app and the smoke share it.
pub const CREDENTIAL_SERVICE: &str = "cmux-remote";

/// Key for the relay-assigned device id.
pub const KEY_DEVICE_ID: &str = "device_id";
/// Key for the bearer token.
pub const KEY_BEARER: &str = "bearer";
/// Key for the relay host the pairing belongs to.
pub const KEY_RELAY_HOST: &str = "relay_host";

/// Deadline for one Secret Service call. An unlock prompt nobody answers must not hang
/// the connection forever.
const SECRET_SERVICE_TIMEOUT: Duration = Duration::from_secs(10);

/// A credential backend failed. The message never contains a stored value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("credential store error: {0}")]
pub struct CredentialError(pub String);

/// A key-value store for the pairing, the counterpart of the Swift `Keychain`.
pub trait CredentialStore: Send + Sync {
    /// Reads `key`.
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>, CredentialError>>;
    /// Writes `key`.
    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), CredentialError>>;
    /// Deletes `key`; deleting a missing key succeeds.
    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CredentialError>>;
    /// Deletes every key of this service.
    fn wipe(&self) -> BoxFuture<'_, Result<(), CredentialError>>;
}

/// An in-memory store for tests and demo mode.
#[derive(Default, Clone)]
pub struct MemoryStore {
    items: Arc<Mutex<BTreeMap<String, String>>>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// The stored keys, for test assertions.
    pub fn keys(&self) -> Vec<String> {
        lock(&self.items).keys().cloned().collect()
    }
}

impl fmt::Debug for MemoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryStore")
            .field("keys", &self.keys())
            .finish()
    }
}

impl CredentialStore for MemoryStore {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>, CredentialError>> {
        let value = lock(&self.items).get(key).cloned();
        Box::pin(async move { Ok(value) })
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), CredentialError>> {
        lock(&self.items).insert(key.to_owned(), value.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CredentialError>> {
        lock(&self.items).remove(key);
        Box::pin(async { Ok(()) })
    }

    fn wipe(&self) -> BoxFuture<'_, Result<(), CredentialError>> {
        lock(&self.items).clear();
        Box::pin(async { Ok(()) })
    }
}

/// A JSON file readable only by the user: directory `0700`, file `0600`, replaced atomically.
#[derive(Debug, Clone)]
pub struct FileStore {
    path: PathBuf,
    write_lock: Arc<Mutex<()>>,
}

impl FileStore {
    /// A store at `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            write_lock: Arc::default(),
        }
    }

    /// `$XDG_STATE_HOME/cmux-remote/credentials.json`, or `~/.local/state/…` when the
    /// variable is unset. `None` when neither `XDG_STATE_HOME` nor `HOME` is set.
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|home| PathBuf::from(home).join(".local").join("state"))
            })?;
        Some(base.join(CREDENTIAL_SERVICE).join("credentials.json"))
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_all(&self) -> Result<BTreeMap<String, String>, CredentialError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| CredentialError("credential file is not valid JSON".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(CredentialError(format!(
                "reading credential file: {}",
                e.kind()
            ))),
        }
    }

    fn write_all(&self, items: &BTreeMap<String, String>) -> Result<(), CredentialError> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

        let io = |what: &str, e: std::io::Error| CredentialError(format!("{what}: {}", e.kind()));
        let dir = self
            .path
            .parent()
            .ok_or_else(|| CredentialError("credential path has no parent".into()))?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| io("creating credential directory", e))?;
        if items.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(io("removing credential file", e)),
            };
        }
        let bytes = serde_json::to_vec(items)
            .map_err(|_| CredentialError("encoding credentials".into()))?;
        let temp = self
            .path
            .with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
        let result = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)
                .map_err(|e| io("creating credential file", e))?;
            file.write_all(&bytes)
                .map_err(|e| io("writing credential file", e))?;
            file.sync_all()
                .map_err(|e| io("syncing credential file", e))?;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| io("setting credential file mode", e))?;
            std::fs::rename(&temp, &self.path).map_err(|e| io("replacing credential file", e))
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result
    }

    fn update(
        &self,
        change: impl FnOnce(&mut BTreeMap<String, String>),
    ) -> Result<(), CredentialError> {
        let _guard = lock(&self.write_lock);
        let mut items = self.read_all()?;
        change(&mut items);
        self.write_all(&items)
    }
}

impl CredentialStore for FileStore {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>, CredentialError>> {
        let result = self.read_all().map(|items| items.get(key).cloned());
        Box::pin(async move { result })
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), CredentialError>> {
        let result = self.update(|items| {
            items.insert(key.to_owned(), value.to_owned());
        });
        Box::pin(async move { result })
    }

    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CredentialError>> {
        let result = self.update(|items| {
            items.remove(key);
        });
        Box::pin(async move { result })
    }

    fn wipe(&self) -> BoxFuture<'_, Result<(), CredentialError>> {
        let result = self.update(BTreeMap::clear);
        Box::pin(async move { result })
    }
}

/// The desktop Secret Service over D-Bus (pure Rust `zbus`, no libdbus).
///
/// Each key is one item in the default collection with the attributes
/// `application=cmux-remote`, `service=<service>` and `account=<key>`.
pub struct SecretServiceStore {
    service: String,
    connection: secret_service::SecretService<'static>,
}

impl fmt::Debug for SecretServiceStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretServiceStore")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

fn ss_error(context: &str, error: &secret_service::Error) -> CredentialError {
    CredentialError(format!("secret service {context}: {error}"))
}

async fn within<T>(
    context: &str,
    future: impl Future<Output = Result<T, secret_service::Error>>,
) -> Result<T, CredentialError> {
    match tokio::time::timeout(SECRET_SERVICE_TIMEOUT, future).await {
        Ok(result) => result.map_err(|e| ss_error(context, &e)),
        Err(_) => Err(CredentialError(format!(
            "secret service {context}: timed out"
        ))),
    }
}

impl SecretServiceStore {
    /// Connects to the session bus and checks that a default collection exists.
    ///
    /// # Errors
    ///
    /// Fails when no Secret Service provider answers in time.
    pub async fn connect(service: &str) -> Result<Self, CredentialError> {
        let connection = within(
            "connect",
            secret_service::SecretService::connect(secret_service::EncryptionType::Dh),
        )
        .await?;
        within("default collection", connection.get_default_collection()).await?;
        Ok(Self {
            service: service.to_owned(),
            connection,
        })
    }

    fn attributes<'a>(
        &'a self,
        key: Option<&'a str>,
    ) -> std::collections::HashMap<&'a str, &'a str> {
        let mut attributes = std::collections::HashMap::from([
            ("application", CREDENTIAL_SERVICE),
            ("service", self.service.as_str()),
        ]);
        if let Some(key) = key {
            attributes.insert("account", key);
        }
        attributes
    }

    async fn delete_matching(&self, key: Option<&str>) -> Result<(), CredentialError> {
        let found = within("search", self.connection.search_items(self.attributes(key))).await?;
        for item in found.unlocked.iter().chain(found.locked.iter()) {
            within("delete", item.delete()).await?;
        }
        Ok(())
    }
}

impl CredentialStore for SecretServiceStore {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>, CredentialError>> {
        Box::pin(async move {
            let found = within(
                "search",
                self.connection.search_items(self.attributes(Some(key))),
            )
            .await?;
            let Some(item) = found.unlocked.first().or(found.locked.first()) else {
                return Ok(None);
            };
            within("unlock", item.ensure_unlocked()).await?;
            let secret = within("read", item.get_secret()).await?;
            String::from_utf8(secret)
                .map(Some)
                .map_err(|_| CredentialError("secret service value is not UTF-8".into()))
        })
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), CredentialError>> {
        Box::pin(async move {
            let collection = within(
                "default collection",
                self.connection.get_default_collection(),
            )
            .await?;
            within("unlock", collection.ensure_unlocked()).await?;
            let label = format!("cmux Remote {key}");
            within(
                "write",
                collection.create_item(
                    &label,
                    self.attributes(Some(key)),
                    value.as_bytes(),
                    true,
                    "text/plain",
                ),
            )
            .await?;
            Ok(())
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CredentialError>> {
        Box::pin(self.delete_matching(Some(key)))
    }

    fn wipe(&self) -> BoxFuture<'_, Result<(), CredentialError>> {
        Box::pin(self.delete_matching(None))
    }
}

/// Which backend an [`AutoStore`] settled on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialBackend {
    /// The desktop Secret Service.
    SecretService,
    /// The `0600` file fallback.
    File,
}

/// Where the pairing is kept, for Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialStatus {
    /// The backend in use.
    pub backend: CredentialBackend,
    /// Why the file is used instead of the keyring; never contains a stored value.
    pub fallback_reason: Option<String>,
}

/// Connects to the keyring backend; tests swap in an in-memory one.
pub(crate) type KeyringConnector = Arc<
    dyn Fn() -> BoxFuture<'static, Result<Arc<dyn CredentialStore>, CredentialError>> + Send + Sync,
>;

enum Chosen {
    Keyring(Arc<dyn CredentialStore>),
    File { store: FileStore, reason: String },
}

impl Chosen {
    fn store(&self) -> &dyn CredentialStore {
        match self {
            Chosen::Keyring(store) => store.as_ref(),
            Chosen::File { store, .. } => store,
        }
    }
}

/// Secret Service when one answers, otherwise the file store; decided on first use.
///
/// Linux additions: when the keyring answers but holds no pairing while the `0600` file
/// does (a run that fell back earlier), the pairing moves into the keyring and the file copy
/// is deleted. When the file is used instead, [`fallback_reason`](Self::fallback_reason)
/// says why, for Settings, and the reason is logged.
pub struct AutoStore {
    service: String,
    file: FileStore,
    connect_keyring: KeyringConnector,
    chosen: OnceCell<Chosen>,
}

impl fmt::Debug for AutoStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutoStore")
            .field("service", &self.service)
            .field("backend", &self.backend())
            .finish()
    }
}

impl AutoStore {
    /// A store for `service` whose fallback file lives at `file_path`.
    pub fn new(service: &str, file_path: impl Into<PathBuf>) -> Self {
        let owned = service.to_owned();
        let connect: KeyringConnector = Arc::new(move || {
            let service = owned.clone();
            Box::pin(async move {
                let store = SecretServiceStore::connect(&service).await?;
                Ok(Arc::new(store) as Arc<dyn CredentialStore>)
            })
        });
        Self::with_keyring(service, file_path, connect)
    }

    pub(crate) fn with_keyring(
        service: &str,
        file_path: impl Into<PathBuf>,
        connect_keyring: KeyringConnector,
    ) -> Self {
        Self {
            service: service.to_owned(),
            file: FileStore::new(file_path),
            connect_keyring,
            chosen: OnceCell::new(),
        }
    }

    /// The app's store: [`CREDENTIAL_SERVICE`] with the default fallback path.
    ///
    /// # Errors
    ///
    /// Fails when neither `XDG_STATE_HOME` nor `HOME` is set.
    pub fn for_app() -> Result<Self, CredentialError> {
        let path = FileStore::default_path()
            .ok_or_else(|| CredentialError("neither XDG_STATE_HOME nor HOME is set".into()))?;
        Ok(Self::new(CREDENTIAL_SERVICE, path))
    }

    /// The backend in use, once one has been chosen.
    pub fn backend(&self) -> Option<CredentialBackend> {
        self.chosen.get().map(|chosen| match chosen {
            Chosen::Keyring(_) => CredentialBackend::SecretService,
            Chosen::File { .. } => CredentialBackend::File,
        })
    }

    /// Why the file store is in use instead of the keyring, once chosen. Never contains a
    /// stored value.
    pub fn fallback_reason(&self) -> Option<&str> {
        match self.chosen.get() {
            Some(Chosen::File { reason, .. }) => Some(reason),
            _ => None,
        }
    }

    /// The backend and fallback reason, once a backend has been chosen.
    pub fn status(&self) -> Option<CredentialStatus> {
        Some(CredentialStatus {
            backend: self.backend()?,
            fallback_reason: self.fallback_reason().map(str::to_owned),
        })
    }

    /// Chooses the backend if needed and returns it.
    pub async fn resolve_backend(&self) -> CredentialBackend {
        match self.chosen().await {
            Chosen::Keyring(_) => CredentialBackend::SecretService,
            Chosen::File { .. } => CredentialBackend::File,
        }
    }

    async fn chosen(&self) -> &Chosen {
        self.chosen.get_or_init(|| self.choose()).await
    }

    async fn choose(&self) -> Chosen {
        let fall_back = |reason: String| {
            log::warn!("credentials: using the 0600 file: {reason}");
            Chosen::File {
                store: self.file.clone(),
                reason,
            }
        };
        let keyring = match (self.connect_keyring)().await {
            Ok(keyring) => keyring,
            Err(error) => return fall_back(format!("the keyring is unavailable ({error})")),
        };
        match migrate_file_pairing(keyring.as_ref(), &self.file).await {
            Ok(()) => Chosen::Keyring(keyring),
            Err(error) => fall_back(format!(
                "the saved pairing could not move into the keyring ({error})"
            )),
        }
    }
}

/// Moves a pairing from the file into a keyring that holds none, then deletes the file copy.
async fn migrate_file_pairing(
    keyring: &dyn CredentialStore,
    file: &FileStore,
) -> Result<(), CredentialError> {
    if keyring.get(KEY_BEARER).await?.is_some() {
        return Ok(());
    }
    // A file that cannot be read holds nothing to move; the keyring is still usable.
    let Ok(Some(bearer)) = file.get(KEY_BEARER).await else {
        return Ok(());
    };
    for key in [KEY_DEVICE_ID, KEY_RELAY_HOST] {
        if let Some(value) = file.get(key).await? {
            keyring.set(key, &value).await?;
        }
    }
    keyring.set(KEY_BEARER, &bearer).await?;
    file.wipe().await?;
    log::info!("credentials: moved the saved pairing from the file into the keyring");
    Ok(())
}

impl CredentialStore for AutoStore {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>, CredentialError>> {
        Box::pin(async move { self.chosen().await.store().get(key).await })
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), CredentialError>> {
        Box::pin(async move { self.chosen().await.store().set(key, value).await })
    }

    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CredentialError>> {
        Box::pin(async move { self.chosen().await.store().delete(key).await })
    }

    fn wipe(&self) -> BoxFuture<'_, Result<(), CredentialError>> {
        Box::pin(async move { self.chosen().await.store().wipe().await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path() -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "cmux-client-test-{}",
                uuid::Uuid::new_v4().simple()
            ))
            .join(CREDENTIAL_SERVICE)
            .join("credentials.json")
    }

    async fn round_trip(store: &dyn CredentialStore) {
        // KeychainTests.testRoundTripAndDelete
        store.set("bearer", "abc").await.unwrap();
        assert_eq!(store.get("bearer").await.unwrap().as_deref(), Some("abc"));
        store.set("bearer", "def").await.unwrap();
        assert_eq!(store.get("bearer").await.unwrap().as_deref(), Some("def"));
        store.delete("bearer").await.unwrap();
        assert_eq!(store.get("bearer").await.unwrap(), None);
        store.delete("bearer").await.unwrap();
        store.set("device_id", "d1").await.unwrap();
        store.set("relay_host", "my-mac.tail.ts.net").await.unwrap();
        store.wipe().await.unwrap();
        assert_eq!(store.get("device_id").await.unwrap(), None);
        assert_eq!(store.get("relay_host").await.unwrap(), None);
    }

    #[tokio::test]
    async fn memory_store_round_trips() {
        round_trip(&MemoryStore::new()).await;
    }

    #[tokio::test]
    async fn file_store_round_trips_with_private_modes() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path();
        let store = FileStore::new(&path);
        round_trip(&store).await;
        store.set("bearer", "abc").await.unwrap();
        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file_mode, 0o600);
        assert_eq!(dir_mode, 0o700);
        // A fresh handle reads what the first one wrote.
        assert_eq!(
            FileStore::new(&path)
                .get("bearer")
                .await
                .unwrap()
                .as_deref(),
            Some("abc")
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[tokio::test]
    async fn file_store_reports_corrupt_files_without_their_contents() {
        let path = temp_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "secret-token-not-json").unwrap();
        let error = FileStore::new(&path).get("bearer").await.unwrap_err();
        assert!(!error.to_string().contains("secret-token"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    fn keyring(store: &MemoryStore) -> KeyringConnector {
        let store = store.clone();
        Arc::new(move || {
            let store: Arc<dyn CredentialStore> = Arc::new(store.clone());
            Box::pin(async move { Ok(store) })
        })
    }

    async fn seed_file(path: &Path) -> FileStore {
        let file = FileStore::new(path);
        file.set(KEY_DEVICE_ID, "d1").await.unwrap();
        file.set(KEY_BEARER, "tok-1").await.unwrap();
        file.set(KEY_RELAY_HOST, "my-mac.tail.ts.net")
            .await
            .unwrap();
        file
    }

    #[tokio::test]
    async fn a_pairing_left_in_the_file_moves_into_an_empty_keyring() {
        let path = temp_path();
        let file = seed_file(&path).await;
        let keys = MemoryStore::new();
        let store = AutoStore::with_keyring(CREDENTIAL_SERVICE, &path, keyring(&keys));

        assert_eq!(
            store.get(KEY_BEARER).await.unwrap().as_deref(),
            Some("tok-1")
        );

        assert_eq!(store.backend(), Some(CredentialBackend::SecretService));
        assert_eq!(store.fallback_reason(), None);
        assert_eq!(
            store.status(),
            Some(CredentialStatus {
                backend: CredentialBackend::SecretService,
                fallback_reason: None,
            })
        );
        assert_eq!(
            keys.get(KEY_DEVICE_ID).await.unwrap().as_deref(),
            Some("d1")
        );
        assert_eq!(
            keys.get(KEY_RELAY_HOST).await.unwrap().as_deref(),
            Some("my-mac.tail.ts.net")
        );
        assert_eq!(
            file.get(KEY_BEARER).await.unwrap(),
            None,
            "no plaintext copy is left"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[tokio::test]
    async fn a_keyring_pairing_wins_over_the_file() {
        let path = temp_path();
        let file = seed_file(&path).await;
        let keys = MemoryStore::new();
        keys.set(KEY_BEARER, "tok-keyring").await.unwrap();
        let store = AutoStore::with_keyring(CREDENTIAL_SERVICE, &path, keyring(&keys));

        assert_eq!(
            store.get(KEY_BEARER).await.unwrap().as_deref(),
            Some("tok-keyring")
        );
        assert_eq!(
            file.get(KEY_BEARER).await.unwrap().as_deref(),
            Some("tok-1")
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[tokio::test]
    async fn an_unavailable_keyring_falls_back_to_the_file_and_says_why() {
        let path = temp_path();
        seed_file(&path).await;
        let refuse: KeyringConnector = Arc::new(|| {
            Box::pin(async { Err(CredentialError("secret service connect: timed out".into())) })
        });
        let store = AutoStore::with_keyring(CREDENTIAL_SERVICE, &path, refuse);

        assert_eq!(
            store.get(KEY_BEARER).await.unwrap().as_deref(),
            Some("tok-1")
        );

        assert_eq!(store.backend(), Some(CredentialBackend::File));
        let reason = store.fallback_reason().unwrap();
        assert!(reason.contains("timed out"), "{reason}");
        assert!(!reason.contains("tok-1"));
        assert_eq!(
            store.status(),
            Some(CredentialStatus {
                backend: CredentialBackend::File,
                fallback_reason: Some(reason.to_owned()),
            })
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[tokio::test]
    #[ignore = "needs a desktop Secret Service; run with --ignored on a desktop session"]
    async fn secret_service_round_trips() {
        let service = format!("cmux-remote-test-{}", uuid::Uuid::new_v4().simple());
        let store = SecretServiceStore::connect(&service).await.unwrap();
        round_trip(&store).await;
    }
}
