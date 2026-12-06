//! Pure TEA application state machine and anti-lockout safety rules for KeyGuard.
//!
//! All OS mutations and read-only probes flow through [`KeyboardBackend`], and all
//! UI/shell side effects (window closing, clipboard writes, native file export dialogs)
//! are returned as [`SideEffect`] values so every transition can be exhaustively unit-tested
//! against a mock backend with zero real OS calls.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;

use crate::backend::KeyboardBackend;
use crate::i18n::{Language, LocalePref, TextKey, resolve_language, tr};
use crate::model::{
    ActionKind, ActionOutcome, DeviceOrigin, DeviceStatus, KeyboardDevice, OsCapabilities,
    active_keyboard_count, effective_display_name, normalize_instance_id,
};
use crate::storage::{
    HistoryEntry, PersistedState, format_export_json, format_export_txt, load_state,
    save_state_atomic,
};
use crate::theme::resolve_is_dark;

/// Default auto-revert countdown duration (seconds) after an immediate disable (exit code `0`).
pub const AUTO_REVERT_SECONDS: u8 = 15;

/// Duration (seconds) that a Raw Input keyboard highlight pulse remains active.
pub const PULSE_DURATION_SECS: u64 = 2;

/// Primary navigation tabs in KeyGuard's main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveTab {
    #[default]
    Devices,
    History,
}

/// Severity level for transient or alert toast banners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// User-facing status, warning, or error banner rendered in the header slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastBanner {
    pub level: ToastLevel,
    pub message: String,
}

/// Cause of a failed automatic revert attempt during a countdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownRevertFailure {
    /// The 15-second auto-revert timer reached zero and re-enabling failed.
    AutoTimeout,
    /// The user attempted to close the window during countdown and re-enabling failed.
    CloseGuard,
}

/// Active 15-second auto-revert countdown state following an immediate disable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertCountdown {
    pub instance_id: String,
    pub display_name: String,
    pub seconds_left: u8,
    pub revert_failure: Option<CountdownRevertFailure>,
}

/// Active modal dialog state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ModalState {
    #[default]
    None,
    ConfirmDisable {
        device: KeyboardDevice,
        requires_force: bool,
        is_last_keyboard: bool,
        force_checked: bool,
        typed_confirm: String,
    },
    ConfirmRestart,
}

/// Supported diagnostics & action history export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    Txt,
}

/// Shell, window, clipboard, and file-dialog side effects returned by [`AppState::update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideEffect {
    None,
    CloseWindow(iced::window::Id),
    CopyClipboard(String),
    ExportDialog {
        format: ExportFormat,
        content: String,
    },
}

/// Complete Elm-architecture application state for KeyGuard.
pub struct AppState {
    pub backend: Arc<dyn KeyboardBackend>,
    pub state_path: PathBuf,
    pub persisted: PersistedState,
    pub devices: Vec<KeyboardDevice>,
    pub capabilities: OsCapabilities,
    pub system_language: Language,
    pub system_dark: bool,
    pub active_tab: ActiveTab,
    pub show_disconnected: bool,
    pub expanded_details: BTreeSet<String>,
    pub editing_alias: Option<(String, String)>,
    pub pulsed_device: Option<(String, Instant)>,
    pub countdown: Option<RevertCountdown>,
    pub pending_restart_ids: BTreeSet<String>,
    pub modal: ModalState,
    pub toast: Option<ToastBanner>,
}

/// Messages processed by [`AppState::update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    RefreshDevices,
    HotplugDetected,
    RawInputIdentified(String),
    TickSecond,
    ToggleShowDisconnected(bool),
    SelectTab(ActiveTab),
    CycleTheme,
    ToggleLanguage,
    LaunchOsk,
    ToggleDetails(String),
    CopyDiagnostics(String),
    StartEditAlias(String),
    EditAliasChanged(String),
    SaveAlias,
    CancelEditAlias,
    RequestDisable(String),
    RequestEnable(String),
    ModalForceToggled(bool),
    ModalTypedConfirmChanged(String),
    ConfirmDisableAction,
    CancelModal,
    KeepDisabled,
    RevertCountdownNow,
    UndoPendingRestart(String),
    RequestRestartModal,
    ConfirmRestartWindows,
    RestoreAllDisabled,
    RequestExport(ExportFormat),
    ExportCompleted(Result<String, String>),
    DismissToast,
    CloseRequested(iced::window::Id),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevertTrigger {
    AutoTimeout,
    Manual,
    CloseGuard,
}

impl AppState {
    /// Initializes KeyGuard state from disk, probes OS capabilities, and enumerates keyboards.
    ///
    /// Never panics on corrupt persisted state or enumeration errors: both surface
    /// localized non-blocking toast banners.
    pub fn new(
        backend: Arc<dyn KeyboardBackend>,
        state_path: PathBuf,
        system_language: Language,
        system_dark: bool,
    ) -> Self {
        let load_report = load_state(&state_path);
        let persisted = load_report.state;
        let lang = resolve_language(persisted.language, system_language);
        let capabilities = backend.os_capabilities();

        let mut toast = if load_report.recovered_from_corruption {
            Some(ToastBanner {
                level: ToastLevel::Warning,
                message: tr(lang, TextKey::CorruptStateWarning).to_string(),
            })
        } else {
            None
        };

        let devices = match backend.enumerate_keyboards() {
            Ok(list) => list,
            Err(err) => {
                let mut message =
                    format_with_detail(tr(lang, TextKey::ToastEnumerateFailed), &err);
                if load_report.recovered_from_corruption {
                    message.push(' ');
                    message.push_str(tr(lang, TextKey::CorruptStateWarning));
                }
                toast = Some(ToastBanner {
                    level: ToastLevel::Error,
                    message,
                });
                Vec::new()
            }
        };

        Self {
            backend,
            state_path,
            persisted,
            devices,
            capabilities,
            system_language,
            system_dark,
            active_tab: ActiveTab::Devices,
            show_disconnected: false,
            expanded_details: BTreeSet::new(),
            editing_alias: None,
            pulsed_device: None,
            countdown: None,
            pending_restart_ids: BTreeSet::new(),
            modal: ModalState::None,
            toast,
        }
    }

    /// Processes a single [`Message`], mutating state and returning any [`SideEffect`].
    pub fn update(&mut self, message: Message) -> SideEffect {
        match message {
            Message::RefreshDevices | Message::HotplugDetected => {
                self.refresh_devices();
                SideEffect::None
            }
            Message::RawInputIdentified(raw_id) => {
                let norm = normalize_instance_id(&raw_id);
                if !norm.is_empty()
                    && self
                        .devices
                        .iter()
                        .any(|d| normalize_instance_id(&d.instance_id) == norm)
                {
                    self.pulsed_device = Some((norm, Instant::now()));
                }
                SideEffect::None
            }
            Message::TickSecond => {
                self.expire_pulse_at(Instant::now());

                let should_auto_revert = if let Some(ref mut countdown) = self.countdown {
                    if countdown.seconds_left > 1 {
                        countdown.seconds_left -= 1;
                        false
                    } else if countdown.seconds_left == 1 {
                        countdown.seconds_left = 0;
                        true
                    } else {
                        // Already at 0 after a previous failed revert; await manual retry or close-guard.
                        false
                    }
                } else {
                    false
                };

                if should_auto_revert {
                    let _ = self.execute_countdown_revert(RevertTrigger::AutoTimeout);
                }
                SideEffect::None
            }
            Message::ToggleShowDisconnected(show) => {
                self.show_disconnected = show;
                SideEffect::None
            }
            Message::SelectTab(tab) => {
                self.active_tab = tab;
                SideEffect::None
            }
            Message::CycleTheme => {
                self.persisted.theme = self.persisted.theme.next();
                self.save_persisted_state();
                SideEffect::None
            }
            Message::ToggleLanguage => {
                let current = self.current_language();
                self.persisted.language = match current {
                    Language::En => LocalePref::Id,
                    Language::Id => LocalePref::En,
                };
                self.save_persisted_state();
                SideEffect::None
            }
            Message::LaunchOsk => {
                if let Err(err) = self.backend.launch_osk() {
                    let lang = self.current_language();
                    self.set_toast(
                        ToastLevel::Error,
                        format_with_detail(tr(lang, TextKey::ToastOskFailed), &err),
                    );
                }
                SideEffect::None
            }
            Message::ToggleDetails(instance_id) => {
                let norm = normalize_instance_id(&instance_id);
                if !norm.is_empty() && !self.expanded_details.remove(&norm) {
                    self.expanded_details.insert(norm);
                }
                SideEffect::None
            }
            Message::CopyDiagnostics(instance_id) => {
                let Some(device) = self.find_device(&instance_id).cloned() else {
                    return SideEffect::None;
                };
                let diagnostics = self.format_device_diagnostics(&device);
                let lang = self.current_language();
                self.set_toast(
                    ToastLevel::Success,
                    tr(lang, TextKey::DiagnosticsCopied).to_string(),
                );
                SideEffect::CopyClipboard(diagnostics)
            }
            Message::StartEditAlias(instance_id) => {
                let norm = normalize_instance_id(&instance_id);
                if !norm.is_empty() {
                    let existing = self.persisted.alias_for(&norm).unwrap_or("").to_string();
                    self.editing_alias = Some((norm, existing));
                }
                SideEffect::None
            }
            Message::EditAliasChanged(draft) => {
                if let Some((_, ref mut current)) = self.editing_alias {
                    *current = draft;
                }
                SideEffect::None
            }
            Message::SaveAlias => {
                if let Some((norm_id, draft)) = self.editing_alias.take() {
                    let cleared = draft.trim().is_empty();
                    self.persisted.set_alias(&norm_id, &draft);
                    let lang = self.current_language();
                    let key = if cleared {
                        TextKey::ToastAliasCleared
                    } else {
                        TextKey::ToastAliasSaved
                    };
                    self.set_toast(ToastLevel::Success, tr(lang, key).to_string());
                    self.save_persisted_state();
                }
                SideEffect::None
            }
            Message::CancelEditAlias => {
                self.editing_alias = None;
                SideEffect::None
            }
            Message::RequestDisable(instance_id) => {
                if self.countdown.is_some() {
                    let lang = self.current_language();
                    self.set_toast(
                        ToastLevel::Warning,
                        tr(lang, TextKey::ToastCountdownBlocked).to_string(),
                    );
                    return SideEffect::None;
                }

                let Some(device) = self.find_device(&instance_id).cloned() else {
                    return SideEffect::None;
                };
                if self.is_pending_restart(&device.instance_id) {
                    let lang = self.current_language();
                    self.set_toast(
                        ToastLevel::Info,
                        tr(lang, TextKey::PendingRestartTitle).to_string(),
                    );
                    return SideEffect::None;
                }
                if !device.present || device.status != DeviceStatus::Enabled {
                    return SideEffect::None;
                }

                let is_last_keyboard = active_keyboard_count(&self.devices) <= 1;
                let requires_force =
                    device.is_critical_input && self.capabilities.supports_pnputil_force;

                self.modal = ModalState::ConfirmDisable {
                    device,
                    requires_force,
                    is_last_keyboard,
                    force_checked: false,
                    typed_confirm: String::new(),
                };
                SideEffect::None
            }
            Message::RequestEnable(instance_id) => {
                let norm = normalize_instance_id(&instance_id);
                if self
                    .countdown
                    .as_ref()
                    .is_some_and(|c| normalize_instance_id(&c.instance_id) == norm)
                {
                    let _ = self.execute_countdown_revert(RevertTrigger::Manual);
                    return SideEffect::None;
                }

                let Some(device) = self.find_device(&instance_id).cloned() else {
                    return SideEffect::None;
                };

                let display_name = self.display_name_for(&device);
                let outcome = self.backend.execute_action(
                    ActionKind::Enable,
                    &device,
                    self.capabilities.supports_pnputil_force,
                );
                self.record_history(&device, ActionKind::Enable, &display_name, &outcome, None);

                let lang = self.current_language();
                match outcome {
                    ActionOutcome::Applied | ActionOutcome::RebootRequired => {
                        self.persisted.mark_enabled(&device.instance_id);
                        self.pending_restart_ids.remove(&norm);
                        self.set_toast(
                            ToastLevel::Success,
                            tr(lang, TextKey::ToastEnableSuccess).to_string(),
                        );
                        self.save_persisted_state();
                        self.refresh_devices();
                    }
                    ActionOutcome::Failed { exit_code, output }
                    | ActionOutcome::NeedsWin11Force { exit_code, output } => {
                        self.set_toast(
                            ToastLevel::Error,
                            format_error_with_exit(
                                tr(lang, TextKey::ToastActionFailed),
                                exit_code,
                                &output,
                            ),
                        );
                        self.save_persisted_state();
                    }
                }
                SideEffect::None
            }
            Message::ModalForceToggled(checked) => {
                if let ModalState::ConfirmDisable {
                    ref mut force_checked,
                    ..
                } = self.modal
                {
                    *force_checked = checked;
                }
                SideEffect::None
            }
            Message::ModalTypedConfirmChanged(value) => {
                if let ModalState::ConfirmDisable {
                    ref mut typed_confirm,
                    ..
                } = self.modal
                {
                    *typed_confirm = value;
                }
                SideEffect::None
            }
            Message::ConfirmDisableAction => {
                self.handle_confirm_disable();
                SideEffect::None
            }
            Message::CancelModal => {
                self.modal = ModalState::None;
                SideEffect::None
            }
            Message::KeepDisabled => {
                if let Some(kept) = self.countdown.take() {
                    self.persisted.mark_disabled(&kept.instance_id);
                    let lang = self.current_language();
                    self.set_toast(
                        ToastLevel::Success,
                        tr(lang, TextKey::ToastKeptDisabled).to_string(),
                    );
                    self.save_persisted_state();
                }
                SideEffect::None
            }
            Message::RevertCountdownNow => {
                if self.countdown.is_some() {
                    let _ = self.execute_countdown_revert(RevertTrigger::Manual);
                }
                SideEffect::None
            }
            Message::UndoPendingRestart(instance_id) => {
                self.handle_undo_pending_restart(&instance_id);
                SideEffect::None
            }
            Message::RequestRestartModal => {
                if self.countdown.is_some() {
                    self.modal = ModalState::None;
                    let lang = self.current_language();
                    self.set_toast(
                        ToastLevel::Warning,
                        tr(lang, TextKey::ToastCountdownBlocked).to_string(),
                    );
                    return SideEffect::None;
                }
                self.modal = ModalState::ConfirmRestart;
                SideEffect::None
            }
            Message::ConfirmRestartWindows => {
                self.modal = ModalState::None;
                if self.countdown.is_some() {
                    let lang = self.current_language();
                    self.set_toast(
                        ToastLevel::Warning,
                        tr(lang, TextKey::ToastCountdownBlocked).to_string(),
                    );
                    return SideEffect::None;
                }
                if let Err(err) = self.backend.restart_windows() {
                    let lang = self.current_language();
                    self.set_toast(
                        ToastLevel::Error,
                        format_with_detail(tr(lang, TextKey::ToastRestartFailed), &err),
                    );
                }
                SideEffect::None
            }
            Message::RestoreAllDisabled => {
                self.handle_restore_all_disabled();
                SideEffect::None
            }
            Message::RequestExport(format) => match format {
                ExportFormat::Json => match format_export_json(&self.persisted, &self.devices) {
                    Ok(content) => SideEffect::ExportDialog { format, content },
                    Err(err) => {
                        let lang = self.current_language();
                        self.set_toast(
                            ToastLevel::Error,
                            format_with_detail(
                                tr(lang, TextKey::ToastExportFailed),
                                &err.to_string(),
                            ),
                        );
                        SideEffect::None
                    }
                },
                ExportFormat::Txt => {
                    let content = format_export_txt(&self.persisted, &self.devices);
                    SideEffect::ExportDialog { format, content }
                }
            },
            Message::ExportCompleted(result) => {
                let lang = self.current_language();
                match result {
                    Ok(detail) => {
                        self.set_toast(
                            ToastLevel::Success,
                            format_with_detail(tr(lang, TextKey::ToastExportSuccess), &detail),
                        );
                    }
                    Err(err) => {
                        self.set_toast(
                            ToastLevel::Error,
                            format_with_detail(tr(lang, TextKey::ToastExportFailed), &err),
                        );
                    }
                }
                SideEffect::None
            }
            Message::DismissToast => {
                self.toast = None;
                SideEffect::None
            }
            Message::CloseRequested(window_id) => {
                if self.countdown.is_none() {
                    SideEffect::CloseWindow(window_id)
                } else if self.execute_countdown_revert(RevertTrigger::CloseGuard) {
                    SideEffect::CloseWindow(window_id)
                } else {
                    SideEffect::None
                }
            }
        }
    }

