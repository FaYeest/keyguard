//! Devices tab view: active counter, Raw Input hint, disconnected filter, and keyboard cards.

use iced::widget::{
    button, column, container, row, scrollable, space, text, text_input, toggler, Column, Row,
};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::i18n::{Language, TextKey, tr};
use crate::model::{DeviceOrigin, DeviceStatus, KeyboardDevice, normalize_instance_id};
use crate::state::{AppState, Message};
use crate::theme::PaletteTokens;

use super::{
    accent_btn_style, badge, card_style, danger_btn_style, mono_font, neutral_pill,
    primary_btn_style, secondary_btn_style, semibold_font, solid_badge, subtle_rule,
    success_btn_style,
};

/// Renders the `Devices` tab body.
pub fn view<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let active_count = state.active_keyboard_count();
    let active_accent = match active_count {
        0 => tokens.danger,
        1 => tokens.warning,
        _ => tokens.success,
    };

    let active_pill = badge(
        format!("{}: {}", tr(lang, TextKey::ActiveKeyboardsLabel), active_count),
        active_accent,
        is_dark,
    );

    let raw_input_hint = badge(tr(lang, TextKey::RawInputHint), tokens.info, is_dark);

    let disconnected_label = format!(
        "{} ({})",
        tr(lang, TextKey::ShowDisconnectedToggle),
        state.disconnected_count()
    );
    let disconnected_toggle = toggler(state.show_disconnected)
        .label(disconnected_label)
        .on_toggle(Message::ToggleShowDisconnected)
        .size(18.0)
        .text_size(12.5);

    let toolbar = container(
        column![
            row![active_pill, space::horizontal(), disconnected_toggle]
                .spacing(10)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            raw_input_hint,
        ]
        .spacing(6)
        .width(Length::Fill),
    )
    .padding([8, 12])
    .width(Length::Fill)
    .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.surface));

    let visible = state.visible_devices();
    let body: Element<'a, Message> = if visible.is_empty() {
        container(
            column![
                text(tr(lang, TextKey::EmptyDevicesTitle))
                    .size(16)
                    .font(semibold_font()),
                text(tr(lang, TextKey::EmptyDevicesHint))
                    .size(13)
                    .color(tokens.text_muted),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([36, 20])
        .center_x(Length::Fill)
        .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.card))
        .into()
    } else {
        let mut cards = Column::new().spacing(10).width(Length::Fill);
        for device in visible {
            cards = cards.push(device_card(state, device, lang, tokens, is_dark));
        }

        scrollable(cards.padding(Padding {
            top: 2.0,
            right: 6.0,
            bottom: 8.0,
            left: 2.0,
        }))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    column![toolbar, body]
        .spacing(12)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn device_card<'a>(
    state: &'a AppState,
    device: &'a KeyboardDevice,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let norm_id = normalize_instance_id(&device.instance_id);
    let is_pulsed = state.is_device_pulsed(&device.instance_id);
    let is_pending_restart = state.is_pending_restart(&device.instance_id);
    let is_countdown_target = state
        .countdown
        .as_ref()
        .is_some_and(|c| normalize_instance_id(&c.instance_id) == norm_id);
    let is_expanded = state.is_details_expanded(&device.instance_id);
    let is_editing = state.is_editing_alias(&device.instance_id);

    let display_name = state.display_name_for(device);
    let has_alias = state.persisted.alias_for(&device.instance_id).is_some();

    let mut title_row = Row::new().spacing(8).align_y(Alignment::Center);
    title_row = title_row.push(text(display_name).size(15.5).font(semibold_font()));
    if is_pulsed {
        let (pulse_pill_bg, pulse_pill_fg) = if is_dark {
            (tokens.pulse_border, Color::from_rgb8(0x0F, 0x17, 0x2A))
        } else {
            (tokens.info, Color::WHITE)
        };
        title_row = title_row.push(solid_badge(
            tr(lang, TextKey::PulseKeyPressed),
            pulse_pill_bg,
            pulse_pill_fg,
        ));
    }

    let mut left_info = Column::new().spacing(5).width(Length::Fill);
    left_info = left_info.push(title_row);

    if has_alias {
        let underlying = underlying_hardware_label(device, lang);
        left_info = left_info.push(text(underlying).size(12).color(tokens.text_muted));
    }

    let (origin_label, origin_accent) = origin_badge_meta(device.origin, lang, tokens);
    let (status_label, status_accent) =
        status_badge_meta(device, is_pending_restart, lang, tokens);

    let mut badges = row![
        badge(origin_label, origin_accent, is_dark),
        badge(status_label, status_accent, is_dark),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if device.is_critical_input && state.capabilities.supports_pnputil_force {
        badges = badges.push(neutral_pill("/force", tokens));
    }
    left_info = left_info.push(badges);

    let primary_action = primary_action_button(
        state,
        device,
        is_pending_restart,
        is_countdown_target,
        lang,
        tokens,
        is_dark,
    );

    let mut header_row = Row::new()
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(left_info);
    if let Some(btn) = primary_action {
        header_row = header_row.push(btn);
    }

    let secondary_row: Element<'a, Message> = if is_editing {
        let draft = state
            .editing_alias
            .as_ref()
            .map(|(_, value)| value.as_str())
            .unwrap_or("");
        row![
            text_input(tr(lang, TextKey::AliasPlaceholder), draft)
                .on_input(Message::EditAliasChanged)
                .on_submit(Message::SaveAlias)
                .padding([6, 10])
                .size(13)
                .width(Length::Fill),
            button(text(tr(lang, TextKey::BtnSave)).size(12.5))
                .padding([6, 12])
                .style(primary_btn_style())
                .on_press(Message::SaveAlias),
            button(text(tr(lang, TextKey::BtnCancel)).size(12.5))
                .padding([6, 12])
                .style(secondary_btn_style(tokens, is_dark))
                .on_press(Message::CancelEditAlias),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
    } else {
        let details_key = if is_expanded {
            TextKey::BtnHideDetails
        } else {
            TextKey::BtnDetails
        };
        row![
            button(text(tr(lang, TextKey::BtnRenameAlias)).size(12))
                .padding([5, 10])
                .style(secondary_btn_style(tokens, is_dark))
                .on_press(Message::StartEditAlias(device.instance_id.clone())),
            button(text(tr(lang, details_key)).size(12))
                .padding([5, 10])
                .style(secondary_btn_style(tokens, is_dark))
                .on_press(Message::ToggleDetails(device.instance_id.clone())),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    };

    let mut card_content = Column::new()
        .spacing(10)
        .width(Length::Fill)
        .push(header_row)
        .push(secondary_row);

    if is_expanded {
        card_content = card_content.push(diagnostics_drawer(device, lang, tokens, is_dark));
    }

    let (bg, border_color, border_width) = if is_pulsed {
        (tokens.pulse_bg, tokens.pulse_border, 2.0)
    } else {
        (tokens.card, tokens.border, 1.0)
    };

    container(card_content)
        .padding([12, 14])
        .width(Length::Fill)
        .style(move |_| card_style(tokens, border_color, border_width, bg))
        .into()
}

fn primary_action_button<'a>(
    state: &'a AppState,
    device: &'a KeyboardDevice,
    is_pending_restart: bool,
    is_countdown_target: bool,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Option<Element<'a, Message>> {
    // Disconnected / phantom devices cannot be enabled or disabled directly.
    if !device.present || device.status == DeviceStatus::Disconnected {
        return None;
    }

    if is_countdown_target {
        let is_retry = state
            .countdown
            .as_ref()
            .is_some_and(|c| c.revert_failure.is_some() || c.seconds_left == 0);
        let label = tr(
            lang,
            if is_retry {
                TextKey::BtnRetryRevert
            } else {
                TextKey::BtnRevertNow
            },
        );
        return Some(
            button(text(label).size(13).font(semibold_font()))
                .padding([7, 14])
                .style(success_btn_style())
                .on_press(Message::RevertCountdownNow)
                .into(),
        );
    }

    let countdown_active = state.countdown.is_some();

    if is_pending_restart {
        let text_color = if is_dark {
            Color::from_rgb8(0x0F, 0x17, 0x2A)
        } else {
            Color::WHITE
        };
        return Some(
            button(
                text(tr(lang, TextKey::BtnUndoEnable))
                    .size(12.5)
                    .font(semibold_font()),
            )
            .padding([7, 12])
            .style(accent_btn_style(tokens.warning, text_color))
            .on_press_maybe(if countdown_active {
                None
            } else {
                Some(Message::UndoPendingRestart(device.instance_id.clone()))
            })
            .into(),
        );
    }

    match device.status {
        DeviceStatus::Enabled => Some(
            button(
                text(tr(lang, TextKey::BtnDisable))
                    .size(13)
                    .font(semibold_font()),
            )
            .padding([7, 16])
            .style(danger_btn_style())
            .on_press_maybe(if countdown_active {
                None
            } else {
                Some(Message::RequestDisable(device.instance_id.clone()))
            })
            .into(),
        ),
        DeviceStatus::Disabled | DeviceStatus::Problem(_) => Some(
            button(
                text(tr(lang, TextKey::BtnEnable))
                    .size(13)
                    .font(semibold_font()),
            )
            .padding([7, 16])
            .style(success_btn_style())
            .on_press(Message::RequestEnable(device.instance_id.clone()))
            .into(),
        ),
        DeviceStatus::Disconnected => None,
    }
}

fn diagnostics_drawer<'a>(
    device: &'a KeyboardDevice,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let none_text = tr(lang, TextKey::DiagNone);
    let friendly = non_empty_or(&device.friendly_name, none_text);
    let parent = device
        .parent_product_name
        .as_deref()
        .map(|s| non_empty_or(s, none_text))
        .unwrap_or(none_text);
    let manufacturer = device
        .manufacturer
        .as_deref()
        .map(|s| non_empty_or(s, none_text))
        .unwrap_or(none_text);
    let enumerator = device
        .enumerator
        .as_deref()
        .map(|s| non_empty_or(s, none_text))
        .unwrap_or(none_text);
    let problem_code = format!("{} (0x{:02X})", device.problem_code, device.problem_code);
    let hw_ids = if device.hardware_ids.is_empty() {
        none_text.to_string()
    } else {
        device.hardware_ids.join(", ")
    };

    let rows = column![
        diag_row(
            tr(lang, TextKey::DiagInstanceId),
            device.instance_id.clone(),
            true,
            tokens,
        ),
        diag_row(
            tr(lang, TextKey::DiagFriendlyName),
            friendly.to_string(),
            false,
            tokens,
        ),
        diag_row(
            tr(lang, TextKey::DiagParentProduct),
            parent.to_string(),
            false,
            tokens,
        ),
        diag_row(
            tr(lang, TextKey::DiagManufacturer),
            manufacturer.to_string(),
            false,
            tokens,
        ),
        diag_row(
            tr(lang, TextKey::DiagEnumerator),
            enumerator.to_string(),
            true,
            tokens,
        ),
        diag_row(
            tr(lang, TextKey::DiagProblemCode),
            problem_code,
            true,
            tokens,
        ),
        diag_row(tr(lang, TextKey::DiagHardwareIds), hw_ids, true, tokens),
        row![
            space::horizontal(),
            button(text(tr(lang, TextKey::BtnCopyDiagnostics)).size(12))
                .padding([5, 12])
                .style(secondary_btn_style(tokens, is_dark))
                .on_press(Message::CopyDiagnostics(device.instance_id.clone())),
        ]
        .width(Length::Fill),
    ]
    .spacing(5)
    .width(Length::Fill);

    column![
        subtle_rule(tokens),
        container(rows)
            .padding([10, 12])
            .width(Length::Fill)
            .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.surface)),
    ]
    .spacing(8)
    .width(Length::Fill)
    .into()
}

