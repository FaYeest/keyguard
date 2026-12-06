//! KeyGuard `iced` graphical user interface views and shared visual components.

mod devices_view;
mod history_view;
mod modals;

use iced::font;
use iced::widget::{
    button, column, container, opaque, row, rule, space, stack, text, tooltip, Column,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding, Theme};

use crate::i18n::{Language, TextKey, tr};
use crate::model::OsCapabilities;
use crate::state::{
    ActiveTab, AppState, CountdownRevertFailure, ExportFormat, Message, ModalState,
    RevertCountdown, ToastBanner, ToastLevel,
};
use crate::theme::{PaletteTokens, ThemePref, palette_tokens};

/// Opens a native save-file dialog for exporting diagnostics and action history.
///
/// Returns `None` if the user cancels the dialog, `Some(Ok(path))` after writing
/// the file, or `Some(Err(reason))` if the write fails.
pub async fn save_export_dialog(
    format: ExportFormat,
    content: String,
) -> Option<Result<String, String>> {
    let (default_name, filter_name, extension) = match format {
        ExportFormat::Json => ("keyguard-diagnostics.json", "JSON", "json"),
        ExportFormat::Txt => ("keyguard-diagnostics.txt", "Text", "txt"),
    };

    let handle = rfd::AsyncFileDialog::new()
        .set_file_name(default_name)
        .add_filter(filter_name, &[extension])
        .save_file()
        .await?;

    let path_display = handle.path().display().to_string();
    match handle.write(content.as_bytes()).await {
        Ok(()) => Some(Ok(path_display)),
        Err(err) => Some(Err(err.to_string())),
    }
}

/// Renders the complete KeyGuard window layout for the current [`AppState`].
pub fn view(state: &AppState) -> Element<'_, Message> {
    let lang = state.current_language();
    let is_dark = state.current_is_dark();
    let tokens = palette_tokens(is_dark);

    let header = header_bar(state, lang, tokens, is_dark);
    let tabs = tab_bar(state, lang, tokens, is_dark);

    let mut page = Column::new()
        .spacing(12)
        .width(Length::Fill)
        .height(Length::Fill)
        .push(header);

    let mut main_body = Column::new()
        .spacing(12)
        .padding(Padding {
            top: 12.0,
            right: 16.0,
            bottom: 14.0,
            left: 16.0,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .push(tabs);

    if let Some(countdown) = &state.countdown {
        main_body = main_body.push(countdown_banner(countdown, lang, tokens, is_dark));
    }

    if !state.pending_restart_ids.is_empty() {
        main_body = main_body.push(pending_restart_banner(state, lang, tokens, is_dark));
    }

    if let Some(toast) = &state.toast {
        main_body = main_body.push(toast_banner(toast, lang, tokens, is_dark));
    }

    let tab_content = match state.active_tab {
        ActiveTab::Devices => devices_view::view(state, lang, tokens, is_dark),
        ActiveTab::History => history_view::view(state, lang, tokens, is_dark),
    };
    main_body = main_body.push(tab_content);

    page = page.push(main_body);

    let base: Element<'_, Message> = container(page)
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    if state.modal != ModalState::None {
        if let Some(modal_card) = modals::view(state, lang, tokens, is_dark) {
            let scrim_alpha = if is_dark { 0.72 } else { 0.50 };
            let backdrop = opaque(
                container(modal_card)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(24)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Color::from_rgba(0.03, 0.05, 0.08, scrim_alpha).into()),
                        ..container::Style::default()
                    }),
            );
            return stack![base, backdrop].into();
        }
    }

    base
}

