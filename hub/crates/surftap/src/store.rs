use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use surftap_protocol::{hub_id, instance_id};

use crate::tokens::{TokenAccess, TokenTargets};

const HUB_KEY_FILE: &str = "hub.key";
const ADMIN_KEY_FILE: &str = "admin.key";
const STATE_FILE: &str = "state.json";
const STATE_TMP_FILE: &str = "state.json.tmp";
const TOKENS_FILE: &str = "tokens.json";
const TOKENS_TMP_FILE: &str = "tokens.json.tmp";
const LOCK_FILE: &str = "hub.lock";
/// The admin API's socket, in the data dir so only its owner can reach it.
pub const ADMIN_SOCKET_FILE: &str = "admin.sock";
const ADMIN_SOCKET_TMP_FILE: &str = "admin.sock.new";

/// `SURFTAP_DATA_DIR` (via the CLI), else `$XDG_DATA_HOME/surftap`, else
/// `~/.local/share/surftap`.
pub fn default_data_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("surftap"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".local/share/surftap"))
}

pub struct HubIdentity {
    pub key: SigningKey,
    pub hub_id: String,
}

/// Creates the data dir (0700) if needed and returns its resolved path. The
/// configured path may be a symlink the operator chose; the resolved
/// directory must be owned by this user and not writable by others.
pub fn resolve_data_dir(data_dir: &Path) -> io::Result<PathBuf> {
    create_private_dir(data_dir)?;
    let resolved = fs::canonicalize(data_dir)?;
    check_private(&resolved, &fs::metadata(&resolved)?, 0o022)?;
    Ok(resolved)
}

/// Resolves an existing data dir without creating it, for CLI commands that
/// talk to a running hub. Applies the same ownership and mode checks.
pub fn open_data_dir(data_dir: &Path) -> io::Result<PathBuf> {
    let resolved = fs::canonicalize(data_dir)?;
    check_private(&resolved, &fs::metadata(&resolved)?, 0o022)?;
    Ok(resolved)
}

/// Binds the admin API socket in the resolved `data_dir`, owner-only,
/// replacing one a stopped hub left behind. The caller holds the data dir
/// lock or its own private data dir, so no live hub's socket is replaced.
/// Returns the listener and the socket file's device and inode, for
/// `remove_admin_socket`.
#[cfg(unix)]
pub(crate) fn bind_admin_socket(
    data_dir: &Path,
) -> io::Result<(tokio::net::UnixListener, (u64, u64))> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let path = data_dir.join(ADMIN_SOCKET_FILE);
    // Bound and made owner-only under another name, then renamed into
    // place, so the CLI never finds it with the umask's mode.
    let fresh = data_dir.join(ADMIN_SOCKET_TMP_FILE);
    clear_stale_socket(&path)?;
    clear_stale_socket(&fresh)?;
    if fs::symlink_metadata(&fresh).is_ok() {
        fs::remove_file(&fresh)?;
    }
    let listener = tokio::net::UnixListener::bind(&fresh).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "cannot create the admin socket {} (a shorter data dir path may help): {err}",
                fresh.display()
            ),
        )
    })?;
    fs::set_permissions(&fresh, fs::Permissions::from_mode(0o600))?;
    fs::rename(&fresh, &path)?;
    let metadata = fs::symlink_metadata(&path)?;
    Ok((listener, (metadata.dev(), metadata.ino())))
}

