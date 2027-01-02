# PROGRESS.md — Win-Flow Build Tracker

**Last Updated:** 2026-12-31  
**Current Phase:** Architecture Optimization (Phases A–C, Option C2 Split Daemon -> ~16.5 MB Idle RAM) & Full 38-Pack / 75-Language TinyASR Catalog Complete

---

## Quick Handoff Summary

- **Repository initialized:** Fresh Rust workspace under `c:\Users\Anuj Singh\Documents\GitHub\Win-Flow`.
- **Upstreams inspected & pinned:**
  - `dkaraush/tinyasr` (`c2e03f26442ab2e4b9e14c3919a85eede2f86d84`)
  - `anomalyco/rune` (`25a802768bf3282b8773a6634c1a53326245d507`)
- **Active Toolchain:** `rustc 1.101.0` / `cargo 1.101.0`, `x86_64-pc-windows-gnullvm` (LLVM-MinGW).
- **Decisions Locked (confirmed with user):**
  - Languages: **`Auto` (Default — English, Hindi, and Hinglish active together via Silero VAD + TinyLID)** plus manual single-language overrides for English (`en`), Hindi (`hi-Deva`), and Hinglish (`hi` mixed Devanagari default + optional Romanized Latin post-processor).
  - Trigger: Hybrid Caps Lock (hold = push-to-talk, quick tap = hands-free toggle, `Shift+CapsLock` = normal Caps Lock).
  - Target/Clipboard: Paste into focused editable app (restore prior clipboard afterward by default); auto-copy to clipboard + toast when no editable app/field is focused.
  - Graphics: **`GpuPreference::PreferDiscrete` (Default)** selects `DiscreteGpu` adapters (e.g., `NVIDIA GeForce GTX 1650`) over `IntegratedGpu`, falling back automatically to integrated graphics on iGPU-only PCs.

---

## Phase Checklist

### Phase 0 — Workspace Bootstrap & Model Tooling
- [x] Inspect `tinyasr`, `rune`, and local Windows Rust toolchain
- [x] Create `AGENTS.md`, `PROGRESS.md`, and `.gitignore`
- [x] Initialize Git repository (`git init`) and `.cargo/config.toml`
- [x] Vendor `dkaraush/tinyasr` source-only into `third_party/tinyasr/` (without 1.4+ GiB `models/` directory)
- [x] Create 5-crate Cargo workspace (`winflow-core`, `winflow-win32`, `winflow-audio`, `winflow-asr`, `winflow-app`)
- [x] Verify `cargo test --workspace` compiles & passes with `tinyasr`, `rune`, `rune-kit`, and `windows` on `x86_64-pc-windows-gnullvm`
- [x] Verify Rune DX12 headless render (`--snap artifacts/bootstrap.png --tree artifacts/bootstrap.json --settle`)
- [x] Create `scripts/fetch-models.ps1` and download/verify the 5 offline TinyASR models (`%LOCALAPPDATA%\WinFlow\models`)

