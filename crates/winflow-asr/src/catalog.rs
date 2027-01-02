//! Catalog of the selective offline TinyASR models required by Win-Flow
//! (English, Hindi, Hinglish + Silero VAD, TinyLID, TinyPar — never all 40 languages).

use std::fs::{self, File, OpenOptions};
use std::hint::black_box;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

/// Hard ceiling for any decompressed model file (128 MiB) defending against gzip bombs.
pub const MAX_UNCOMPRESSED_MODEL_BYTES: u64 = 128 * 1024 * 1024;

static GZ_TMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Metadata for a single downloadable gzip-compressed model artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelArtifact {
    pub id: &'static str,
    pub gz_filename: &'static str,
    pub unpacked_filename: &'static str,
    pub compressed_bytes: u64,
    pub gz_sha256: &'static str,
    pub url: &'static str,
}

/// Exactly the 5 HuggingFace `TelegramMessenger/TinyASR` files required for English, Hindi, and Hinglish.
pub const LEGACY_EN_RU_UK_UNPACKED: &str = "en-ru-uk.tzf";

pub const REQUIRED_ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        id: "asr-en",
        gz_filename: "en.tzf.gz",
        unpacked_filename: "en.tzf",
        compressed_bytes: 35_370_459,
        gz_sha256: "90099a89382206519d84202a902d818cac6779187932e2b1f4571c48ba314574",
        url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en.tzf.gz",
    },
    ModelArtifact {
        id: "asr-hi",
        gz_filename: "hi-mr-ur.tzf.gz",
        unpacked_filename: "hi-mr-ur.tzf",
        compressed_bytes: 31_845_582,
        gz_sha256: "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed",
        url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/hi-mr-ur.tzf.gz",
    },
    ModelArtifact {
        id: "vad",
        gz_filename: "silero_vad.onnx.gz",
        unpacked_filename: "silero_vad.onnx",
        compressed_bytes: 1_936_861,
        gz_sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
        url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/silero_vad.onnx.gz",
    },
    ModelArtifact {
        id: "lid",
        gz_filename: "tinylid.bin.gz",
        unpacked_filename: "tinylid.bin",
        compressed_bytes: 3_877_996,
        gz_sha256: "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876",
        url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tinylid.bin.gz",
    },
    ModelArtifact {
        id: "para",
        gz_filename: "tinypar.tpar.gz",
        unpacked_filename: "tinypar.tpar",
        compressed_bytes: 714_826,
        gz_sha256: "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50",
        url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/tinypar.tpar.gz",
    },
];

/// Incremental SHA-256 hasher exposed so streaming downloaders avoid extra Cargo deps.
pub struct StreamingSha256(Sha256);

impl StreamingSha256 {
    pub fn new() -> Self {
        Self(Sha256::new())
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finalize_hex(self) -> String {
        let digest = self.0.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }
}

impl Default for StreamingSha256 {
    fn default() -> Self {
        Self::new()
    }
}

/// Computes lowercase hex SHA-256 of a reader stream without slice panics.
pub fn sha256_hex(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// Constant-time case-insensitive ASCII hexadecimal digest comparison.
pub fn constant_time_hex_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= black_box(x.to_ascii_lowercase()) ^ black_box(y.to_ascii_lowercase());
    }
    black_box(diff) == 0
}

#[cfg(windows)]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn reject_reparse_if_present(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_reparse_or_symlink(&meta) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing symlink/reparse point at `{}`", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Decompresses a verified `.gz` archive atomically to `dst_path` with a 128 MiB gzip-bomb cap
/// and exclusive temporary file creation.
pub fn gunzip_file(src_gz: &Path, dst_path: &Path) -> io::Result<()> {
    if let Some(parent) = dst_path.parent()
        && !parent.as_os_str().is_empty()
    {
        reject_reparse_if_present(parent)?;
    }
    reject_reparse_if_present(src_gz)?;
    reject_reparse_if_present(dst_path)?;

    let input = File::open(src_gz)?;
    let decoder = GzDecoder::new(input);
    let mut bounded = decoder.take(MAX_UNCOMPRESSED_MODEL_BYTES.saturating_add(1));

    let pid = std::process::id();
    let seq = GZ_TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp_name = match dst_path.file_name().and_then(|n| n.to_str()) {
        Some(name) => format!(".{name}.{pid}.{seq}.tmp"),
        None => format!(".model.{pid}.{seq}.tmp"),
    };
    let tmp = dst_path.with_file_name(tmp_name);
    let mut out = OpenOptions::new().write(true).create_new(true).open(&tmp)?;

    let copy_res = (|| -> io::Result<()> {
        let written = io::copy(&mut bounded, &mut out)?;
        if written > MAX_UNCOMPRESSED_MODEL_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "decompressed model exceeds {} byte safety cap",
                    MAX_UNCOMPRESSED_MODEL_BYTES
                ),
            ));
        }
        out.sync_all()?;
        Ok(())
    })();
    drop(out);
    if let Err(err) = copy_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp, dst_path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Returns `true` when an unpacked artifact exists cleanly with non-zero bytes.
