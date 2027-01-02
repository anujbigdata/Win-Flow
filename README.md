# Win-Flow

Minimalist, **100% offline** voice dictation for Windows — built in Rust with [`tinyasr`](https://github.com/dkaraush/tinyasr) and [`rune`](https://github.com/anomalyco/rune).

---

## Preview

### Main App
![Win-Flow Home](docs/screenshots/app-home.png)
![Win-Flow Languages](docs/screenshots/app-languages.png)

### First-Run Onboarding
![Win-Flow Onboarding Welcome](docs/screenshots/onboarding-welcome.png)
![Win-Flow Onboarding Languages](docs/screenshots/onboarding-languages.png)

---

## Features

- **English, Hindi & Hinglish (Auto Mode) + 70+ Expandable Languages** — Defaults strictly to English, Devanagari Hindi (`।`), and Hinglish via Silero VAD + TinyLID, with an expandable catalog covering Indian regional (Marathi, Urdu, Tamil, Telugu, Kannada, Malayalam, Gujarati, Bengali, Punjabi, etc.) and global TinyASR languages.
- **~16.5 MB Idle Background Daemon** — Split-process architecture keeps the tray daemon & zero-GPU Win32 layered pill HUD (`[✕ | waveform | ■]`) at ~16.5 MB RAM when idle, while loading DX12 UI windows ephemerally on demand and auto-unloading idle ASR weights.
- **Strictly Selective Models (~70.3 MiB)** — Downloads only the verified offline files needed for your chosen languages (`~35–70.3 MiB` total, powered by TinyASR v11 `en.tzf`) over Rust `rune-http` + Windows Schannel TLS with constant-time SHA-256 verification.
- **Guided First-Run Onboarding** — Pick languages, stream model packs with live speed/progress and offline retry recovery, and verify your microphone + `CapsLock` shortcut on launch.
- **Hybrid `CapsLock` Trigger + Clipboard Fallback** — Hold (`>= 280 ms`) for push-to-talk, tap for hands-free (`Shift + CapsLock` keeps regular Caps Lock; `Esc` cancels). Pastes into focused inputs or automatically copies to your clipboard when no input is focused.
- **On-Device Insights & Dictionary** — Track local WPM speed, target-app breakdown, and 12-week activity streaks alongside custom vocabulary biasing and voice snippets.
- **Signed Auto-Updates & OTA Model Manifests** — Prefers dedicated GPUs (`DiscreteGpu`) when available, verifies Ed25519-signed app updates from GitHub Releases for one-click restart, and syncs compatible TinyASR weight updates safely via signed `models-manifest.json`.

---

## Download (Windows x86_64)

Grab the latest build from [**GitHub Releases**](https://github.com/anujbigdata/Win-Flow/releases/latest):

| Package | Best for |
| :--- | :--- |
| `Win-Flow-v0.1.8-windows-x86_64-setup.exe` | Standard Windows install with Start Menu shortcuts & uninstaller |
| `Win-Flow-v0.1.8-windows-x86_64.zip` | Portable folder — extract anywhere and run `winflow-app.exe` |

---

## Architecture

| Crate | Purpose |
| :--- | :--- |
| `winflow-core` | Pure domain models, dictation state machine, offline insights, dictionary, atomic JSON config |
| `winflow-win32` | `WH_KEYBOARD_LL` `CapsLock` hook, UIA focus probe, clipboard/Unicode text injection, startup |
| `winflow-audio` | WASAPI audio capture, 16 kHz resampling, lock-free 12-band audio meter |
| `winflow-asr` | Selective TinyASR catalog/verification, background worker, Hinglish Romanizer |
| `winflow-app` | Rune DX12 desktop UI, Liquid Glass HUD overlay, system tray, onboarding, streaming downloader & auto-updater |

---

## Build from Source

Requires Rust (`edition = "2024"`, Windows `x86_64-pc-windows-msvc` or `x86_64-pc-windows-gnullvm`).

```powershell
# Run workspace tests
cargo test --workspace

# Run Win-Flow in development
cargo run -p winflow-app

# Build release binary & installer/portable ZIP
cargo build --release -p winflow-app --bin winflow-app --bin winflow-pack
.\target\release\winflow-pack.exe --sequence 1008
```

## License

Apache-2.0
