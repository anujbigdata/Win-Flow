//! Deterministic dictation lifecycle state machine for Win-Flow.

use crate::config::{AppSettings, CapsLockMode, HinglishScript, InjectionMethod, LanguageMode};
use crate::dictionary::DictionaryStore;
use crate::history::{DeliveryOutcome, TranscriptEntry, compute_wpm, count_words};
use crate::ids::{DurationMs, TranscriptId, UnixMs};

/// Classification of the active Windows foreground target captured when dictation runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    /// Confirmed editable text input, editor, browser input, or terminal.
    Editable { app_name: String },
    /// No app open, desktop/taskbar, or read-only surface -> automatic clipboard fallback.
    NonEditable { reason: String },
    /// Foreground window could not be introspected via UIA/caret; policy decides paste vs copy.
    Unknown { app_name: String },
}

/// Visual state rendered by the floating Rune HUD pill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastKind {
    CopiedToClipboard,
    Info,
    Error,
}

/// UI snapshot pushed to the non-activating Rune overlay (`Hud`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HudPresentation {
    #[default]
    Hidden,
    Listening {
        language: LanguageMode,
        locked_hands_free: bool,
        partial_text: String,
        started_ms: u64,
    },
    Processing {
        language: LanguageMode,
        latest_partial: String,
    },
    Toast {
        kind: ToastKind,
        title: String,
        detail: String,
    },
}

/// Events fed into [`DictationMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineInput {
    CapsDown { now_ms: u64 },
    CapsUp { now_ms: u64 },
    CancelKey { now_ms: u64 },
    StartFromUi { now_ms: u64 },
    StopFromUi { now_ms: u64 },
    FocusProbeReady(FocusTarget),
    AsrPartial { text: String },
    AsrFinished {
        raw_text: String,
        detected_lang_code: String,
        resolved_language: LanguageMode,
        duration_ms: DurationMs,
        created_at_unix_ms: UnixMs,
        now_ms: u64,
    },
    AsrFailed { message: String, now_ms: u64 },
    CycleLanguage,
    Tick { now_ms: u64 },
    UpdateSettings(AppSettings),
}

/// Side effects emitted by [`DictationMachine::step`] for the app runtime to execute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineEffect {
    StartAudioCapture,
    StopAudioCapture,
    StartAsrSession {
        language: LanguageMode,
        hinglish_script: HinglishScript,
        auto_lid: bool,
        context_phrases: Vec<String>,
    },
    FinishAsrSession,
    CancelAsrSession,
    ProbeFocusTarget,
    DeliverToTarget {
        text: String,
        app_name: String,
        method: InjectionMethod,
        restore_clipboard: bool,
    },
    CopyToClipboard {
        text: String,
    },
    RecordTranscript(TranscriptEntry),
    HudChanged(HudPresentation),
    ScheduleWakeAt(u64),
}

struct AsrCompletion {
    raw_text: String,
    detected_lang_code: String,
    resolved_language: LanguageMode,
    duration_ms: DurationMs,
    created_at_unix_ms: UnixMs,
    now_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Listening {
        started_ms: u64,
        cap_down: bool,
        locked_hands_free: bool,
        partial_text: String,
        target_snapshot: Option<FocusTarget>,
    },
    Finalizing {
        partial_text: String,
        target_snapshot: Option<FocusTarget>,
    },
    Toast {
        expires_ms: u64,
    },
}

/// Pure, deterministic coordinator connecting Caps Lock input, audio, TinyASR, focus probing,
/// HUD presentation, and clipboard/injection delivery.
#[derive(Clone, Debug)]
pub struct DictationMachine {
    settings: AppSettings,
    phase: Phase,
}

