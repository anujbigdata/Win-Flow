//! Local filesystem paths and crash-safe, bounded, symlink-resistant atomic JSON persistence.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Hard upper bound for any local Win-Flow JSON configuration, history, or dictionary file (16 MiB).
pub const MAX_JSON_FILE_BYTES: u64 = 16 * 1024 * 1024;

static TMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Standard directories and files used by Win-Flow on Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppPaths {
    pub root: PathBuf,
    pub models_dir: PathBuf,
    pub config_file: PathBuf,
    pub history_file: PathBuf,
    pub dictionary_file: PathBuf,
}

impl AppPaths {
    /// Resolves `%LOCALAPPDATA%\WinFlow`, falling back to `%USERPROFILE%\AppData\Local\WinFlow`
    /// or the OS temp directory (never an attacker-controlled current working directory).
    pub fn resolve_default() -> Self {
        let base = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|v| !v.is_empty())
                    .map(|p| PathBuf::from(p).join("AppData").join("Local"))
            })
            .unwrap_or_else(|| std::env::temp_dir().join("WinFlowFallback"));
        Self::from_base_dir(base.join("WinFlow"))
    }

    /// Builds paths rooted at a custom directory (useful in tests and portable mode).
    pub fn from_base_dir(root: PathBuf) -> Self {
        Self {
            models_dir: root.join("models"),
            config_file: root.join("config.json"),
            history_file: root.join("history.json"),
            dictionary_file: root.join("dictionary.json"),
            root,
        }
    }

    /// Ensures the application data and model directories exist on disk as real directories.
    pub fn ensure_dirs(&self) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        ensure_not_reparse_or_symlink(&self.root)?;
        fs::create_dir_all(&self.models_dir)?;
        ensure_not_reparse_or_symlink(&self.models_dir)?;
        Ok(())
    }
}

fn ensure_not_reparse_or_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || is_windows_reparse(&meta) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("refusing symlink or reparse point at `{}`", path.display()),
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(windows)]
fn is_windows_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_windows_reparse(_meta: &fs::Metadata) -> bool {
    false
}

/// Atomically writes `bytes` to `path` via an exclusively created temporary sibling + sync + rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
        ensure_not_reparse_or_symlink(parent)?;
    }
    ensure_not_reparse_or_symlink(path)?;

    let pid = std::process::id();
    let seq = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp_name = match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => format!(".{name}.{pid}.{seq}.tmp"),
        None => format!(".winflow.{pid}.{seq}.tmp"),
    };
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;

    let write_res = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// Loads a JSON file if present (rejecting symlinks and files > 16 MiB), or returns `T::default()`.
pub fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(err) => return Err(err),
    };
    if meta.file_type().is_symlink() || is_windows_reparse(&meta) || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing non-regular or symlinked file `{}`", path.display()),
        ));
    }
    if meta.len() > MAX_JSON_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("JSON file `{}` exceeds {} byte limit", path.display(), MAX_JSON_FILE_BYTES),
        ));
    }

    let file = File::open(path)?;
    let mut bounded = file.take(MAX_JSON_FILE_BYTES + 1);
    let mut raw = String::new();
    bounded.read_to_string(&mut raw)?;
    if (raw.len() as u64) > MAX_JSON_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("JSON file `{}` exceeds {} byte limit", path.display(), MAX_JSON_FILE_BYTES),
        ));
    }
    serde_json::from_str(&raw).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

/// Serializes `value` as pretty JSON and writes it atomically to `path`.
pub fn save_json_pretty<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let json = serde_json::to_string_pretty(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write_atomic(path, json.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("winflow_core_{tag}_{nanos}"))
    }

    #[test]
    fn atomic_write_and_json_round_trip() {
        let dir = temp_test_dir("storage");
        let paths = AppPaths::from_base_dir(dir.clone());
        paths.ensure_dirs().expect("create dirs");

        let payload = vec!["alpha".to_owned(), "beta".to_owned()];
        save_json_pretty(&paths.config_file, &payload).expect("save json");
        let loaded: Vec<String> = load_json_or_default(&paths.config_file).expect("load json");
        assert_eq!(loaded, payload);

        let missing: Vec<String> =
            load_json_or_default(&dir.join("missing.json")).expect("missing defaults");
        assert!(missing.is_empty());

        // Reject files larger than MAX_JSON_FILE_BYTES cleanly without OOM.
        let huge_path = dir.join("huge.json");
        let huge_file = File::create(&huge_path).expect("create huge");
        huge_file
            .set_len(MAX_JSON_FILE_BYTES + 128)
            .expect("set len");
        drop(huge_file);
        let err = load_json_or_default::<Vec<String>>(&huge_path).expect_err("reject oversized");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let _ = fs::remove_dir_all(&dir);
    }
}
