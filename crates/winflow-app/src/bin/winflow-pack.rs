//! Pure-Rust Windows release bundler for Win-Flow:
//! produces `Win-Flow-v<version>-windows-x86_64-setup.exe` (`RNWINSETUP_V1` overlay via
//! `rune-update`), `Win-Flow-v<version>-windows-x86_64.zip` (portable ZIP), and `SHA256SUMS.txt`.

#![forbid(unsafe_code)]

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("winflow-pack is only supported on Windows targets.");
    std::process::exit(1);
}

#[cfg(target_os = "windows")]
fn main() {
    if let Err(err) = windows_pack::run() {
        eprintln!("winflow-pack error: {err}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "windows")]
mod windows_pack {
    use std::fs;
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use rune_update::win_install::cli::WIN_INSTALL_MARKER;
    use rune_update::win_install::overlay::{
        SetupMeta, append_overlay, extract_zip_bytes, peek_overlay_from_path,
        verify_overlay_payload_at_path,
    };
    use rune_update::win_install::product::ProductSpec;
    use winflow_asr::catalog::sha256_hex;

    const ZIP_LFH_SIG: u32 = 0x0403_4b50;
    const ZIP_CDH_SIG: u32 = 0x0201_4b50;
    const ZIP_EOCD_SIG: u32 = 0x0605_4b50;
    const ZIP_METHOD_STORED: u16 = 0;
    const ZIP_METHOD_DEFLATED: u16 = 8;
    const ZIP_FLAG_UTF8: u16 = 0x0800;
    const ZIP_VERSION_MADE_BY_UNIX: u16 = 0x0314;
    const ZIP_VERSION_NEEDED: u16 = 20;
    const DETERMINISTIC_DOS_TIME: u16 = 0x0000;
    const DETERMINISTIC_DOS_DATE: u16 = 0x0021;
    const MODE_EXEC_ZIP: u32 = 0o100755;
    const MODE_FILE_ZIP: u32 = 0o100644;

    const PORTABLE_README: &str = "\
Win-Flow v0.1.0 — Offline Windows Voice Dictation (English · Hindi · Hinglish)
=============================================================================

Quick Start (Portable Edition)
------------------------------
1. Double-click `winflow-app.exe` to start Win-Flow in your system tray.
2. On first run, open the Win-Flow dashboard -> Languages and click `Download`
   once (~68.5 MiB) to fetch the 5 selective offline TinyASR model files into
   `%LOCALAPPDATA%\\WinFlow\\models`.
3. Hold `CapsLock` (>= 280 ms) to dictate push-to-talk, or quick-tap `CapsLock`
   for hands-free dictation (`Shift + CapsLock` toggles regular Caps Lock;
   `Esc` cancels).
4. Dictated text pastes automatically into any open editor, or copies to your
   clipboard with a notification toast when no input field is focused.

Want Start Menu shortcuts & Add/Remove Programs uninstall support?
Download `Win-Flow-v0.1.0-windows-x86_64-setup.exe` from the GitHub Release.
";

    struct ZipEntry<'a> {
        path: String,
        data: &'a [u8],
        executable: bool,
    }

    pub(super) fn run() -> Result<(), String> {
        let workspace_root = find_workspace_root()?;
        let version = env!("CARGO_PKG_VERSION");
        let release_exe = workspace_root
            .join("target")
            .join("release")
            .join("winflow-app.exe");
        let icon_path = workspace_root
            .join("crates")
            .join("winflow-app")
            .join("assets")
            .join("winflow.ico");
        let notif_path = workspace_root
            .join("crates")
            .join("winflow-app")
            .join("assets")
            .join("notification-icon.png");

        let mut exe_bytes = fs::read(&release_exe).map_err(|e| {
            format!(
                "missing release executable `{}` ({e}); run `cargo build --release -p winflow-app` first",
                release_exe.display()
            )
        })?;
        if !exe_bytes
            .windows(WIN_INSTALL_MARKER.len())
            .any(|w| w == WIN_INSTALL_MARKER)
        {
            return Err(format!(
                "`{}` does not embed RNWININSTALL_V1 marker",
                release_exe.display()
            ));
        }

        let ico_bytes =
            fs::read(&icon_path).map_err(|e| format!("reading {}: {e}", icon_path.display()))?;
        let notif_bytes =
            fs::read(&notif_path).map_err(|e| format!("reading {}: {e}", notif_path.display()))?;

        let bundle_dir = workspace_root.join("target").join("bundle");
        fs::create_dir_all(&bundle_dir)
            .map_err(|e| format!("creating {}: {e}", bundle_dir.display()))?;

        let stem = format!("Win-Flow-v{version}-windows-x86_64");
        let setup_path = bundle_dir.join(format!("{stem}-setup.exe"));
        let zip_path = bundle_dir.join(format!("{stem}.zip"));
        let sums_path = bundle_dir.join("SHA256SUMS.txt");

        // 1. Build flat-root ZIP payload for RNWINSETUP_V1 installer overlay and round-trip verify.
        let setup_entries = vec![
            ZipEntry {
                path: "Assets/winflow.ico".to_owned(),
                data: &ico_bytes,
                executable: false,
            },
            ZipEntry {
                path: "notification-icon.png".to_owned(),
                data: &notif_bytes,
                executable: false,
            },
            ZipEntry {
                path: "winflow-app.exe".to_owned(),
                data: &exe_bytes,
                executable: true,
            },
        ];
        let flat_zip = write_zip(&setup_entries)?;
        verify_zip_extracts(&flat_zip, "setup-payload")?;

        let orig_exe_bytes = exe_bytes.clone();

        let spec = ProductSpec::new("Win-Flow", "com.winflow.app", "winflow-app.exe", version)
            .with_publisher("Win-Flow Contributors")
            .with_homepage("https://github.com/anujbigdata/Win-Flow")
            .with_scheme("winflow")
            .with_app_artifact("winflow", "winflow-app");
        let mut setup_meta = SetupMeta::from_product(&spec);
        setup_meta.payload_format = Some("zip".to_owned());

        let footer = append_overlay(&mut exe_bytes, &flat_zip, &setup_meta)?;
        fs::write(&setup_path, &exe_bytes)
            .map_err(|e| format!("writing {}: {e}", setup_path.display()))?;

        // Verify written setup.exe back cleanly through rune-update's reader + SHA-256 verifier.
        let peeked = peek_overlay_from_path(&setup_path)?
            .ok_or_else(|| "setup.exe overlay footer not detected after write".to_owned())?;
        verify_overlay_payload_at_path(&setup_path, &peeked)?;
        assert_eq!(peeked.footer.payload_sha256, footer.payload_sha256);

        // 2. Build portable ZIP bundle with top-level folder and verify extraction.
        let portable_entries = vec![
            ZipEntry {
                path: format!("{stem}/Assets/winflow.ico"),
                data: &ico_bytes,
                executable: false,
            },
            ZipEntry {
                path: format!("{stem}/README.txt"),
                data: PORTABLE_README.as_bytes(),
                executable: false,
            },
            ZipEntry {
                path: format!("{stem}/notification-icon.png"),
                data: &notif_bytes,
                executable: false,
            },
            ZipEntry {
                path: format!("{stem}/winflow-app.exe"),
                data: &orig_exe_bytes,
                executable: true,
            },
        ];
        let portable_zip = write_zip(&portable_entries)?;
        verify_zip_extracts(&portable_zip, "portable-zip")?;
        fs::write(&zip_path, &portable_zip)
            .map_err(|e| format!("writing {}: {e}", zip_path.display()))?;

        // 3. Emit SHA256SUMS.txt
        let setup_sha = sha256_hex(
            fs::File::open(&setup_path)
                .map_err(|e| format!("opening {}: {e}", setup_path.display()))?,
        )
        .map_err(|e| format!("hashing setup.exe: {e}"))?;
        let zip_sha = sha256_hex(
            fs::File::open(&zip_path)
                .map_err(|e| format!("opening {}: {e}", zip_path.display()))?,
        )
        .map_err(|e| format!("hashing portable zip: {e}"))?;

        let sums_body = format!(
            "{setup_sha}  {}\n{zip_sha}  {}\n",
            setup_path.file_name().unwrap_or_default().to_string_lossy(),
            zip_path.file_name().unwrap_or_default().to_string_lossy(),
        );
        fs::write(&sums_path, sums_body.as_bytes())
            .map_err(|e| format!("writing {}: {e}", sums_path.display()))?;

        println!(
            "[win-setup] {} ({} B, sha256:{setup_sha})",
            setup_path.display(),
            fs::metadata(&setup_path).map(|m| m.len()).unwrap_or(0)
        );
        println!(
            "[win-zip  ] {} ({} B, sha256:{zip_sha})",
            zip_path.display(),
            fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0)
        );
        println!("[checksums] {}", sums_path.display());

        Ok(())
    }

    fn find_workspace_root() -> Result<PathBuf, String> {
        let mut cur = std::env::current_dir().map_err(|e| format!("cwd: {e}"))?;
        loop {
            if cur.join("Cargo.toml").is_file() && cur.join("crates").is_dir() {
                return Ok(cur);
            }
            if !cur.pop() {
                return Err("could not locate Win-Flow workspace root".to_owned());
            }
        }
    }

    fn verify_zip_extracts(zip_bytes: &[u8], label: &str) -> Result<(), String> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("winflow_pack_verify_{label}_{stamp}"));
        let res = extract_zip_bytes(zip_bytes, &dir);
        let _ = fs::remove_dir_all(&dir);
        res.map(|_| ())
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = 0u32.wrapping_sub(crc & 1);
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn compress_deflate(data: &[u8]) -> Result<Vec<u8>, String> {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(data)
            .map_err(|e| format!("deflate write: {e}"))?;
        enc.finish().map_err(|e| format!("deflate finish: {e}"))
    }

    fn write_zip(entries: &[ZipEntry<'_>]) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut central = Vec::new();

        for entry in entries {
            let name_bytes = entry.path.as_bytes();
            let name_len =
                u16::try_from(name_bytes.len()).map_err(|_| "zip filename exceeds u16::MAX")?;
            let uncomp_len =
                u32::try_from(entry.data.len()).map_err(|_| "zip entry exceeds 4 GiB")?;
            let crc = crc32(entry.data);
            let deflated = compress_deflate(entry.data)?;
            let (method, payload): (u16, &[u8]) = if deflated.len() < entry.data.len() {
                (ZIP_METHOD_DEFLATED, &deflated)
            } else {
                (ZIP_METHOD_STORED, entry.data)
            };
            let comp_len =
                u32::try_from(payload.len()).map_err(|_| "compressed entry exceeds 4 GiB")?;
            let lfh_offset =
                u32::try_from(out.len()).map_err(|_| "zip archive exceeds 4 GiB offset")?;

            // Local file header (30 bytes + name + payload)
            out.extend_from_slice(&ZIP_LFH_SIG.to_le_bytes());
            out.extend_from_slice(&ZIP_VERSION_NEEDED.to_le_bytes());
            out.extend_from_slice(&ZIP_FLAG_UTF8.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&DETERMINISTIC_DOS_TIME.to_le_bytes());
            out.extend_from_slice(&DETERMINISTIC_DOS_DATE.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&uncomp_len.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(payload);

            // Central directory header (46 bytes + name)
            let mode = if entry.executable {
                MODE_EXEC_ZIP
            } else {
                MODE_FILE_ZIP
            };
            let external_attrs = mode << 16;
            central.extend_from_slice(&ZIP_CDH_SIG.to_le_bytes());
            central.extend_from_slice(&ZIP_VERSION_MADE_BY_UNIX.to_le_bytes());
            central.extend_from_slice(&ZIP_VERSION_NEEDED.to_le_bytes());
            central.extend_from_slice(&ZIP_FLAG_UTF8.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&DETERMINISTIC_DOS_TIME.to_le_bytes());
            central.extend_from_slice(&DETERMINISTIC_DOS_DATE.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&comp_len.to_le_bytes());
            central.extend_from_slice(&uncomp_len.to_le_bytes());
            central.extend_from_slice(&name_len.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&external_attrs.to_le_bytes());
            central.extend_from_slice(&lfh_offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }

        let cd_offset = u32::try_from(out.len()).map_err(|_| "zip central dir offset > 4 GiB")?;
        let cd_size = u32::try_from(central.len()).map_err(|_| "zip central dir size > 4 GiB")?;
        let count = u16::try_from(entries.len()).map_err(|_| "zip entry count > u16::MAX")?;
        out.extend_from_slice(&central);

        // End of central directory (22 bytes)
        out.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());

        Ok(out)
    }
}