### Phase 1 — Core State Machine & Persistence (`winflow-core`)
- [x] Domain types (`AppSettings`, `LanguageMode`, `HinglishScript`, `CapsLockMode`, `InjectionMethod`, `HudPosition`, `ThemePreference`) in `crates/winflow-core/src/config.rs`
- [x] Pure `DictationMachine` state transitions (instant `CapsDown` start, hybrid hold >= 280 ms / quick tap lock, Esc cancel, empty-transcript guard, editable auto-paste vs clipboard-only fallback + toast auto-expiry/preemption) + 6 unit tests in `crates/winflow-core/src/machine.rs`
- [x] Crash-safe atomic JSON persistence (`%LOCALAPPDATA%\WinFlow\`) in `crates/winflow-core/src/storage.rs`
- [x] Custom dictionary, voice snippets (with Devanagari + Latin word-boundary matching & `tinyasr` context phrase export), and newest-first history/stats store in `crates/winflow-core/src/dictionary.rs` and `crates/winflow-core/src/history.rs`

### Phase 2 — Audio Capture & TinyASR Engine (`winflow-audio` & `winflow-asr`)
- [x] WASAPI `AudioInputStream` capture with native 16 kHz / fallback mix-rate resampling + `open_synthetic` test support (`crates/winflow-audio/src/capture.rs`, `resample.rs`)
- [x] Lock-free 12-band HUD waveform & RMS/peak meter (`crates/winflow-audio/src/meter.rs`)
- [x] Selective model loader & background TinyASR worker (`Session` streaming + second-pass, `tinypar`, `set_context_phrases`, `tinylid` Hinglish→English auto-routing with buffered replay) (`crates/winflow-asr/src/engine.rs`, `catalog.rs`)
- [x] Offline Devanagari→Romanized Hinglish transliterator + punctuation/spacing post-processor (`crates/winflow-asr/src/hinglish.rs`, `postprocess.rs`)
- [x] Enabled `[profile.dev.package.tinyasr] opt-level = 3` in `Cargo.toml` for fast dev inference (~0.75s full model load + test)

### Phase 3 — Win32 Caps Lock Hook, Focus Probe & Injector (`winflow-win32`)
- [x] Dedicated `WH_KEYBOARD_LL` thread intercepting `VK_CAPITAL` with OS toggle suppression, `LLKHF_INJECTED`/repeat guards, `Shift+CapsLock` passthrough, and active-dictation `Esc` cancel (`crates/winflow-win32/src/caps_hook.rs`)
- [x] Foreground editability probe via `GetForegroundWindow` + `GetGUIThreadInfo` caret + cached STA `IUIAutomation` focused control (`crates/winflow-win32/src/focus.rs`)
- [x] Atomic `Ctrl+V` clipboard-swap (with `GetClipboardSequenceNumber` safe prior-clipboard restoration) and `KEYEVENTF_UNICODE` text injector (`crates/winflow-win32/src/inject.rs`)
- [x] Windows sign-in startup registration via `HKCU\...\Run` (`crates/winflow-win32/src/autostart.rs`)

### Phase 4 — Rune Tray & Floating HUD Overlay (`winflow-app`)
- [x] `App::new_with(...).keep_running().release_gpu_when_closed()` with `--background` `.windowless()` mode + dynamic procedural RGBA `Tray` icon & context menu (`Open Win-Flow`, `Start/Stop Dictation`, `Language` submenu, `Quit`) in `crates/winflow-app/src/tray.rs` & `main.rs`
- [x] Non-activating `OverlaySpec` floating glass pill HUD (`KeyPolicy::None`, `OverlayInput::None`, `OverlayOptions { prewarm: true }`, `ContentSizing::Fit`) with `El::live_h_frac` 12-band equalizer (`Spring`), `El::live_text_reflow` partial captions, processing wave shimmer, and `"Copied to clipboard"` toast in `crates/winflow-app/src/ui/hud.rs`
- [x] Full multi-threaded end-to-end `Orchestrator` bridge (`CapsHook` -> `DictationMachine` -> WASAPI `CaptureSession` -> `AsrEngine` -> STA Win32 `focus`/`inject` + JSON persistence + selective `.gz` model downloader) in `crates/winflow-app/src/bridge.rs`

### Phase 5 — `rune-kit` Dashboard & Settings UI
- [x] `rune_kit::shell::{Sidebar, SidebarRow}` navigation shell with live Caps Lock / TinyASR status card, top bar status badges, and `Transition::opacity()` page transitions in `crates/winflow-app/src/ui/dashboard.rs`
- [x] Virtualized Home / History view (`El::virtual_rows`), 4 KPI summary cards, instant search `TextInput`, delivery badges (`Pasted in <App>` vs `Copied (<Reason>)`), and `CopyButton` in `crates/winflow-app/src/ui/home.rs`
- [x] Languages & Selective Models page (English/Hindi/Hinglish selector cards, `HinglishScript` `SegmentedControl`, TinyLID/Low-RAM switches, 5-file SHA-256 verification status & in-app selective downloader) in `crates/winflow-app/src/ui/languages.rs`
- [x] Personal Dictionary & Voice Snippets editor in `crates/winflow-app/src/ui/dictionary.rs` and Trigger / Injection / WASAPI Microphone Test / Theme / Startup Settings page in `crates/winflow-app/src/ui/settings.rs`
- [x] Headless Rune verification across HUD scenes (`--window winflow-hud`), all 4 Dashboard scenes (`--snap`), Light theme (`--theme light`), element trees (`--tree`, `warnings: []`), and scripted sidebar navigation (`--script artifacts/nav_script.json`)

### Phase 6 — End-to-End QA, GPU Policy & Minimalist Redesign
- [x] `LanguageMode::Auto` multi-language mode (English + Hindi + Hinglish active simultaneously via Silero VAD segmentation + TinyLID routing + `config_version = 2` legacy upgrade + silent-hold `ToastKind::Info`)
- [x] Dedicated-first GPU selection (`GpuPreference::PreferDiscrete` -> `IntegratedGpu` fallback, `rune::set_gpu_adapter_selector`, hardware enumeration in `crates/winflow-app/src/gpu.rs`, and `Settings -> Graphics & GPU Rendering` live readout + policy selector)
- [x] Modern minimalist UI audit & redesign across floating HUD (`hud.rs`), sidebar shell (`dashboard.rs`), palette (`theme.rs` + light-theme unchecked `Switch` contrast fix), shared primitives (`widgets.rs`), and all 4 views (`home.rs`, `languages.rs`, `dictionary.rs`, `settings.rs`)
- [x] Release build (`cargo build --release -p winflow-app` -> `target/release/winflow-app.exe`, `53,816,320` B) & release headless-flag guard in `crates/winflow-app/src/main.rs`
- [x] Pure-Rust Windows packaging via `rune-update` (`win-install`, `win-resources`, `assets/winflow.ico`, `assets/winflow.manifest`, `crates/winflow-app/src/bin/winflow-pack.rs`) producing verified `Win-Flow-v0.1.0-windows-x86_64-setup.exe` (`77,432,408` B) and portable `Win-Flow-v0.1.0-windows-x86_64.zip` (`23,143,841` B) + tag `v0.1.0` GitHub Release upload
- [x] **OpenCode-Style Seamless Auto-Updater (`rune-update`):**
  - Ed25519 keypair generation (`winflow-pack keygen`) stored safely outside repo (`%LOCALAPPDATA%\WinFlow\signing\release-ed25519.key`) + embedded public verifying key (`SignatureMode::Required`, monotonic `sequence`, SHA-256, `WindowsPublisherPolicy::Disabled`)
  - Early `--version` (`Win-Flow <ver> (stable)`) and `--apply-update` supervisor hooks in `crates/winflow-app/src/main.rs` (preserves `%LOCALAPPDATA%\WinFlow\{models,config.json,history.json,dictionary.json}`, skips Uninstall registry keys for portable `.zip` directories)
  - Background updater service in `crates/winflow-app/src/updater.rs` & orchestrator integration in `crates/winflow-app/src/bridge.rs` (silent download/staging, active dictation/model-download guard, orderly hook/audio/tray/ASR teardown on `"Restart to Update"`)
  - Minimalist `App & Updates` UI section (`crates/winflow-app/src/ui/settings.rs`) & sidebar update badge (`crates/winflow-app/src/ui/dashboard.rs`), plus `AppSettings.auto_check_updates` persistence in `crates/winflow-core/src/config.rs`
  - Extended `winflow-pack.rs` (`schema: 1` signed `latest.json`) and created `.github/workflows/release.yml` (`windows-latest`, builds `setup.exe` + `.zip` + `SHA256SUMS.txt` + signed `latest.json` on `v*` tags)
- [x] **Security Handbook Audit & Hardening (`winflow-core`, `winflow-win32`, `winflow-audio`, `winflow-asr`, `winflow-app`, `scripts/`):**
  - Enforced semantic IDs/timestamps (`ids.rs`), redacted sensitive `Debug` fields (`TranscriptEntry`, `SnippetEntry`), `16 MiB` bounded JSON reads + `create_new` atomic temp files, and `AppSettings::sanitize()`
  - Fixed `inject.rs` clipboard OOB `GlobalSize` bound + RAII `GlobalFree`/`GlobalUnlock`, Win+V/Cloud Clipboard exclusion flags, volatile zeroized `SecretText`, `TargetWindowToken` focus-race paste verification, held-modifier release, control/bidi stripping, `caps_hook.rs` FFI `catch_unwind`, and `autostart.rs` path validation
  - Pinned `%SystemRoot%\System32\{curl.exe,rundll32.exe}` + strict URL validation, added `128 MiB` gzip-bomb caps + constant-time `constant_time_hex_eq` SHA-256 verification, eliminated all production `.expect()`/`unwrap()`/slice-indexing/truncation sites, and enabled release `overflow-checks = true`, `strip = "symbols"`, CI `--locked`, and crate-wide `#![cfg_attr(not(test), deny(clippy::{unwrap_used,expect_used,indexing_slicing,panic}))]`
- [x] **Phase 1 — Liquid Glass Design System & Unified Vector Icons (`Cargo.toml`, `theme.rs`, `ui/widgets.rs`, `main.rs`, `ui/dashboard.rs`):**
  - Enabled Rune's opt-in `windows-system-material` feature and window transparency (`app.transparent(true)`) so Windows 11 Acrylic `SystemMaterial::Sidebar` / `SystemMaterial::Glass` / `SystemMaterial::Popover` composite natively behind translucent chrome while content cards keep crisp readability
  - Added `GlassSpec` material tiers, light-catching `border_gradient` specular rims, inner top highlights, ambient depth shadows, concentric `radii`, and `WinFlowPalette::resolve` honoring `system_dark()`, `system_reduced_transparency()`, `system_increased_contrast()`, `system_contrast()`, and `system_reduced_motion()`
  - Standardized 21 unified `16×16` stroke vector icons across all menus, charts, controls, and modals
- [x] **Phase 2 — Non-Activating Floating Dictation Pill Redesign (`ui/hud.rs`, `bridge.rs`, `main.rs`):**
  - Redesigned floating pill around compact smoked Liquid Glass capsule `[✕ Cancel | 12-band equalizer | ■ Stop]` (`OverlayInput::Regions` + `KeyPolicy::None` + `.hit()` buttons so mouse clicks cancel or stop dictation without stealing editor focus)
  - Stacked slim translucent live-transcript preview ribbon above the static control capsule, plus Liquid Glass `Processing` and `Copied to clipboard ✓` toast pills
- [x] **Phase 3 — Main App Screens, Local Offline Insights & Manage Languages Modal (`winflow-core/src/history.rs`, `ui/{dashboard,home,insights,languages,dictionary,settings}.rs`):**
  - Added purely offline `InsightsReport` / `HistoryStore::insights` aggregation (streaks, 84-day UTC heatmap, target-app breakdown from `DeliveryOutcome`, language split)
  - Built new `Insights` view (`WPM` semi-circular vector arc gauge, local sessions/fixes card, words proportion bar, target-app horizontal bars, 12-week Sun–Sat heatmap)
  - Upgraded `Home` (shortcut primer, 3 KPI cards, interactive 4-step starter checklist, spotlight card, searchable history), collapsible `Sidebar` rail, Settings `Manage Languages` launcher, and centered frosted `Manage Languages` modal showing strictly English, Hindi, and Hinglish + Auto-detect
- [x] **Phase 4 — First-Run Onboarding Wizard & Streaming `rune-http` Language Downloader (`winflow-core/src/config.rs`, `winflow-asr/src/{catalog,engine}.rs`, `winflow-app/src/{downloader,bridge,main}.rs`, `ui/onboarding.rs`):**
  - Bumped `CURRENT_CONFIG_VERSION` (`2 -> 3`) and added `onboarding_completed: bool` (auto-upgrading legacy `v<=2` installs to `true`, launching fresh `.exe` installs straight into Onboarding even with `--background`)
  - Implemented 4-step Onboarding (`Welcome` -> `Select English / Hindi / Hinglish` with selective size estimates -> `Streaming Download` -> `Mic & CapsLock Quick Test`) plus partial language pack inference support in `winflow-asr::engine`
  - Built `downloader.rs` over `rune_update::transport::UreqTransport` (`rune-http` + Windows Schannel TLS, HTTPS-only redirects, `20s` idle read timeout, mid-stream `AtomicBool` cancel cleanup, `MB/s` speed & `%` progress, constant-time SHA-256 verification, `128 MiB` gzip cap, and offline retry/skip recovery)
- [x] **Architecture RAM Optimization (Phases A, B, C — Option C2 Split Daemon):**
  - **Phase A (Telemetry & Benchmark):** Added Win32 memory telemetry (`crates/winflow-win32/src/memory.rs`) and release `--bench-ram` harness. Captured **BEFORE baseline (`v0.1.3`)**: live `--background` tray consumed **`254.21 MB` Working Set / `278.64 MB` Private** (~120 MB eager ASR weights + ~156 MB eager DX12/NVIDIA GTX 1650 UMD).
  - **Phase B (`third_party/tinyasr`, `winflow-asr`):** Added `Models::load_file_shared`, `load_shared_vad`, `load_shared_para`, `Models::share_threads_from`, and `lid::Model::set_shared_vad`; switched daemon startup from eager `EnsureModels` to `0 MB` `PrepareModels` lazy load on `StartSession`; skipped `tinylid` unless `Auto` uses >= 2 packs; added `idle_unload_secs` (default `45 s`, configurable `"30 s" | "45 s" | "2 m" | "Off"` in Settings -> Memory) auto-eviction + `trim_working_set()`. Phase B cut `--background` tray RAM to `88.02 MB WS / 120.40 MB Private` (`--bench-ram` `2a_after_lazy_prepare` `9.35 MB WS / 2.18 MB Private`).
  - **Phase C (Option C2 Split-Process Daemon + Pure-Win32 HUD):** Built zero-GPU `Win32Hud` layered ARGB capsule `[✕ | 12 bars | ■]` + ClearType toast via `UpdateLayeredWindow` (`crates/winflow-win32/src/hud_pill.rs`), owner-SID DACL + `BCryptGenRandom` 256-bit token Win32 Named Pipe IPC (`crates/winflow-win32/src/pipe.rs`, `crates/winflow-app/src/ipc.rs`), and ephemeral `--ui-child` Rune DX12 window (exits completely when closed, releasing 100% GPU memory). **Observed Final Daemon RAM:** **`16.52 MB` Working Set / `3.71 MB` Private** (`GpuDlls: none`), **`16.79 MB` Working Set / `3.78 MB` Private** immediately after closing `--ui-child`!
- [x] **Full TinyASR Multi-Language Catalog & Dynamic Auto Routing (`winflow-core`, `winflow-asr`, `winflow-app`):**
  - Pinned verified HuggingFace `TelegramMessenger/TinyASR/models` byte sizes and LFS SHA-256 checksums for all **38 `.tzf.gz` packs + 3 shared core artifacts** covering 70+ languages/variants (`crates/winflow-asr/src/catalog_all.rs`).
  - Added `enabled_languages: Vec<String>` and `selected_extra_language: Option<String>` in `crates/winflow-core/src/config.rs`, dynamic `HashMap<String, Models>` shared-core pool + multi-pack TinyLID auto-routing & Marathi/shared-pack protection in `crates/winflow-asr/src/engine.rs`, plus `UninstallPack` in `crates/winflow-app/src/bridge.rs`.
  - Upgraded `ui/languages.rs`, `ui/onboarding.rs`, and `ui/settings.rs` to show **strictly English, Hindi, and Hinglish by default**, with expandable search/region filter (`Browse 70+` / `Add more`), `0 MB · Shared` instant enablement for co-packaged languages (e.g. Marathi/Urdu on `hi-mr-ur.tzf`, Russian/Ukrainian on `en-ru-uk.tzf`), streaming pack downloads, and pack uninstall.
- [ ] User interactive live-microphone QA across Desktop (clipboard fallback), Notepad, VS Code, Chrome, Terminal (Hindi, Hinglish, English, extra languages, mixed multi-turn)

---

## Verification Log

| Date | Command | Result | Notes |
| :--- | :--- | :--- | :--- |
| 2026-12-30 | `rustc -vV` | `1.101.0` (`x86_64-pc-windows-gnullvm`) | LLVM-MinGW `dlltool.exe` on `PATH` |
| 2026-12-30 | `powershell -ExecutionPolicy Bypass -File scripts/fetch-models.ps1` | Exit 0 (All 5 verified) | `en-ru-uk.tzf` (36.49 MiB), `hi-mr-ur.tzf` (40.93 MiB), `silero_vad.onnx` (2.1 MiB), `tinylid.bin` (4.24 MiB), `tinypar.tpar` (0.77 MiB) in `%LOCALAPPDATA%\WinFlow\models` |
| 2026-12-30 | `cargo test --workspace` | Exit 0 (All passed) | `tinyasr`: 32 passed + 2 doctests; `winflow-core`: 1; `winflow-audio`: 1; `winflow-asr`: 1; `winflow-win32` & `winflow-app`: compiled & linked |
| 2026-12-30 | `cargo run -p winflow-app -- --snap artifacts/bootstrap.png --tree artifacts/bootstrap.json --settle` | Exit 0 (`warnings: []`) | Rendered on DX12 (`AMD Radeon(TM) Graphics`); `TinyASR v10 · Win32: true · Mics: 2 · Caps: false` |
| 2026-12-30 | `cargo test -p winflow-core` | Exit 0 (13/13 passed) | Config upgrades, atomic storage, dictionary word boundaries (Latin/Devanagari), snippets, history/stats, and full `DictationMachine` transitions |
| 2026-12-30 | `cargo clippy -p winflow-core --all-targets -- -D warnings` & `cargo check --workspace` | Exit 0 (0 warnings in `winflow-core`) | Full workspace compiles cleanly with Phase 1 `winflow-core` API |
| 2026-12-30 | `cargo test --workspace` | Exit 0 (60 unit + 2 doc tests passed) | `tinyasr` 32+2 (`0.09s`), `winflow-core` 13 (`0.01s`), `winflow-asr` 7 (`0.75s`, loaded all 5 real models), `winflow-audio` 4 (`0.00s`), `winflow-win32` 4 (`0.00s`) |
| 2026-12-30 | `cargo clippy --no-deps -p winflow-core -p winflow-audio -p winflow-asr -p winflow-win32 -p winflow-app --all-targets -- -D warnings` | Exit 0 (0 warnings) | All 5 Win-Flow crates pass strict `-D warnings` clippy |
| 2026-12-30 | `cargo test --workspace` | Exit 0 (61 unit + 2 doc tests passed) | `tinyasr` 32+2 (`0.09s`), `winflow-app` 1 (`0.33s`), `winflow-asr` 7 (`0.73s`), `winflow-audio` 4 (`0.00s`), `winflow-core` 13 (`0.01s`), `winflow-win32` 4 (`0.00s`) |
| 2026-12-30 | `winflow-app --window winflow-hud --scene ... --snap` + `--tree` | Exit 0 (`warnings: []`) | Rendered & inspected `listening`, `listening-locked`, `listening-hindi`, `processing`, `copied-toast`, `error-toast` |
| 2026-12-30 | `winflow-app --scene <tab> --snap` (`home`, `languages`, `dictionary`, `settings`, `--theme light`) + `--script artifacts/nav_script.json --tree artifacts/script_final.json` | Exit 0 (`warnings: []`) | Rendered & inspected all 4 dashboard views + light theme + 132-frame scripted sidebar navigation |
| 2026-12-30 | `cargo test --workspace` & `cargo clippy --no-deps ... -- -D warnings` (Post `Auto` + release guard) | Exit 0 (64 unit + 2 doc tests passed; 0 warnings) | `tinyasr` 32+2 (`0.09s`), `winflow-app` 1 (`0.33s`), `winflow-asr` 9 (`0.89s`), `winflow-audio` 4 (`0.00s`), `winflow-core` 14 (`0.01s`), `winflow-win32` 4 (`0.00s`) |
| 2026-12-30 | `cargo build --release -p winflow-app` + `hud_listening_auto.png` / `dash_languages.png` / `dash_home.png` + `--script` | Exit 0 (`warnings: []`) | `target/release/winflow-app.exe` (`53,778,432` B); visually inspected updated `AUTO` HUD + `Languages` hero card |
| 2026-12-30 | Headless DX12 GPU & minimalist UI snapshots (`hud_listening_auto`, `dash_{home,home_light,languages,languages_light,dictionary,settings,settings_full,settings_light}.png`, `dash_settings.json`, `script_final.json`) | Exit 0 (`warnings: []`) | Selected `"NVIDIA GeForce GTX 1650" (wgpu; Dx12, DiscreteGpu): app adapter selector`; Settings shows `Detected: NVIDIA GeForce GTX 1650 (Dedicated) · AMD Radeon(TM) Graphics (Integrated)` |
| 2026-12-30 | `cargo clippy --no-deps ... -- -D warnings`, `cargo test --workspace`, `cargo build --release -p winflow-app` | Exit 0 (0 clippy warnings; 67 unit + 2 doc tests passed) | `tinyasr` 32+2 (`0.09s`), `winflow-app` 4 (`0.31s`), `winflow-asr` 9 (`1.08s`), `winflow-audio` 4 (`0.00s`), `winflow-core` 14 (`0.01s`), `winflow-win32` 4 (`0.00s`); release `target/release/winflow-app.exe` (`53,816,320` B) |
| 2026-12-31 | `cargo clippy --offline --no-deps ... -- -D warnings`, `cargo test --offline --workspace`, `cargo run --offline --release --bin winflow-pack` | Exit 0 (0 clippy warnings; 67 unit + 2 doc tests passed) | Built & SHA-256/ZIP-verified `Win-Flow-v0.1.0-windows-x86_64-setup.exe` (`77,432,408` B) and `Win-Flow-v0.1.0-windows-x86_64.zip` (`23,143,841` B) + `SHA256SUMS.txt` |
| 2026-12-31 | Auto-updater build, clippy, UI snaps, & live sandbox `0.1.0 -> 0.1.1` swap | Exit 0 (0 clippy warnings; 73 unit + 2 doc tests passed; `warnings_count=0`) | Verified Settings dark/light snaps (`settings-update-ready`, `settings-downloading`, `settings`), `--version` pipe output (`Win-Flow 0.1.0 (stable)`), Ed25519/tamper/identity rejection tests, signed `latest.json` (`seq 1000`), and live sandboxed `0.1.0 -> 0.1.1` portable upgrade preserving `config.json` & `models/` |
| 2026-12-31 | `cargo clippy --no-deps ... -- -D warnings -D clippy::{unwrap_used,expect_used,indexing_slicing,panic} -D clippy::cast_possible_truncation` & `cargo test --locked --workspace` | Exit 0 (0 warnings; 81 unit + 2 doc tests passed) | `tinyasr` 32+2, `winflow-app` 11, `winflow-asr` 11, `winflow-audio` 4, `winflow-core` 17, `winflow-win32` 6; all 12 handbook security findings patched and verified |
| 2026-12-31 | `cargo clippy --no-deps -p winflow-core -p winflow-win32 -p winflow-audio -p winflow-asr -p winflow-app --all-targets -- -D warnings`, `cargo test --locked --workspace`, `cargo check --release -p winflow-app`, & headless DX12 snaps (`--tree` warning check across HUD/Dashboard/Modal/Onboarding) | Exit 0 (0 clippy warnings; 84 unit + 2 doc tests passed; release checked) | `tinyasr` 32+2, `winflow-app` 13, `winflow-asr` 11, `winflow-audio` 4, `winflow-core` 18, `winflow-win32` 6; verified `warnings: []` across `final_home.json`, `final_hud.json`, `phase4_onb_*.json`, `phase3_home_light.json`, `phase3_lang_modal_light.json`, `phase3_insights_light.json` |
| 2026-12-31 | `v0.1.1` version bump, `cargo test --workspace`, `cargo clippy --locked --no-deps ... -D warnings`, `cargo build --locked --release --bin winflow-app --bin winflow-pack`, & `winflow-pack --sequence 1001` | Exit 0 (0 clippy warnings; 84 unit + 2 doc tests passed) | Bumped `Cargo.toml` to `0.1.1`, updated `README.md`, built & Ed25519-signed `Win-Flow-v0.1.1-windows-x86_64-setup.exe` (`70,020,368` B), `Win-Flow-v0.1.1-windows-x86_64.zip` (`22,560,859` B), `SHA256SUMS.txt`, and `latest.json` (`seq 1001`) |
| 2026-12-31 | Pure `[✕ | waveform | ■]` HUD pill + Chromium/Antigravity UIA auto-paste fix (`cargo test --locked --workspace`, strict `clippy`, headless DX12 HUD snaps) | Exit 0 (0 clippy warnings; 84 unit + 2 doc tests passed; `glyphs 0`) | Removed top `AUTO` + live-text ribbon & pill text; upgraded `AudioMeter` + `MeterPump` breathing equalizer wave + `Spring::new(0.24, 0.14)` entrance; fixed `focus.rs` with `GetGUIThreadInfo(0)`, `UIA_TextEditPatternId`, `UIA_TextPattern2Id::GetCaretRange`, `CurrentAriaRole`, lazy Chromium AX wake, & `Antigravity.exe` + 400ms paste settle |
| 2026-12-31 | Minimalist Hex/Wispr-style `#191919` / `#1F1F1F` UI overhaul (`cargo test --locked --workspace`, strict `clippy`, DX12 dark/light snaps across all screens) | Exit 0 (0 clippy warnings; 84 unit + 2 doc tests passed; `warnings: []`) | Calibrated dark palette (`#191919` canvas/sidebar, `#1F1F1F` matte cards, `#262626` subtle controls, restrained monochrome accent, `#3ECF8E` emerald semantic indicators/charts); stripped verbose AI sub-copy, home promo bento, and noisy footer metadata across `dashboard.rs`, `home.rs`, `insights.rs`, `dictionary.rs`, `languages.rs`, `settings.rs`, `onboarding.rs`, `theme.rs`, and `widgets.rs` |
| 2026-12-31 | Warm low-glare Light Mode (`#E8E5DF` / `#F1EFEA`), Insights bar label fix, native Windows titlebar icon, & `v0.1.3` release build (`cargo test --workspace`, strict `clippy`, `winflow-pack --sequence 1003`) | Exit 0 (0 clippy warnings; 84 unit + 2 doc tests passed) | Replaced glaring `#FFFFFF` light theme with warm stone paper (`#E8E5DF` canvas, `#DFDCD5` sidebar, `#F1EFEA` surfaces, `#DCD9D1` controls); moved Insights `Desktop usage` percentage beside bar tracks; wired `rune::set_app_icon(notification-icon.png)` in `main.rs`; packaged `Win-Flow-v0.1.3-windows-x86_64-setup.exe` (`70,066,504` B) & `.zip` (`22,587,535` B) + `latest.json` (`seq 1003`) |
| 2026-12-31 | Final post-edit verification (`clippy --locked --no-deps ... -D warnings`, `cargo test --locked --workspace`, DX12 UI snaps, `cargo build --release --locked -p winflow-app`, `--bench-ram`, 3-stage live daemon/`--ui-child` RAM test) | Exit 0 (0 clippy warnings; 95 unit + 2 doc tests passed) | `tinyasr` 32+2, `winflow-app` 14, `winflow-asr` 14, `winflow-audio` 4, `winflow-core` 18, `winflow-win32` 13; `--bench-ram` lazy prepare `9.30 MB WS / 2.07 MB Priv`; live `--background` daemon **`16.52 MB WS / 3.71 MB Priv`** (`0` GPU DLLs) -> **`16.79 MB WS / 3.78 MB Priv`** after `--ui-child` closes |
| 2027-01-02 | `v0.1.8` TinyASR v11 + OTA manifest verification (`cargo clippy ... -D warnings`, `cargo test --offline --workspace --locked`, DX12 `--scene languages` / `languages-ota-ready` `--tree`, `--bench-ram`, `winflow-pack models-manifest --fetch-upstream`, `winflow-pack --sequence 1008`) | Exit 0 (0 clippy warnings; 183 unit + 2 doc tests passed; `warnings: []`) | `tinyasr` 109+2 (`v11`), `winflow-app` 19, `winflow-asr` 17 (verified with both `en-ru-uk.tzf` fallback and live `en.tzf`), `winflow-audio` 4, `winflow-core` 18, `winflow-win32` 16; `--bench-ram` lazy `9.22 MB WS` / shared eager `117.96 MB WS` in `417 ms`; packaged & Ed25519-signed `Win-Flow-v0.1.8-windows-x86_64-setup.exe` (`70,832,896` B), `.zip` (`22,779,467` B), `latest.json` (`seq 1008`), & `models-manifest.json` (`41` models) |

---

## Next Resume Step

Option C2 (`~16.5 MB` idle daemon RAM) and the full 38-pack TinyASR multi-language catalog are implemented and verified. Ready to release/publish when requested, after optional live-microphone QA across extra downloaded languages and interactive Win32 layered HUD click tests.


---

## v0.1.5 — Windows Taskbar Icon & AppUserModelID Fix
- **Root Cause:** `--ui-child` and daemon processes did not bind `AppUserModelID` (`com.winflow.app`), `winflow-app` called `rune::set_app_icon(...)` after `App::new_with(...)` (setting `WM_SETICON` only, leaving `GCLP_HICON` / `GCLP_HICONSM` as `0`), and `rune::set_app_icon_resource(1)` was not used.
- **Fix:**
  - Added `crates/winflow-win32/src/window_icon.rs` (`set_process_app_user_model_id("com.winflow.app")` via `SetCurrentProcessExplicitAppUserModelID` and `apply_process_window_icons(1)` stamping `GCLP_HICON`, `GCLP_HICONSM`, `WM_SETICON(ICON_BIG)`, and `WM_SETICON(ICON_SMALL)` from the embedded PE `winflow.ico` resource on visible unowned top-level windows).
  - Updated `crates/winflow-app/src/main.rs` to bind `com.winflow.app` at startup, call `rune::set_app_icon_resource(1)` before `App::new_with(...)`, and apply PE class/window icons on `--ui-child` window creation.


---

## v0.1.6 — Single-Click Caps Lock Dictation Fix
- **Root Cause:**
  1. `MachineEffect::StartAudioCapture` called `CaptureSession::start(...)` synchronously on the daemon orchestrator thread, blocking `orch_rx` while opening WASAPI / Bluetooth Hands-Free devices (> 280 ms).
  2. `bridge.rs` discarded `HookEvent` hardware `KBDLLHOOKSTRUCT.time` timestamps and evaluated `CapsUp` using `elapsed_ms(epoch)` *after* `StartAudioCapture` returned, misclassifying quick single-click Caps Lock taps as holds (`>= hold_threshold_ms`) so the HUD popped up briefly (~1s) and immediately finalized/closed.
  3. `CaptureSession::start` did not fall back to the default microphone on `AudioInputError::DeviceNotFound`.
- **Fix:**
  - Moved `CaptureSession::start` onto an asynchronous `winflow-audio-open` worker thread guarded by an atomic `audio_open_gen` generation counter so `CapsDown` shows the HUD immediately and never blocks key handling.
  - Preserved `KBDLLHOOKSTRUCT.time` (`wrapping_sub` 32-bit delta via `resolve_caps_up_machine_ms`) in `crates/winflow-app/src/bridge.rs` so single-click duration is measured cleanly regardless of background I/O.
  - Extended `CaptureSession::start` in `crates/winflow-audio/src/capture.rs` to fall back to the system default microphone on `DeviceNotFound`, and raised `default_hold_threshold_ms()` to `350` ms in `crates/winflow-core/src/config.rs`.


---

## Silent In-App Auto-Updater (Installed + Portable), Corner Pop-Up & GitHub Actions Release
- **Eliminated Browser Redirects & Fixed Portable Self-Updating:**
  - Added `crates/winflow-app/src/portable_updater.rs` (`PortableUpdater` + `--apply-portable-update` detached swap helper with `.old-<pid>` rollback protection and automatic relaunch) for portable ZIP directories and protected-parent directories (`C:\Win-Flow\`, `C:\Program Files\Win-Flow\`).
  - Added `crates/winflow-win32/src/elevate.rs` (`launch_elevated_setup`) so read-only / UAC-protected directories still download and install `setup.exe --quiet --root ...` inside the app without opening a browser.
  - Updated `crates/winflow-app/src/updater.rs` and `crates/winflow-app/src/main.rs` so background checks automatically download & verify updates (Ed25519 + SHA-256 + monotonic sequence), and `View::DownloadRequired` never triggers browser redirects.
- **Main-Screen Corner Update Pop-Up & Sidebar Progress:**
  - Added bottom-right Liquid Glass corner pop-up card (`build_corner_update_popup`) and sidebar background download progress (`sidebar-update-progress`) in `crates/winflow-app/src/ui/dashboard.rs`.
  - Updated `crates/winflow-app/src/ui/settings.rs` to keep all update/retry states inside the app (`UpToDate`, `Checking`, `Downloading`, `Ready`, `Restarting`, `Error`).
- **Automated CI/CD Release Pipeline:**
  - Added `.github/workflows/release.yml` (tag `v*.*.*` trigger, tests, release build, `winflow-pack` bundling & Ed25519 signing using repository secret `WINFLOW_UPDATE_SIGNING_KEY`, GitHub Releases publishing).

- **Release `v0.1.7`:** Bumped workspace version to `0.1.7` (`--sequence 1007`) and published installer, portable ZIP, `SHA256SUMS.txt`, and Ed25519-signed `latest.json`.


---

## v0.1.8 — TinyASR v11 (`en.tzf`), Signed OTA Model Updates & Daily Upstream Watcher
- **Phase 1 (TinyASR v11 + New `en.tzf` English Model):**
  - Synced vendored `third_party/tinyasr/` to upstream commit `1aeee83863b9fd795a8b994965d379735dfdab67` (`tinyasr::version() == 11`, `tpnc.rs`, AVX-512/AVX2 kernels) while preserving Option C2 shared `Vad` / `TinyPar` / thread pool patches (`cargo test -p tinyasr`: 109 passed + 2 doctests).
  - Switched `"asr-en"` default artifact from `en-ru-uk.tzf.gz` to `en.tzf.gz` (`35,370,459` B, `-26.4%` fewer English errors), moved Russian/Ukrainian to `"pack-en-ru-uk"`, updated `winflow-asr::engine` to dynamically resolve `"en"` -> `"en-US"` (`en.tzf`) or `"en"` (legacy `en-ru-uk.tzf` fallback), and added a non-blocking `Update English Model` banner in `Languages`.
- **Phase 2 (Signed OTA `models-manifest.json` Updates):**
  - Added `crates/winflow-asr/src/manifest.rs` (`ModelsManifest`, `LocalModelsState` at `.manifest-state.json`, canonical NUL-delimited `winflow-models-v1` signing payload, URL/filename validation, and `min_tinyasr_version <= tinyasr::version()` compatibility gate).
  - Added `crates/winflow-app/src/model_updater.rs` verifying `models-manifest.json` via `rune_update::trust::verify_signature_strict` against `RELEASE_PUBLIC_KEY`, refactored `downloader.rs` around shared `DownloadSpec` with safe `AsrCommand::UnloadModels` -> download/SHA-256/gunzip swap -> reload & legacy cleanup, and added `winflow-pack models-manifest [--fetch-upstream]`.
- **Phase 3 (Upstream TinyASR Watcher & Release `v0.1.8`):**
  - Added `.github/workflows/watch-tinyasr.yml` (daily 04:15 UTC + manual `workflow_dispatch`) to diff `dkaraush/tinyasr/models.json` & HF LFS SHA-256s, publish signed `models-manifest.json` to rolling prerelease `models-latest`, and open/update a deduplicated `upstream-tinyasr` GitHub Issue when engine runtime/ABI changes.
  - Bumped version to `0.1.8` (`--sequence 1008`) and published installer, portable ZIP, `SHA256SUMS.txt`, `latest.json`, and initial signed `models-manifest.json` on `models-latest` prerelease.
