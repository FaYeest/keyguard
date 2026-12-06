//! Adaptive confirmation modals (`ConfirmDisable` and `ConfirmRestart`).

use iced::widget::{
    button, checkbox, column, container, row, scrollable, space, text, text_input, Column,
};
use iced::{Alignment, Border, Color, Element, Length, Shadow, Vector};

use crate::i18n::{Language, TextKey, tr};
use crate::model::KeyboardDevice;
use crate::state::{AppState, Message, ModalState};
use crate::theme::PaletteTokens;

use super::{
    card_style, danger_btn_style, mono_font, secondary_btn_style, semibold_font, subtle_rule,
    tinted_box_style,
};

/// Returns the active modal dialog card, or `None` when no modal is open.
pub fn view<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Option<Element<'a, Message>> {
    match &state.modal {
        ModalState::None => None,
        ModalState::ConfirmDisable {
            device,
            requires_force,
            is_last_keyboard,
            force_checked,
            typed_confirm,
        } => Some(confirm_disable_modal(
            state,
            device,
            *requires_force,
            *is_last_keyboard,
            *force_checked,
            typed_confirm,
            lang,
            tokens,
            is_dark,
        )),
        ModalState::ConfirmRestart => Some(confirm_restart_modal(lang, tokens, is_dark)),
    }
}

#[allow(clippy::too_many_arguments)]
fn confirm_disable_modal<'a>(
    state: &'a AppState,
    device: &'a KeyboardDevice,
    requires_force: bool,
    is_last_keyboard: bool,
    force_checked: bool,
    typed_confirm: &'a str,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let target_name = state.display_name_for(device);
    let remaining = state.active_keyboard_count().saturating_sub(1);
    let can_confirm = state.can_confirm_disable();

    let title = if is_last_keyboard {
        text(tr(lang, TextKey::ModalDisableLastTitle))
            .size(18)
            .font(semibold_font())
            .color(tokens.danger)
    } else {
        text(tr(lang, TextKey::ModalDisableTitle))
            .size(18)
            .font(semibold_font())
    };

    let remaining_color = match remaining {
        0 => tokens.danger,
        1 => tokens.warning,
        _ => tokens.success,
    };

    let target_summary = container(
        column![
            row![
                text(tr(lang, TextKey::ModalDisableTargetLabel))
                    .size(12.5)
                    .color(tokens.text_muted),
                text(target_name).size(13.5).font(semibold_font()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text(device.instance_id.as_str())
                .size(11.5)
                .font(mono_font())
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .color(tokens.text_muted),
            row![
                text(tr(lang, TextKey::ModalDisableRemainingPrefix))
                    .size(12.5)
                    .color(tokens.text_muted),
                text(remaining.to_string())
                    .size(13.5)
                    .font(semibold_font())
                    .color(remaining_color),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(5)
        .width(Length::Fill),
    )
    .padding([10, 12])
    .width(Length::Fill)
    .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.surface));

    let mut content = Column::new()
        .spacing(12)
        .width(Length::Fill)
        .push(title)
        .push(target_summary)
        .push(
            text(tr(lang, TextKey::ModalDisableSafeHint))
                .size(12.5)
                .color(tokens.text_muted),
        );

    if is_last_keyboard {
        let last_warning_box = container(
            column![
                text(tr(lang, TextKey::ModalLastKeyboardWarning))
                    .size(13)
                    .font(semibold_font())
                    .color(tokens.danger),
                button(text(tr(lang, TextKey::ModalOpenOskButton)).size(12.5))
                    .padding([6, 12])
                    .style(secondary_btn_style(tokens, is_dark))
                    .on_press(Message::LaunchOsk),
                text(tr(lang, TextKey::ModalTypeDisablePrompt))
                    .size(12.5)
                    .font(semibold_font()),
                text_input(tr(lang, TextKey::ModalTypeDisablePlaceholder), typed_confirm)
                    .on_input(Message::ModalTypedConfirmChanged)
                    .on_submit_maybe(if can_confirm {
                        Some(Message::ConfirmDisableAction)
                    } else {
                        None
                    })
                    .padding([7, 10])
                    .size(13)
                    .width(Length::Fill),
            ]
            .spacing(8)
            .width(Length::Fill),
        )
        .padding([12, 14])
        .width(Length::Fill)
        .style(move |_| tinted_box_style(tokens.danger, is_dark));

        content = content.push(last_warning_box);
    }

    if requires_force {
        let force_box = container(
            checkbox(force_checked)
                .label(tr(lang, TextKey::ModalForceAckCheckbox))
                .on_toggle(Message::ModalForceToggled)
                .size(18.0)
                .text_size(12.5),
        )
        .padding([10, 12])
        .width(Length::Fill)
        .style(move |_| tinted_box_style(tokens.warning, is_dark));

        content = content.push(force_box);
    }

    let footer = row![
        space::horizontal(),
        button(text(tr(lang, TextKey::BtnCancel)).size(13))
            .padding([8, 16])
            .style(secondary_btn_style(tokens, is_dark))
            .on_press(Message::CancelModal),
        button(
            text(tr(lang, TextKey::ModalConfirmDisableBtn))
                .size(13)
                .font(semibold_font()),
        )
        .padding([8, 16])
        .style(danger_btn_style())
        .on_press_maybe(if can_confirm {
            Some(Message::ConfirmDisableAction)
        } else {
            None
        }),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    content = content.push(subtle_rule(tokens)).push(footer);

    let (border_color, border_width) = if is_last_keyboard {
        (tokens.danger, 2.0)
    } else {
        (tokens.border, 1.0)
    };

    modal_shell(content.into(), 500.0, tokens, border_color, border_width)
}

fn confirm_restart_modal<'a>(
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let content = column![
        text(tr(lang, TextKey::ModalRestartTitle))
            .size(18)
            .font(semibold_font()),
        text(tr(lang, TextKey::ModalRestartBody)).size(13.5),
        subtle_rule(tokens),
        row![
            space::horizontal(),
            button(text(tr(lang, TextKey::BtnCancel)).size(13))
                .padding([8, 16])
                .style(secondary_btn_style(tokens, is_dark))
                .on_press(Message::CancelModal),
            button(
                text(tr(lang, TextKey::ModalRestartConfirmBtn))
                    .size(13)
                    .font(semibold_font()),
            )
            .padding([8, 16])
            .style(danger_btn_style())
            .on_press(Message::ConfirmRestartWindows),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    ]
    .spacing(14)
    .width(Length::Fill);

    modal_shell(content.into(), 450.0, tokens, tokens.warning, 1.5)
}

fn modal_shell<'a>(
    body: Element<'a, Message>,
    max_width: f32,
    tokens: PaletteTokens,
    border_color: Color,
    border_width: f32,
) -> Element<'a, Message> {
    container(scrollable(body))
        .padding([18, 20])
        .max_width(max_width)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(tokens.card.into()),
            border: Border {
                color: border_color,
                width: border_width,
                radius: 12.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba8(0x00, 0x00, 0x00, 0.42),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 24.0,
            },
            ..container::Style::default()
        })
        .into()
}