/// Fails if something other than a socket is at `path`; a socket there is
/// one a stopped hub left behind.
#[cfg(unix)]
fn clear_stale_socket(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a socket", path.display()),
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Removes the admin socket `bind_admin_socket` made, and nothing that has
/// replaced it since.
#[cfg(unix)]
pub(crate) fn remove_admin_socket(data_dir: &Path, bound: (u64, u64)) {
    use std::os::unix::fs::MetadataExt;
    let path = data_dir.join(ADMIN_SOCKET_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|m| (m.dev(), m.ino()) == bound) {
        let _ = fs::remove_file(path);
    }
}

/// The admin API socket in an opened data dir, checked to be a socket
/// only this user can use, so the admin key goes to no one else.
#[cfg(unix)]
pub(crate) fn admin_socket(data_dir: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let path = data_dir.join(ADMIN_SOCKET_FILE);
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.file_type().is_socket() {
        return Err(permission_denied(format!(
            "{} is not a socket",
            path.display()
        )));
    }
    check_private(&path, &metadata, 0o077)?;
    Ok(path)
}

/// Held for as long as a hub serves from a data dir.
pub struct DataDirLock {
    _file: fs::File,
}

/// Creates the data dir if needed and takes an exclusive lock on it, so a
/// second hub cannot load the same state and overwrite this one's saves
/// (which could, for example, bring back a revoked token).
pub fn lock_data_dir(data_dir: &Path) -> io::Result<DataDirLock> {
    let resolved = resolve_data_dir(data_dir)?;
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(resolved.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(DataDirLock { _file: file }),
        Err(fs::TryLockError::WouldBlock) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("another hub is already serving from {}", resolved.display()),
        )),
        Err(fs::TryLockError::Error(err)) => Err(err),
    }
}

/// Loads the hub key from a resolved data dir, creating a new key (0600) on
/// first start. A key other users could read is rejected rather than trusted.
pub fn load_or_create_identity(data_dir: &Path) -> io::Result<HubIdentity> {
    let seed = load_or_create_key(&data_dir.join(HUB_KEY_FILE))?;
    let key = SigningKey::from_bytes(&seed);
    let hub_id = hub_id(&key.verifying_key().to_bytes());
    Ok(HubIdentity { key, hub_id })
}

/// The local admin key the CLI presents to the admin API, created on first
/// start with the same rules as the hub key.
pub fn load_or_create_admin_key(data_dir: &Path) -> io::Result<[u8; 32]> {
    load_or_create_key(&data_dir.join(ADMIN_KEY_FILE))
}

/// Reads the admin key without creating it.
pub fn read_admin_key(data_dir: &Path) -> io::Result<[u8; 32]> {
    read_key(&data_dir.join(ADMIN_KEY_FILE))
}

fn load_or_create_key(path: &Path) -> io::Result<[u8; 32]> {
    match read_key(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).map_err(io::Error::other)?;
            write_private_file(path, &key)?;
            Ok(key)
        }
        result => result,
    }
}

fn read_key(path: &Path) -> io::Result<[u8; 32]> {
    read_private(path, 0o077)?
        .try_into()
        .map_err(|_| invalid_data(format!("{} must be exactly 32 bytes", path.display())))
}

/// A browser extension that completed pairing.
#[derive(Debug, Clone)]
pub struct PairedExtension {
    pub instance_id: String,
    pub public_key: VerifyingKey,
    pub machine: String,
    pub browser: String,
    pub profile: String,
    pub display_name: String,
    pub aliases: Vec<String>,
}

