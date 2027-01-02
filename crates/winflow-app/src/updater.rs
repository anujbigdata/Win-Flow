//! In-app OpenCode-style auto-updater built cleanly on `rune-update`.
//!
//! Features:
//! - Background check on startup + periodic 6h interval when enabled (`auto_check_updates`).
//! - Silent download & staging into `%LOCALAPPDATA%\WinFlow\updates`, verified strictly with
//!   Ed25519 manifest signatures (`SignatureMode::Required`) + SHA-256 + monotonic sequence.
//! - Supports both `setup.exe` installations (`install.json` present) and user-writable
//!   portable `.zip` directories (falling back gracefully to GitHub Releases link if read-only).
//! - Explicitly preserves `%LOCALAPPDATA%\WinFlow\{models,config.json,history.json,dictionary.json}`.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune_update::config::UpdaterConfig;
use rune_update::feed::{CheckCtx, Feed, FeedOutcome, StaticJsonFeed};
use rune_update::hooks::{ExternalOpen, ProfileLease, UpdateHooks};
use rune_update::machine::{Attempt, View};
use rune_update::model::{BuildChannel, UpdateError};
use rune_update::platform::PlatformBuilder;
use rune_update::service::{MakePlatform, UpdaterService};
use rune_update::store::FileUpdateStore;
use rune_update::trust::{SignatureMode, TrustPolicy, WindowsPublisherPolicy};
use rune_update::windows::WindowsOptions;
use serde::{Deserialize, Serialize};

pub(crate) const APP_DISPLAY_NAME: &str = "Win-Flow";
pub(crate) const APP_SLUG: &str = "winflow";
pub(crate) const APP_ARTIFACT: &str = "winflow-app";
pub(crate) const BUNDLE_ID: &str = "com.winflow.app";
pub(crate) const FEED_CHANNEL: &str = "stable";

pub(crate) const RELEASE_MANIFEST_URL: &str =
    "https://github.com/anujbigdata/Win-Flow/releases/latest/download/latest.json";
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const RELEASE_PAGE_URL: &str = "https://github.com/anujbigdata/Win-Flow/releases/latest";

/// Default Ed25519 verifying public key matching `%LOCALAPPDATA%\WinFlow\signing\release-ed25519.key`
/// and the GitHub Actions secret `WINFLOW_UPDATE_SIGNING_KEY`.
const RELEASE_PUBLIC_KEY: [u8; 32] = [
    16, 223, 177, 33, 65, 173, 49, 156, 104, 8, 95, 129, 6, 142, 65, 128, 111, 119, 90, 98, 219,
    120, 203, 14, 250, 150, 203, 33, 31, 56, 192, 181,
];

/// High-level update lifecycle rendered in Settings & Sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum UpdatePhase {
    Disabled { reason: String },
    Idle,
    Checking,
    Downloading { version: String },
    Ready { version: String },
    Restarting { version: String },
    UpToDate,
    DownloadRequired { version: String, url: String },
    Installed { version: String },
    Error { message: String },
}

/// UI-safe snapshot of Win-Flow's self-updater state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UpdateUiState {
    pub current_version: String,
    pub phase: UpdatePhase,
    pub notes: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub progress_frac: u16,
    pub is_portable: bool,
}

impl UpdateUiState {
    pub(crate) fn for_headless() -> Self {
        Self {
            current_version: env!("CARGO_PKG_VERSION").to_owned(),
            phase: UpdatePhase::UpToDate,
            notes: None,
            downloaded_bytes: 0,
            total_bytes: 0,
            progress_frac: 0,
            is_portable: false,
        }
    }

    pub(crate) fn initial(auto_check: bool, exe_path: Option<&Path>) -> Self {
        let is_portable = exe_path.is_some_and(is_portable_install);
        let phase = match exe_path.and_then(disabled_reason_for_exe) {
            Some(reason) => UpdatePhase::Disabled { reason },
            None if auto_check => UpdatePhase::Idle,
            None => UpdatePhase::Idle,
        };
        Self {
            current_version: env!("CARGO_PKG_VERSION").to_owned(),
            phase,
            notes: None,
            downloaded_bytes: 0,
            total_bytes: 0,
            progress_frac: 0,
            is_portable,
        }
    }