    /// Returns keyboard devices visible under the current `show_disconnected` filter.
    pub fn visible_devices(&self) -> Vec<&KeyboardDevice> {
        if self.show_disconnected {
            self.devices.iter().collect()
        } else {
            self.devices
                .iter()
                .filter(|d| d.present && d.status != DeviceStatus::Disconnected)
                .collect()
        }
    }

    /// Returns all currently disabled keyboard devices (both KeyGuard-managed and external).
    pub fn disabled_devices(&self) -> Vec<&KeyboardDevice> {
        self.devices
            .iter()
            .filter(|d| d.status == DeviceStatus::Disabled)
            .collect()
    }

    /// Returns all keyboard devices eligible for 1-Click Restore (disabled or awaiting restart).
    pub fn restorable_devices(&self) -> Vec<&KeyboardDevice> {
        self.devices
            .iter()
            .filter(|d| d.status == DeviceStatus::Disabled || self.is_pending_restart(&d.instance_id))
            .collect()
    }

    /// Returns `true` when the open [`ModalState::ConfirmDisable`] satisfies all safety gates.
    pub fn can_confirm_disable(&self) -> bool {
        if self.countdown.is_some() {
            return false;
        }

        match &self.modal {
            ModalState::ConfirmDisable {
                requires_force,
                is_last_keyboard,
                force_checked,
                typed_confirm,
                ..
            } => {
                if *requires_force && !*force_checked {
                    return false;
                }
                if *is_last_keyboard && typed_confirm.trim() != "DISABLE" {
                    return false;
                }
                true
            }
            ModalState::None | ModalState::ConfirmRestart => false,
        }
    }

    /// Returns the effective UI [`Language`] combining persisted preference and Windows locale.
    pub fn current_language(&self) -> Language {
        resolve_language(self.persisted.language, self.system_language)
    }

    /// Returns whether Dark mode is currently active.
    pub fn current_is_dark(&self) -> bool {
        resolve_is_dark(self.persisted.theme, self.system_dark)
    }

    /// Returns the number of currently present and enabled keyboards.
    pub fn active_keyboard_count(&self) -> usize {
        active_keyboard_count(&self.devices)
    }

    /// Returns the number of disconnected/phantom keyboard devnodes.
    pub fn disconnected_count(&self) -> usize {
        self.devices
            .iter()
            .filter(|d| !d.present || d.status == DeviceStatus::Disconnected)
            .count()
    }

    /// Resolves the localized display name for `device` using KeyGuard's priority chain.
    pub fn display_name_for(&self, device: &KeyboardDevice) -> String {
        let lang = self.current_language();
        effective_display_name(
            device,
            self.persisted.alias_for(&device.instance_id),
            tr(lang, TextKey::UnnamedKeyboard),
        )
    }

    /// Returns `true` when `instance_id` is currently highlighted by a non-expired Raw Input pulse.
    pub fn is_device_pulsed(&self, instance_id: &str) -> bool {
        let Some((ref pulsed_id, started_at)) = self.pulsed_device else {
            return false;
        };
        let norm = normalize_instance_id(instance_id);
        !norm.is_empty()
            && *pulsed_id == norm
            && started_at.elapsed() < Duration::from_secs(PULSE_DURATION_SECS)
    }

    /// Returns `true` when the diagnostic drawer for `instance_id` is expanded.
    pub fn is_details_expanded(&self, instance_id: &str) -> bool {
        let norm = normalize_instance_id(instance_id);
        !norm.is_empty() && self.expanded_details.contains(&norm)
    }

    /// Returns `true` when `instance_id` is waiting for a Windows reboot (exit code `3010`).
    pub fn is_pending_restart(&self, instance_id: &str) -> bool {
        let norm = normalize_instance_id(instance_id);
        !norm.is_empty() && self.pending_restart_ids.contains(&norm)
    }

    /// Returns `true` when the inline alias editor is currently open for `instance_id`.
    pub fn is_editing_alias(&self, instance_id: &str) -> bool {
        let norm = normalize_instance_id(instance_id);
        !norm.is_empty()
            && self
                .editing_alias
                .as_ref()
                .is_some_and(|(editing_id, _)| editing_id == &norm)
    }

    /// Returns `(instance_id, display_name)` pairs for all devices awaiting Windows restart.
    pub fn pending_restart_targets(&self) -> Vec<(String, String)> {
        let lang = self.current_language();
        self.pending_restart_ids
            .iter()
            .map(|norm_id| {
                if let Some(device) = self.find_device(norm_id) {
                    (device.instance_id.clone(), self.display_name_for(device))
                } else {
                    let label = self
                        .persisted
                        .alias_for(norm_id)
                        .unwrap_or_else(|| tr(lang, TextKey::UnnamedKeyboard))
                        .to_string();
                    (norm_id.clone(), label)
                }
            })
            .collect()
    }

    fn find_device(&self, instance_id: &str) -> Option<&KeyboardDevice> {
        let norm = normalize_instance_id(instance_id);
        if norm.is_empty() {
            return None;
        }
        self.devices
            .iter()
            .find(|d| normalize_instance_id(&d.instance_id) == norm)
    }

    fn set_toast(&mut self, level: ToastLevel, message: String) {
        self.toast = Some(ToastBanner { level, message });
    }

    fn expire_pulse_at(&mut self, now: Instant) {
        if let Some((_, started_at)) = self.pulsed_device {
            if now.saturating_duration_since(started_at) >= Duration::from_secs(PULSE_DURATION_SECS)
            {
                self.pulsed_device = None;
            }
        }
    }

    fn save_persisted_state(&mut self) {
        if let Err(err) = save_state_atomic(&self.state_path, &self.persisted) {
            let lang = self.current_language();
            let warning = format_with_detail(
                tr(lang, TextKey::ToastSaveStateFailed),
                &err.to_string(),
            );
            // Preserve existing Error and Warning toasts (e.g. close-guard revert failure
            // or Win10 NeedsWin11Force compatibility warning) rather than clobbering them.
            if let Some(ref mut existing) = self.toast {
                if matches!(existing.level, ToastLevel::Error | ToastLevel::Warning) {
                    existing.message.push(' ');
                    existing.message.push_str(&warning);
                    return;
                }
            }
            self.set_toast(ToastLevel::Warning, warning);
        }
    }