fn header_bar<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let (os_label, os_accent) = os_capability_pill(state.capabilities, lang, tokens);

    let osk_button = tooltip(
        button(text(tr(lang, TextKey::BtnOsk)).size(12.5).font(semibold_font()))
            .padding([6, 10])
            .style(secondary_btn_style(tokens, is_dark))
            .on_press(Message::LaunchOsk),
        container(text(tr(lang, TextKey::TooltipOsk)).size(12))
            .padding([6, 10])
            .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.card)),
        tooltip::Position::Bottom,
    );

    let refresh_button = button(text(tr(lang, TextKey::BtnRefresh)).size(12.5))
        .padding([6, 10])
        .style(secondary_btn_style(tokens, is_dark))
        .on_press(Message::RefreshDevices);

    let theme_key = match state.persisted.theme {
        ThemePref::System => TextKey::ThemeSystem,
        ThemePref::Light => TextKey::ThemeLight,
        ThemePref::Dark => TextKey::ThemeDark,
    };
    let theme_button = button(text(tr(lang, theme_key)).size(12.5))
        .padding([6, 10])
        .style(secondary_btn_style(tokens, is_dark))
        .on_press(Message::CycleTheme);

    let lang_label = match lang {
        Language::En => format!(
            "{} / {}",
            tr(lang, TextKey::LangToggleEn),
            tr(lang, TextKey::LangToggleId)
        ),
        Language::Id => format!(
            "{} / {}",
            tr(lang, TextKey::LangToggleId),
            tr(lang, TextKey::LangToggleEn)
        ),
    };
    let lang_button = button(text(lang_label).size(12.5).font(semibold_font()))
        .padding([6, 10])
        .style(secondary_btn_style(tokens, is_dark))
        .on_press(Message::ToggleLanguage);

    let header_row = row![
        column![
            row![
                text(tr(lang, TextKey::AppTitle))
                    .size(20)
                    .font(semibold_font()),
                badge(os_label, os_accent, is_dark),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            text(tr(lang, TextKey::AppSubtitle))
                .size(12)
                .color(tokens.text_muted),
        ]
        .spacing(2),
        space::horizontal(),
        row![osk_button, refresh_button, theme_button, lang_button]
            .spacing(6)
            .align_y(Alignment::Center),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    column![
        container(header_row)
            .padding([12, 16])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(tokens.surface.into()),
                ..container::Style::default()
            }),
        subtle_rule(tokens),
    ]
    .width(Length::Fill)
    .into()
}

fn tab_bar<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let devices_active = state.active_tab == ActiveTab::Devices;
    let history_active = state.active_tab == ActiveTab::History;

    let restore_count = history_view::recovery_item_count(state);

    let history_label = if restore_count > 0 {
        format!(
            "{} ({restore_count})",
            tr(lang, TextKey::TabHistoryRestore)
        )
    } else {
        tr(lang, TextKey::TabHistoryRestore).to_string()
    };

    let devices_tab = button(
        text(tr(lang, TextKey::TabDevices))
            .size(13.5)
            .font(semibold_font()),
    )
    .padding([7, 16])
    .style(tab_btn_style(devices_active, tokens, is_dark))
    .on_press(Message::SelectTab(ActiveTab::Devices));

    let history_tab = button(text(history_label).size(13.5).font(semibold_font()))
        .padding([7, 16])
        .style(tab_btn_style(history_active, tokens, is_dark))
        .on_press(Message::SelectTab(ActiveTab::History));

    row![devices_tab, history_tab]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

fn countdown_banner_body(countdown: &RevertCountdown, lang: Language) -> String {
    match countdown.revert_failure {
        Some(CountdownRevertFailure::CloseGuard) => {
            tr(lang, TextKey::CloseGuardRevertFailedAlert).to_string()
        }
        Some(CountdownRevertFailure::AutoTimeout) => {
            tr(lang, TextKey::AutoRevertFailedAlert).to_string()
        }
        None if countdown.seconds_left == 0 => {
            tr(lang, TextKey::AutoRevertFailedAlert).to_string()
        }
        None => format!(
            "{} {}{}",
            tr(lang, TextKey::CountdownMessagePrefix),
            countdown.seconds_left,
            tr(lang, TextKey::CountdownSecondsSuffix)
        ),
    }
}

