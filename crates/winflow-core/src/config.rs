//! User preferences, language modes, and trigger configuration.

use serde::{Deserialize, Serialize};

/// Supported offline dictation languages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageMode {
    /// Automatically detects and handles English, Hindi, and Hinglish together.
    #[default]
    Auto,
    English,
    Hindi,
    Hinglish,
}

impl LanguageMode {
    /// Human-readable label shown in dashboard & tray menus.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto (All 3)",
            Self::English => "English",
            Self::Hindi => "Hindi",
            Self::Hinglish => "Hinglish",
        }
    }

    /// Compact badge rendered inside the floating HUD pill.
    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::Auto => "AUTO",
            Self::English => "EN",
            Self::Hindi => "HI",
            Self::Hinglish => "HING",
        }
    }

    /// Cycles through Auto + the 3 explicit languages for quick HUD/tray switching.
    pub const fn cycle_next(self) -> Self {
        match self {
            Self::Auto => Self::English,
            Self::English => Self::Hindi,
            Self::Hindi => Self::Hinglish,
            Self::Hinglish => Self::Auto,
        }
    }
}

/// Output script preference when dictating in Hinglish.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HinglishScript {
    /// Native TinyASR `hi` output: Devanagari Hindi with inline Latin English words.
    #[default]
    MixedDevanagari,
    /// Romanized Hinglish transliterated into Latin script while keeping English words verbatim.
    RomanizedLatin,
}

impl HinglishScript {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::MixedDevanagari => "Devanagari + English",
            Self::RomanizedLatin => "Romanized Latin",
        }
    }
}

/// Caps Lock trigger ergonomics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CapsLockMode {
    /// Hold (>= `hold_threshold_ms`) for push-to-talk, or quick tap for hands-free toggle.
    #[default]
    Hybrid,
    /// Record only while Caps Lock is held down.
    HoldOnly,
    /// Toggle recording on/off with each Caps Lock press.
    TapToggle,
}

impl CapsLockMode {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Hybrid => "Hybrid (Hold or Tap)",
            Self::HoldOnly => "Hold to Talk",
            Self::TapToggle => "Tap to Toggle",
        }
    }
}

/// How finalized dictation is inserted into an active editable window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InjectionMethod {
    /// Temporarily place text on the clipboard and dispatch `Ctrl+V`.
    #[default]
    AutoClipboardPaste,
    /// Emit UTF-16 `KEYEVENTF_UNICODE` keystrokes without touching the clipboard.
    DirectUnicodeTyping,
    /// Always copy to the clipboard without sending paste/keystrokes.
    ClipboardOnly,
}

/// Floating pill HUD screen anchor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HudPosition {
    #[default]
    BottomCenter,
    TopCenter,
}

/// UI color theme preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreference {
    #[default]
    System,
    Dark,
    Light,
}

fn default_hold_threshold_ms() -> u64 {
    350
}

fn default_toast_duration_ms() -> u64 {
    2200
}

fn default_max_history_entries() -> usize {
    500
}

fn default_idle_unload_secs() -> u64 {
    45
}

pub fn default_enabled_languages() -> Vec<String> {
    vec!["en".to_owned(), "hi-Deva".to_owned(), "hi".to_owned()]
}

/// Hardware GPU preference for Win-Flow's DX12 UI renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuPreference {
    /// Use a Dedicated (`DiscreteGpu`) GPU whenever present; fall back seamlessly to
    /// `IntegratedGpu` on single-GPU systems.
    #[default]
    PreferDiscrete,
    /// Prefer an Integrated (`IntegratedGpu`) GPU for lower battery draw when available.
    PreferIntegrated,
    /// Use Rune's default policy (whichever GPU drives the primary Windows display).
    PrimaryDisplay,
}

impl GpuPreference {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::PreferDiscrete => "Dedicated GPU (Auto)",
            Self::PreferIntegrated => "Integrated GPU",
            Self::PrimaryDisplay => "Primary Display",
        }
    }
}