    fn prune_pending_restart_ids(&mut self) {
        let devices = &self.devices;
        self.pending_restart_ids.retain(|norm_id| {
            devices
                .iter()
                .find(|d| normalize_instance_id(&d.instance_id) == *norm_id)
                .is_some_and(|d| {
                    d.present
                        && !matches!(
                            d.status,
                            DeviceStatus::Disabled | DeviceStatus::Disconnected
                        )
                })
        });
    }

    fn refresh_devices(&mut self) {
        match self.backend.enumerate_keyboards() {
            Ok(list) => {
                self.devices = list;
                self.prune_pending_restart_ids();
                self.reconcile_confirm_disable_modal();
            }
            Err(err) => {
                let lang = self.current_language();
                self.set_toast(
                    ToastLevel::Error,
                    format_with_detail(tr(lang, TextKey::ToastEnumerateFailed), &err),
                );
            }
        }
    }

    /// Keeps an open `ConfirmDisable` modal synchronized with live device changes so
    /// unplugging a fallback keyboard immediately activates the last-keyboard guard.
    fn reconcile_confirm_disable_modal(&mut self) {
        let target_id = match &self.modal {
            ModalState::ConfirmDisable { device, .. } => device.instance_id.clone(),
            ModalState::None | ModalState::ConfirmRestart => return,
        };

        let Some(updated) = self.find_device(&target_id).cloned() else {
            self.modal = ModalState::None;
            return;
        };
        if !updated.present
            || updated.status != DeviceStatus::Enabled
            || self.is_pending_restart(&updated.instance_id)
        {
            self.modal = ModalState::None;
            return;
        }

        let new_is_last = active_keyboard_count(&self.devices) <= 1;
        let new_requires_force =
            updated.is_critical_input && self.capabilities.supports_pnputil_force;

        if let ModalState::ConfirmDisable {
            ref mut device,
            ref mut requires_force,
            ref mut is_last_keyboard,
            ref mut force_checked,
            ref mut typed_confirm,
        } = self.modal
        {
            if new_requires_force && !*requires_force {
                *force_checked = false;
            }
            if new_is_last && !*is_last_keyboard {
                typed_confirm.clear();
            }
            *device = updated;
            *requires_force = new_requires_force;
            *is_last_keyboard = new_is_last;
        }
    }

    fn handle_confirm_disable(&mut self) {
        if self.countdown.is_some() {
            self.modal = ModalState::None;
            let lang = self.current_language();
            self.set_toast(
                ToastLevel::Warning,
                tr(lang, TextKey::ToastCountdownBlocked).to_string(),
            );
            return;
        }

        if !self.can_confirm_disable() {
            return;
        }

        let (modal_device, modal_requires_force, modal_is_last) = match &self.modal {
            ModalState::ConfirmDisable {
                device,
                requires_force,
                is_last_keyboard,
                ..
            } => (device.clone(), *requires_force, *is_last_keyboard),
            ModalState::None | ModalState::ConfirmRestart => return,
        };

        // Fresh live re-enumeration right before execution to eliminate TOCTOU lockout races
        // (e.g. fallback USB keyboard unplugged milliseconds before Confirm was clicked).
        match self.backend.enumerate_keyboards() {
            Ok(list) => {
                self.devices = list;
                self.prune_pending_restart_ids();
            }
            Err(err) => {
                self.modal = ModalState::None;
                let lang = self.current_language();
                self.set_toast(
                    ToastLevel::Error,
                    format_with_detail(tr(lang, TextKey::ToastEnumerateFailed), &err),
                );
                return;
            }
        }

        // Re-verify against the fresh live device snapshot right before execution.
        let Some(current_device) = self.find_device(&modal_device.instance_id).cloned() else {
            self.modal = ModalState::None;
            return;
        };
        if self.is_pending_restart(&current_device.instance_id) {
            self.modal = ModalState::None;
            let lang = self.current_language();
            self.set_toast(
                ToastLevel::Info,
                tr(lang, TextKey::PendingRestartTitle).to_string(),
            );
            return;
        }
        if !current_device.present || current_device.status != DeviceStatus::Enabled {
            self.modal = ModalState::None;
            return;
        }

        let now_is_last = active_keyboard_count(&self.devices) <= 1;
        let now_requires_force =
            current_device.is_critical_input && self.capabilities.supports_pnputil_force;
        if (now_is_last && !modal_is_last) || (now_requires_force && !modal_requires_force) {
            self.reconcile_confirm_disable_modal();
            return;
        }

        self.modal = ModalState::None;

        let display_name = self.display_name_for(&current_device);
        let outcome = self.backend.execute_action(
            ActionKind::Disable,
            &current_device,
            self.capabilities.supports_pnputil_force,
        );
        let note = if now_requires_force {
            Some("Disabled with /force")
        } else {
            None
        };
        self.record_history(
            &current_device,
            ActionKind::Disable,
            &display_name,
            &outcome,
            note,
        );

        let lang = self.current_language();
        let norm_id = normalize_instance_id(&current_device.instance_id);
        match outcome {
            ActionOutcome::Applied => {
                self.persisted.mark_disabled(&current_device.instance_id);
                self.pending_restart_ids.remove(&norm_id);
                self.countdown = Some(RevertCountdown {
                    instance_id: current_device.instance_id.clone(),
                    display_name,
                    seconds_left: AUTO_REVERT_SECONDS,
                    revert_failure: None,
                });
                self.toast = None;
                self.save_persisted_state();
                self.refresh_devices();
            }
            ActionOutcome::RebootRequired => {
                self.persisted.mark_disabled(&current_device.instance_id);
                self.pending_restart_ids.insert(norm_id);
                self.set_toast(
                    ToastLevel::Info,
                    tr(lang, TextKey::PendingRestartTitle).to_string(),
                );
                self.save_persisted_state();
                self.refresh_devices();
            }
            ActionOutcome::NeedsWin11Force { .. } => {
                self.set_toast(
                    ToastLevel::Warning,
                    tr(lang, TextKey::Win10NeedsForceBanner).to_string(),
                );
                self.save_persisted_state();
            }
            ActionOutcome::Failed { exit_code, output } => {
                self.set_toast(
                    ToastLevel::Error,
                    format_error_with_exit(
                        tr(lang, TextKey::ToastActionFailed),
                        exit_code,
                        &output,
                    ),
                );
                self.save_persisted_state();
            }
        }
    }

    fn execute_countdown_revert(&mut self, trigger: RevertTrigger) -> bool {
        let Some(countdown) = self.countdown.clone() else {
            return true;
        };

        let target_device = self
            .find_device(&countdown.instance_id)
            .cloned()
            .unwrap_or_else(|| fallback_device(&countdown.instance_id, &countdown.display_name));
        let display_name = if self.find_device(&countdown.instance_id).is_some() {
            self.display_name_for(&target_device)
        } else {
            countdown.display_name.clone()
        };

        let outcome = self.backend.execute_action(
            ActionKind::Enable,
            &target_device,
            self.capabilities.supports_pnputil_force,
        );
        let note = match trigger {
            RevertTrigger::AutoTimeout => "Auto-revert after 15s countdown",
            RevertTrigger::Manual => "Manual revert during countdown",
            RevertTrigger::CloseGuard => "Close-guard auto-revert before closing window",
        };
        self.record_history(
            &target_device,
            ActionKind::Enable,
            &display_name,
            &outcome,
            Some(note),
        );

        let lang = self.current_language();
        let norm_id = normalize_instance_id(&target_device.instance_id);
        match outcome {
            ActionOutcome::Applied | ActionOutcome::RebootRequired => {
                self.countdown = None;
                self.persisted.mark_enabled(&target_device.instance_id);
                self.pending_restart_ids.remove(&norm_id);
                if trigger != RevertTrigger::CloseGuard {
                    let success_key = match trigger {
                        RevertTrigger::Manual => TextKey::ToastEnableSuccess,
                        RevertTrigger::AutoTimeout | RevertTrigger::CloseGuard => {
                            TextKey::ToastAutoReverted
                        }
                    };
                    self.set_toast(ToastLevel::Success, tr(lang, success_key).to_string());
                }
                self.save_persisted_state();
                self.refresh_devices();
                true
            }
            ActionOutcome::Failed { exit_code, output }
            | ActionOutcome::NeedsWin11Force { exit_code, output } => {
                // Only pin seconds_left to 0 and set revert_failure for AutoTimeout/CloseGuard
                // (preventing TickSecond spin-loops). Preserve remaining auto-revert time if a
                // Manual retry fails.
                if let Some(failure_kind) = match trigger {
                    RevertTrigger::AutoTimeout => Some(CountdownRevertFailure::AutoTimeout),
                    RevertTrigger::CloseGuard => Some(CountdownRevertFailure::CloseGuard),
                    RevertTrigger::Manual => None,
                } {
                    if let Some(ref mut active) = self.countdown {
                        active.seconds_left = 0;
                        active.revert_failure = Some(failure_kind);
                    }
                }
                let base_key = match trigger {
                    RevertTrigger::CloseGuard => TextKey::CloseGuardRevertFailedAlert,
                    RevertTrigger::AutoTimeout => TextKey::AutoRevertFailedAlert,
                    RevertTrigger::Manual => TextKey::ToastActionFailed,
                };
                self.set_toast(
                    ToastLevel::Error,
                    format_error_with_exit(tr(lang, base_key), exit_code, &output),
                );
                self.save_persisted_state();
                false
            }
        }
    }

    fn handle_undo_pending_restart(&mut self, instance_id: &str) {
        let norm_id = normalize_instance_id(instance_id);
        if norm_id.is_empty() || !self.pending_restart_ids.contains(&norm_id) {
            return;
        }

        let target_device = match self.find_device(&norm_id).cloned() {
            Some(device) => device,
            None => {
                let lang = self.current_language();
                let name = self
                    .persisted
                    .alias_for(&norm_id)
                    .unwrap_or_else(|| tr(lang, TextKey::UnnamedKeyboard));
                fallback_device(instance_id, name)
            }
        };

        let display_name = self.display_name_for(&target_device);
        let outcome = self.backend.execute_action(
            ActionKind::Enable,
            &target_device,
            self.capabilities.supports_pnputil_force,
        );
        self.record_history(
            &target_device,
            ActionKind::Enable,
            &display_name,
            &outcome,
            Some("Undo pending restart"),
        );

        let lang = self.current_language();
        match outcome {
            ActionOutcome::Applied | ActionOutcome::RebootRequired => {
                self.pending_restart_ids.remove(&norm_id);
                self.persisted.mark_enabled(&target_device.instance_id);
                self.set_toast(
                    ToastLevel::Success,
                    tr(lang, TextKey::ToastUndoPendingSuccess).to_string(),
                );
                self.save_persisted_state();
                self.refresh_devices();
            }
            ActionOutcome::Failed { exit_code, output }
            | ActionOutcome::NeedsWin11Force { exit_code, output } => {
                self.set_toast(
                    ToastLevel::Error,
                    format_error_with_exit(
                        tr(lang, TextKey::ToastActionFailed),
                        exit_code,
                        &output,
                    ),
                );
                self.save_persisted_state();
            }
        }
    }

