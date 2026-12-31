//! Pure-Rust Windows release bundler & Ed25519 manifest signer for Win-Flow.
//!
//! Usage:
//!   winflow-pack [options]                 Pack setup.exe, portable .zip, SHA256SUMS.txt (+ optional signed latest.json)
//!   winflow-pack keygen --out <seed-file>  Generate an Ed25519 signing seed & print public key
//!
//! Options for pack:
//!   --sequence <u64>           Monotonic release sequence (default: 1)
//!   --notes <text>             Inline release notes for latest.json
//!   --notes-file <path>        UTF-8 release notes file for latest.json
//!   --url-base <url>           Download base URL (default: GitHub Releases download URL for v<version>)
//!   --key-env <VAR>            Env var holding base64 32-byte Ed25519 seed (default if set: WINFLOW_UPDATE_SIGNING_KEY)
//!   --key-file <path>          Path to file holding base64 32-byte Ed25519 seed
//!   --manifest                 Write latest.json even without a signing key (unsigned; requires key if signing wanted)
//!   --out-dir <dir>            Output directory (default: target/bundle)

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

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
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use rune_update::model::Checksum;
    use rune_update::packaging::manifest::{
        ManifestBuildInput, TargetArtifactInput, build_and_sign_manifest, generate_keypair,
        sha256_reader,
    };
    use rune_update::win_install::cli::WIN_INSTALL_MARKER;
    use rune_update::win_install::overlay::{
        SetupMeta, append_overlay, extract_zip_bytes, peek_overlay_from_path,
        verify_overlay_payload_at_path,
    };
    use rune_update::win_install::product::ProductSpec;
    use rune_update::zeroize::Zeroizing;
    use winflow_asr::catalog::sha256_hex;

    const DEFAULT_GITHUB_RELEASES_DL_BASE: &str =
        "https://github.com/anujbigdata/Win-Flow/releases/download";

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
Win-Flow — Offline Windows Voice Dictation (English · Hindi · Hinglish)
======================================================================

Quick Start (Portable Edition)
------------------------------
1. Double-click `winflow-app.exe` to launch the guided Setup Wizard (first run).
2. Choose English, Hindi, Hinglish (or all 3 in Auto Mode) to stream the verified
   selective TinyASR models (~34–68.5 MiB) into `%LOCALAPPDATA%\\WinFlow\\models`.
