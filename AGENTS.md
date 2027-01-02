# AGENTS.md — Win-Flow AI Agent Guide

> Read this file **and** `PROGRESS.md` before making any changes. Update `PROGRESS.md` whenever you finish a task, change an architectural decision, or hit a blocker.
> **Release Rule:** Whenever code changes are pushed to GitHub, follow `RELEASE.md` to bump the version, build the installer & portable ZIP, create the next tag, and publish to GitHub Releases.

## 1. Mission & Product Requirements

**Win-Flow** is an open-source, **100% offline** Windows alternative to Wispr Flow written in Rust.

Core requirements:
1. **Language & Platform:** Rust desktop application targeting Windows (`x86_64-pc-windows-gnullvm` and `x86_64-pc-windows-msvc`).
2. **Offline Speech Recognition (`dkaraush/tinyasr`):**
   - Consume `tinyasr` directly as a Rust crate (`edition = "2024"`, `#![deny(unsafe_code)]`, zero Cargo deps).
   - **Strictly selective models:** Download and install **only** the 5 files needed for **English**, **Hindi**, and **Hinglish** (~70.3 MiB compressed total) into `%LOCALAPPDATA%\WinFlow\models\` (or local `./models/` during dev). **Never** download all 40 languages and **never** commit model binaries to Git.
   - Supported languages & modes:
     - **English (`en`)**: `en.tzf` (TinyASR v11, codes `en-US`/`en-CA`/`en-GB`/`en-AU`, resolved automatically from `"en"` with `en-ru-uk.tzf` fallback for legacy upgrades & `ru`/`uk` support).
     - **Hindi (`hi-Deva`)**: `hi-mr-ur.tzf` with lang code `"hi-Deva"` (pure Devanagari with `।`).
     - **Hinglish (`hi`)**: `tinyasr` does not ship a separate `hinglish.tzf`. `hi-mr-ur.tzf` lang `"hi"` natively outputs Devanagari Hindi + inline Latin English tokens + `.` punctuation. Combine with `tinylid` (`["en", "hi"]`) speech routing + optional offline Devanagari→Romanized Latin post-processing (`winflow-asr::hinglish`).
3. **Frontend UI (`anomalyco/rune` + `rune-kit`):**
   - Native DirectX 12 GPU-rendered UI using Rune (`dev` pinned rev in `Cargo.toml`).
   - Background tray daemon (`App::new(...).keep_running().windowless()` + `Tray`).
   - Non-activating floating pill HUD (`App::overlay(OverlaySpec::new(...))`, Windows `WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED` + `SW_SHOWNOACTIVATE`) with `Live<f32>` audio waveform bars.
   - Dashboard / Settings / History window built with `rune-kit` (`default-features = false` + needed features only).
4. **Caps Lock Trigger + Auto-Clipboard Fallback:**
   - Pressing/holding `CapsLock` (`VK_CAPITAL`) starts dictation immediately and **suppresses** the Windows Caps Lock toggle state (use `Shift+CapsLock` as passthrough for real Caps Lock).
   - Supports **Hybrid** trigger by default: Hold (`>= 280 ms`) = push-to-talk, Quick Tap (`< 280 ms`) = hands-free toggle; `Esc` cancels.
   - When dictation ends:
     - If an editable text field/app is focused (`IUIAutomation` + `GetGUIThreadInfo`), inject text (`Ctrl+V` clipboard-swap or `KEYEVENTF_UNICODE`) and optionally restore prior clipboard.
     - If **no app or no editable input is open/focused** (e.g., Desktop, Taskbar, static page, read-only view), **automatically copy dictation to the Windows clipboard** and display a brief HUD toast (`Copied to clipboard ✓`).

---

## 2. Workspace Architecture & Crate Boundaries

Maintain strict separation of concerns across crates:

| Crate | Unsafe Policy | Responsibility |
| :--- | :--- | :--- |
| `crates/winflow-core` | `#![forbid(unsafe_code)]` | Pure domain models, deterministic dictation state machine, settings, history store, custom dictionary/snippets. Zero Win32/UI/ASR deps. |
| `crates/winflow-win32` | Isolated `unsafe` with `// SAFETY:` comments | `WH_KEYBOARD_LL` Caps Lock hook thread, `IUIAutomation`/`GetGUIThreadInfo` focus editability probe, `SendInput` text injection, Windows startup registration. |
| `crates/winflow-audio` | `#![forbid(unsafe_code)]` | WASAPI capture via `rune::AudioInputStream`, device mix-rate → 16 kHz mono resampling, lock-free RMS/peak meter. |
| `crates/winflow-asr` | `#![forbid(unsafe_code)]` | Selective model catalog/SHA-256 verification/gunzip, `tinyasr` worker (`Session`, `tinylid`, `tinypar`, `set_context_phrases`), Hinglish transliteration & post-processing. |
| `crates/winflow-app` | `#![forbid(unsafe_code)]` | Rune binary: tray, non-activating HUD overlay, dashboard views, worker bridge. |