    fn handle_restore_all_disabled(&mut self) {
        let lang = self.current_language();
        let mut seen = BTreeSet::new();
        let mut targets: Vec<KeyboardDevice> = Vec::new();

        for device in self.disabled_devices() {
            let norm_id = normalize_instance_id(&device.instance_id);
            if !norm_id.is_empty() && seen.insert(norm_id) {
                targets.push(device.clone());
            }
        }

        let pending_ids: Vec<String> = self.pending_restart_ids.iter().cloned().collect();
        for norm_id in pending_ids {
            if !norm_id.is_empty() && seen.insert(norm_id.clone()) {
                let device = self.find_device(&norm_id).cloned().unwrap_or_else(|| {
                    let name = self
                        .persisted
                        .alias_for(&norm_id)
                        .unwrap_or_else(|| tr(lang, TextKey::UnnamedKeyboard));
                    fallback_device(&norm_id, name)
                });
                targets.push(device);
            }
        }

        if let Some(ref countdown) = self.countdown {
            let norm_id = normalize_instance_id(&countdown.instance_id);
            if !norm_id.is_empty() && seen.insert(norm_id) {
                let device = self
                    .find_device(&countdown.instance_id)
                    .cloned()
                    .unwrap_or_else(|| {
                        fallback_device(&countdown.instance_id, &countdown.display_name)
                    });
                targets.push(device);
            }
        }

        if targets.is_empty() {
            self.set_toast(
                ToastLevel::Info,
                tr(lang, TextKey::EmptyRestoreState).to_string(),
            );
            return;
        }

        let mut any_succeeded = false;
        let mut any_failed = false;

        for device in targets {
            let display_name = self.display_name_for(&device);
            let outcome = self.backend.execute_action(
                ActionKind::Enable,
                &device,
                self.capabilities.supports_pnputil_force,
            );
            self.record_history(
                &device,
                ActionKind::Enable,
                &display_name,
                &outcome,
                Some("1-Click Restore All"),
            );

            let norm_id = normalize_instance_id(&device.instance_id);
            match outcome {
                ActionOutcome::Applied | ActionOutcome::RebootRequired => {
                    any_succeeded = true;
                    self.persisted.mark_enabled(&device.instance_id);
                    self.pending_restart_ids.remove(&norm_id);
                    if self
                        .countdown
                        .as_ref()
                        .is_some_and(|c| normalize_instance_id(&c.instance_id) == norm_id)
                    {
                        self.countdown = None;
                    }
                }
                ActionOutcome::Failed { .. } | ActionOutcome::NeedsWin11Force { .. } => {
                    any_failed = true;
                }
            }
        }

        if !any_failed {
            self.set_toast(
                ToastLevel::Success,
                tr(lang, TextKey::ToastRestoreAllSuccess).to_string(),
            );
        } else if any_succeeded {
            self.set_toast(
                ToastLevel::Warning,
                tr(lang, TextKey::ToastRestoreAllPartial).to_string(),
            );
        } else {
            self.set_toast(
                ToastLevel::Error,
                tr(lang, TextKey::ToastRestoreAllPartial).to_string(),
            );
        }

        self.save_persisted_state();
        self.refresh_devices();
    }

    fn record_history(
        &mut self,
        device: &KeyboardDevice,
        action: ActionKind,
        display_name: &str,
        outcome: &ActionOutcome,
        note: Option<&str>,
    ) {
        let (outcome_label, exit_code, raw_detail) = match outcome {
            ActionOutcome::Applied => ("Applied", Some(0), ""),
            ActionOutcome::RebootRequired => (
                "RebootRequired",
                Some(3010),
                "Restart required to complete device state change",
            ),
            ActionOutcome::NeedsWin11Force { exit_code, output } => {
                ("NeedsWin11Force", Some(*exit_code), output.as_str())
            }
            ActionOutcome::Failed { exit_code, output } => {
                ("Failed", Some(*exit_code), output.as_str())
            }
        };

        let detail = match (note.map(str::trim).filter(|s| !s.is_empty()), raw_detail.trim()) {
            (Some(n), "") => n.to_string(),
            (None, d) => d.to_string(),
            (Some(n), d) => format!("{n}: {d}"),
        };

        self.persisted.push_history(HistoryEntry {
            timestamp_utc: Utc::now().to_rfc3339(),
            action,
            instance_id: device.instance_id.clone(),
            display_name: display_name.to_string(),
            outcome: outcome_label.to_string(),
            exit_code,
            detail,
        });
    }

    fn format_device_diagnostics(&self, device: &KeyboardDevice) -> String {
        let display_name = self.display_name_for(device);
        let alias = self.persisted.alias_for(&device.instance_id).unwrap_or("None");
        let parent_product = device.parent_product_name.as_deref().unwrap_or("None");
        let manufacturer = device.manufacturer.as_deref().unwrap_or("None");
        let enumerator = device.enumerator.as_deref().unwrap_or("None");
        let hardware_ids = if device.hardware_ids.is_empty() {
            "None".to_string()
        } else {
            device.hardware_ids.join(", ")
        };
        let status = match device.status {
            DeviceStatus::Enabled if self.is_pending_restart(&device.instance_id) => {
                "Pending Restart".to_string()
            }
            DeviceStatus::Enabled => "Enabled".to_string(),
            DeviceStatus::Disabled => "Disabled".to_string(),
            DeviceStatus::Problem(code) => format!("Problem({code})"),
            DeviceStatus::Disconnected => "Disconnected".to_string(),
        };
        let origin = match device.origin {
            DeviceOrigin::InternalPs2 => "Internal PS/2",
            DeviceOrigin::ExternalUsb => "External USB",
            DeviceOrigin::ExternalBluetooth => "External Bluetooth",
            DeviceOrigin::HidAmbiguous => "HID (Ambiguous)",
        };
        let present = if device.present { "Yes" } else { "No" };
        let critical = if device.is_critical_input {
            "Yes"
        } else {
            "No"
        };
        let managed = if self.persisted.is_managed_disabled(&device.instance_id) {
            "Yes"
        } else {
            "No"
        };

        format!(
            "Display Name: {display_name}\n\
             Friendly Name: {}\n\
             Parent Product: {parent_product}\n\
             Custom Alias: {alias}\n\
             Instance ID: {}\n\
             Status: {status}\n\
             Present: {present}\n\
             Origin: {origin}\n\
             Critical Input: {critical}\n\
             Managed Disabled by KeyGuard: {managed}\n\
             Manufacturer: {manufacturer}\n\
             Enumerator: {enumerator}\n\
             Problem Code: {}\n\
             Hardware IDs: {hardware_ids}",
            device.friendly_name, device.instance_id, device.problem_code,
        )
    }
}

fn fallback_device(instance_id: &str, display_name: &str) -> KeyboardDevice {
    KeyboardDevice {
        instance_id: instance_id.to_string(),
        friendly_name: display_name.to_string(),
        parent_product_name: None,
        manufacturer: None,
        enumerator: None,
        hardware_ids: Vec::new(),
        status: DeviceStatus::Disabled,
        problem_code: 22,
        present: true,
        origin: DeviceOrigin::HidAmbiguous,
        is_critical_input: false,
    }
}

fn format_with_detail(base: &str, detail: &str) -> String {
    let trimmed = detail.trim();
    if trimmed.is_empty() {
        base.to_string()
    } else {
        format!("{base} ({trimmed})")
    }
}