pub const CURRENT_CONFIG_VERSION: u32 = 3;

fn default_true() -> bool {
    true
}

/// Top-level persisted user settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    #[serde(default)]
    pub config_version: u32,
    pub language: LanguageMode,
    pub hinglish_script: HinglishScript,
    pub caps_lock_mode: CapsLockMode,
    #[serde(default = "default_hold_threshold_ms")]
    pub hold_threshold_ms: u64,
    #[serde(default = "default_true")]
    pub auto_lid_in_hinglish: bool,
    pub injection_method: InjectionMethod,
    #[serde(default = "default_true")]
    pub restore_clipboard_after_paste: bool,
    pub paste_in_unrecognized_apps: bool,
    #[serde(default)]
    pub show_live_preview_in_hud: bool,
    #[serde(default = "default_toast_duration_ms")]
    pub toast_duration_ms: u64,
    pub hud_position: HudPosition,
    pub theme: ThemePreference,
    #[serde(default)]
    pub gpu_preference: GpuPreference,
    pub selected_mic_id: Option<String>,
    pub sound_effects: bool,
    pub low_ram_mode: bool,
    #[serde(default = "default_idle_unload_secs")]
    pub idle_unload_secs: u64,
    #[serde(default = "default_enabled_languages")]
    pub enabled_languages: Vec<String>,
    #[serde(default)]
    pub selected_extra_language: Option<String>,
    pub launch_at_login: bool,
    #[serde(default = "default_max_history_entries")]
    pub max_history_entries: usize,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub onboarding_completed: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            config_version: CURRENT_CONFIG_VERSION,
            language: LanguageMode::Auto,
            hinglish_script: HinglishScript::MixedDevanagari,
            caps_lock_mode: CapsLockMode::Hybrid,
            hold_threshold_ms: default_hold_threshold_ms(),
            auto_lid_in_hinglish: true,
            injection_method: InjectionMethod::AutoClipboardPaste,
            restore_clipboard_after_paste: true,
            paste_in_unrecognized_apps: false,
            show_live_preview_in_hud: false,
            toast_duration_ms: default_toast_duration_ms(),
            hud_position: HudPosition::BottomCenter,
            theme: ThemePreference::System,
            gpu_preference: GpuPreference::PreferDiscrete,
            selected_mic_id: None,
            sound_effects: false,
            low_ram_mode: false,
            idle_unload_secs: default_idle_unload_secs(),
            enabled_languages: default_enabled_languages(),
            selected_extra_language: None,
            launch_at_login: false,
            max_history_entries: default_max_history_entries(),
            auto_check_updates: true,
            onboarding_completed: false,
        }
    }
}

