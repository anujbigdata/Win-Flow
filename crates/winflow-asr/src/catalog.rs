//! Catalog of the selective offline TinyASR models required by Win-Flow
//! (English, Hindi, Hinglish + Silero VAD, TinyLID, TinyPar — never all 40 languages).

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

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
pub const REQUIRED_ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        id: "asr-en",
        gz_filename: "en-ru-uk.tzf.gz",
        unpacked_filename: "en-ru-uk.tzf",
        compressed_bytes: 33_400_935,
        gz_sha256: "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
        url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-ru-uk.tzf.gz",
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

/// Computes lowercase hex SHA-256 of a reader stream.
pub fn sha256_hex(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// Decompresses a verified `.gz` archive atomically to `dst_path`.
pub fn gunzip_file(src_gz: &Path, dst_path: &Path) -> io::Result<()> {
    let input = File::open(src_gz)?;
    let mut decoder = GzDecoder::new(input);
    let tmp = dst_path.with_extension("tmp");
    let mut out = File::create(&tmp)?;
    io::copy(&mut decoder, &mut out)?;
    out.flush()?;
    drop(out);
    std::fs::rename(&tmp, dst_path)?;
    Ok(())
}

/// Checks whether all 5 selective offline models are present and non-empty in `models_dir`.
pub fn all_unpacked_present(models_dir: &Path) -> bool {
    missing_artifacts(models_dir).is_empty()
}

/// Returns which of the 5 selective artifacts are still missing in `models_dir`.
pub fn missing_artifacts(models_dir: &Path) -> Vec<&'static ModelArtifact> {
    REQUIRED_ARTIFACTS
        .iter()
        .filter(|item| {
            !models_dir
                .join(item.unpacked_filename)
                .metadata()
                .is_ok_and(|m| m.len() > 0)
        })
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

impl ModelPaths {
    pub fn from_dir(models_dir: &Path) -> Self {
        Self {
            en_asr: models_dir.join("en-ru-uk.tzf"),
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
        assert_eq!(total_bytes, 71_776_200);
    }
}