fn format_error_with_exit(base: &str, exit_code: i32, output: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        format!("{base} (exit {exit_code})")
    } else {
        format!("{base} (exit {exit_code}: {trimmed})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::VecDeque;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::i18n::{LocalePref, TextKey, tr};
    use crate::model::{
        ActionKind, ActionOutcome, DeviceOrigin, DeviceStatus, normalize_instance_id,
    };
    use crate::storage::{load_state, save_state_atomic};
    use crate::theme::ThemePref;

    struct TempTestDir {
        path: PathBuf,
    }

    impl TempTestDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "keyguard-state-test-{label}-{pid}-{nanos}-{seq}"
            ));
            std::fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }

        fn state_path(&self) -> PathBuf {
            self.path.join("state.json")
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    struct MockBackend {
        capabilities: OsCapabilities,
        devices: Mutex<Result<Vec<KeyboardDevice>, String>>,
        outcomes: Mutex<VecDeque<ActionOutcome>>,
        executed: Mutex<Vec<(ActionKind, String, bool)>>,
        osk_result: Mutex<Result<(), String>>,
        osk_calls: Mutex<usize>,
        restart_result: Mutex<Result<(), String>>,
        restart_calls: Mutex<usize>,
    }

    impl MockBackend {
        fn new(capabilities: OsCapabilities, devices: Vec<KeyboardDevice>) -> Self {
            Self {
                capabilities,
                devices: Mutex::new(Ok(devices)),
                outcomes: Mutex::new(VecDeque::new()),
                executed: Mutex::new(Vec::new()),
                osk_result: Mutex::new(Ok(())),
                osk_calls: Mutex::new(0),
                restart_result: Mutex::new(Ok(())),
                restart_calls: Mutex::new(0),
            }
        }

        fn push_outcome(&self, outcome: ActionOutcome) {
            self.outcomes.lock().unwrap().push_back(outcome);
        }

        fn set_devices(&self, devices: Result<Vec<KeyboardDevice>, String>) {
            *self.devices.lock().unwrap() = devices;
        }

        fn set_osk_result(&self, res: Result<(), String>) {
            *self.osk_result.lock().unwrap() = res;
        }

        fn set_restart_result(&self, res: Result<(), String>) {
            *self.restart_result.lock().unwrap() = res;
        }

        fn executed_actions(&self) -> Vec<(ActionKind, String, bool)> {
            self.executed.lock().unwrap().clone()
        }

        fn osk_call_count(&self) -> usize {
            *self.osk_calls.lock().unwrap()
        }

        fn restart_call_count(&self) -> usize {
            *self.restart_calls.lock().unwrap()
        }
    }

    impl KeyboardBackend for MockBackend {
        fn os_capabilities(&self) -> OsCapabilities {
            self.capabilities
        }

        fn enumerate_keyboards(&self) -> Result<Vec<KeyboardDevice>, String> {
            self.devices.lock().unwrap().clone()
        }

        fn execute_action(
            &self,
            action: ActionKind,
            device: &KeyboardDevice,
            supports_force: bool,
        ) -> ActionOutcome {
            self.executed.lock().unwrap().push((
                action,
                device.instance_id.clone(),
                supports_force,
            ));

            let outcome = self
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(ActionOutcome::Applied);

            if outcome == ActionOutcome::Applied {
                let target_norm = normalize_instance_id(&device.instance_id);
                if let Ok(ref mut list) = *self.devices.lock().unwrap() {
                    if let Some(found) = list
                        .iter_mut()
                        .find(|d| normalize_instance_id(&d.instance_id) == target_norm)
                    {
                        match action {
                            ActionKind::Disable => {
                                found.status = DeviceStatus::Disabled;
                                found.problem_code = 22;
                                found.present = true;
                            }
                            ActionKind::Enable => {
                                found.status = DeviceStatus::Enabled;
                                found.problem_code = 0;
                                found.present = true;
                            }
                        }
                    }
                }
            }

            outcome
        }

        fn launch_osk(&self) -> Result<(), String> {
            *self.osk_calls.lock().unwrap() += 1;
            self.osk_result.lock().unwrap().clone()
        }

        fn restart_windows(&self) -> Result<(), String> {
            *self.restart_calls.lock().unwrap() += 1;
            self.restart_result.lock().unwrap().clone()
        }
    }

    fn win11_caps() -> OsCapabilities {
        OsCapabilities {
            major: 10,
            minor: 0,
            build: 22621,
            supports_pnputil_force: true,
        }
    }

    fn win10_caps() -> OsCapabilities {
        OsCapabilities {
            major: 10,
            minor: 0,
            build: 19045,
            supports_pnputil_force: false,
        }
    }

    fn internal_ps2(status: DeviceStatus) -> KeyboardDevice {
        KeyboardDevice {
            instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
            friendly_name: "Standard PS/2 Keyboard".to_string(),
            parent_product_name: None,
            manufacturer: Some("(Standard keyboards)".to_string()),
            enumerator: Some("ACPI".to_string()),
            hardware_ids: vec![r"ACPI\VEN_MSI&DEV_0007".to_string()],
            status,
            problem_code: match status {
                DeviceStatus::Enabled => 0,
                DeviceStatus::Disabled => 22,
                DeviceStatus::Disconnected => 45,
                DeviceStatus::Problem(c) => c,
            },
            present: status != DeviceStatus::Disconnected,
            origin: DeviceOrigin::InternalPs2,
            is_critical_input: true,
        }
    }

    fn external_usb(id: &str, parent_name: Option<&str>, status: DeviceStatus) -> KeyboardDevice {
        KeyboardDevice {
            instance_id: id.to_string(),
            friendly_name: "HID Keyboard Device".to_string(),
            parent_product_name: parent_name.map(str::to_string),
            manufacturer: Some("Keychron".to_string()),
            enumerator: Some("HID".to_string()),
            hardware_ids: vec![r"HID\VID_3434&PID_0221".to_string()],
            status,
            problem_code: match status {
                DeviceStatus::Enabled => 0,
                DeviceStatus::Disabled => 22,
                DeviceStatus::Disconnected => 45,
                DeviceStatus::Problem(c) => c,
            },
            present: status != DeviceStatus::Disconnected,
            origin: DeviceOrigin::ExternalUsb,
            is_critical_input: false,
        }
    }

    fn disconnected_phantoms(count: usize) -> Vec<KeyboardDevice> {
        (0..count)
            .map(|i| KeyboardDevice {
                instance_id: format!(r"HID\VID_3554&PID_F567\PHANTOM_{i}"),
                friendly_name: "HID Keyboard Device".to_string(),
                parent_product_name: None,
                manufacturer: None,
                enumerator: Some("HID".to_string()),
                hardware_ids: vec![r"HID\VID_3554&PID_F567".to_string()],
                status: DeviceStatus::Disconnected,
                problem_code: 45,
                present: false,
                origin: DeviceOrigin::HidAmbiguous,
                is_critical_input: false,
            })
            .collect()
    }

    #[test]
    fn test_default_filter_hides_disconnected_and_toggle_shows_all() {
        let dir = TempTestDir::new("filter");
        let mut devices = vec![
            internal_ps2(DeviceStatus::Enabled),
            external_usb(
                r"HID\VID_3434&PID_0221\7&1234&0&0000",
                Some("Keychron K2 Pro"),
                DeviceStatus::Enabled,
            ),
        ];
        devices.extend(disconnected_phantoms(14));

        let backend = Arc::new(MockBackend::new(win11_caps(), devices));
        let mut state = AppState::new(backend, dir.state_path(), Language::En, true);

        assert!(!state.show_disconnected);
        assert_eq!(state.devices.len(), 16);
        assert_eq!(state.visible_devices().len(), 2);
        assert_eq!(state.disconnected_count(), 14);
        assert_eq!(state.active_keyboard_count(), 2);

        let effect = state.update(Message::ToggleShowDisconnected(true));
        assert_eq!(effect, SideEffect::None);
        assert!(state.show_disconnected);
        assert_eq!(state.visible_devices().len(), 16);

        state.update(Message::ToggleShowDisconnected(false));
        assert_eq!(state.visible_devices().len(), 2);
    }

    #[test]
    fn test_disable_with_other_active_keyboard_starts_15s_countdown_and_reverts_on_zero() {
        let dir = TempTestDir::new("countdown-revert");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2, usb]));
        backend.push_outcome(ActionOutcome::Applied); // Disable
        backend.push_outcome(ActionOutcome::Applied); // Auto-revert Enable

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);

        state.update(Message::RequestDisable(ps2_id.clone()));
        match &state.modal {
            ModalState::ConfirmDisable {
                device,
                requires_force,
                is_last_keyboard,
                force_checked,
                typed_confirm,
            } => {
                assert_eq!(device.instance_id, ps2_id);
                assert!(*requires_force);
                assert!(!*is_last_keyboard);
                assert!(!*force_checked);
                assert!(typed_confirm.is_empty());
            }
            other => panic!("expected ConfirmDisable modal, got {other:?}"),
        }
        assert!(!state.can_confirm_disable());

        state.update(Message::ModalForceToggled(true));
        assert!(state.can_confirm_disable());

        state.update(Message::ConfirmDisableAction);
        assert_eq!(state.modal, ModalState::None);
        assert_eq!(
            state.countdown,
            Some(RevertCountdown {
                instance_id: ps2_id.clone(),
                display_name: "Standard PS/2 Keyboard".to_string(),
                seconds_left: AUTO_REVERT_SECONDS,
                revert_failure: None,
            })
        );
        assert!(state.persisted.is_managed_disabled(&ps2_id));
        assert_eq!(state.persisted.history.len(), 1);
        assert_eq!(state.persisted.history[0].action, ActionKind::Disable);
        assert_eq!(state.persisted.history[0].outcome, "Applied");
        assert_eq!(state.persisted.history[0].exit_code, Some(0));

        // 14 ticks decrement down to 1 without triggering Enable yet.
        for expected_left in (1..AUTO_REVERT_SECONDS).rev() {
            state.update(Message::TickSecond);
            assert_eq!(
                state.countdown.as_ref().map(|c| c.seconds_left),
                Some(expected_left)
            );
        }
        assert_eq!(backend.executed_actions().len(), 1);

        // 15th tick hits 0 and immediately invokes ActionKind::Enable.
        state.update(Message::TickSecond);
        assert!(state.countdown.is_none());
        assert!(!state.persisted.is_managed_disabled(&ps2_id));
        assert_eq!(state.persisted.history.len(), 2);
        assert_eq!(state.persisted.history[1].action, ActionKind::Enable);
        assert_eq!(state.persisted.history[1].outcome, "Applied");

        let actions = backend.executed_actions();
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0], (ActionKind::Disable, ps2_id.clone(), true));
        assert_eq!(actions[1], (ActionKind::Enable, ps2_id.clone(), true));

        let reloaded = load_state(&dir.state_path());
        assert!(!reloaded.recovered_from_corruption);
        assert!(!reloaded.state.is_managed_disabled(&ps2_id));
        assert_eq!(reloaded.state.history.len(), 2);
    }

    #[test]
    fn test_keep_disabled_cancels_countdown_and_persists_managed_id() {
        let dir = TempTestDir::new("keep-disabled");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2, usb]));
        backend.push_outcome(ActionOutcome::Applied);

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);
        assert!(state.countdown.is_some());

        state.update(Message::KeepDisabled);
        assert!(state.countdown.is_none());
        assert!(state.persisted.is_managed_disabled(&ps2_id));
        assert_eq!(backend.executed_actions().len(), 1);
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Success,
                message: tr(Language::En, TextKey::ToastKeptDisabled).to_string(),
            })
        );

        let reloaded = load_state(&dir.state_path());
        assert!(reloaded.state.is_managed_disabled(&ps2_id));
    }

    #[test]
    fn test_last_active_keyboard_requires_typed_disable_confirmation() {
        let dir = TempTestDir::new("last-keyboard");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let mut devices = vec![ps2];
        devices.extend(disconnected_phantoms(14));

        let backend = Arc::new(MockBackend::new(win11_caps(), devices));
        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        assert_eq!(state.active_keyboard_count(), 1);

        state.update(Message::RequestDisable(ps2_id.clone()));
        match &state.modal {
            ModalState::ConfirmDisable {
                requires_force,
                is_last_keyboard,
                ..
            } => {
                assert!(*requires_force);
                assert!(*is_last_keyboard);
            }
            other => panic!("expected ConfirmDisable modal, got {other:?}"),
        }

        // Neither checkbox alone nor lowercase "disable" nor "DISABLE" without checkbox unlocks it.
        assert!(!state.can_confirm_disable());

        state.update(Message::ModalForceToggled(true));
        assert!(!state.can_confirm_disable());

        state.update(Message::ModalTypedConfirmChanged("disable".to_string()));
        assert!(!state.can_confirm_disable());

        // Attempting to confirm while locked must be a no-op and keep modal open.
        state.update(Message::ConfirmDisableAction);
        assert!(backend.executed_actions().is_empty());
        assert!(matches!(state.modal, ModalState::ConfirmDisable { .. }));

        state.update(Message::ModalForceToggled(false));
        state.update(Message::ModalTypedConfirmChanged("DISABLE".to_string()));
        assert!(!state.can_confirm_disable());

        state.update(Message::ModalForceToggled(true));
        assert!(state.can_confirm_disable());

        // Non-critical single active USB keyboard requires only "DISABLE" (no /force checkbox).
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );
        let usb_id = usb.instance_id.clone();
        let usb_backend = Arc::new(MockBackend::new(win11_caps(), vec![usb]));
        let mut usb_state =
            AppState::new(usb_backend, dir.path().join("usb.json"), Language::En, false);
        usb_state.update(Message::RequestDisable(usb_id));
        assert!(!usb_state.can_confirm_disable());
        usb_state.update(Message::ModalTypedConfirmChanged("  DISABLE  ".to_string()));
        assert!(usb_state.can_confirm_disable());
    }

    #[test]
    fn test_close_request_during_countdown_reverts_and_blocks_if_revert_fails() {
        let window_id = iced::window::Id::unique();

        // Case A: countdown active + Enable returns Applied -> reverts and closes.
        let dir_a = TempTestDir::new("close-a");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );
        let usb_id = usb.instance_id.clone();

        let backend_a = Arc::new(MockBackend::new(
            win11_caps(),
            vec![ps2.clone(), usb.clone()],
        ));
        backend_a.push_outcome(ActionOutcome::Applied); // Disable
        backend_a.push_outcome(ActionOutcome::Applied); // Close-guard Enable

        let mut state_a = AppState::new(backend_a.clone(), dir_a.state_path(), Language::En, true);
        state_a.update(Message::RequestDisable(ps2_id.clone()));
        state_a.update(Message::ModalForceToggled(true));
        state_a.update(Message::ConfirmDisableAction);
        assert!(state_a.countdown.is_some());

        // Case C: RequestDisable while countdown active is blocked with warning toast.
        let effect_c = state_a.update(Message::RequestDisable(usb_id.clone()));
        assert_eq!(effect_c, SideEffect::None);
        assert_eq!(state_a.modal, ModalState::None);
        assert_eq!(
            state_a.toast,
            Some(ToastBanner {
                level: ToastLevel::Warning,
                message: tr(Language::En, TextKey::ToastCountdownBlocked).to_string(),
            })
        );
        assert_eq!(backend_a.executed_actions().len(), 1);

        // Now test Case A close during countdown.
        let close_effect_a = state_a.update(Message::CloseRequested(window_id));
        assert_eq!(close_effect_a, SideEffect::CloseWindow(window_id));
        assert!(state_a.countdown.is_none());
        assert!(!state_a.persisted.is_managed_disabled(&ps2_id));
        let actions_a = backend_a.executed_actions();
        assert_eq!(actions_a.len(), 2);
        assert_eq!(actions_a[1].0, ActionKind::Enable);
        assert_eq!(actions_a[1].1, ps2_id);

        // Case B: countdown active + Enable returns Failed -> blocks close with Error toast.
        let dir_b = TempTestDir::new("close-b");
        let backend_b = Arc::new(MockBackend::new(win11_caps(), vec![ps2, usb]));
        backend_b.push_outcome(ActionOutcome::Applied); // Disable
        backend_b.push_outcome(ActionOutcome::Failed {
            exit_code: 5,
            output: "Access denied".to_string(),
        }); // Close-guard Enable fails
        backend_b.push_outcome(ActionOutcome::Applied); // Manual retry succeeds

        let mut state_b = AppState::new(backend_b.clone(), dir_b.state_path(), Language::En, true);
        state_b.update(Message::RequestDisable(ps2_id.clone()));
        state_b.update(Message::ModalForceToggled(true));
        state_b.update(Message::ConfirmDisableAction);

        let close_effect_b = state_b.update(Message::CloseRequested(window_id));
        assert_eq!(close_effect_b, SideEffect::None);
        let toast_b = state_b
            .toast
            .as_ref()
            .expect("expected error toast on failed revert");
        assert_eq!(toast_b.level, ToastLevel::Error);
        assert!(
            toast_b
                .message
                .contains(tr(Language::En, TextKey::CloseGuardRevertFailedAlert))
        );
        assert!(state_b.countdown.is_some());
        assert_eq!(state_b.countdown.as_ref().unwrap().seconds_left, 0);
        assert_eq!(
            state_b.countdown.as_ref().unwrap().revert_failure,
            Some(CountdownRevertFailure::CloseGuard)
        );

        // TickSecond while seconds_left == 0 must not spam Enable repeatedly.
        let calls_before_tick = backend_b.executed_actions().len();
        state_b.update(Message::TickSecond);
        assert_eq!(backend_b.executed_actions().len(), calls_before_tick);

        // Retry via RevertCountdownNow succeeds and clears countdown; then CloseRequested closes cleanly.
        state_b.update(Message::RevertCountdownNow);
        assert!(state_b.countdown.is_none());
        let close_after_retry = state_b.update(Message::CloseRequested(window_id));
        assert_eq!(close_after_retry, SideEffect::CloseWindow(window_id));
    }

    #[test]
    fn test_exit_3010_skips_countdown_marks_pending_restart_and_allows_undo() {
        let dir = TempTestDir::new("exit-3010");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2, usb]));
        backend.push_outcome(ActionOutcome::RebootRequired); // Disable returns 3010
        backend.push_outcome(ActionOutcome::Applied); // Undo Enable succeeds

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);

        assert!(state.countdown.is_none());
        assert!(state.is_pending_restart(&ps2_id));
        assert!(state.persisted.is_managed_disabled(&ps2_id));
        assert_eq!(state.toast.as_ref().map(|t| t.level), Some(ToastLevel::Info));
        assert_eq!(state.persisted.history.len(), 1);
        assert_eq!(state.persisted.history[0].outcome, "RebootRequired");
        assert_eq!(state.persisted.history[0].exit_code, Some(3010));

        // UndoPendingRestart re-enables and clears the pending restart state.
        state.update(Message::UndoPendingRestart(ps2_id.clone()));
        assert!(!state.is_pending_restart(&ps2_id));
        assert!(!state.persisted.is_managed_disabled(&ps2_id));
        assert_eq!(state.persisted.history.len(), 2);
        assert_eq!(state.persisted.history[1].action, ActionKind::Enable);

        let actions = backend.executed_actions();
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].0, ActionKind::Disable);
        assert_eq!(actions[1].0, ActionKind::Enable);
        assert_eq!(actions[1].1, ps2_id);
    }

    #[test]
    fn test_restore_all_disabled_enables_both_keyguard_and_external_disabled_devices() {
        let dir = TempTestDir::new("restore-all");
        let managed_ps2 = internal_ps2(DeviceStatus::Disabled);
        let external_disabled_usb = external_usb(
            r"HID\VID_046D&PID_C52B\7&AAAA&0&0000",
            Some("Logitech MX Keys"),
            DeviceStatus::Disabled,
        );
        let active_usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let mut initial = PersistedState::default();
        initial.mark_disabled(&managed_ps2.instance_id);
        save_state_atomic(&dir.state_path(), &initial).expect("seed state");

        let backend = Arc::new(MockBackend::new(
            win11_caps(),
            vec![
                managed_ps2.clone(),
                external_disabled_usb.clone(),
                active_usb,
            ],
        ));
        backend.push_outcome(ActionOutcome::Applied);
        backend.push_outcome(ActionOutcome::Applied);

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        assert_eq!(state.disabled_devices().len(), 2);
        assert!(state.persisted.is_managed_disabled(&managed_ps2.instance_id));
        assert!(
            !state
                .persisted
                .is_managed_disabled(&external_disabled_usb.instance_id)
        );

        state.update(Message::RestoreAllDisabled);

        let actions = backend.executed_actions();
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].0, ActionKind::Enable);
        assert_eq!(actions[0].1, managed_ps2.instance_id);
        assert_eq!(actions[1].0, ActionKind::Enable);
        assert_eq!(actions[1].1, external_disabled_usb.instance_id);

        assert!(state.persisted.managed_disabled_ids.is_empty());
        assert_eq!(state.persisted.history.len(), 2);
        assert!(state.disabled_devices().is_empty());
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Success,
                message: tr(Language::En, TextKey::ToastRestoreAllSuccess).to_string(),
            })
        );
    }

    #[test]
    fn test_raw_input_identified_matches_case_insensitively_and_expires() {
        let dir = TempTestDir::new("raw-input");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2]));
        let mut state = AppState::new(backend, dir.state_path(), Language::En, true);

        // Unknown device is ignored.
        state.update(Message::RawInputIdentified(
            r"HID\VID_9999&PID_0001\UNKNOWN".to_string(),
        ));
        assert!(state.pulsed_device.is_none());

        // Lowercase matching ID sets normalized pulsed_device.
        state.update(Message::RawInputIdentified(
            r"acpi\msi0007\4&2c29d78a&0".to_string(),
        ));
        let (norm_id, started_at) = state
            .pulsed_device
            .clone()
            .expect("expected pulsed_device to be set");
        assert_eq!(norm_id, ps2_id);
        assert!(state.is_device_pulsed(&ps2_id));
        assert!(state.is_device_pulsed(r"acpi\msi0007\4&2c29d78a&0"));

        // Deterministic expiry check at exact PULSE_DURATION_SECS boundary.
        state.expire_pulse_at(started_at + Duration::from_secs(PULSE_DURATION_SECS));
        assert!(state.pulsed_device.is_none());
        assert!(!state.is_device_pulsed(&ps2_id));

        // Also verify TickSecond clears an already-expired pulse.
        state.update(Message::RawInputIdentified(
            r"acpi\msi0007\4&2c29d78a&0".to_string(),
        ));
        if let Some(expired_instant) =
            Instant::now().checked_sub(Duration::from_secs(PULSE_DURATION_SECS + 1))
        {
            state.pulsed_device = Some((ps2_id.clone(), expired_instant));
            assert!(!state.is_device_pulsed(&ps2_id));
            state.update(Message::TickSecond);
            assert!(state.pulsed_device.is_none());
        }
    }

    #[test]
    fn test_needs_win11_force_shows_compatibility_warning_without_starting_countdown() {
        let dir = TempTestDir::new("win10-needs-force");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win10_caps(), vec![ps2, usb]));
        backend.push_outcome(ActionOutcome::NeedsWin11Force {
            exit_code: 50,
            output: "The request is not supported.".to_string(),
        });

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        state.update(Message::RequestDisable(ps2_id.clone()));
        match &state.modal {
            ModalState::ConfirmDisable {
                requires_force,
                is_last_keyboard,
                ..
            } => {
                assert!(!*requires_force);
                assert!(!*is_last_keyboard);
            }
            other => panic!("expected ConfirmDisable modal, got {other:?}"),
        }
        assert!(state.can_confirm_disable());

        state.update(Message::ConfirmDisableAction);
        assert!(state.countdown.is_none());
        assert!(!state.persisted.is_managed_disabled(&ps2_id));
        assert!(state.pending_restart_ids.is_empty());
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Warning,
                message: tr(Language::En, TextKey::Win10NeedsForceBanner).to_string(),
            })
        );
        assert_eq!(state.persisted.history.len(), 1);
        assert_eq!(state.persisted.history[0].outcome, "NeedsWin11Force");
        assert_eq!(state.persisted.history[0].exit_code, Some(50));
    }

    #[test]
    fn test_startup_corrupt_state_and_enumeration_error_toasts() {
        let dir = TempTestDir::new("startup-corrupt");
        std::fs::write(dir.state_path(), b"{corrupt json").expect("write corrupt state");

        let backend = Arc::new(MockBackend::new(
            win11_caps(),
            vec![internal_ps2(DeviceStatus::Enabled)],
        ));
        let state = AppState::new(backend, dir.state_path(), Language::Id, true);
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Warning,
                message: tr(Language::Id, TextKey::CorruptStateWarning).to_string(),
            })
        );

        let err_dir = TempTestDir::new("startup-enum-err");
        let err_backend = Arc::new(MockBackend::new(win11_caps(), vec![]));
        err_backend.set_devices(Err("SetupDiGetClassDevsW failed".to_string()));
        let err_state = AppState::new(err_backend, err_dir.state_path(), Language::En, false);
        assert!(err_state.devices.is_empty());
        assert_eq!(
            err_state.toast.as_ref().map(|t| t.level),
            Some(ToastLevel::Error)
        );
    }

    #[test]
    fn test_alias_theme_language_details_copy_export_osk_and_restart_workflows() {
        let dir = TempTestDir::new("misc-workflows");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2]));
        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);

        // Alias edit, save, reload from disk, and clear.
        state.update(Message::StartEditAlias(ps2_id.clone()));
        assert!(state.is_editing_alias(&ps2_id));
        state.update(Message::EditAliasChanged("  Laptop Built-In  ".to_string()));
        state.update(Message::SaveAlias);
        assert!(state.editing_alias.is_none());
        assert_eq!(state.persisted.alias_for(&ps2_id), Some("Laptop Built-In"));
        assert_eq!(
            load_state(&dir.state_path()).state.alias_for(&ps2_id),
            Some("Laptop Built-In")
        );

        state.update(Message::StartEditAlias(ps2_id.clone()));
        state.update(Message::EditAliasChanged("   ".to_string()));
        state.update(Message::SaveAlias);
        assert_eq!(state.persisted.alias_for(&ps2_id), None);

        state.update(Message::StartEditAlias(ps2_id.clone()));
        state.update(Message::CancelEditAlias);
        assert!(state.editing_alias.is_none());

        // Theme cycle: System -> Light -> Dark -> System.
        assert_eq!(state.persisted.theme, ThemePref::System);
        assert!(state.current_is_dark());
        state.update(Message::CycleTheme);
        assert_eq!(state.persisted.theme, ThemePref::Light);
        assert!(!state.current_is_dark());
        state.update(Message::CycleTheme);
        assert_eq!(state.persisted.theme, ThemePref::Dark);
        assert!(state.current_is_dark());
        state.update(Message::CycleTheme);
        assert_eq!(state.persisted.theme, ThemePref::System);

        // Language toggle: En -> Id -> En.
        assert_eq!(state.current_language(), Language::En);
        state.update(Message::ToggleLanguage);
        assert_eq!(state.persisted.language, LocalePref::Id);
        assert_eq!(state.current_language(), Language::Id);
        state.update(Message::ToggleLanguage);
        assert_eq!(state.persisted.language, LocalePref::En);
        assert_eq!(state.current_language(), Language::En);

        // Details toggle & CopyDiagnostics.
        assert!(!state.is_details_expanded(&ps2_id));
        state.update(Message::ToggleDetails(ps2_id.to_lowercase()));
        assert!(state.is_details_expanded(&ps2_id));
        let copy_effect = state.update(Message::CopyDiagnostics(ps2_id.clone()));
        match copy_effect {
            SideEffect::CopyClipboard(text) => {
                assert!(text.contains(&ps2_id));
                assert!(text.contains("Standard PS/2 Keyboard"));
                assert!(text.contains("ACPI"));
            }
            other => panic!("expected CopyClipboard, got {other:?}"),
        }

        // Export JSON & TXT + ExportCompleted.
        match state.update(Message::RequestExport(ExportFormat::Json)) {
            SideEffect::ExportDialog { format, content } => {
                assert_eq!(format, ExportFormat::Json);
                let parsed: serde_json::Value =
                    serde_json::from_str(&content).expect("export JSON must parse cleanly");
                assert_eq!(parsed["devices"][0]["instance_id"], ps2_id);
            }
            other => panic!("expected ExportDialog(Json), got {other:?}"),
        }
        match state.update(Message::RequestExport(ExportFormat::Txt)) {
            SideEffect::ExportDialog { format, content } => {
                assert_eq!(format, ExportFormat::Txt);
                assert!(content.contains(&ps2_id));
            }
            other => panic!("expected ExportDialog(Txt), got {other:?}"),
        }
        state.update(Message::ExportCompleted(Ok("report.json".to_string())));
        assert_eq!(
            state.toast.as_ref().map(|t| t.level),
            Some(ToastLevel::Success)
        );
        state.update(Message::ExportCompleted(Err("disk full".to_string())));
        assert_eq!(
            state.toast.as_ref().map(|t| t.level),
            Some(ToastLevel::Error)
        );

        // Tabs & modal cancel.
        assert_eq!(state.active_tab, ActiveTab::Devices);
        state.update(Message::SelectTab(ActiveTab::History));
        assert_eq!(state.active_tab, ActiveTab::History);
        state.update(Message::SelectTab(ActiveTab::Devices));
        assert_eq!(state.active_tab, ActiveTab::Devices);
        state.update(Message::RequestRestartModal);
        assert_eq!(state.modal, ModalState::ConfirmRestart);
        state.update(Message::CancelModal);
        assert_eq!(state.modal, ModalState::None);

        // OSK & Restart modal (all mocked!).
        state.update(Message::LaunchOsk);
        assert_eq!(backend.osk_call_count(), 1);
        backend.set_osk_result(Err("missing osk".to_string()));
        state.update(Message::LaunchOsk);
        assert_eq!(
            state.toast.as_ref().map(|t| t.level),
            Some(ToastLevel::Error)
        );

        state.update(Message::RequestRestartModal);
        assert_eq!(state.modal, ModalState::ConfirmRestart);
        backend.set_restart_result(Err("shutdown denied".to_string()));
        state.update(Message::ConfirmRestartWindows);
        assert_eq!(state.modal, ModalState::None);
        assert_eq!(backend.restart_call_count(), 1);
        assert_eq!(
            state.toast.as_ref().map(|t| t.level),
            Some(ToastLevel::Error)
        );

        state.update(Message::DismissToast);
        assert!(state.toast.is_none());
    }

    #[test]
    fn test_hotplug_unplugging_fallback_keyboard_upgrades_open_modal_to_last_keyboard_guard() {
        let dir = TempTestDir::new("hotplug-modal");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2.clone(), usb]));
        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);

        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        assert!(state.can_confirm_disable());

        // Fallback USB keyboard is unplugged before confirmation!
        backend.set_devices(Ok(vec![ps2]));
        state.update(Message::HotplugDetected);

        match &state.modal {
            ModalState::ConfirmDisable {
                is_last_keyboard, ..
            } => assert!(*is_last_keyboard),
            other => panic!("expected upgraded ConfirmDisable modal, got {other:?}"),
        }
        assert!(!state.can_confirm_disable());
    }

    #[test]
    fn test_save_state_failure_surfaces_non_blocking_warning_toast() {
        let dir = TempTestDir::new("save-fail");
        let blocked_state_path = dir.path().join("blocked_state.json");

        let backend = Arc::new(MockBackend::new(
            win11_caps(),
            vec![internal_ps2(DeviceStatus::Enabled)],
        ));
        let mut state = AppState::new(backend, blocked_state_path.clone(), Language::En, true);
        assert!(state.toast.is_none());

        // Place a directory at state_path after boot so atomic replace fails cleanly.
        std::fs::create_dir_all(&blocked_state_path).expect("create blocking dir at state_path");

        // Persisting a mutation to a directory path fails cleanly without panicking.
        state.update(Message::CycleTheme);
        assert_eq!(state.persisted.theme, ThemePref::Light);
        assert_eq!(
            state.toast.as_ref().map(|t| t.level),
            Some(ToastLevel::Warning)
        );
        assert!(
            state
                .toast
                .as_ref()
                .unwrap()
                .message
                .contains(tr(Language::En, TextKey::ToastSaveStateFailed))
        );
    }

    #[test]
    fn test_disable_failure_non_enabled_guards_request_enable_and_partial_restore() {
        let dir = TempTestDir::new("edge-guards");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let disabled_usb = external_usb(
            r"HID\VID_046D&PID_C52B\7&AAAA&0&0000",
            Some("Logitech MX Keys"),
            DeviceStatus::Disabled,
        );
        let disabled_usb_id = disabled_usb.instance_id.clone();
        let active_usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );
        let phantom = disconnected_phantoms(1).pop().unwrap();
        let phantom_id = phantom.instance_id.clone();

        let backend = Arc::new(MockBackend::new(
            win11_caps(),
            vec![ps2, disabled_usb, active_usb, phantom],
        ));
        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::Id, false);

        // RequestDisable on already-disabled or disconnected devices is safely ignored.
        state.update(Message::RequestDisable(disabled_usb_id.clone()));
        assert_eq!(state.modal, ModalState::None);
        state.update(Message::RequestDisable(phantom_id));
        assert_eq!(state.modal, ModalState::None);

        // CloseRequested with no countdown closes immediately without backend calls.
        let win_id = iced::window::Id::unique();
        assert_eq!(
            state.update(Message::CloseRequested(win_id)),
            SideEffect::CloseWindow(win_id)
        );
        assert!(backend.executed_actions().is_empty());

        // ToggleLanguage from system Indonesian switches to English, then back to Indonesian.
        assert_eq!(state.current_language(), Language::Id);
        state.update(Message::ToggleLanguage);
        assert_eq!(state.current_language(), Language::En);
        assert_eq!(state.persisted.language, LocalePref::En);

        // Failed disable does NOT start countdown or mark managed disabled.
        backend.push_outcome(ActionOutcome::Failed {
            exit_code: 5,
            output: "Access denied".to_string(),
        });
        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);
        assert!(state.countdown.is_none());
        assert!(!state.persisted.is_managed_disabled(&ps2_id));
        assert_eq!(state.toast.as_ref().map(|t| t.level), Some(ToastLevel::Error));

        // Direct RequestEnable on disabled_usb succeeds and clears managed ID.
        state.persisted.mark_disabled(&disabled_usb_id);
        backend.push_outcome(ActionOutcome::Applied);
        state.update(Message::RequestEnable(disabled_usb_id.clone()));
        assert!(!state.persisted.is_managed_disabled(&disabled_usb_id));
        assert_eq!(
            state.toast.as_ref().map(|t| t.level),
            Some(ToastLevel::Success)
        );

        // Partial RestoreAllDisabled: 1 succeeds, 1 fails -> Warning toast, failed ID stays managed.
        let d1 = internal_ps2(DeviceStatus::Disabled);
        let d2 = external_usb(
            r"HID\VID_046D&PID_C52B\7&BBBB&0&0000",
            Some("MX Mechanical"),
            DeviceStatus::Disabled,
        );
        state.persisted.mark_disabled(&d1.instance_id);
        state.persisted.mark_disabled(&d2.instance_id);
        backend.set_devices(Ok(vec![d1.clone(), d2.clone()]));
        state.update(Message::RefreshDevices);

        backend.push_outcome(ActionOutcome::Applied);
        backend.push_outcome(ActionOutcome::Failed {
            exit_code: 1,
            output: "Driver busy".to_string(),
        });
        state.update(Message::RestoreAllDisabled);

        assert!(!state.persisted.is_managed_disabled(&d1.instance_id));
        assert!(state.persisted.is_managed_disabled(&d2.instance_id));
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Warning,
                message: tr(Language::En, TextKey::ToastRestoreAllPartial).to_string(),
            })
        );
    }

    #[test]
    fn test_restore_all_includes_pending_restart_and_active_countdown_devices() {
        // Case A: Exit-3010 Pending Restart device (still Enabled in SetupAPI) is restored
        // by RestoreAllDisabled and surfaced by restorable_devices() while disabled_devices() stays strict.
        let dir_a = TempTestDir::new("restore-all-pending");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend_a = Arc::new(MockBackend::new(win11_caps(), vec![ps2.clone(), usb.clone()]));
        backend_a.push_outcome(ActionOutcome::RebootRequired); // Disable returns 3010
        backend_a.push_outcome(ActionOutcome::Applied); // RestoreAll Enable succeeds

        let mut state_a = AppState::new(backend_a.clone(), dir_a.state_path(), Language::En, true);
        state_a.update(Message::RequestDisable(ps2_id.clone()));
        state_a.update(Message::ModalForceToggled(true));
        state_a.update(Message::ConfirmDisableAction);

        assert!(state_a.is_pending_restart(&ps2_id));
        assert!(state_a.disabled_devices().is_empty());
        assert_eq!(state_a.restorable_devices().len(), 1);
        assert_eq!(state_a.restorable_devices()[0].instance_id, ps2_id);

        state_a.update(Message::RestoreAllDisabled);
        assert!(!state_a.is_pending_restart(&ps2_id));
        assert!(!state_a.persisted.is_managed_disabled(&ps2_id));
        assert!(state_a.restorable_devices().is_empty());
        let actions_a = backend_a.executed_actions();
        assert_eq!(actions_a.len(), 2);
        assert_eq!(actions_a[1].0, ActionKind::Enable);
        assert_eq!(actions_a[1].1, ps2_id);
        assert_eq!(
            state_a.toast,
            Some(ToastBanner {
                level: ToastLevel::Success,
                message: tr(Language::En, TextKey::ToastRestoreAllSuccess).to_string(),
            })
        );

        // Case B: Active countdown device with stale device cache (still Enabled or missing
        // from self.devices because refresh failed) is STILL restored & countdown cleared.
        let dir_b = TempTestDir::new("restore-all-countdown");
        let backend_b = Arc::new(MockBackend::new(win11_caps(), vec![ps2.clone(), usb.clone()]));
        backend_b.push_outcome(ActionOutcome::Applied); // Disable succeeds -> starts countdown
        backend_b.push_outcome(ActionOutcome::Applied); // RestoreAll Enable succeeds

        let mut state_b = AppState::new(backend_b.clone(), dir_b.state_path(), Language::En, true);
        state_b.update(Message::RequestDisable(ps2_id.clone()));
        state_b.update(Message::ModalForceToggled(true));
        state_b.update(Message::ConfirmDisableAction);
        assert!(state_b.countdown.is_some());

        // Simulate stale cache where the countdown device is missing from self.devices.
        state_b.devices = vec![usb];
        assert!(state_b.disabled_devices().is_empty());

        state_b.update(Message::RestoreAllDisabled);
        assert!(state_b.countdown.is_none());
        assert!(!state_b.persisted.is_managed_disabled(&ps2_id));
        let actions_b = backend_b.executed_actions();
        assert_eq!(actions_b.len(), 2);
        assert_eq!(actions_b[1].0, ActionKind::Enable);
        assert_eq!(actions_b[1].1, ps2_id);
        assert_eq!(
            state_b.toast,
            Some(ToastBanner {
                level: ToastLevel::Success,
                message: tr(Language::En, TextKey::ToastRestoreAllSuccess).to_string(),
            })
        );
    }

    #[test]
    fn test_restart_modal_and_confirm_blocked_while_countdown_active() {
        let dir = TempTestDir::new("restart-blocked-countdown");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2, usb]));
        backend.push_outcome(ActionOutcome::Applied);

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        state.update(Message::RequestDisable(ps2_id));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);
        assert!(state.countdown.is_some());

        state.update(Message::RequestRestartModal);
        assert_eq!(state.modal, ModalState::None);
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Warning,
                message: tr(Language::En, TextKey::ToastCountdownBlocked).to_string(),
            })
        );
        assert_eq!(backend.restart_call_count(), 0);

        // Even if ConfirmRestartWindows is dispatched directly during countdown, block it!
        state.modal = ModalState::ConfirmRestart;
        state.update(Message::ConfirmRestartWindows);
        assert_eq!(state.modal, ModalState::None);
        assert_eq!(backend.restart_call_count(), 0);
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Warning,
                message: tr(Language::En, TextKey::ToastCountdownBlocked).to_string(),
            })
        );
    }

    #[test]
    fn test_failed_manual_revert_preserves_remaining_timer_for_auto_revert() {
        let dir = TempTestDir::new("manual-revert-preserves-timer");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2, usb]));
        backend.push_outcome(ActionOutcome::Applied); // Disable
        backend.push_outcome(ActionOutcome::Failed {
            exit_code: 5,
            output: "Transient lock".to_string(),
        }); // Manual RevertCountdownNow fails
        backend.push_outcome(ActionOutcome::Failed {
            exit_code: 5,
            output: "Still busy".to_string(),
        }); // Manual RequestEnable on countdown device fails
        backend.push_outcome(ActionOutcome::Applied); // Auto-revert at 0 succeeds

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);

        // Tick 3 seconds down to 12.
        for _ in 0..3 {
            state.update(Message::TickSecond);
        }
        assert_eq!(state.countdown.as_ref().map(|c| c.seconds_left), Some(12));

        // Transient manual revert failure via RevertCountdownNow must NOT kill seconds_left.
        state.update(Message::RevertCountdownNow);
        assert_eq!(state.countdown.as_ref().map(|c| c.seconds_left), Some(12));
        assert_eq!(state.toast.as_ref().map(|t| t.level), Some(ToastLevel::Error));

        // Transient manual revert failure via RequestEnable must also preserve seconds_left.
        state.update(Message::RequestEnable(ps2_id.clone()));
        assert_eq!(state.countdown.as_ref().map(|c| c.seconds_left), Some(12));
        assert_eq!(state.toast.as_ref().map(|t| t.level), Some(ToastLevel::Error));

        // Remaining 12 ticks reach 0 and trigger automatic revert!
        for _ in 0..12 {
            state.update(Message::TickSecond);
        }
        assert!(state.countdown.is_none());
        assert!(!state.persisted.is_managed_disabled(&ps2_id));
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Success,
                message: tr(Language::En, TextKey::ToastAutoReverted).to_string(),
            })
        );
        assert_eq!(backend.executed_actions().len(), 4);

        // Also verify successful manual revert shows ToastEnableSuccess (not ToastAutoReverted).
        backend.push_outcome(ActionOutcome::Applied); // Disable
        backend.push_outcome(ActionOutcome::Applied); // Manual RevertCountdownNow
        state.update(Message::RequestDisable(ps2_id));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);
        state.update(Message::RevertCountdownNow);
        assert!(state.countdown.is_none());
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Success,
                message: tr(Language::En, TextKey::ToastEnableSuccess).to_string(),
            })
        );
    }

    #[test]
    fn test_confirm_disable_re_enumerates_and_blocks_toctou_unplug_escalation() {
        let dir = TempTestDir::new("toctou-confirm");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2.clone(), usb]));
        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);

        // Open modal while 2 keyboards are active (normal /force modal, not last keyboard).
        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        assert!(state.can_confirm_disable());

        // Fallback USB keyboard is unplugged WITHOUT any prior HotplugDetected message!
        backend.set_devices(Ok(vec![ps2.clone()]));

        // ConfirmDisableAction must re-enumerate live devices, detect escalation, block Disable,
        // and upgrade the modal to require typed "DISABLE".
        state.update(Message::ConfirmDisableAction);
        assert!(backend.executed_actions().is_empty());
        match &state.modal {
            ModalState::ConfirmDisable {
                is_last_keyboard,
                typed_confirm,
                ..
            } => {
                assert!(*is_last_keyboard);
                assert!(typed_confirm.is_empty());
            }
            other => panic!("expected escalated ConfirmDisable modal, got {other:?}"),
        }
        assert!(!state.can_confirm_disable());

        // If fresh enumeration fails during ConfirmDisableAction, fail closed with Error toast.
        state.update(Message::ModalTypedConfirmChanged("DISABLE".to_string()));
        assert!(state.can_confirm_disable());
        backend.set_devices(Err("SetupAPI transient failure".to_string()));
        state.update(Message::ConfirmDisableAction);
        assert!(backend.executed_actions().is_empty());
        assert_eq!(state.modal, ModalState::None);
        assert_eq!(state.toast.as_ref().map(|t| t.level), Some(ToastLevel::Error));
    }

    #[test]
    fn test_pending_restart_guards_reject_duplicate_disable_prune_stale_and_ignore_duplicate_undo() {
        let dir = TempTestDir::new("pending-restart-guards");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2.clone(), usb.clone()]));
        backend.push_outcome(ActionOutcome::RebootRequired); // Disable returns 3010
        backend.push_outcome(ActionOutcome::Applied); // First Undo succeeds

        let mut state = AppState::new(backend.clone(), dir.state_path(), Language::En, true);
        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);
        assert!(state.is_pending_restart(&ps2_id));

        // 1) RequestDisable on an already pending-restart device must NOT reopen ConfirmDisable.
        state.update(Message::DismissToast);
        state.update(Message::RequestDisable(ps2_id.clone()));
        assert_eq!(state.modal, ModalState::None);
        assert_eq!(
            state.toast,
            Some(ToastBanner {
                level: ToastLevel::Info,
                message: tr(Language::En, TextKey::PendingRestartTitle).to_string(),
            })
        );

        // 2) UndoPendingRestart succeeds once; duplicate UndoPendingRestart is a clean no-op.
        state.update(Message::UndoPendingRestart(ps2_id.clone()));
        assert!(!state.is_pending_restart(&ps2_id));
        assert_eq!(backend.executed_actions().len(), 2);
        assert_eq!(state.persisted.history.len(), 2);

        state.update(Message::UndoPendingRestart(ps2_id.clone()));
        assert_eq!(backend.executed_actions().len(), 2);
        assert_eq!(state.persisted.history.len(), 2);

        // 3) Re-enter pending restart, then observe live device becoming Disabled -> pruned on refresh.
        backend.push_outcome(ActionOutcome::RebootRequired);
        state.update(Message::RequestDisable(ps2_id.clone()));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);
        assert!(state.is_pending_restart(&ps2_id));

        backend.set_devices(Ok(vec![internal_ps2(DeviceStatus::Disabled), usb]));
        state.update(Message::RefreshDevices);
        assert!(!state.is_pending_restart(&ps2_id));
    }

    #[test]
    fn test_save_state_failure_preserves_existing_warning_toast() {
        let dir = TempTestDir::new("save-fail-preserve-warn");
        let blocked_state_path = dir.path().join("blocked_state.json");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win10_caps(), vec![ps2, usb]));
        backend.push_outcome(ActionOutcome::NeedsWin11Force {
            exit_code: 50,
            output: "Not supported".to_string(),
        });

        let mut state = AppState::new(backend, blocked_state_path.clone(), Language::En, true);
        std::fs::create_dir_all(&blocked_state_path).expect("block state_path with directory");

        state.update(Message::RequestDisable(ps2_id));
        state.update(Message::ConfirmDisableAction);

        let toast = state.toast.as_ref().expect("expected combined warning toast");
        assert_eq!(toast.level, ToastLevel::Warning);
        assert!(toast.message.contains(tr(Language::En, TextKey::Win10NeedsForceBanner)));
        assert!(toast.message.contains(tr(Language::En, TextKey::ToastSaveStateFailed)));
    }

    #[test]
    fn test_countdown_revert_failure_distinguishes_auto_timeout_and_close_guard() {
        let dir = TempTestDir::new("revert-failure-kind");
        let ps2 = internal_ps2(DeviceStatus::Enabled);
        let ps2_id = ps2.instance_id.clone();
        let usb = external_usb(
            r"HID\VID_3434&PID_0221\7&1234&0&0000",
            Some("Keychron K2 Pro"),
            DeviceStatus::Enabled,
        );

        let backend = Arc::new(MockBackend::new(win11_caps(), vec![ps2.clone(), usb.clone()]));
        backend.push_outcome(ActionOutcome::Applied); // Disable starts 15s countdown
        backend.push_outcome(ActionOutcome::Failed {
            exit_code: 5,
            output: "Auto-revert failed".to_string(),
        }); // AutoTimeout Enable fails
        backend.push_outcome(ActionOutcome::Failed {
            exit_code: 5,
            output: "Manual retry failed".to_string(),
        }); // Manual retry while failed preserves AutoTimeout
        backend.push_outcome(ActionOutcome::Failed {
            exit_code: 5,
            output: "Close-guard failed".to_string(),
        }); // CloseRequested upgrades to CloseGuard

        let mut state = AppState::new(backend, dir.state_path(), Language::En, true);
        state.update(Message::RequestDisable(ps2_id));
        state.update(Message::ModalForceToggled(true));
        state.update(Message::ConfirmDisableAction);
        assert_eq!(state.countdown.as_ref().unwrap().revert_failure, None);

        // Expire countdown via 15 ticks -> AutoTimeout failure.
        for _ in 0..AUTO_REVERT_SECONDS {
            state.update(Message::TickSecond);
        }
        let cd = state.countdown.as_ref().expect("countdown stays active on failure");
        assert_eq!(cd.seconds_left, 0);
        assert_eq!(cd.revert_failure, Some(CountdownRevertFailure::AutoTimeout));
        assert!(
            state
                .toast
                .as_ref()
                .unwrap()
                .message
                .contains(tr(Language::En, TextKey::AutoRevertFailedAlert))
        );
        assert!(
            !state
                .toast
                .as_ref()
                .unwrap()
                .message
                .contains(tr(Language::En, TextKey::CloseGuardRevertFailedAlert))
        );

        // Manual retry failure keeps AutoTimeout rather than falsely marking CloseGuard.
        state.update(Message::RevertCountdownNow);
        assert_eq!(
            state.countdown.as_ref().unwrap().revert_failure,
            Some(CountdownRevertFailure::AutoTimeout)
        );

        // Now attempting to close the window upgrades failure cause to CloseGuard.
        let effect = state.update(Message::CloseRequested(iced::window::Id::unique()));
        assert_eq!(effect, SideEffect::None);
        assert_eq!(
            state.countdown.as_ref().unwrap().revert_failure,
            Some(CountdownRevertFailure::CloseGuard)
        );
        assert!(
            state
                .toast
                .as_ref()
                .unwrap()
                .message
                .contains(tr(Language::En, TextKey::CloseGuardRevertFailedAlert))
        );
    }
}