impl AppSettings {
    /// Serializes settings as pretty JSON.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parses settings from JSON, upgrading partial configs with defaults and clamping bounds.
    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        let mut settings: Self = serde_json::from_str(raw)?;
        settings.sanitize();
        Ok(settings)
    }

    /// Clamps numeric durations/limits and strips control characters from untrusted config values.
    pub fn sanitize(&mut self) {
        self.hold_threshold_ms = self.hold_threshold_ms.clamp(120, 1200);
        self.toast_duration_ms = self.toast_duration_ms.clamp(800, 6000);
        self.max_history_entries = self.max_history_entries.clamp(20, 5000);
        if self.idle_unload_secs > 3600 {
            self.idle_unload_secs = 3600;
        }
        let mut cleaned_langs: Vec<String> = Vec::new();
        for code in self.enabled_languages.drain(..) {
            let trimmed: String = code.chars().filter(|c| !c.is_control()).take(32).collect();
            let trimmed = trimmed.trim().to_owned();
            if !trimmed.is_empty() && !cleaned_langs.contains(&trimmed) {
                cleaned_langs.push(trimmed);
            }
        }
        if cleaned_langs.is_empty() {
            cleaned_langs = default_enabled_languages();
        }
        self.enabled_languages = cleaned_langs;
        if let Some(extra) = self.selected_extra_language.take() {
            let trimmed: String = extra.chars().filter(|c| !c.is_control()).take(32).collect();
            let trimmed = trimmed.trim().to_owned();
            if !trimmed.is_empty() {
                self.selected_extra_language = Some(trimmed);
            }
        }
        if let Some(id) = self.selected_mic_id.take() {
            let cleaned: String = id
                .chars()
                .filter(|c| !c.is_control())
                .take(512)
                .collect();
            let trimmed = cleaned.trim().to_owned();
            if !trimmed.is_empty() {
                self.selected_mic_id = Some(trimmed);
            }
        }
    }

    /// Upgrades pre-v3 persisted configs so existing installations keep their setup and get Auto mode.
    pub fn upgrade_legacy(&mut self) -> bool {
        self.sanitize();
        if self.config_version < CURRENT_CONFIG_VERSION {
            if self.config_version < 2 && self.language == LanguageMode::English {
                self.language = LanguageMode::Auto;
            }
            if !self.onboarding_completed {
                self.onboarding_completed = true;
            }
            self.config_version = CURRENT_CONFIG_VERSION;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_upgrades_with_sensible_defaults() {
        let partial = r#"{"language": "Hinglish"}"#;
        let mut parsed = AppSettings::from_json(partial).expect("parse partial config");
        assert_eq!(parsed.language, LanguageMode::Hinglish);
        assert_eq!(parsed.hold_threshold_ms, 350);
        assert!(parsed.restore_clipboard_after_paste);
        assert!(!parsed.paste_in_unrecognized_apps);
        assert!(parsed.auto_check_updates);
        assert!(!parsed.onboarding_completed);
        assert!(parsed.upgrade_legacy());
        assert!(parsed.onboarding_completed);
        assert_eq!(parsed.language, LanguageMode::Hinglish);
        assert_eq!(parsed.config_version, CURRENT_CONFIG_VERSION);

        let v2_existing = r#"{"config_version": 2, "language": "English"}"#;
        let mut upgraded_v2 = AppSettings::from_json(v2_existing).expect("parse v2 config");
        assert!(upgraded_v2.upgrade_legacy());
        assert!(upgraded_v2.onboarding_completed);
        assert_eq!(upgraded_v2.language, LanguageMode::English);

        let legacy_default = r#"{"language": "English"}"#;
        let mut legacy = AppSettings::from_json(legacy_default).expect("parse legacy config");
        assert!(legacy.upgrade_legacy());
        assert_eq!(legacy.language, LanguageMode::Auto);
        assert_eq!(legacy.gpu_preference, GpuPreference::PreferDiscrete);

        let fresh = AppSettings::default();
        assert!(!fresh.onboarding_completed);
        assert_eq!(fresh.config_version, CURRENT_CONFIG_VERSION);
    }

    #[test]
    fn language_cycle_covers_all_modes() {
        assert_eq!(LanguageMode::Auto.cycle_next(), LanguageMode::English);
        assert_eq!(LanguageMode::English.cycle_next(), LanguageMode::Hindi);
        assert_eq!(LanguageMode::Hindi.cycle_next(), LanguageMode::Hinglish);
        assert_eq!(LanguageMode::Hinglish.cycle_next(), LanguageMode::Auto);
    }

    #[test]
    fn sanitize_clamps_untrusted_config_values() {
        let raw = r#"{
            "hold_threshold_ms": 999999,
            "toast_duration_ms": 1,
            "max_history_entries": 9999999,
            "selected_mic_id": "  mic\u0000\u001b1  "
        }"#;
        let parsed = AppSettings::from_json(raw).expect("parse untrusted");
        assert_eq!(parsed.hold_threshold_ms, 1200);
        assert_eq!(parsed.toast_duration_ms, 800);
        assert_eq!(parsed.max_history_entries, 5000);
        assert_eq!(parsed.selected_mic_id.as_deref(), Some("mic1"));
    }
}