impl PairedExtension {
    pub fn slug(&self) -> String {
        format!("{}/{}/{}", self.machine, self.browser, self.profile)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StateFile {
    #[serde(default)]
    extensions: Vec<ExtensionRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExtensionRecord {
    instance_id: String,
    public_key: String,
    machine: String,
    browser: String,
    profile: String,
    display_name: String,
    #[serde(default)]
    aliases: Vec<String>,
}

/// Reads paired extensions from `state.json`; a missing file means none are
/// paired. Every record's `instanceId` must derive from its public key.
pub fn load_paired_extensions(data_dir: &Path) -> io::Result<HashMap<String, PairedExtension>> {
    let path = data_dir.join(STATE_FILE);
    let raw = match read_private(&path, 0o022) {
        Ok(raw) => String::from_utf8(raw)
            .map_err(|_| invalid_data(format!("{}: not UTF-8", path.display())))?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(err) => return Err(err),
    };
    let state: StateFile = serde_json::from_str(&raw)
        .map_err(|err| invalid_data(format!("{}: {err}", path.display())))?;

    let mut extensions = HashMap::new();
    let mut slugs = HashSet::new();
    for record in state.extensions {
        let public_key = decode_public_key(&record.public_key).ok_or_else(|| {
            invalid_data(format!(
                "{}: invalid public key for {}",
                path.display(),
                record.instance_id
            ))
        })?;
        if instance_id(&public_key.to_bytes()) != record.instance_id {
            return Err(invalid_data(format!(
                "{}: instanceId {} does not match its public key",
                path.display(),
                record.instance_id
            )));
        }
        let extension = PairedExtension {
            instance_id: record.instance_id,
            public_key,
            machine: record.machine,
            browser: record.browser,
            profile: record.profile,
            display_name: record.display_name,
            aliases: record.aliases,
        };
        if !slugs.insert(extension.slug()) {
            return Err(invalid_data(format!(
                "{}: duplicate target {}",
                path.display(),
                extension.slug()
            )));
        }
        if extensions
            .insert(extension.instance_id.clone(), extension)
            .is_some()
        {
            return Err(invalid_data(format!(
                "{}: duplicate instanceId",
                path.display()
            )));
        }
    }
    Ok(extensions)
}

/// Replaces `state.json` atomically.
pub fn save_paired_extensions(
    data_dir: &Path,
    extensions: &HashMap<String, PairedExtension>,
) -> io::Result<()> {
    let mut records: Vec<ExtensionRecord> = extensions
        .values()
        .map(|e| ExtensionRecord {
            instance_id: e.instance_id.clone(),
            public_key: BASE64URL_NOPAD.encode(e.public_key.as_bytes()),
            machine: e.machine.clone(),
            browser: e.browser.clone(),
            profile: e.profile.clone(),
            display_name: e.display_name.clone(),
            aliases: e.aliases.clone(),
        })
        .collect();
    records.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    let mut json = serde_json::to_vec_pretty(&StateFile {
        extensions: records,
    })
    .expect("state always serializes");
    json.push(b'\n');
    replace_file(data_dir, STATE_FILE, STATE_TMP_FILE, &json)
}

/// An MCP token as stored: only the SHA-256 of the secret is kept.
#[derive(Debug, Clone)]
pub struct StoredToken {
    pub name: String,
    pub hash: [u8; 32],
    /// Unix seconds.
    pub created_at: u64,
    /// Unix seconds.
    pub last_used_at: Option<u64>,
    pub access: TokenAccess,
    pub targets: TokenTargets,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TokensFile {
    #[serde(default)]
    tokens: Vec<TokenRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TokenRecord {
    name: String,
    hash: String,
    created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_used_at: Option<u64>,
    #[serde(default = "TokenAccess::full")]
    access: TokenAccess,
    #[serde(default, skip_serializing_if = "TokenTargets::is_all")]
    targets: TokenTargets,
}

/// Reads MCP tokens from `tokens.json`; a missing file means none exist.
pub fn load_tokens(data_dir: &Path) -> io::Result<Vec<StoredToken>> {
    let path = data_dir.join(TOKENS_FILE);
    let raw = match read_private(&path, 0o077) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let file: TokensFile = serde_json::from_slice(&raw)
        .map_err(|err| invalid_data(format!("{}: {err}", path.display())))?;
    let mut names = HashSet::new();
    file.tokens
        .into_iter()
        .map(|record| {
            let hash: [u8; 32] = BASE64URL_NOPAD
                .decode(record.hash.as_bytes())
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| {
                    invalid_data(format!(
                        "{}: invalid hash for {}",
                        path.display(),
                        record.name
                    ))
                })?;
            if !names.insert(record.name.clone()) {
                return Err(invalid_data(format!(
                    "{}: duplicate token {}",
                    path.display(),
                    record.name
                )));
            }
            Ok(StoredToken {
                name: record.name,
                hash,
                created_at: record.created_at,
                last_used_at: record.last_used_at,
                access: record.access,
                targets: record.targets,
            })
        })
        .collect()
}

/// Replaces `tokens.json` atomically, sorted by name.
pub fn save_tokens(data_dir: &Path, tokens: &[StoredToken]) -> io::Result<()> {
    let mut records: Vec<TokenRecord> = tokens
        .iter()
        .map(|t| TokenRecord {
            name: t.name.clone(),
            hash: BASE64URL_NOPAD.encode(&t.hash),
            created_at: t.created_at,
            last_used_at: t.last_used_at,
            access: t.access.clone(),
            targets: t.targets.clone(),
        })
        .collect();
    records.sort_by(|a, b| a.name.cmp(&b.name));
    let mut json = serde_json::to_vec_pretty(&TokensFile { tokens: records })
        .expect("tokens always serialize");
    json.push(b'\n');
    replace_file(data_dir, TOKENS_FILE, TOKENS_TMP_FILE, &json)
}

/// Replaces `name` atomically: writes a 0600 temp file, syncs it, and
/// renames it over the old file, so a crash leaves either version intact.
fn replace_file(data_dir: &Path, name: &str, tmp_name: &str, contents: &[u8]) -> io::Result<()> {
    let tmp = data_dir.join(tmp_name);
    match fs::remove_file(&tmp) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    write_private_file(&tmp, contents)?;
    fs::rename(&tmp, data_dir.join(name))?;
    // The new state is installed once the rename succeeds, so callers must
    // treat it as saved; a failed directory sync only weakens durability.
    #[cfg(unix)]
    if let Err(err) = fs::File::open(data_dir).and_then(|dir| dir.sync_all()) {
        tracing::warn!(%err, "state saved but the data dir could not be synced");
    }
    Ok(())
}

fn decode_public_key(text: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = BASE64URL_NOPAD
        .decode(text.as_bytes())
        .ok()?
        .try_into()
        .ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

fn invalid_data(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Reads a file that must be a regular file owned by this user with none of
/// the `forbidden` mode bits. It is opened without following symlinks and
/// checked through the open descriptor, so the checked file is the one read.
pub(crate) fn read_private(path: &Path, forbidden: u32) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK so a FIFO cannot block startup before the type check.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return permission_denied(format!("{} must not be a symlink", path.display()));
        }
        err
    })?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(permission_denied(format!(
            "{} must be a regular file",
            path.display()
        )));
    }
    check_private(path, &metadata, forbidden)?;
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)?;
    Ok(contents)
}