fn countdown_banner<'a>(
    countdown: &'a RevertCountdown,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let revert_failed = countdown.revert_failure.is_some() || countdown.seconds_left == 0;
    let accent = if revert_failed {
        tokens.danger
    } else {
        tokens.warning
    };

    let body_text = countdown_banner_body(countdown, lang);

    let revert_label = tr(
        lang,
        if revert_failed {
            TextKey::BtnRetryRevert
        } else {
            TextKey::BtnRevertNow
        },
    );

    let mut actions = row![
        button(text(revert_label).size(12.5).font(semibold_font()))
            .padding([7, 12])
            .style(success_btn_style())
            .on_press(Message::RevertCountdownNow),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if revert_failed {
        actions = actions.push(
            button(text(tr(lang, TextKey::BtnOsk)).size(12.5).font(semibold_font()))
                .padding([7, 12])
                .style(secondary_btn_style(tokens, is_dark))
                .on_press(Message::LaunchOsk),
        );
    }

    actions = actions.push(
        button(
            text(tr(lang, TextKey::BtnKeepDisabled))
                .size(12.5)
                .font(semibold_font()),
        )
        .padding([7, 12])
        .style(secondary_btn_style(tokens, is_dark))
        .on_press(Message::KeepDisabled),
    );

    container(
        row![
            column![
                row![
                    text(tr(lang, TextKey::CountdownTitle))
                        .size(14)
                        .font(semibold_font())
                        .color(accent),
                    text("—").size(13).color(tokens.text_muted),
                    text(countdown.display_name.as_str())
                        .size(13.5)
                        .font(semibold_font()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text(body_text).size(12.5),
            ]
            .spacing(3)
            .width(Length::Fill),
            actions,
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([10, 14])
    .width(Length::Fill)
    .style(move |_| tinted_box_style(accent, is_dark))
    .into()
}

fn pending_restart_banner<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let countdown_active = state.countdown.is_some();
    let targets = state.pending_restart_targets();

    let mut targets_col = Column::new().spacing(6).width(Length::Fill);
    for (instance_id, display_name) in targets {
        let undo_btn = button(text(tr(lang, TextKey::BtnUndoEnable)).size(12))
            .padding([5, 10])
            .style(secondary_btn_style(tokens, is_dark))
            .on_press_maybe(if countdown_active {
                None
            } else {
                Some(Message::UndoPendingRestart(instance_id))
            });

        targets_col = targets_col.push(
            row![
                text(display_name)
                    .size(12.5)
                    .font(semibold_font())
                    .width(Length::Fill),
                undo_btn,
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        );
    }

    let restart_text_color = if is_dark {
        Color::from_rgb8(0x0F, 0x17, 0x2A)
    } else {
        Color::WHITE
    };

    let header_row = row![
        column![
            text(tr(lang, TextKey::PendingRestartTitle))
                .size(14)
                .font(semibold_font())
                .color(tokens.warning),
            text(tr(lang, TextKey::PendingRestartBody)).size(12.5),
        ]
        .spacing(2)
        .width(Length::Fill),
        button(
            text(tr(lang, TextKey::BtnRestartWindows))
                .size(12.5)
                .font(semibold_font()),
        )
        .padding([7, 14])
        .style(accent_btn_style(tokens.warning, restart_text_color))
        .on_press_maybe(if countdown_active {
            None
        } else {
            Some(Message::RequestRestartModal)
        }),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    container(
        column![header_row, targets_col]
            .spacing(8)
            .width(Length::Fill),
    )
    .padding([10, 14])
    .width(Length::Fill)
    .style(move |_| tinted_box_style(tokens.warning, is_dark))
    .into()
}

fn toast_banner<'a>(
    toast: &'a ToastBanner,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let accent = match toast.level {
        ToastLevel::Info => tokens.info,
        ToastLevel::Success => tokens.success,
        ToastLevel::Warning => tokens.warning,
        ToastLevel::Error => tokens.danger,
    };

    container(
        row![
            text(toast.message.as_str())
                .size(12.5)
                .color(accent)
                .width(Length::Fill),
            button(text(tr(lang, TextKey::BtnDismiss)).size(12))
                .padding([4, 10])
                .style(secondary_btn_style(tokens, is_dark))
                .on_press(Message::DismissToast),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([8, 12])
    .width(Length::Fill)
    .style(move |_| tinted_box_style(accent, is_dark))
    .into()
}

fn os_capability_pill(
    capabilities: OsCapabilities,
    lang: Language,
    tokens: PaletteTokens,
) -> (&'static str, Color) {
    let is_win11 = capabilities.major >= 10 && capabilities.build >= 22000;
    let is_win10 = capabilities.major >= 10 && capabilities.build < 22000;

    if is_win11 {
        if capabilities.supports_pnputil_force {
            (tr(lang, TextKey::OsCapWin11ForceOk), tokens.success)
        } else {
            (tr(lang, TextKey::OsCapWin11NoForce), tokens.warning)
        }
    } else if is_win10 {
        if capabilities.supports_pnputil_force {
            (tr(lang, TextKey::OsCapForceOk), tokens.success)
        } else {
            (tr(lang, TextKey::OsCapWin10NoForce), tokens.warning)
        }
    } else if capabilities.supports_pnputil_force {
        (tr(lang, TextKey::OsCapForceOk), tokens.success)
    } else {
        (tr(lang, TextKey::OsCapNoForce), tokens.warning)
    }
}

pub(crate) fn semibold_font() -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    }
}

pub(crate) fn mono_font() -> Font {
    Font::MONOSPACE
}

fn composite_over(fg: Color, bg: Color) -> Color {
    let a = fg.a.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    Color {
        r: (fg.r * a + bg.r * inv).clamp(0.0, 1.0),
        g: (fg.g * a + bg.g * inv).clamp(0.0, 1.0),
        b: (fg.b * a + bg.b * inv).clamp(0.0, 1.0),
        a: 1.0,
    }
}

pub(crate) fn badge_style(accent: Color, is_dark: bool) -> container::Style {
    let tokens = palette_tokens(is_dark);
    let fill = if is_dark { tokens.bg } else { tokens.card };
    container::Style {
        background: Some(fill.into()),
        border: Border {
            color: accent,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    }
}

pub(crate) fn badge<'a>(
    label: impl Into<String>,
    accent: Color,
    is_dark: bool,
) -> Element<'a, Message> {
    container(text(label.into()).size(11.5).font(semibold_font()).color(accent))
        .padding([3, 8])
        .style(move |_| badge_style(accent, is_dark))
        .into()
}

pub(crate) fn solid_badge<'a>(
    label: impl Into<String>,
    background: Color,
    foreground: Color,
) -> Element<'a, Message> {
    container(
        text(label.into())
            .size(11.5)
            .font(semibold_font())
            .color(foreground),
    )
    .padding([3, 9])
    .style(move |_| container::Style {
        background: Some(background.into()),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

pub(crate) fn neutral_pill<'a>(
    label: impl Into<String>,
    tokens: PaletteTokens,
) -> Element<'a, Message> {
    container(
        text(label.into())
            .size(11)
            .font(mono_font())
            .color(tokens.text_muted),
    )
    .padding([3, 8])
    .style(move |_| container::Style {
        background: Some(tokens.surface.into()),
        border: Border {
            color: tokens.border,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

pub(crate) fn card_style(
    _tokens: PaletteTokens,
    border_color: Color,
    border_width: f32,
    background: Color,
) -> container::Style {
    container::Style {
        background: Some(background.into()),
        border: Border {
            color: border_color,
            width: border_width,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    }
}

pub(crate) fn tinted_box_style(accent: Color, is_dark: bool) -> container::Style {
    let tokens = palette_tokens(is_dark);
    let base = if is_dark { tokens.bg } else { tokens.card };
    let tint_alpha = if is_dark { 0.08 } else { 0.06 };
    let fill = composite_over(
        Color {
            a: tint_alpha,
            ..accent
        },
        base,
    );
    container::Style {
        background: Some(fill.into()),
        border: Border {
            color: accent,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    }
}

pub(crate) fn subtle_rule(tokens: PaletteTokens) -> Element<'static, Message> {
    rule::horizontal(1)
        .style(move |_| rule::Style {
            color: tokens.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

pub(crate) fn primary_btn_style() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = button::primary(theme, status);
        style.border.radius = 6.0.into();
        style
    }
}

pub(crate) fn success_btn_style() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = button::success(theme, status);
        style.border.radius = 6.0.into();
        style
    }
}

pub(crate) fn danger_btn_style() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = button::danger(theme, status);
        style.border.radius = 6.0.into();
        style
    }
}

pub(crate) fn accent_btn_style(
    base_bg: Color,
    text_color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = match status {
            button::Status::Active => base_bg,
            button::Status::Hovered => adjust_brightness(base_bg, 0.08),
            button::Status::Pressed => adjust_brightness(base_bg, -0.06),
            button::Status::Disabled => Color { a: 0.40, ..base_bg },
        };
        let fg = match status {
            button::Status::Disabled => Color {
                a: 0.55,
                ..text_color
            },
            _ => text_color,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
            ..button::Style::default()
        }
    }
}

pub(crate) fn secondary_btn_style(
    tokens: PaletteTokens,
    is_dark: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let palette = theme.palette();
        let bg = match status {
            button::Status::Active => tokens.card,
            button::Status::Hovered => {
                if is_dark {
                    adjust_brightness(tokens.card, 0.07)
                } else {
                    tokens.surface
                }
            }
            button::Status::Pressed => tokens.surface,
            button::Status::Disabled => Color {
                a: 0.50,
                ..tokens.surface
            },
        };
        let fg = match status {
            button::Status::Disabled => Color {
                a: 0.45,
                ..palette.text
            },
            _ => palette.text,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: tokens.border,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..button::Style::default()
        }
    }
}

fn tab_btn_style(
    active: bool,
    tokens: PaletteTokens,
    is_dark: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if active {
            let mut style = button::primary(theme, status);
            style.border.radius = 8.0.into();
            style
        } else {
            let mut style = secondary_btn_style(tokens, is_dark)(theme, status);
            style.border.radius = 8.0.into();
            style
        }
    }
}