3. Hold `CapsLock` (>= 280 ms) for push-to-talk, or quick-tap `CapsLock` for
   hands-free dictation (`Shift + CapsLock` toggles regular Caps Lock; `Esc`
   or the floating pill's `✕` / `■` buttons cancel or finish without stealing focus).
4. Dictated text pastes automatically into any open editor, or copies to your
   clipboard with a HUD toast when no input field is focused.
5. Future updates can be downloaded silently and applied in one click from Settings.
";

    struct ZipEntry<'a> {
        path: String,
        data: &'a [u8],
        executable: bool,
    }

    struct PackOptions {
        sequence: u64,
        notes: Option<String>,
        url_base: Option<String>,
        key_env: Option<String>,
        key_file: Option<PathBuf>,
        out_dir: Option<PathBuf>,
        write_manifest: bool,
    }

    pub(super) fn run() -> Result<(), String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("keygen") {
            return run_keygen(args.get(1..).unwrap_or(&[]));
        }
        let opts = parse_pack_args(&args)?;
        run_pack(opts)
    }

    fn next_arg<'a>(args: &'a [String], idx: &mut usize, flag: &str) -> Result<&'a str, String> {
        *idx += 1;
        args.get(*idx)
            .map(String::as_str)
            .ok_or_else(|| format!("{flag} requires a value"))
    }

    fn run_keygen(args: &[String]) -> Result<(), String> {
        let mut out_path: Option<PathBuf> = None;
        let mut force = false;
        let mut i = 0;
        while let Some(arg) = args.get(i) {
            match arg.as_str() {
                "--out" | "-o" => out_path = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
                "--force" => force = true,
                other => return Err(format!("unknown keygen flag `{other}`")),
            }
            i += 1;
        }
        let out_path = out_path.ok_or_else(|| "keygen requires `--out <seed-file>`".to_owned())?;
        if out_path.exists() && !force {
            return Err(format!(
                "refusing to overwrite existing key `{}` without --force",
                out_path.display()
            ));
        }
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("creating key dir `{}`: {e}", parent.display()))?;
        }

        let kp = generate_keypair().map_err(|e| format!("keygen failed: {e}"))?;
        let seed_b64 = kp.secret_key_base64();
        let tmp = out_path.with_extension(format!("{}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("creating key seed `{}`: {e}", tmp.display()))?;
        f.write_all(format!("{}\n", *seed_b64).as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("writing key seed `{}`: {e}", tmp.display()))?;
        drop(f);
        fs::rename(&tmp, &out_path)
            .map_err(|e| format!("installing key seed `{}`: {e}", out_path.display()))?;

        println!("Saved Ed25519 private signing seed to {}", out_path.display());
        println!("Public key (base64): {}", kp.public_key_base64());
        println!("Public key (hex)   : {}", kp.public_key_hex());
        println!("Public key [u8; 32]: {:?}", kp.public_key);
        Ok(())
    }

    fn parse_pack_args(args: &[String]) -> Result<PackOptions, String> {
        let mut opts = PackOptions {
            sequence: 1,
            notes: None,
            url_base: None,
            key_env: None,
            key_file: None,
            out_dir: None,
            write_manifest: false,
        };
        let mut i = 0;
        while let Some(arg) = args.get(i) {
            match arg.as_str() {
                "--sequence" => {
                    let raw = next_arg(args, &mut i, "--sequence")?;
                    opts.sequence = raw
                        .parse::<u64>()
                        .map_err(|_| format!("invalid --sequence `{raw}`"))?;
                }
                "--notes" => {
                    opts.notes = Some(next_arg(args, &mut i, "--notes")?.to_owned());
                }
                "--notes-file" => {
                    let path = next_arg(args, &mut i, "--notes-file")?;
                    let body = fs::read_to_string(path)
                        .map_err(|e| format!("reading notes file `{path}`: {e}"))?;
                    opts.notes = Some(body);
                }
                "--url-base" => {
                    opts.url_base = Some(
                        next_arg(args, &mut i, "--url-base")?
                            .trim_end_matches('/')
                            .to_owned(),
                    );
                }
                "--key-env" => {
                    opts.key_env = Some(next_arg(args, &mut i, "--key-env")?.to_owned());
                    opts.write_manifest = true;
                }
                "--key-file" => {
                    opts.key_file = Some(PathBuf::from(next_arg(args, &mut i, "--key-file")?));
                    opts.write_manifest = true;
                }
                "--out-dir" | "-o" => {
                    opts.out_dir = Some(PathBuf::from(next_arg(args, &mut i, "--out-dir")?));
                }
                "--manifest" => {
                    opts.write_manifest = true;
                }
                other => return Err(format!("unknown pack flag `{other}`")),
            }
            i += 1;
        }
        if opts.key_env.is_some() && opts.key_file.is_some() {
            return Err("pass either --key-env or --key-file, not both".to_owned());
        }
        Ok(opts)
    }

    fn load_signing_seed(opts: &PackOptions) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        if let Some(ref path) = opts.key_file {
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("reading key file `{}`: {e}", path.display()))?;
            return decode_seed_b64(&raw).map(Some);
        }
        let env_name = opts
            .key_env
            .as_deref()
            .unwrap_or("WINFLOW_UPDATE_SIGNING_KEY");
        match std::env::var(env_name) {
            Ok(val) if !val.trim().is_empty() => decode_seed_b64(&val).map(Some),
            Ok(_) | Err(_) if opts.key_env.is_some() => Err(format!(
                "signing key env var `{env_name}` is unset or empty"
            )),
            Ok(_) | Err(_) => Ok(None),
        }
    }

    fn decode_seed_b64(raw: &str) -> Result<Zeroizing<[u8; 32]>, String> {
        let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = decode_base64(&cleaned)?;
        if bytes.len() != 32 {
            return Err(format!(
                "expected 32-byte Ed25519 signing seed, got {} bytes",
                bytes.len()
            ));
        }
        let mut seed = Zeroizing::new([0u8; 32]);
        seed.copy_from_slice(&bytes);
        Ok(seed)
    }

    fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
        let bytes = input.as_bytes();
        if !bytes.len().is_multiple_of(4) || bytes.is_empty() {
            return Err("invalid base64 length".to_owned());
        }
        let decode_char = |b: u8| -> Result<u8, String> {
            match b {
                b'A'..=b'Z' => Ok(b - b'A'),
                b'a'..=b'z' => Ok(b - b'a' + 26),
                b'0'..=b'9' => Ok(b - b'0' + 52),
                b'+' => Ok(62),
                b'/' => Ok(63),
                _ => Err(format!("invalid base64 byte: {}", b as char)),
            }
        };
        let mut out = Vec::with_capacity(bytes.as_chunks::<4>().0.len().saturating_mul(3));
        for chunk in bytes.as_chunks::<4>().0 {
            let pad = usize::from(chunk[2] == b'=') + usize::from(chunk[3] == b'=');
            let a = decode_char(chunk[0])?;
            let b = decode_char(chunk[1])?;
            let c = if chunk[2] == b'=' {
                0
            } else {
                decode_char(chunk[2])?
            };
            let d = if chunk[3] == b'=' {
                0
            } else {
                decode_char(chunk[3])?
            };
            let triple = (u32::from(a) << 18)
                | (u32::from(b) << 12)
                | (u32::from(c) << 6)
                | u32::from(d);
            out.push(((triple >> 16) & 0xFF) as u8);
            if pad < 2 {
                out.push(((triple >> 8) & 0xFF) as u8);
            }
            if pad == 0 {
                out.push((triple & 0xFF) as u8);
            }
        }
        Ok(out)
    }

    fn run_pack(opts: PackOptions) -> Result<(), String> {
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

        let bundle_dir = opts
            .out_dir
            .clone()
            .unwrap_or_else(|| workspace_root.join("target").join("bundle"));
        fs::create_dir_all(&bundle_dir)
            .map_err(|e| format!("creating {}: {e}", bundle_dir.display()))?;

        let stem = format!("Win-Flow-v{version}-windows-x86_64");
        let setup_filename = format!("{stem}-setup.exe");
        let zip_filename = format!("{stem}.zip");
        let setup_path = bundle_dir.join(&setup_filename);
        let zip_path = bundle_dir.join(&zip_filename);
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

        let sums_body = format!("{setup_sha}  {setup_filename}\n{zip_sha}  {zip_filename}\n");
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

        // 4. Emit Ed25519-signed latest.json when a signing key or --manifest is requested.
        let signing_seed = load_signing_seed(&opts)?;
        if opts.write_manifest || signing_seed.is_some() {
            let base = opts
                .url_base
                .unwrap_or_else(|| format!("{DEFAULT_GITHUB_RELEASES_DL_BASE}/v{version}"));
            let manifest_path = bundle_dir.join("latest.json");

            let (zip_size, zip_checksum) = hash_file(&zip_path)?;
            let (setup_size, setup_checksum) = hash_file(&setup_path)?;

            let manifest_input = ManifestBuildInput {
                app: "winflow".to_owned(),
                artifact: "winflow-app".to_owned(),
                channel: "stable".to_owned(),
                sequence: opts.sequence,
                version: version.to_owned(),
                rollout_percent: 100,
                required: false,
                notes: opts.notes,
                targets: vec![
                    TargetArtifactInput {
                        target_key: "windows-x86_64".to_owned(),
                        url: format!("{base}/{zip_filename}"),
                        size: zip_size,
                        checksum: zip_checksum,
                        patches: Vec::new(),
                    },
                    TargetArtifactInput {
                        target_key: "windows-x64-setup".to_owned(),
                        url: format!("{base}/{setup_filename}"),
                        size: setup_size,
                        checksum: setup_checksum,
                        patches: Vec::new(),
                    },
                ],
            };

            let manifest_json = build_and_sign_manifest(
                &manifest_input,
                signing_seed.as_deref(),
            )
            .map_err(|e| format!("building latest.json: {e}"))?;
            fs::write(&manifest_path, manifest_json.as_bytes())
                .map_err(|e| format!("writing {}: {e}", manifest_path.display()))?;
            println!(
                "[manifest ] {} ({}signed, seq {})",
                manifest_path.display(),
                if signing_seed.is_some() { "Ed25519-" } else { "un" },
                opts.sequence
            );
        }

        Ok(())
    }

    fn hash_file(path: &Path) -> Result<(u64, Checksum), String> {
        let mut f =
            fs::File::open(path).map_err(|e| format!("opening `{}`: {e}", path.display()))?;
        sha256_reader(&mut f).map_err(|e| format!("hashing `{}`: {e}", path.display()))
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