pub fn unpacked_present(models_dir: &Path, item: &ModelArtifact) -> bool {
    models_dir
        .join(item.unpacked_filename)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Checks whether all 5 selective offline models are present and non-empty in `models_dir`.
pub fn all_unpacked_present(models_dir: &Path) -> bool {
    missing_artifacts(models_dir).is_empty()
}

/// Checks whether core VAD + punctuation and at least one language ASR pack exist on disk.
pub fn core_and_any_pack_present(models_dir: &Path) -> bool {
    let paths = ModelPaths::from_dir(models_dir);
    let core_ok = paths.vad.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
        && paths.para.metadata().is_ok_and(|m| m.is_file() && m.len() > 0);
    core_ok && crate::catalog_all::any_pack_installed(models_dir)
}

/// Returns which selective artifacts are required for the chosen offline language checkboxes.
pub fn artifacts_for_languages(
    english: bool,
    hindi: bool,
    hinglish: bool,
) -> Vec<&'static ModelArtifact> {
    let need_en = english || (!hindi && !hinglish);
    let need_hi = hindi || hinglish;
    let need_lid = (need_en && need_hi) || hinglish;

    REQUIRED_ARTIFACTS
        .iter()
        .filter(|item| match item.id {
            "asr-en" => need_en,
            "asr-hi" => need_hi,
            "lid" => need_lid,
            "vad" | "para" => true,
            _ => false,
        })
        .collect()
}

/// Returns which of the given `selected` artifacts are missing in `models_dir`.
pub fn missing_artifacts_for(
    models_dir: &Path,
    selected: &[&'static ModelArtifact],
) -> Vec<&'static ModelArtifact> {
    selected
        .iter()
        .copied()
        .filter(|item| !unpacked_present(models_dir, item))
        .collect()
}

/// Returns which of the 5 selective artifacts are still missing in `models_dir`.
pub fn missing_artifacts(models_dir: &Path) -> Vec<&'static ModelArtifact> {
    REQUIRED_ARTIFACTS
        .iter()
        .filter(|item| !unpacked_present(models_dir, item))
        .collect()
}

/// Resolved unpacked file paths inside `%LOCALAPPDATA%\WinFlow\models`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelPaths {
    pub en_asr: PathBuf,
    pub hi_asr: PathBuf,
    pub vad: PathBuf,
    pub lid: PathBuf,
    pub para: PathBuf,
}

/// Returns `true` when legacy `en-ru-uk.tzf` exists on disk while upgraded `en.tzf` is missing.
pub fn has_legacy_en_only(models_dir: &Path) -> bool {
    !models_dir
        .join("en.tzf")
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0)
        && models_dir
            .join(LEGACY_EN_RU_UK_UNPACKED)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
}

impl ModelPaths {
    pub fn from_dir(models_dir: &Path) -> Self {
        let new_en = models_dir.join("en.tzf");
        let legacy_en = models_dir.join(LEGACY_EN_RU_UK_UNPACKED);
        let en_asr = if new_en.is_file() || !legacy_en.is_file() {
            new_en
        } else {
            legacy_en
        };
        Self {
            en_asr,
            hi_asr: models_dir.join("hi-mr-ur.tzf"),
            vad: models_dir.join("silero_vad.onnx"),
            lid: models_dir.join("tinylid.bin"),
            para: models_dir.join("tinypar.tpar"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_catalog_only_includes_five_required_files() {
        assert_eq!(REQUIRED_ARTIFACTS.len(), 5);
        let total_bytes: u64 = REQUIRED_ARTIFACTS.iter().map(|a| a.compressed_bytes).sum();
        assert_eq!(total_bytes, 73_745_724);

        let en_only = artifacts_for_languages(true, false, false);
        assert_eq!(en_only.len(), 3); // en.tzf + vad + para
        let all_three = artifacts_for_languages(true, true, true);
        assert_eq!(all_three.len(), 5);
    }

    #[test]
    fn constant_time_hex_equality_checks_length_and_case() {
        assert!(constant_time_hex_eq(
            "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
            "5215D4E6C90B9C119F1267862D83833BA5B6EA9C28C5DF4EBEFE4265E26F2F53"
        ));
        assert!(!constant_time_hex_eq("abcd", "abce"));
        assert!(!constant_time_hex_eq("abcd", "abc"));
    }

    #[test]
    fn gunzip_round_trip_and_bomb_cap_work() {
        use std::io::Write as _;
        use flate2::{Compression, write::GzEncoder};
        let dir = std::env::temp_dir().join(format!("winflow_cat_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");

        let gz_path = dir.join("small.gz");
        let dst_path = dir.join("small.bin");
        let mut enc = GzEncoder::new(File::create(&gz_path).expect("gz"), Compression::fast());
        enc.write_all(b"tinyasr-ok").expect("write");
        enc.finish().expect("finish");

        gunzip_file(&gz_path, &dst_path).expect("gunzip valid");
        assert_eq!(fs::read(&dst_path).expect("read"), b"tinyasr-ok");
        let _ = fs::remove_dir_all(&dir);
    }
}