fn diag_row<'a>(
    label: &'static str,
    value: String,
    monospace: bool,
    tokens: PaletteTokens,
) -> Element<'a, Message> {
    let val_widget = if monospace {
        text(value)
            .size(12)
            .font(mono_font())
            .wrapping(text::Wrapping::WordOrGlyph)
    } else {
        text(value).size(12)
    };

    row![
        container(text(label).size(12).color(tokens.text_muted)).width(Length::Fixed(130.0)),
        val_widget.width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Start)
    .width(Length::Fill)
    .into()
}

fn underlying_hardware_label(device: &KeyboardDevice, lang: Language) -> String {
    if let Some(parent) = device
        .parent_product_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return parent.to_string();
    }
    let friendly = device.friendly_name.trim();
    if !friendly.is_empty() {
        return friendly.to_string();
    }
    tr(lang, TextKey::UnnamedKeyboard).to_string()
}

fn origin_badge_meta(
    origin: DeviceOrigin,
    lang: Language,
    tokens: PaletteTokens,
) -> (&'static str, Color) {
    match origin {
        DeviceOrigin::InternalPs2 => (tr(lang, TextKey::OriginInternalPs2), tokens.info),
        DeviceOrigin::ExternalUsb => (tr(lang, TextKey::OriginExternalUsb), tokens.success),
        DeviceOrigin::ExternalBluetooth => (tr(lang, TextKey::OriginBluetooth), tokens.info),
        DeviceOrigin::HidAmbiguous => (tr(lang, TextKey::OriginHid), tokens.text_muted),
    }
}

fn status_badge_meta(
    device: &KeyboardDevice,
    is_pending_restart: bool,
    lang: Language,
    tokens: PaletteTokens,
) -> (String, Color) {
    if is_pending_restart {
        return (
            tr(lang, TextKey::StatusPendingRestart).to_string(),
            tokens.warning,
        );
    }

    match device.status {
        DeviceStatus::Enabled => (tr(lang, TextKey::StatusActive).to_string(), tokens.success),
        DeviceStatus::Disabled => (tr(lang, TextKey::StatusDisabled).to_string(), tokens.danger),
        DeviceStatus::Disconnected => (
            tr(lang, TextKey::StatusDisconnected).to_string(),
            tokens.text_muted,
        ),
        DeviceStatus::Problem(code) => (
            format!("{} ({code})", tr(lang, TextKey::StatusProblem)),
            tokens.warning,
        ),
    }
}

fn non_empty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    }
}