    pub(crate) fn has_actionable_update(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Ready { .. }
                | UpdatePhase::Installed { .. }
                | UpdatePhase::DownloadRequired { .. }
        )
    }

    pub(crate) fn progress_ratio(&self) -> f32 {
        (self.progress_frac as f32 / 1000.0).clamp(0.0, 1.0)
    }

    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn progress_caption(&self) -> Option<String> {
        let pct = (f32::from(self.progress_frac) / 10.0)
            .clamp(0.0, 100.0)
            .round() as u32;
        if self.total_bytes > 0 {
            Some(format!(
                "{} / {} ({pct}%)",
                format_bytes(self.downloaded_bytes),
                format_bytes(self.total_bytes)
            ))
        } else if self.downloaded_bytes > 0 {
            Some(format!("{} downloaded", format_bytes(self.downloaded_bytes)))
        } else {
            None
        }
    }
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes as f64 >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else if bytes as f64 >= KIB {
        format!("{:.0} KB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CapturedReleaseMeta {
    pub version: String,
    pub notes: Option<String>,
}

struct WinFlowFeed {
    inner: StaticJsonFeed,
    manifest_url: String,
    captured: Arc<Mutex<Option<CapturedReleaseMeta>>>,
}

impl WinFlowFeed {
    fn new(manifest_url: String, captured: Arc<Mutex<Option<CapturedReleaseMeta>>>) -> Self {
        let inner = StaticJsonFeed::new(manifest_url.clone())
            .with_id("winflow-github-releases")
            .with_expected_identity(APP_SLUG, APP_ARTIFACT, FEED_CHANNEL);
        Self {
            inner,
            manifest_url,
            captured,
        }
    }
}

impl Feed for WinFlowFeed {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Result<FeedOutcome, UpdateError> {
        let outcome = self.inner.check(ctx)?;
        if let FeedOutcome::Available(ref cand) = outcome {
            if cand.app != APP_SLUG
                || (!cand.artifact.is_empty() && cand.artifact != APP_ARTIFACT)
            {
                return Err(UpdateError::verification(format!(
                    "manifest identity mismatch: got `{}/{}`",
                    cand.app, cand.artifact
                )));
            }
            if let Ok(mut guard) = self.captured.lock() {
                *guard = Some(CapturedReleaseMeta {
                    version: cand.offer.version.clone(),
                    notes: cand.offer.notes.clone(),
                });
            }
        }
        Ok(outcome)
    }

    fn external_artifact_url(&self, ctx: &CheckCtx<'_>, target_slug: &str) -> Option<String> {
        let _ = &self.manifest_url;
        self.inner.external_artifact_url(ctx, target_slug)
    }
}

type OpenUrlFn = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

struct WinFlowHooks {
    open_url: OpenUrlFn,
}

impl UpdateHooks for WinFlowHooks {
    fn holds_profile(&self) -> ProfileLease {
        ProfileLease::Held
    }

    fn open_external_url(&self, url: &str) -> Result<ExternalOpen, String> {
        (self.open_url)(url)?;
        Ok(ExternalOpen::Handled)
    }
}

pub(crate) fn is_portable_install(exe: &Path) -> bool {
    exe.parent()
        .is_some_and(|dir| !dir.join("install.json").is_file())
}

pub(crate) fn is_cargo_target_exe(exe: &Path) -> bool {
    let norm = exe.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    norm.contains("\\target\\debug\\") || norm.contains("\\target\\release\\")
}

fn debug_manifest_override() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        std::env::var("WINFLOW_UPDATE_MANIFEST_URL")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn debug_pubkey_override() -> Option<[u8; 32]> {
    #[cfg(debug_assertions)]
    {
        std::env::var("WINFLOW_UPDATE_PUBLIC_KEY_HEX")
            .ok()
            .and_then(|s| parse_hex_32(&s))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn disabled_reason_for_exe(exe: &Path) -> Option<String> {
    if debug_manifest_override().is_some() {
        return None;
    }
    if is_cargo_target_exe(exe) {
        return Some(
            "Self-update is inactive during local Cargo runs (use a packaged setup.exe or portable ZIP build)."
                .to_owned(),
        );
    }
    None
}

fn parse_hex_32(raw: &str) -> Option<[u8; 32]> {
    let cleaned = raw.trim();
    if cleaned.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let byte_str = &cleaned[i * 2..i * 2 + 2];
        *slot = u8::from_str_radix(byte_str, 16).ok()?;
    }
    Some(out)
}

pub(crate) fn resolve_public_keys() -> Vec<[u8; 32]> {
    if let Some(key) = debug_pubkey_override() {
        return vec![key];
    }
    if let Some(compile_hex) = option_env!("WINFLOW_UPDATE_PUBLIC_KEY_HEX")
        && let Some(key) = parse_hex_32(compile_hex)
    {
        return vec![key];
    }
    vec![RELEASE_PUBLIC_KEY]
}

fn build_updater_config(updates_dir: PathBuf, auto_check: bool) -> UpdaterConfig {
    let mut cfg = UpdaterConfig::new(APP_DISPLAY_NAME, env!("CARGO_PKG_VERSION"))
        .with_channels(BuildChannel::Stable, FEED_CHANNEL)
        .with_trust(TrustPolicy {
            ed25519_public_keys: resolve_public_keys(),
            signature_mode: SignatureMode::Required,
            enforce_monotonic_sequence: true,
            windows_publisher: WindowsPublisherPolicy::Disabled,
            ..Default::default()
        })
        .with_updates_dir(updates_dir)
        .with_resume_downloads(true);

    cfg.app_slug = APP_SLUG.to_owned();
    cfg.bundle_id = BUNDLE_ID.to_owned();
    cfg.initial_delay = Duration::from_secs(3);
    cfg.check_interval = Duration::from_secs(6 * 3600);
    cfg.auto_check = auto_check;
    // OpenCode style: silently download & verify in background, then let the user click
    // "Restart to Update" cleanly when ready — never interrupt an active dictation session.
    cfg.auto_install_on_ready = false;
    cfg.install_on_quit = false;
    cfg
}

pub(crate) enum QuitConsent {
    Service(Attempt),
    Portable,
}

fn is_parent_writable(exe: &Path) -> bool {
    exe.parent()
        .and_then(|root| root.parent())
        .is_some_and(crate::portable_updater::is_dir_writable)
}

/// Host controller bridging `rune_update::service::UpdaterService` (for per-user `setup.exe`
/// installs) and [`PortableUpdater`] (for portable ZIP & protected-parent installs) into
/// Win-Flow's orchestrator.
pub(crate) struct UpdaterHost {
    service: Option<UpdaterService>,
    portable: Option<crate::portable_updater::PortableUpdater>,
    captured: Arc<Mutex<Option<CapturedReleaseMeta>>>,
    ui_state: UpdateUiState,
    handoff_restarting: Option<String>,
    last_error: Option<String>,
}

impl UpdaterHost {
    pub(crate) fn start(
        updates_dir: PathBuf,
        auto_check: bool,
        waker: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let exe_path = std::env::current_exe().ok();
        let initial_state = UpdateUiState::initial(auto_check, exe_path.as_deref());

        if let UpdatePhase::Disabled { .. } = initial_state.phase {
            return Self {
                service: None,
                portable: None,
                captured: Arc::new(Mutex::new(None)),
                ui_state: initial_state,
                handoff_restarting: None,
                last_error: None,
            };
        }

        let Some(exe) = exe_path else {
            return Self {
                service: None,
                portable: None,
                captured: Arc::new(Mutex::new(None)),
                ui_state: UpdateUiState {
                    phase: UpdatePhase::Disabled {
                        reason: "Could not locate executable path.".to_owned(),
                    },
                    ..initial_state
                },
                handoff_restarting: None,
                last_error: None,
            };
        };

        let _ = std::fs::create_dir_all(&updates_dir);
        let cfg = build_updater_config(updates_dir.clone(), auto_check);
        let manifest_url =
            debug_manifest_override().unwrap_or_else(|| RELEASE_MANIFEST_URL.to_owned());

        Self::start_with_exe(exe, updates_dir, cfg, manifest_url, initial_state, waker)
    }

    fn start_with_exe(
        exe: PathBuf,
        updates_dir: PathBuf,
        cfg: UpdaterConfig,
        manifest_url: String,
        initial_state: UpdateUiState,
        waker: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let _ = std::fs::create_dir_all(&updates_dir);
        let captured = Arc::new(Mutex::new(None));
        let feed: Arc<dyn Feed> = Arc::new(WinFlowFeed::new(manifest_url, Arc::clone(&captured)));

        let is_installed = !is_portable_install(&exe);
        let use_service = is_installed && is_parent_writable(&exe);

        if !use_service {
            let portable = crate::portable_updater::PortableUpdater::start(
                exe,
                updates_dir,
                cfg,
                feed,
                Arc::clone(&captured),
                waker,
            );
            let mut host = Self {
                service: None,
                portable: Some(portable),
                captured,
                ui_state: initial_state,
                handoff_restarting: None,
                last_error: None,
            };
            host.refresh_ui_state();
            return host;
        }

        let store_path = updates_dir.join("updater-store.json");
        let store = Arc::new(FileUpdateStore::new(store_path));
        let hooks: Arc<dyn UpdateHooks> = Arc::new(WinFlowHooks {
            open_url: Arc::new(|_| {
                Err("In-app updates only: external browser redirects are disabled".to_owned())
            }),
        });

        let platform_cfg = cfg.clone();
        let platform_feed = Arc::clone(&feed);
        let platform_hooks = Arc::clone(&hooks);
        let platform_store = Arc::clone(&store);
        let force_owned = true;

        let make: MakePlatform = Box::new(move || {
            #[cfg(target_os = "windows")]
            let win_opts = WindowsOptions {
                product: Some(crate::winflow_product_spec()),
                relaunch_args: Some(Vec::new()),
                external_installer_url: None,
                force_owned,
                ..Default::default()
            };
            #[cfg(not(target_os = "windows"))]
            let win_opts = WindowsOptions::default();

            PlatformBuilder::new(exe.clone(), platform_cfg.clone())
                .feed(platform_feed.clone())
                .hooks(platform_hooks.clone())
                .store(platform_store.clone())
                .windows(win_opts)
                .build()
        });

        let service = UpdaterService::start(
            &cfg,
            make,
            Some(store),
            Some(hooks),
            None,
            Some(waker),
        );

        let mut host = Self {
            service: Some(service),
            portable: None,
            captured,
            ui_state: initial_state,
            handoff_restarting: None,
            last_error: None,
        };
        host.refresh_ui_state();
        host
    }

    pub(crate) fn state(&self) -> &UpdateUiState {
        &self.ui_state
    }

    pub(crate) fn is_downloading(&self) -> bool {
        matches!(self.ui_state.phase, UpdatePhase::Downloading { .. })
    }

    pub(crate) fn poll(&mut self) -> bool {
        if let Some(ref mut portable) = self.portable {
            let changed = portable.poll();
            self.refresh_ui_state();
            return changed;
        }
        let Some(svc) = self.service.as_mut() else {
            return false;
        };
        let prev_rev = svc.revision();
        let prev_prog = svc.progress_revision();
        let prev_phase = self.ui_state.phase.clone();
        let prev_downloaded = self.ui_state.downloaded_bytes;
        let _changed = svc.poll();

        if let Some(err) = svc.take_apply_error() {
            self.last_error = Some(err);
        }

        let rev_changed = svc.revision() != prev_rev || svc.progress_revision() != prev_prog;
        self.refresh_ui_state();
        rev_changed
            || self.ui_state.phase != prev_phase
            || self.ui_state.downloaded_bytes != prev_downloaded
    }

    pub(crate) fn check_now(&mut self) -> bool {
        self.last_error = None;
        if let Some(ref portable) = self.portable {
            portable.check();
            self.refresh_ui_state();
            return true;
        }
        let Some(svc) = self.service.as_mut() else {
            return false;
        };
        svc.check();
        self.refresh_ui_state();
        true
    }

    pub(crate) fn install_now(&mut self) -> bool {
        self.last_error = None;
        if let Some(ref portable) = self.portable {
            let ok = portable.install();
            self.refresh_ui_state();
            return ok;
        }
        let Some(svc) = self.service.as_mut() else {
            return false;
        };
        if let UpdatePhase::Ready { version } | UpdatePhase::Installed { version } =
            &self.ui_state.phase
        {
            self.handoff_restarting = Some(version.clone());
        }
        svc.install();
        self.refresh_ui_state();
        true
    }

    pub(crate) fn set_auto_check_enabled(&mut self, enabled: bool) {
        if let Some(ref portable) = self.portable {
            portable.set_auto_check_enabled(enabled);
        }
        if let Some(svc) = self.service.as_mut() {
            svc.set_auto_check_enabled(enabled);
        }
    }

    pub(crate) fn set_app_focused(&mut self, focused: bool) {
        if let Some(svc) = self.service.as_mut() {
            svc.set_app_focused(focused);
        }
    }

    pub(crate) fn pending_quit_consent(&self) -> Option<QuitConsent> {
        if let Some(ref portable) = self.portable {
            return portable.pending_quit_consent().then_some(QuitConsent::Portable);
        }
        self.service
            .as_ref()?
            .pending_quit_consent()
            .map(QuitConsent::Service)
    }

    pub(crate) fn approve_quit(&mut self, attempt: QuitConsent) {
        match attempt {
            QuitConsent::Portable => {
                if let Some(ref portable) = self.portable {
                    portable.approve_quit();
                }
            }
            QuitConsent::Service(a) => {
                if let Some(svc) = self.service.as_mut() {
                    svc.approve_quit(a);
                }
            }
        }
    }

    pub(crate) fn defer_quit(&mut self, attempt: QuitConsent) {
        self.handoff_restarting = None;
        match attempt {
            QuitConsent::Portable => {
                if let Some(ref portable) = self.portable {
                    portable.defer_quit();
                }
            }
            QuitConsent::Service(a) => {
                if let Some(svc) = self.service.as_mut() {
                    svc.defer_quit(a);
                }
            }
        }
    }

    pub(crate) fn take_handoff_quit(&mut self) -> bool {
        if let Some(ref portable) = self.portable {
            return portable.take_handoff_quit();
        }
        self.service
            .as_mut()
            .is_some_and(UpdaterService::take_handoff_quit)
    }

    pub(crate) fn shutdown(&mut self) {
        if let Some(mut portable) = self.portable.take() {
            portable.shutdown();
        }
        if let Some(mut svc) = self.service.take() {
            svc.finish_quit();
        }
    }

    fn refresh_ui_state(&mut self) {
        if let Some(ref portable) = self.portable {
            let p = portable.snapshot();
            self.ui_state = UpdateUiState {
                current_version: env!("CARGO_PKG_VERSION").to_owned(),
                phase: p.phase,
                notes: p.notes,
                downloaded_bytes: p.downloaded_bytes,
                total_bytes: p.total_bytes,
                progress_frac: p.progress_frac,
                is_portable: self.ui_state.is_portable,
            };
            return;
        }
        let Some(svc) = self.service.as_ref() else {
            return;
        };
        let snap = svc.snapshot();
        let captured = self.captured.lock().ok().and_then(|g| g.clone());

        #[allow(clippy::cast_possible_truncation)]
        let (mut downloaded, mut total, mut frac) = match snap.progress {
            Some(p) => {
                let ratio = p.fraction().unwrap_or(0.0);
                (
                    p.downloaded,
                    p.total,
                    (ratio * 1000.0).round().clamp(0.0, 1000.0) as u16,
                )
            }
            None => (0, 0, 0),
        };

        let phase = if let Some(ref restarting_ver) = self.handoff_restarting {
            match &snap.state {
                View::Error(msg) => {
                    self.handoff_restarting = None;
                    UpdatePhase::Error {
                        message: msg.clone(),
                    }
                }
                View::Idle | View::UpToDate | View::Checking => {
                    self.handoff_restarting = None;
                    self.map_view(&snap.state, captured.as_ref(), &mut downloaded, &mut total, &mut frac)
                }
                View::Installing(v) => UpdatePhase::Restarting { version: v.clone() },
                _ => UpdatePhase::Restarting {
                    version: restarting_ver.clone(),
                },
            }
        } else {
            self.map_view(&snap.state, captured.as_ref(), &mut downloaded, &mut total, &mut frac)
        };

        let notes = match &phase {
            UpdatePhase::Downloading { version }
            | UpdatePhase::Ready { version }
            | UpdatePhase::DownloadRequired { version, .. }
            | UpdatePhase::Installed { version }
            | UpdatePhase::Restarting { version } => captured
                .as_ref()
                .filter(|c| c.version == *version)
                .and_then(|c| c.notes.clone())
                .filter(|n| !n.trim().is_empty()),
            _ => None,
        };

        self.ui_state = UpdateUiState {
            current_version: snap.version.clone(),
            phase,
            notes,
            downloaded_bytes: downloaded,
            total_bytes: total,
            progress_frac: frac,
            is_portable: self.ui_state.is_portable,
        };
    }

    fn map_view(
        &self,
        view: &View,
        _captured: Option<&CapturedReleaseMeta>,
        _downloaded: &mut u64,
        _total: &mut u64,
        frac: &mut u16,
    ) -> UpdatePhase {
        match view {
            View::Starting => UpdatePhase::Idle,
            View::Disabled => UpdatePhase::Disabled {
                reason: "Automatic updates are unavailable in this environment.".to_owned(),
            },
            View::Idle => {
                if let Some(err) = self.last_error.as_ref() {
                    UpdatePhase::Error {
                        message: err.clone(),
                    }
                } else {
                    UpdatePhase::Idle
                }
            }
            View::Checking => UpdatePhase::Checking,
            View::Downloading(version) => UpdatePhase::Downloading {
                version: version.clone(),
            },
            View::UpToDate => UpdatePhase::UpToDate,
            View::Installed(version) => UpdatePhase::Installed {
                version: version.clone(),
            },
            View::Ready(version) => {
                *frac = 1000;
                UpdatePhase::Ready {
                    version: version.clone(),
                }
            }
            View::DownloadRequired(version) => UpdatePhase::Error {
                message: format!("Could not stage v{version} automatically. Click Retry to try again."),
            },
            View::Installing(version) => UpdatePhase::Restarting {
                version: version.clone(),
            },
            View::Error(message) => UpdatePhase::Error {
                message: message.clone(),
            },
        }
    }
}

/// Resolves an OS utility under `%SystemRoot%\System32` strictly so CWD/`PATH` cannot hijack it.
pub(crate) fn system32_exe(binary_name: &str) -> Result<PathBuf, String> {
    let sys_root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .ok_or_else(|| "SystemRoot environment variable is unset".to_owned())?;
    let candidate = PathBuf::from(sys_root).join("System32").join(binary_name);
    let meta = std::fs::symlink_metadata(&candidate)
        .map_err(|e| format!("System binary `{}` unavailable: {e}", candidate.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "Refusing non-regular System32 binary `{}`",
            candidate.display()
        ));
    }
    Ok(candidate)
}

/// Rejects shell/argument injection characters (`"`, whitespace, `%`, `\`, `;`, `&`, `|`, etc.)
/// and confirms the URL stays strictly within `anujbigdata/Win-Flow` releases.
pub(crate) fn validate_release_url(raw_url: &str) -> Result<&str, String> {
    let url = raw_url.trim();
    if url.is_empty() || url.len() > 512 {
        return Err("Invalid release URL length".to_owned());
    }
    let allowed_origin = url.starts_with("https://github.com/anujbigdata/Win-Flow/")
        || (cfg!(debug_assertions) && url.starts_with("http://127.0.0.1:"));
    if !allowed_origin {
        return Err(format!("Blocked unexpected release URL `{url}`"));
    }
    let all_safe_chars = url.bytes().all(|b| {
        matches!(
            b,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b':'
                | b'/'
                | b'?'
                | b'#'
                | b'='
                | b'+'
        )
    });
    if !all_safe_chars {
        return Err("Blocked disallowed characters in release URL".to_owned());
    }
    Ok(url)
}

/// Validates and opens an external release/installer URL in the user's default Windows browser
/// via pinned `%SystemRoot%\System32\rundll32.exe`.
pub(crate) fn open_release_url_in_browser(raw_url: &str) -> Result<(), String> {
    let url = validate_release_url(raw_url)?;

    #[cfg(target_os = "windows")]
    {
        let rundll32 = system32_exe("rundll32.exe")?;
        std::process::Command::new(rundll32)
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| format!("Could not open browser: {e}"))?;
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    {
        Err("Browser opening is only implemented on Windows".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_public_key_parses_cleanly() {
        let keys = resolve_public_keys();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0], RELEASE_PUBLIC_KEY);
        assert_eq!(
            parse_hex_32("10dfb12141ad319c68085f81068e41806f775a62db78cb0efa96cb211f38c0b5"),
            Some(RELEASE_PUBLIC_KEY)
        );
        assert!(parse_hex_32("not-hex").is_none());
    }

    #[test]
    fn release_url_validation_blocks_command_and_path_injection() {
        assert!(validate_release_url(RELEASE_PAGE_URL).is_ok());
        assert!(validate_release_url("https://github.com/anujbigdata/Win-Flow/releases/tag/v0.1.1").is_ok());
        assert!(validate_release_url("https://github.com/anujbigdata/Win-Flow/x\" calc.exe").is_err());
        assert!(validate_release_url("https://github.com/anujbigdata/Win-Flow/%COMSPEC%").is_err());
        assert!(validate_release_url("https://github.com/anujbigdata/Win-Flow/a&calc.exe").is_err());
        assert!(validate_release_url("https://evil.example.com/Win-Flow/latest").is_err());
    }

    #[test]
    fn cargo_target_paths_are_detected_for_dev_guard() {
        assert!(is_cargo_target_exe(Path::new(
            r"C:\repo\target\debug\winflow-app.exe"
        )));
        assert!(is_cargo_target_exe(Path::new(
            r"C:\repo\target\release\winflow-app.exe"
        )));
        assert!(!is_cargo_target_exe(Path::new(
            r"C:\Users\Test\AppData\Local\Programs\Win-Flow\winflow-app.exe"
        )));
        assert!(!is_cargo_target_exe(Path::new(
            r"D:\Tools\Win-Flow-Portable\winflow-app.exe"
        )));
    }

    #[test]
    fn updater_config_passes_rune_update_validation() {
        let tmp = std::env::temp_dir().join("winflow-updater-cfg-test");
        let cfg = build_updater_config(tmp, true);
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.app_slug, "winflow");
        assert_eq!(cfg.feed_channel, "stable");
        assert_eq!(cfg.trust.signature_mode, SignatureMode::Required);
        assert!(cfg.trust.enforce_monotonic_sequence);
        assert!(!cfg.auto_install_on_ready);
        assert!(!cfg.install_on_quit);
    }

    #[test]
    fn progress_caption_formats_human_readable_sizes() {
        let state = UpdateUiState {
            current_version: "0.1.0".to_owned(),
            phase: UpdatePhase::Downloading {
                version: "0.1.1".to_owned(),
            },
            notes: None,
            downloaded_bytes: 12 * 1024 * 1024,
            total_bytes: 36 * 1024 * 1024,
            progress_frac: 333,
            is_portable: false,
        };
        assert_eq!(
            state.progress_caption().as_deref(),
            Some("12.0 MB / 36.0 MB (33%)")
        );
    }

    #[test]
    fn signed_manifest_verification_rejects_tampering_and_wrong_identity() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        use rune_update::engine::UpdateEngine;
        use rune_update::model::{Checksum, InstallKind, TargetArch, TargetOs, TargetPlatform};
        use rune_update::packaging::manifest::{
            ManifestBuildInput, TargetArtifactInput, build_and_sign_manifest, generate_keypair,
        };
        use rune_update::store::MemoryUpdateStore;
        use rune_update::transport::UreqTransport;

        let kp = generate_keypair().expect("ed25519 keypair");
        let zip_sha = Checksum::Sha256([0x42; 32]);
        let signed_input = ManifestBuildInput {
            app: APP_SLUG.to_owned(),
            artifact: APP_ARTIFACT.to_owned(),
            channel: FEED_CHANNEL.to_owned(),
            sequence: 99_000_000,
            version: "99.0.0".to_owned(),
            rollout_percent: 100,
            required: false,
            notes: Some("Security & auto-update release".to_owned()),
            targets: vec![TargetArtifactInput {
                target_key: "windows-x86_64".to_owned(),
                url: "http://127.0.0.1:9/Win-Flow-v99.0.0-windows-x86_64.zip".to_owned(),
                size: 1234,
                checksum: zip_sha,
                patches: Vec::new(),
            }],
        };

        let valid_json =
            build_and_sign_manifest(&signed_input, Some(kp.secret_key())).expect("signed manifest");
        let unsigned_json =
            build_and_sign_manifest(&signed_input, None).expect("unsigned manifest");
        let tampered_json = valid_json.replacen("99.0.0", "99.0.9", 1);

        let mut wrong_app_input = signed_input.clone();
        wrong_app_input.app = "impostor-app".to_owned();
        let wrong_app_json =
            build_and_sign_manifest(&wrong_app_input, Some(kp.secret_key())).expect("wrong app");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let server = std::thread::spawn(move || {
            for body in [valid_json, unsigned_json, tampered_json, wrong_app_json] {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(resp.as_bytes()).expect("write response");
            }
        });

        let url = format!("http://{addr}/latest.json");
        let platform = TargetPlatform {
            os: TargetOs::Windows,
            arch: TargetArch::X86_64,
            install: InstallKind::WindowsBundle,
        };

        let make_engine = |endpoint: &str| {
            let mut cfg = build_updater_config(
                std::env::temp_dir().join("winflow-manifest-test"),
                true,
            );
            cfg.trust.ed25519_public_keys = vec![kp.public_key];
            let captured = Arc::new(Mutex::new(None));
            let feed = Arc::new(WinFlowFeed::new(endpoint.to_owned(), Arc::clone(&captured)));
            let engine = UpdateEngine::new(
                cfg,
                feed,
                Arc::new(UreqTransport::new()),
                Arc::new(MemoryUpdateStore::default()),
            );
            (engine, captured)
        };

        // 1. Valid Ed25519-signed manifest succeeds and captures notes.
        let (engine_ok, cap_ok) = make_engine(&url);
        let outcome = engine_ok
            .check_feed_required(platform, &["windows-x86_64"])
            .expect("valid signed manifest accepted");
        assert!(matches!(outcome, FeedOutcome::Available(_)));
        let cap_meta = cap_ok.lock().expect("cap").clone().expect("captured");
        assert_eq!(cap_meta.version, "99.0.0");
        assert_eq!(
            cap_meta.notes.as_deref(),
            Some("Security & auto-update release")
        );

        // 2. Unsigned manifest is rejected under SignatureMode::Required.
        let (engine_unsigned, _) = make_engine(&url);
        assert!(
            engine_unsigned
                .check_feed_required(platform, &["windows-x86_64"])
                .is_err()
        );

        // 3. Tampered manifest fails Ed25519 signature verification.
        let (engine_tampered, _) = make_engine(&url);
        assert!(
            engine_tampered
                .check_feed_required(platform, &["windows-x86_64"])
                .is_err()
        );

        // 4. Wrong-app manifest fails expected identity verification.
        let (engine_wrong_app, _) = make_engine(&url);
        assert!(
            engine_wrong_app
                .check_feed_required(platform, &["windows-x86_64"])
                .is_err()
        );

        server.join().expect("server thread");
    }

    #[test]
    fn sandbox_handoff_child() {
        let Ok(sandbox_exe) = std::env::var("WINFLOW_SANDBOX_EXE") else {
            return;
        };
        if std::env::var("WINFLOW_SANDBOX_CHILD_HANDOFF").as_deref() != Ok("1") {
            return;
        }
        let updates_dir = PathBuf::from(
            std::env::var("WINFLOW_SANDBOX_UPDATES_DIR").expect("WINFLOW_SANDBOX_UPDATES_DIR"),
        );
        let manifest_url =
            std::env::var("WINFLOW_SANDBOX_MANIFEST_URL").expect("WINFLOW_SANDBOX_MANIFEST_URL");

        let mut cfg = build_updater_config(updates_dir.clone(), false);
        cfg.trust.ed25519_public_keys = resolve_public_keys();

        let initial = UpdateUiState::initial(false, Some(Path::new(&sandbox_exe)));
        let notified = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let wake_flag = Arc::clone(&notified);
        let mut host = UpdaterHost::start_with_exe(
            PathBuf::from(&sandbox_exe),
            updates_dir,
            cfg,
            manifest_url,
            initial,
            Arc::new(move || {
                let (m, cv) = &*wake_flag;
                let mut g = m.lock().expect("wake lock");
                *g = true;
                cv.notify_all();
            }),
        );

        let wait_wake = || {
            let (m, cv) = &*notified;
            let mut g = m.lock().expect("wait lock");
            while !*g {
                let (next, res) = cv.wait_timeout(g, Duration::from_millis(100)).expect("wait");
                g = next;
                if res.timed_out() {
                    break;
                }
            }
            *g = false;
        };

        assert!(host.check_now());
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            host.poll();
            if let UpdatePhase::Ready { ref version } = host.state().phase {
                assert_eq!(version, "0.1.1");
                assert!(host.state().notes.is_some());
                break;
            }
            if let UpdatePhase::Error { ref message } = host.state().phase {
                panic!("sandbox updater error before ready: {message}");
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for Ready(0.1.1), last phase: {:?}",
                host.state().phase
            );
            wait_wake();
        }

        assert!(host.install_now());
        let install_deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            host.poll();
            if let Some(attempt) = host.pending_quit_consent() {
                host.approve_quit(attempt);
                host.poll();
            }
            if host.take_handoff_quit() {
                break;
            }
            if let UpdatePhase::Error { ref message } = host.state().phase {
                panic!("sandbox updater error during install: {message}");
            }
            assert!(
                std::time::Instant::now() < install_deadline,
                "timed out waiting for handoff_quit, last phase: {:?}",
                host.state().phase
            );
            wait_wake();
        }
    }
}