fn adjust_brightness(color: Color, delta: f32) -> Color {
    Color {
        r: (color.r + delta).clamp(0.0, 1.0),
        g: (color.g + delta).clamp(0.0, 1.0),
        b: (color.b + delta).clamp(0.0, 1.0),
        a: color.a,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;

    use super::*;
    use crate::backend::KeyboardBackend;
    use crate::i18n::LocalePref;
    use crate::model::{
        ActionKind, ActionOutcome, DeviceOrigin, DeviceStatus, KeyboardDevice, OsCapabilities,
    };
    use crate::state::{
        ActiveTab, AppState, CountdownRevertFailure, ModalState, RevertCountdown, ToastBanner,
        ToastLevel,
    };
    use crate::storage::HistoryEntry;
    use crate::theme::{ThemePref, keyguard_theme};

    struct SmokeBackend {
        devices: Vec<KeyboardDevice>,
        capabilities: OsCapabilities,
    }

    impl KeyboardBackend for SmokeBackend {
        fn os_capabilities(&self) -> OsCapabilities {
            self.capabilities
        }

        fn enumerate_keyboards(&self) -> Result<Vec<KeyboardDevice>, String> {
            Ok(self.devices.clone())
        }

        fn execute_action(
            &self,
            _action: ActionKind,
            _device: &KeyboardDevice,
            _supports_force: bool,
        ) -> ActionOutcome {
            ActionOutcome::Applied
        }

        fn launch_osk(&self) -> Result<(), String> {
            Ok(())
        }

        fn restart_windows(&self) -> Result<(), String> {
            Ok(())
        }
    }

    fn sample_devices() -> Vec<KeyboardDevice> {
        vec![
            KeyboardDevice {
                instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
                friendly_name: "Standard PS/2 Keyboard".to_string(),
                parent_product_name: None,
                manufacturer: Some("(Standard keyboards)".to_string()),
                enumerator: Some("ACPI".to_string()),
                hardware_ids: vec![r"ACPI\VEN_MSI&DEV_0007".to_string()],
                status: DeviceStatus::Enabled,
                problem_code: 0,
                present: true,
                origin: DeviceOrigin::InternalPs2,
                is_critical_input: true,
            },
            KeyboardDevice {
                instance_id: r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000".to_string(),
                friendly_name: "HID Keyboard Device".to_string(),
                parent_product_name: Some("Keychron K2 Pro".to_string()),
                manufacturer: Some("Keychron".to_string()),
                enumerator: Some("HID".to_string()),
                hardware_ids: vec![r"HID\VID_3554&PID_F567".to_string()],
                status: DeviceStatus::Disabled,
                problem_code: 22,
                present: true,
                origin: DeviceOrigin::ExternalUsb,
                is_critical_input: false,
            },
            KeyboardDevice {
                instance_id: r"HID\VID_0000&PID_0001\8&PHANTOM&0".to_string(),
                friendly_name: "Phantom Keyboard".to_string(),
                parent_product_name: None,
                manufacturer: None,
                enumerator: Some("HID".to_string()),
                hardware_ids: vec![],
                status: DeviceStatus::Disconnected,
                problem_code: 45,
                present: false,
                origin: DeviceOrigin::HidAmbiguous,
                is_critical_input: false,
            },
            KeyboardDevice {
                instance_id: r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}\9&BT&0".to_string(),
                friendly_name: "Bluetooth HID Keyboard".to_string(),
                parent_product_name: Some("MX Keys Mini".to_string()),
                manufacturer: Some("Logitech".to_string()),
                enumerator: Some("BTHENUM".to_string()),
                hardware_ids: vec![],
                status: DeviceStatus::Problem(10),
                problem_code: 10,
                present: true,
                origin: DeviceOrigin::ExternalBluetooth,
                is_critical_input: false,
            },
        ]
    }

    fn build_smoke_state() -> AppState {
        let backend = Arc::new(SmokeBackend {
            devices: sample_devices(),
            capabilities: OsCapabilities {
                major: 10,
                minor: 0,
                build: 26100,
                supports_pnputil_force: true,
            },
        });
        let temp_path = PathBuf::from(std::env::temp_dir()).join("keyguard-ui-smoke-nonexistent.json");
        let mut state = AppState::new(backend, temp_path, Language::En, true);
        state
            .persisted
            .set_alias(r"ACPI\MSI0007\4&2C29D78A&0", "Laptop Internal");
        state
            .persisted
            .mark_disabled(r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000");
        state.persisted.push_history(HistoryEntry {
            timestamp_utc: "2026-12-06T12:34:56Z".to_string(),
            action: ActionKind::Disable,
            instance_id: r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000".to_string(),
            display_name: "Keychron K2 Pro".to_string(),
            outcome: "Applied".to_string(),
            exit_code: Some(0),
            detail: "Disabled cleanly".to_string(),
        });
        state
    }

    #[test]
    fn test_view_renders_across_themes_languages_tabs_banners_and_modals() {
        let mut state = build_smoke_state();
        state.show_disconnected = true;
        state
            .expanded_details
            .insert(r"ACPI\MSI0007\4&2C29D78A&0".to_string());
        state.pulsed_device = Some((r"ACPI\MSI0007\4&2C29D78A&0".to_string(), Instant::now()));
        state.editing_alias = Some((
            r"HID\VID_3554&PID_F567&MI_00\7&21015942&0&0000".to_string(),
            "Work Keyboard".to_string(),
        ));
        state
            .pending_restart_ids
            .insert(r"ACPI\MSI0007\4&2C29D78A&0".to_string());
        state.toast = Some(ToastBanner {
            level: ToastLevel::Warning,
            message: "Smoke warning toast".to_string(),
        });

        let modal_variants = [
            ModalState::None,
            ModalState::ConfirmDisable {
                device: state.devices[0].clone(),
                requires_force: false,
                is_last_keyboard: false,
                force_checked: false,
                typed_confirm: String::new(),
            },
            ModalState::ConfirmDisable {
                device: state.devices[0].clone(),
                requires_force: true,
                is_last_keyboard: false,
                force_checked: true,
                typed_confirm: String::new(),
            },
            ModalState::ConfirmDisable {
                device: state.devices[0].clone(),
                requires_force: true,
                is_last_keyboard: true,
                force_checked: false,
                typed_confirm: "DISA".to_string(),
            },
            ModalState::ConfirmRestart,
        ];

        for theme in [ThemePref::Light, ThemePref::Dark, ThemePref::System] {
            state.persisted.theme = theme;
            for locale in [LocalePref::En, LocalePref::Id] {
                state.persisted.language = locale;
                for tab in [ActiveTab::Devices, ActiveTab::History] {
                    state.active_tab = tab;
                    for countdown in [
                        None,
                        Some(RevertCountdown {
                            instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
                            display_name: "Laptop Internal".to_string(),
                            seconds_left: 12,
                            revert_failure: None,
                        }),
                        Some(RevertCountdown {
                            instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
                            display_name: "Laptop Internal".to_string(),
                            seconds_left: 0,
                            revert_failure: Some(CountdownRevertFailure::AutoTimeout),
                        }),
                        Some(RevertCountdown {
                            instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
                            display_name: "Laptop Internal".to_string(),
                            seconds_left: 0,
                            revert_failure: Some(CountdownRevertFailure::CloseGuard),
                        }),
                    ] {
                        state.countdown = countdown;
                        for modal in &modal_variants {
                            state.modal = modal.clone();
                            let _element = view(&state);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn test_view_renders_empty_devices_and_empty_history_states() {
        let backend = Arc::new(SmokeBackend {
            devices: Vec::new(),
            capabilities: OsCapabilities {
                major: 10,
                minor: 0,
                build: 19045,
                supports_pnputil_force: false,
            },
        });
        let temp_path = PathBuf::from(std::env::temp_dir()).join("keyguard-ui-empty-nonexistent.json");
        let mut state = AppState::new(backend, temp_path, Language::Id, false);

        state.active_tab = ActiveTab::Devices;
        drop(view(&state));

        state.active_tab = ActiveTab::History;
        drop(view(&state));
    }

    #[test]
    fn test_recovery_item_count_deduplicates_disabled_pending_and_countdown() {
        let mut state = build_smoke_state();
        // Initially 1 disabled keyboard in `sample_devices()`.
        assert_eq!(history_view::recovery_item_count(&state), 1);

        // Adding a pending-restart entry for an enabled device adds 1 more restorable item.
        state
            .pending_restart_ids
            .insert(r"ACPI\MSI0007\4&2C29D78A&0".to_string());
        assert_eq!(history_view::recovery_item_count(&state), 2);

        // Countdown targeting an already-counted device must not double-count.
        state.countdown = Some(RevertCountdown {
            instance_id: r"acpi\msi0007\4&2c29d78a&0".to_string(),
            display_name: "Laptop Internal".to_string(),
            seconds_left: 10,
            revert_failure: None,
        });
        assert_eq!(history_view::recovery_item_count(&state), 2);

        // Countdown targeting a distinct device ID increments the count by 1.
        state.countdown = Some(RevertCountdown {
            instance_id: r"HID\VID_9999&PID_0001\7&CUSTOM&0".to_string(),
            display_name: "Custom Unlisted".to_string(),
            seconds_left: 10,
            revert_failure: None,
        });
        assert_eq!(history_view::recovery_item_count(&state), 3);
    }

    fn srgb_channel_to_linear(c: f32) -> f64 {
        let c = f64::from(c.clamp(0.0, 1.0));
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn relative_luminance(color: Color) -> f64 {
        0.2126 * srgb_channel_to_linear(color.r)
            + 0.7152 * srgb_channel_to_linear(color.g)
            + 0.0722 * srgb_channel_to_linear(color.b)
    }

    fn wcag_contrast_ratio(fg: Color, bg: Color) -> f64 {
        let l1 = relative_luminance(fg);
        let l2 = relative_luminance(bg);
        let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (lighter + 0.05) / (darker + 0.05)
    }

    fn extract_solid_bg(style: container::Style) -> Color {
        match style.background {
            Some(Background::Color(color)) => color,
            other => panic!("expected solid Background::Color, got {other:?}"),
        }
    }

    #[test]
    fn test_badge_and_tinted_box_wcag_aa_contrast_across_all_surfaces() {
        for is_dark in [false, true] {
            let pref = if is_dark {
                ThemePref::Dark
            } else {
                ThemePref::Light
            };
            let palette = keyguard_theme(pref, is_dark).palette();
            let tokens = palette_tokens(is_dark);

            let surfaces = [
                ("bg", tokens.bg),
                ("surface", tokens.surface),
                ("card", tokens.card),
                ("pulse_bg", tokens.pulse_bg),
            ];
            let accents = [
                ("info", tokens.info),
                ("success", tokens.success),
                ("warning", tokens.warning),
                ("danger", tokens.danger),
                ("text_muted", tokens.text_muted),
            ];

            for (accent_name, accent) in accents {
                let badge_bg = extract_solid_bg(badge_style(accent, is_dark));
                let box_bg = extract_solid_bg(tinted_box_style(accent, is_dark));

                for (surface_name, surface) in surfaces {
                    let composited_badge_bg = composite_over(badge_bg, surface);
                    let badge_ratio = wcag_contrast_ratio(accent, composited_badge_bg);
                    assert!(
                        badge_ratio >= 4.5,
                        "badge({accent_name}) on {surface_name} (is_dark={is_dark}) contrast {badge_ratio:.2} < 4.5"
                    );

                    let composited_box_bg = composite_over(box_bg, surface);
                    for (fg_name, fg) in [
                        (accent_name, accent),
                        ("text", palette.text),
                        ("text_muted", tokens.text_muted),
                    ] {
                        let box_ratio = wcag_contrast_ratio(fg, composited_box_bg);
                        assert!(
                            box_ratio >= 4.5,
                            "tinted_box({accent_name}) fg={fg_name} on {surface_name} (is_dark={is_dark}) contrast {box_ratio:.2} < 4.5"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_countdown_banner_distinguishes_auto_timeout_and_close_guard_copy() {
        let active = RevertCountdown {
            instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
            display_name: "Laptop Internal".to_string(),
            seconds_left: 9,
            revert_failure: None,
        };
        let auto_failed = RevertCountdown {
            instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
            display_name: "Laptop Internal".to_string(),
            seconds_left: 0,
            revert_failure: Some(CountdownRevertFailure::AutoTimeout),
        };
        let close_failed = RevertCountdown {
            instance_id: r"ACPI\MSI0007\4&2C29D78A&0".to_string(),
            display_name: "Laptop Internal".to_string(),
            seconds_left: 0,
            revert_failure: Some(CountdownRevertFailure::CloseGuard),
        };

        for lang in [Language::En, Language::Id] {
            let active_copy = countdown_banner_body(&active, lang);
            assert!(active_copy.contains('9'));
            assert!(active_copy.contains(tr(lang, TextKey::CountdownMessagePrefix)));

            let auto_copy = countdown_banner_body(&auto_failed, lang);
            assert_eq!(auto_copy, tr(lang, TextKey::AutoRevertFailedAlert));
            assert_ne!(auto_copy, tr(lang, TextKey::CloseGuardRevertFailedAlert));

            let close_copy = countdown_banner_body(&close_failed, lang);
            assert_eq!(close_copy, tr(lang, TextKey::CloseGuardRevertFailedAlert));
        }

        // Verify full banner widget tree renders cleanly for all three states.
        let mut state = build_smoke_state();
        for cd in [active, auto_failed, close_failed] {
            state.countdown = Some(cd);
            drop(view(&state));
        }
    }
}
