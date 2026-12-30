//! Local filesystem paths and crash-safe atomic JSON persistence.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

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
    /// Resolves `%LOCALAPPDATA%\WinFlow` (or a local fallback if `LOCALAPPDATA` is unset).
    pub fn resolve_default() -> Self {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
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

    /// Ensures the application data and model directories exist on disk.
    pub fn ensure_dirs(&self) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.models_dir)?;
        Ok(())
    }
}

/// Atomically writes `bytes` to `path` via a sibling temporary file + flush + rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp_name = match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => format!(".{name}.tmp"),
        None => ".winflow.tmp".to_owned(),
    };
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = File::create(&tmp_path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    fs::rename(&tmp_path, path)?;
    Ok(())
}

/// Loads a JSON file if present, returning `T::default()` if the file does not exist.
pub fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(err) => Err(err),
    }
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

        let _ = fs::remove_dir_all(&dir);
    }
}