#[cfg(unix)]
fn check_private(path: &Path, metadata: &fs::Metadata, forbidden: u32) -> io::Result<()> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    check_mode_and_owner(path, metadata, forbidden, unsafe { libc::geteuid() })
}

#[cfg(not(unix))]
fn check_private(_path: &Path, _metadata: &fs::Metadata, _forbidden: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn check_mode_and_owner(
    path: &Path,
    metadata: &fs::Metadata,
    forbidden: u32,
    euid: u32,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if metadata.uid() != euid {
        return Err(permission_denied(format!(
            "{} must be owned by the user running the hub",
            path.display()
        )));
    }
    if metadata.mode() & forbidden != 0 {
        return Err(permission_denied(format!(
            "{} is accessible to other users; run chmod go-rwx on it",
            path.display()
        )));
    }
    Ok(())
}

/// Whether `path` exists as a real directory (not a symlink) owned by this
/// user and closed to others; an error if it exists but is not.
pub(crate) fn check_private_dir(path: &Path) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        metadata => metadata?,
    };
    if !metadata.is_dir() {
        return Err(permission_denied(format!(
            "{} must be a directory, not a file or symlink",
            path.display()
        )));
    }
    check_private(path, &metadata, 0o077)?;
    Ok(true)
}

/// Creates `path` as a private directory unless it is one already.
pub(crate) fn ensure_private_dir(path: &Path) -> io::Result<()> {
    if !check_private_dir(path)? {
        create_private_dir(path)?;
        check_private_dir(path)?;
    }
    Ok(())
}

/// Makes renames and new entries in directory `path` durable.
pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn permission_denied(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

#[cfg(unix)]
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

#[cfg(not(unix))]
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

/// `create_new` so a concurrent first start cannot silently replace a key.
pub(crate) fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn rejects_a_fifo_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: c_path is a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let err = read_private(&path, 0o022).expect_err("FIFO must be rejected");
        assert!(err.to_string().contains("regular file"), "{err}");
    }

    #[test]
    fn rejects_paths_owned_by_another_user() {
        let dir = tempfile::tempdir().unwrap();
        let metadata = fs::metadata(dir.path()).unwrap();
        let err = check_mode_and_owner(dir.path(), &metadata, 0, metadata.uid() + 1)
            .expect_err("foreign owner must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(err.to_string().contains("owned by"), "{err}");
        check_mode_and_owner(dir.path(), &metadata, 0, metadata.uid()).unwrap();
    }
}