Rules:
- Keep all Win32 FFI (`windows-sys` / `windows` / `unsafe`) strictly inside `crates/winflow-win32`.
- Never perform disk I/O or blocking ASR work on the Rune UI thread (`view`, `poll`, event handlers). Use worker threads and push updates via `AppHandle` / `OverlayHandle` / `Live<T>`.
- Keep every `rune` / `rune-kit` dependency in `Cargo.toml` pinned to the **exact same git URL and `rev`**.

---

## 3. Pinned Upstreams & Environment Notes

- **Rust Toolchain:** Verified on `rustc 1.101.0` / `cargo 1.101.0` (`x86_64-pc-windows-gnullvm` with `MartinStorsjo.LLVM-MinGW` `dlltool.exe` on `PATH`; `edition = "2024"`). Keep compatibility with both `x86_64-pc-windows-gnullvm` and `x86_64-pc-windows-msvc`.
- **Pinned `dkaraush/tinyasr`:** `main` @ `1aeee83863b9fd795a8b994965d379735dfdab67` (vendored source-only in `third_party/tinyasr/` without `models/` so `cargo` never clones all 40 languages; `tinyasr::version() == 11`)
- **Pinned `anomalyco/rune`:** `dev` @ `25a802768bf3282b8773a6634c1a53326245d507`
- **Model files (HuggingFace `TelegramMessenger/TinyASR`, `models/`):**
  - `en.tzf.gz` (`35,370,459` B, SHA-256 `90099a89382206519d84202a902d818cac6779187932e2b1f4571c48ba314574`)
  - `hi-mr-ur.tzf.gz` (`31,845,582` B, SHA-256 `e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed`)
  - `silero_vad.onnx.gz` (`1,936,861` B, SHA-256 `4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13`)
  - `tinylid.bin.gz` (`3,877,996` B, SHA-256 `40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876`)
  - `tinypar.tpar.gz` (`714,826` B, SHA-256 `cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50`)
- **Signed OTA Model Manifest:** `winflow-pack models-manifest` builds & Ed25519-signs `models-manifest.json` (`min_tinyasr_version` gated), monitored daily by `.github/workflows/watch-tinyasr.yml` on the `models-latest` prerelease.

---

## 4. Common Commands

```powershell
# Download & verify the 5 offline models (~70.3 MiB compressed) into %LOCALAPPDATA%\WinFlow\models
powershell -ExecutionPolicy Bypass -File scripts/fetch-models.ps1

# Check & test workspace
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets

# Headless Rune UI verification (once winflow-app UI scenes exist)
cargo run -p winflow-app -- --snap artifacts/hud.png --settle
cargo run -p winflow-app -- --tree artifacts/hud.json --settle
```

---

## 5. Agent Handoff Protocol

When ending a session or finishing a phase:
1. Run `cargo test --workspace` (or relevant crate checks) and record the exact observed pass/fail output in `PROGRESS.md`.
2. Update `PROGRESS.md` checkboxes, completed artifacts, open bugs/quirks, and **Next Resume Step**.
3. Never claim a file, API, or test passes without running/reading it in the current session.