impl DictationMachine {
    pub fn new(mut settings: AppSettings) -> Self {
        settings.sanitize();
        Self {
            settings,
            phase: Phase::Idle,
        }
    }

    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    pub fn is_listening(&self) -> bool {
        matches!(self.phase, Phase::Listening { .. })
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.phase, Phase::Listening { .. } | Phase::Finalizing { .. })
    }

    /// Processes one event and returns ordered effects for the host runtime.
    pub fn step(
        &mut self,
        input: MachineInput,
        dictionary: &DictionaryStore,
    ) -> Vec<MachineEffect> {
        let mut effects = Vec::new();

        match input {
            MachineInput::UpdateSettings(mut next) => {
                next.sanitize();
                self.settings = next;
            }
            MachineInput::CycleLanguage => {
                self.settings.language = self.settings.language.cycle_next();
                if let Phase::Listening {
                    locked_hands_free,
                    partial_text,
                    started_ms,
                    ..
                } = &self.phase
                {
                    effects.push(MachineEffect::HudChanged(HudPresentation::Listening {
                        language: self.settings.language,
                        locked_hands_free: *locked_hands_free,
                        partial_text: partial_text.clone(),
                        started_ms: *started_ms,
                    }));
                }
            }
            MachineInput::CapsDown { now_ms } => {
                self.on_caps_down(now_ms, dictionary, &mut effects);
            }
            MachineInput::CapsUp { now_ms } => {
                self.on_caps_up(now_ms, &mut effects);
            }
            MachineInput::StartFromUi { now_ms } => {
                if matches!(self.phase, Phase::Idle | Phase::Toast { .. }) {
                    self.start_listening(now_ms, false, true, dictionary, &mut effects);
                }
            }
            MachineInput::StopFromUi { .. } => {
                if matches!(self.phase, Phase::Listening { .. }) {
                    self.enter_finalizing(&mut effects);
                }
            }
            MachineInput::CancelKey { .. } => {
                self.cancel_active(&mut effects);
            }
            MachineInput::FocusProbeReady(target) => match &mut self.phase {
                Phase::Listening {
                    target_snapshot, ..
                }
                | Phase::Finalizing {
                    target_snapshot, ..
                } => {
                    *target_snapshot = Some(target);
                }
                Phase::Idle | Phase::Toast { .. } => {}
            },
            MachineInput::AsrPartial { text } => {
                if let Phase::Listening {
                    locked_hands_free,
                    partial_text,
                    started_ms,
                    ..
                } = &mut self.phase
                    && *partial_text != text
                {
                    *partial_text = text.clone();
                    effects.push(MachineEffect::HudChanged(HudPresentation::Listening {
                        language: self.settings.language,
                        locked_hands_free: *locked_hands_free,
                        partial_text: text,
                        started_ms: *started_ms,
                    }));
                }
            }
            MachineInput::AsrFinished {
                raw_text,
                detected_lang_code,
                resolved_language,
                duration_ms,
                created_at_unix_ms,
                now_ms,
            } => {
                self.on_asr_finished(
                    AsrCompletion {
                        raw_text,
                        detected_lang_code,
                        resolved_language,
                        duration_ms,
                        created_at_unix_ms,
                        now_ms,
                    },
                    dictionary,
                    &mut effects,
                );
            }
            MachineInput::AsrFailed { message, now_ms } => {
                if self.is_busy() {
                    effects.push(MachineEffect::StopAudioCapture);
                    effects.push(MachineEffect::CancelAsrSession);
                }
                let expires_ms = now_ms.saturating_add(self.settings.toast_duration_ms);
                self.phase = Phase::Toast { expires_ms };
                effects.push(MachineEffect::HudChanged(HudPresentation::Toast {
                    kind: ToastKind::Error,
                    title: "Dictation failed".to_owned(),
                    detail: message,
                }));
                effects.push(MachineEffect::ScheduleWakeAt(expires_ms));
            }
            MachineInput::Tick { now_ms } => {
                if let Phase::Toast { expires_ms } = self.phase
                    && now_ms >= expires_ms
                {
                    self.phase = Phase::Idle;
                    effects.push(MachineEffect::HudChanged(HudPresentation::Hidden));
                }
            }
        }

        effects
    }

    fn start_listening(
        &mut self,
        now_ms: u64,
        cap_down: bool,
        locked_hands_free: bool,
        dictionary: &DictionaryStore,
        effects: &mut Vec<MachineEffect>,
    ) {
        self.phase = Phase::Listening {
            started_ms: now_ms,
            cap_down,
            locked_hands_free,
            partial_text: String::new(),
            target_snapshot: None,
        };
        effects.push(MachineEffect::StartAudioCapture);
        effects.push(MachineEffect::StartAsrSession {
            language: self.settings.language,
            hinglish_script: self.settings.hinglish_script,
            auto_lid: self.settings.language == LanguageMode::Auto
                || (self.settings.auto_lid_in_hinglish
                    && self.settings.language == LanguageMode::Hinglish),
            context_phrases: dictionary.context_phrases(),
        });
        effects.push(MachineEffect::ProbeFocusTarget);
        effects.push(MachineEffect::HudChanged(HudPresentation::Listening {
            language: self.settings.language,
            locked_hands_free,
            partial_text: String::new(),
            started_ms: now_ms,
        }));
    }

    fn on_caps_down(
        &mut self,
        now_ms: u64,
        dictionary: &DictionaryStore,
        effects: &mut Vec<MachineEffect>,
    ) {
        match &mut self.phase {
            Phase::Idle | Phase::Toast { .. } => {
                let locked_hands_free = self.settings.caps_lock_mode == CapsLockMode::TapToggle;
                self.start_listening(now_ms, true, locked_hands_free, dictionary, effects);
            }
            Phase::Listening {
                cap_down,
                locked_hands_free,
                ..
            } => {
                // Ignore OS key auto-repeat while Caps Lock is physically held.
                if *cap_down {
                    return;
                }
                if *locked_hands_free {
                    self.enter_finalizing(effects);
                } else {
                    *cap_down = true;
                }
            }
            Phase::Finalizing { .. } => {
                // Ignore key presses while the second-pass decoder is flushing (<150 ms).
            }
        }
    }

    fn on_caps_up(&mut self, now_ms: u64, effects: &mut Vec<MachineEffect>) {
        let should_finalize = match &mut self.phase {
            Phase::Listening {
                started_ms,
                cap_down,
                locked_hands_free,
                partial_text,
                ..
            } => {
                if !*cap_down {
                    return;
                }
                *cap_down = false;

                match self.settings.caps_lock_mode {
                    CapsLockMode::HoldOnly => true,
                    CapsLockMode::TapToggle => false,
                    CapsLockMode::Hybrid => {
                        if *locked_hands_free {
                            false
                        } else if now_ms.saturating_sub(*started_ms)
                            < self.settings.hold_threshold_ms
                        {
                            *locked_hands_free = true;
                            effects.push(MachineEffect::HudChanged(
                                HudPresentation::Listening {
                                    language: self.settings.language,
                                    locked_hands_free: true,
                                    partial_text: partial_text.clone(),
                                    started_ms: *started_ms,
                                },
                            ));
                            false
                        } else {
                            true
                        }
                    }
                }
            }
            _ => false,
        };

        if should_finalize {
            self.enter_finalizing(effects);
        }
    }

    fn enter_finalizing(&mut self, effects: &mut Vec<MachineEffect>) {
        let previous = std::mem::replace(&mut self.phase, Phase::Idle);
        let (partial_text, target_snapshot) = match previous {
            Phase::Listening {
                partial_text,
                target_snapshot,
                ..
            } => (partial_text, target_snapshot),
            other => {
                self.phase = other;
                return;
            }
        };

        self.phase = Phase::Finalizing {
            partial_text: partial_text.clone(),
            target_snapshot,
        };
        effects.push(MachineEffect::StopAudioCapture);
        effects.push(MachineEffect::ProbeFocusTarget);
        effects.push(MachineEffect::FinishAsrSession);
        effects.push(MachineEffect::HudChanged(HudPresentation::Processing {
            language: self.settings.language,
            latest_partial: partial_text,
        }));
    }

    fn cancel_active(&mut self, effects: &mut Vec<MachineEffect>) {
        match self.phase {
            Phase::Listening { .. } => {
                self.phase = Phase::Idle;
                effects.push(MachineEffect::StopAudioCapture);
                effects.push(MachineEffect::CancelAsrSession);
                effects.push(MachineEffect::HudChanged(HudPresentation::Hidden));
            }
            Phase::Finalizing { .. } => {
                self.phase = Phase::Idle;
                effects.push(MachineEffect::CancelAsrSession);
                effects.push(MachineEffect::HudChanged(HudPresentation::Hidden));
            }
            Phase::Toast { .. } => {
                self.phase = Phase::Idle;
                effects.push(MachineEffect::HudChanged(HudPresentation::Hidden));
            }
            Phase::Idle => {}
        }
    }

    fn on_asr_finished(
        &mut self,
        completion: AsrCompletion,
        dictionary: &DictionaryStore,
        effects: &mut Vec<MachineEffect>,
    ) {
        let AsrCompletion {
            raw_text,
            detected_lang_code,
            resolved_language,
            duration_ms,
            created_at_unix_ms,
            now_ms,
        } = completion;
        let target_snapshot = match std::mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Finalizing {
                target_snapshot, ..
            }
            | Phase::Listening {
                target_snapshot, ..
            } => target_snapshot,
            other => {
                self.phase = other;
                return;
            }
        };

        let formatted = dictionary.apply(&raw_text);
        if formatted.trim().is_empty() {
            if duration_ms.get() >= 900 {
                let expires_ms = now_ms.saturating_add(self.settings.toast_duration_ms.min(1800));
                self.phase = Phase::Toast { expires_ms };
                effects.push(MachineEffect::HudChanged(HudPresentation::Toast {
                    kind: ToastKind::Info,
                    title: "No speech detected".to_owned(),
                    detail: "Check microphone or speak closer while CapsLock is active".to_owned(),
                }));
                effects.push(MachineEffect::ScheduleWakeAt(expires_ms));
            } else {
                effects.push(MachineEffect::HudChanged(HudPresentation::Hidden));
            }
            return;
        }

        let word_count = count_words(&formatted);
        let wpm = compute_wpm(word_count, duration_ms);
        let delivery = self.resolve_delivery(target_snapshot, &formatted, now_ms, effects);

        effects.push(MachineEffect::RecordTranscript(TranscriptEntry {
            id: TranscriptId::ZERO,
            created_at_unix_ms,
            language: resolved_language,
            detected_lang_code,
            text: formatted,
            raw_text,
            duration_ms,
            word_count,
            wpm,
            delivery,
        }));
    }

    fn resolve_delivery(
        &mut self,
        target_snapshot: Option<FocusTarget>,
        text: &str,
        now_ms: u64,
        effects: &mut Vec<MachineEffect>,
    ) -> DeliveryOutcome {
        if self.settings.injection_method == InjectionMethod::ClipboardOnly {
            return self.emit_clipboard_fallback(text, "Clipboard-only mode", now_ms, effects);
        }

        match target_snapshot {
            Some(FocusTarget::Editable { app_name }) => {
                effects.push(MachineEffect::DeliverToTarget {
                    text: text.to_owned(),
                    app_name: app_name.clone(),
                    method: self.settings.injection_method,
                    restore_clipboard: self.settings.restore_clipboard_after_paste,
                });
                effects.push(MachineEffect::HudChanged(HudPresentation::Hidden));
                DeliveryOutcome::Pasted { app_name }
            }
            Some(FocusTarget::Unknown { app_name })
                if self.settings.paste_in_unrecognized_apps =>
            {
                effects.push(MachineEffect::DeliverToTarget {
                    text: text.to_owned(),
                    app_name: app_name.clone(),
                    method: self.settings.injection_method,
                    restore_clipboard: self.settings.restore_clipboard_after_paste,
                });
                effects.push(MachineEffect::HudChanged(HudPresentation::Hidden));
                DeliveryOutcome::Pasted { app_name }
            }
            Some(FocusTarget::NonEditable { reason }) => {
                self.emit_clipboard_fallback(text, &reason, now_ms, effects)
            }
            Some(FocusTarget::Unknown { app_name }) => {
                let reason = format!("No editable input in {app_name}");
                self.emit_clipboard_fallback(text, &reason, now_ms, effects)
            }
            None => {
                self.emit_clipboard_fallback(text, "No editable app focused", now_ms, effects)
            }
        }
    }

    fn emit_clipboard_fallback(
        &mut self,
        text: &str,
        reason: &str,
        now_ms: u64,
        effects: &mut Vec<MachineEffect>,
    ) -> DeliveryOutcome {
        let expires_ms = now_ms.saturating_add(self.settings.toast_duration_ms);
        self.phase = Phase::Toast { expires_ms };
        effects.push(MachineEffect::CopyToClipboard {
            text: text.to_owned(),
        });
        effects.push(MachineEffect::HudChanged(HudPresentation::Toast {
            kind: ToastKind::CopiedToClipboard,
            title: "Copied to clipboard".to_owned(),
            detail: reason.to_owned(),
        }));
        effects.push(MachineEffect::ScheduleWakeAt(expires_ms));
        DeliveryOutcome::CopiedToClipboard {
            reason: reason.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_hold_starts_immediately_and_pastes_into_editable_app() {
        let mut machine = DictationMachine::new(AppSettings::default());
        let mut dict = DictionaryStore::default();
        dict.add_entry("win flow", "Win-Flow", false);

        let start = machine.step(MachineInput::CapsDown { now_ms: 100 }, &dict);
        assert!(machine.is_listening());
        assert!(start.contains(&MachineEffect::StartAudioCapture));
        assert!(start.contains(&MachineEffect::ProbeFocusTarget));

        // OS key repeat while held is ignored cleanly.
        assert!(
            machine
                .step(MachineInput::CapsDown { now_ms: 200 }, &dict)
                .is_empty()
        );

        machine.step(
            MachineInput::FocusProbeReady(FocusTarget::Editable {
                app_name: "Code.exe".to_owned(),
            }),
            &dict,
        );

        // Hold >= 280 ms -> release finishes immediately.
        let stop = machine.step(MachineInput::CapsUp { now_ms: 600 }, &dict);
        assert!(stop.contains(&MachineEffect::StopAudioCapture));
        assert!(stop.contains(&MachineEffect::FinishAsrSession));

        let done = machine.step(
            MachineInput::AsrFinished {
                raw_text: "Open win flow now.".to_owned(),
                detected_lang_code: "en".to_owned(),
                resolved_language: LanguageMode::English,
                duration_ms: DurationMs::new(500),
                created_at_unix_ms: UnixMs::new(1_700_000_000_000),
                now_ms: 680,
            },
            &dict,
        );

        assert!(done.iter().any(|e| matches!(
            e,
            MachineEffect::DeliverToTarget { text, app_name, .. }
                if text == "Open Win-Flow now." && app_name == "Code.exe"
        )));
        assert!(done.contains(&MachineEffect::HudChanged(HudPresentation::Hidden)));
        assert!(!machine.is_busy());
    }

    #[test]
    fn hybrid_quick_tap_locks_hands_free_and_copies_to_clipboard_when_no_app_open() {
        let mut machine = DictationMachine::new(AppSettings::default());
        let dict = DictionaryStore::default();

        machine.step(MachineInput::CapsDown { now_ms: 1_000 }, &dict);
        machine.step(
            MachineInput::FocusProbeReady(FocusTarget::NonEditable {
                reason: "Desktop focused".to_owned(),
            }),
            &dict,
        );

        // Release after 120 ms (< 280 ms) -> locks hands-free instead of stopping.
        let tap_up = machine.step(MachineInput::CapsUp { now_ms: 1_120 }, &dict);
        assert!(machine.is_listening());
        assert!(!tap_up.contains(&MachineEffect::StopAudioCapture));
        assert!(tap_up.iter().any(|e| matches!(
            e,
            MachineEffect::HudChanged(HudPresentation::Listening {
                locked_hands_free: true,
                ..
            })
        )));

        // Second tap down ends dictation immediately.
        let stop = machine.step(MachineInput::CapsDown { now_ms: 3_000 }, &dict);
        assert!(stop.contains(&MachineEffect::FinishAsrSession));

        let done = machine.step(
            MachineInput::AsrFinished {
                raw_text: "Note to self".to_owned(),
                detected_lang_code: "en".to_owned(),
                resolved_language: LanguageMode::English,
                duration_ms: DurationMs::new(2_000),
                created_at_unix_ms: UnixMs::new(1_700_000_002_000),
                now_ms: 3_080,
            },
            &dict,
        );

        assert!(done.contains(&MachineEffect::CopyToClipboard {
            text: "Note to self".to_owned()
        }));
        assert!(done.contains(&MachineEffect::ScheduleWakeAt(5_280)));

        // Toast stays visible until expiration, then hides cleanly.
        assert!(
            machine
                .step(MachineInput::Tick { now_ms: 4_000 }, &dict)
                .is_empty()
        );
        let expired = machine.step(MachineInput::Tick { now_ms: 5_280 }, &dict);
        assert_eq!(
            expired,
            vec![MachineEffect::HudChanged(HudPresentation::Hidden)]
        );
    }

    #[test]
    fn escape_cancels_and_empty_transcript_leaves_clipboard_untouched() {
        let mut machine = DictationMachine::new(AppSettings::default());
        let dict = DictionaryStore::default();

        machine.step(MachineInput::CapsDown { now_ms: 10 }, &dict);
        let cancelled = machine.step(MachineInput::CancelKey { now_ms: 200 }, &dict);
        assert_eq!(
            cancelled,
            vec![
                MachineEffect::StopAudioCapture,
                MachineEffect::CancelAsrSession,
                MachineEffect::HudChanged(HudPresentation::Hidden),
            ]
        );
        assert!(!machine.is_busy());

        // Accidental silent tap -> no history, no clipboard write.
        machine.step(MachineInput::CapsDown { now_ms: 500 }, &dict);
        machine.step(MachineInput::CapsUp { now_ms: 900 }, &dict);
        let empty_done = machine.step(
            MachineInput::AsrFinished {
                raw_text: "   ".to_owned(),
                detected_lang_code: "en".to_owned(),
                resolved_language: LanguageMode::English,
                duration_ms: DurationMs::new(400),
                created_at_unix_ms: UnixMs::new(1_700_000_005_000),
                now_ms: 950,
            },
            &dict,
        );
        assert_eq!(
            empty_done,
            vec![MachineEffect::HudChanged(HudPresentation::Hidden)]
        );
    }

    #[test]
    fn caps_down_preempts_active_toast_immediately() {
        let mut machine = DictationMachine::new(AppSettings::default());
        let dict = DictionaryStore::default();

        machine.step(MachineInput::CapsDown { now_ms: 100 }, &dict);
        machine.step(MachineInput::CapsUp { now_ms: 500 }, &dict);
        machine.step(
            MachineInput::AsrFinished {
                raw_text: "Hello".to_owned(),
                detected_lang_code: "en".to_owned(),
                resolved_language: LanguageMode::English,
                duration_ms: DurationMs::new(400),
                created_at_unix_ms: UnixMs::new(1_700_000_001_000),
                now_ms: 550,
            },
            &dict,
        );

        let restart = machine.step(MachineInput::CapsDown { now_ms: 700 }, &dict);
        assert!(machine.is_listening());
        assert!(restart.contains(&MachineEffect::StartAudioCapture));
    }

    #[test]
    fn tap_toggle_and_hold_only_modes_behave_distinctly() {
        let dict = DictionaryStore::default();

        // HoldOnly stops immediately even on a quick 50 ms tap.
        let mut hold_only = DictationMachine::new(AppSettings {
            caps_lock_mode: CapsLockMode::HoldOnly,
            ..AppSettings::default()
        });
        hold_only.step(MachineInput::CapsDown { now_ms: 10 }, &dict);
        let up = hold_only.step(MachineInput::CapsUp { now_ms: 60 }, &dict);
        assert!(up.contains(&MachineEffect::FinishAsrSession));

        // TapToggle stays listening across first CapsUp, stops on second CapsDown.
        let mut tap_toggle = DictationMachine::new(AppSettings {
            caps_lock_mode: CapsLockMode::TapToggle,
            ..AppSettings::default()
        });
        tap_toggle.step(MachineInput::CapsDown { now_ms: 10 }, &dict);
        let first_up = tap_toggle.step(MachineInput::CapsUp { now_ms: 600 }, &dict);
        assert!(!first_up.contains(&MachineEffect::FinishAsrSession));
        assert!(tap_toggle.is_listening());
        let second_down = tap_toggle.step(MachineInput::CapsDown { now_ms: 700 }, &dict);
        assert!(second_down.contains(&MachineEffect::FinishAsrSession));
    }

    #[test]
    fn cycle_language_and_error_toast_work_cleanly() {
        let dict = DictionaryStore::default();
        let mut machine = DictationMachine::new(AppSettings::default());

        machine.step(MachineInput::CapsDown { now_ms: 10 }, &dict);
        let switched = machine.step(MachineInput::CycleLanguage, &dict);
        assert_eq!(machine.settings().language, LanguageMode::English);
        assert!(switched.iter().any(|e| matches!(
            e,
            MachineEffect::HudChanged(HudPresentation::Listening {
                language: LanguageMode::English,
                ..
            })
        )));

        let failed = machine.step(
            MachineInput::AsrFailed {
                message: "Models missing".to_owned(),
                now_ms: 200,
            },
            &dict,
        );
        assert!(failed.contains(&MachineEffect::StopAudioCapture));
        assert!(failed.contains(&MachineEffect::CancelAsrSession));
        assert!(failed.iter().any(|e| matches!(
            e,
            MachineEffect::HudChanged(HudPresentation::Toast {
                kind: ToastKind::Error,
                ..
            })
        )));
        assert!(!machine.is_busy());
    }

    #[test]
    fn no_speech_after_long_hold_shows_info_toast_while_preserving_clipboard() {
        let dict = DictionaryStore::default();
        let mut machine = DictationMachine::new(AppSettings::default());
        assert_eq!(machine.settings().language, LanguageMode::Auto);

        machine.step(MachineInput::CapsDown { now_ms: 100 }, &dict);
        machine.step(MachineInput::CapsUp { now_ms: 1_500 }, &dict);
        let done = machine.step(
            MachineInput::AsrFinished {
                raw_text: String::new(),
                detected_lang_code: "hi".to_owned(),
                resolved_language: LanguageMode::Auto,
                duration_ms: DurationMs::new(1_400),
                created_at_unix_ms: UnixMs::new(1_700_000_000_000),
                now_ms: 1_560,
            },
            &dict,
        );

        assert!(!done.iter().any(|e| matches!(e, MachineEffect::CopyToClipboard { .. })));
        assert!(done.iter().any(|e| matches!(
            e,
            MachineEffect::HudChanged(HudPresentation::Toast {
                kind: ToastKind::Info,
                ..
            })
        )));
    }
}
