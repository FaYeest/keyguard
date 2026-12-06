//! History & Restore tab view: disabled keyboard recovery panel and action log with export.

use std::collections::BTreeSet;

use iced::widget::{button, column, container, row, scrollable, space, text, Column};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::i18n::{Language, TextKey, tr};
use crate::model::{ActionKind, normalize_instance_id};
use crate::state::{AppState, ExportFormat, Message};
use crate::storage::HistoryEntry;
use crate::theme::PaletteTokens;

use super::{
    accent_btn_style, badge, card_style, mono_font, secondary_btn_style, semibold_font,
    subtle_rule, success_btn_style,
};

struct RecoveryItem {
    instance_id: String,
    display_name: String,
    managed_by_keyguard: bool,
    is_pending_restart: bool,
    is_countdown_target: bool,
}

/// Renders the `History & Restore` tab body.
pub fn view<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let recovery_section = build_recovery_section(state, lang, tokens, is_dark);
    let history_section = build_history_section(state, lang, tokens, is_dark);

    scrollable(
        column![recovery_section, history_section]
            .spacing(16)
            .padding(Padding {
                top: 2.0,
                right: 6.0,
                bottom: 12.0,
                left: 2.0,
            })
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Returns the deduplicated count of devices shown in the Disabled Keyboards Recovery panel.
pub(super) fn recovery_item_count(state: &AppState) -> usize {
    collect_recovery_items(state).len()
}

fn collect_recovery_items(state: &AppState) -> Vec<RecoveryItem> {
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    let countdown_norm = state
        .countdown
        .as_ref()
        .map(|c| normalize_instance_id(&c.instance_id));

    for device in state.restorable_devices() {
        let norm_id = normalize_instance_id(&device.instance_id);
        if norm_id.is_empty() || !seen.insert(norm_id.clone()) {
            continue;
        }
        let is_pending = state.is_pending_restart(&device.instance_id);
        let is_countdown = countdown_norm.as_deref() == Some(norm_id.as_str());
        let managed = state.persisted.is_managed_disabled(&device.instance_id)
            || is_pending
            || is_countdown;

        items.push(RecoveryItem {
            instance_id: device.instance_id.clone(),
            display_name: state.display_name_for(device),
            managed_by_keyguard: managed,
            is_pending_restart: is_pending,
            is_countdown_target: is_countdown,
        });
    }

    for (instance_id, display_name) in state.pending_restart_targets() {
        let norm_id = normalize_instance_id(&instance_id);
        if norm_id.is_empty() || !seen.insert(norm_id.clone()) {
            continue;
        }
        let is_countdown = countdown_norm.as_deref() == Some(norm_id.as_str());
        items.push(RecoveryItem {
            instance_id,
            display_name,
            managed_by_keyguard: true,
            is_pending_restart: true,
            is_countdown_target: is_countdown,
        });
    }

    if let Some(countdown) = &state.countdown {
        let norm_id = normalize_instance_id(&countdown.instance_id);
        if !norm_id.is_empty() && seen.insert(norm_id) {
            items.push(RecoveryItem {
                instance_id: countdown.instance_id.clone(),
                display_name: countdown.display_name.clone(),
                managed_by_keyguard: true,
                is_pending_restart: false,
                is_countdown_target: true,
            });
        }
    }

    items
}

fn build_recovery_section<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let items = collect_recovery_items(state);
    let has_items = !items.is_empty();

    let header = row![
        column![
            text(tr(lang, TextKey::RestoreSectionTitle))
                .size(16)
                .font(semibold_font()),
            text(tr(lang, TextKey::RestoreSectionDesc))
                .size(12.5)
                .color(tokens.text_muted),
        ]
        .spacing(3)
        .width(Length::Fill),
        button(
            text(tr(lang, TextKey::BtnRestoreAll))
                .size(13)
                .font(semibold_font()),
        )
        .padding([8, 14])
        .style(success_btn_style())
        .on_press_maybe(if has_items {
            Some(Message::RestoreAllDisabled)
        } else {
            None
        }),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let list_body: Element<'a, Message> = if items.is_empty() {
        container(
            text(tr(lang, TextKey::EmptyRestoreState))
                .size(13)
                .color(tokens.text_muted),
        )
        .padding([14, 12])
        .width(Length::Fill)
        .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.surface))
        .into()
    } else {
        let countdown_active = state.countdown.is_some();
        let mut list = Column::new().spacing(8).width(Length::Fill);
        for item in items {
            list = list.push(recovery_row(
                item,
                countdown_active,
                state
                    .countdown
                    .as_ref()
                    .is_some_and(|c| c.revert_failure.is_some() || c.seconds_left == 0),
                lang,
                tokens,
                is_dark,
            ));
        }
        list.into()
    };

    container(
        column![header, subtle_rule(tokens), list_body]
            .spacing(10)
            .width(Length::Fill),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.card))
    .into()
}

fn recovery_row<'a>(
    item: RecoveryItem,
    countdown_active: bool,
    countdown_retry: bool,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let origin_tag = if item.managed_by_keyguard {
        badge(tr(lang, TextKey::TagDisabledByKeyGuard), tokens.info, is_dark)
    } else {
        badge(
            tr(lang, TextKey::TagDisabledExternally),
            tokens.warning,
            is_dark,
        )
    };

    let mut meta_badges = row![origin_tag].spacing(6).align_y(Alignment::Center);
    if item.is_pending_restart {
        meta_badges = meta_badges.push(badge(
            tr(lang, TextKey::StatusPendingRestart),
            tokens.warning,
            is_dark,
        ));
    } else if item.is_countdown_target {
        meta_badges = meta_badges.push(badge(
            tr(lang, TextKey::CountdownTitle),
            tokens.warning,
            is_dark,
        ));
    }

    let action_btn: Element<'a, Message> = if item.is_countdown_target {
        let label = tr(
            lang,
            if countdown_retry {
                TextKey::BtnRetryRevert
            } else {
                TextKey::BtnRevertNow
            },
        );
        button(text(label).size(12.5).font(semibold_font()))
            .padding([6, 12])
            .style(success_btn_style())
            .on_press(Message::RevertCountdownNow)
            .into()
    } else if item.is_pending_restart {
        let text_color = if is_dark {
            Color::from_rgb8(0x0F, 0x17, 0x2A)
        } else {
            Color::WHITE
        };
        button(
            text(tr(lang, TextKey::BtnUndoEnable))
                .size(12.5)
                .font(semibold_font()),
        )
        .padding([6, 12])
        .style(accent_btn_style(tokens.warning, text_color))
        .on_press_maybe(if countdown_active {
            None
        } else {
            Some(Message::UndoPendingRestart(item.instance_id.clone()))
        })
        .into()
    } else {
        button(
            text(tr(lang, TextKey::BtnEnable))
                .size(12.5)
                .font(semibold_font()),
        )
        .padding([6, 14])
        .style(success_btn_style())
        .on_press(Message::RequestEnable(item.instance_id.clone()))
        .into()
    };

    container(
        row![
            column![
                text(item.display_name).size(14).font(semibold_font()),
                text(item.instance_id)
                    .size(11.5)
                    .font(mono_font())
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .width(Length::Fill)
                    .color(tokens.text_muted),
                meta_badges,
            ]
            .spacing(4)
            .width(Length::Fill),
            action_btn,
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([10, 12])
    .width(Length::Fill)
    .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.surface))
    .into()
}

fn build_history_section<'a>(
    state: &'a AppState,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let header = row![
        text(tr(lang, TextKey::HistorySectionTitle))
            .size(16)
            .font(semibold_font()),
        space::horizontal(),
        button(text(tr(lang, TextKey::BtnExportJson)).size(12.5))
            .padding([6, 12])
            .style(secondary_btn_style(tokens, is_dark))
            .on_press(Message::RequestExport(ExportFormat::Json)),
        button(text(tr(lang, TextKey::BtnExportTxt)).size(12.5))
            .padding([6, 12])
            .style(secondary_btn_style(tokens, is_dark))
            .on_press(Message::RequestExport(ExportFormat::Txt)),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let content: Element<'a, Message> = if state.persisted.history.is_empty() {
        container(
            text(tr(lang, TextKey::EmptyHistoryState))
                .size(13)
                .color(tokens.text_muted),
        )
        .padding([16, 12])
        .width(Length::Fill)
        .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.surface))
        .into()
    } else {
        let mut rows = Column::new().spacing(8).width(Length::Fill);
        for entry in state.persisted.history.iter().rev() {
            rows = rows.push(history_row(entry, lang, tokens, is_dark));
        }
        rows.into()
    };

    container(
        column![header, subtle_rule(tokens), content]
            .spacing(10)
            .width(Length::Fill),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.card))
    .into()
}

fn history_row<'a>(
    entry: &'a HistoryEntry,
    lang: Language,
    tokens: PaletteTokens,
    is_dark: bool,
) -> Element<'a, Message> {
    let (action_label, action_accent) = match entry.action {
        ActionKind::Disable => (tr(lang, TextKey::ActionDisable), tokens.danger),
        ActionKind::Enable => (tr(lang, TextKey::ActionEnable), tokens.success),
    };

    let outcome_accent = outcome_color(&entry.outcome, tokens);
    let outcome_label = localize_outcome(&entry.outcome, lang);

    let mut top_row = row![
        text(format_timestamp(&entry.timestamp_utc))
            .size(11.5)
            .font(mono_font())
            .color(tokens.text_muted),
        badge(action_label, action_accent, is_dark),
        space::horizontal(),
        badge(outcome_label, outcome_accent, is_dark),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if let Some(code) = entry.exit_code {
        let exit_label = format!("({} {code})", tr(lang, TextKey::HistoryExitCodePrefix));
        top_row = top_row.push(
            text(exit_label)
                .size(11.5)
                .font(mono_font())
                .color(tokens.text_muted),
        );
    }

    let mut card_col = Column::new()
        .spacing(4)
        .width(Length::Fill)
        .push(top_row)
        .push(
            text(entry.display_name.as_str())
                .size(13)
                .font(semibold_font()),
        )
        .push(
            text(entry.instance_id.as_str())
                .size(11)
                .font(mono_font())
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .color(tokens.text_muted),
        );

    let detail = entry.detail.trim();
    if !detail.is_empty() {
        card_col = card_col.push(
            text(detail)
                .size(11.5)
                .width(Length::Fill)
                .color(tokens.text_muted),
        );
    }

    container(card_col)
        .padding([9, 11])
        .width(Length::Fill)
        .style(move |_| card_style(tokens, tokens.border, 1.0, tokens.surface))
        .into()
}

fn localize_outcome(outcome: &str, lang: Language) -> String {
    let trimmed = outcome.trim();
    if trimmed.eq_ignore_ascii_case("Applied") {
        tr(lang, TextKey::OutcomeApplied).to_string()
    } else if trimmed.eq_ignore_ascii_case("RebootRequired") {
        tr(lang, TextKey::OutcomeRebootRequired).to_string()
    } else if trimmed.eq_ignore_ascii_case("NeedsWin11Force") {
        tr(lang, TextKey::OutcomeNeedsWin11Force).to_string()
    } else if trimmed.eq_ignore_ascii_case("Failed") {
        tr(lang, TextKey::OutcomeFailed).to_string()
    } else {
        trimmed.to_string()
    }
}

fn outcome_color(outcome: &str, tokens: PaletteTokens) -> Color {
    let upper = outcome.to_ascii_uppercase();
    if upper.contains("FAIL") || upper.contains("ERROR") {
        tokens.danger
    } else if upper.contains("REBOOT") || upper.contains("FORCE") || upper.contains("WARN") {
        tokens.warning
    } else {
        tokens.success
    }
}

fn format_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(prefix) = trimmed.get(..19) {
        if prefix.is_ascii() && prefix.as_bytes()[10] == b'T' {
            return format!("{} {}Z", &prefix[..10], &prefix[11..19]);
        }
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_timestamp_valid_and_multibyte_utf8_no_panic() {
        assert_eq!(
            format_timestamp("2026-12-06T12:34:56Z"),
            "2026-12-06 12:34:56Z"
        );
        assert_eq!(
            format_timestamp("  2026-12-06T12:34:56.789012+00:00  "),
            "2026-12-06 12:34:56Z"
        );
        assert_eq!(format_timestamp(""), "");
        assert_eq!(format_timestamp("2026-12-06"), "2026-12-06");

        // Adversarial UTF-8: byte 10 is b'T' while byte 19 lands inside 2-byte 'é' (bytes 18..20).
        let straddles_19 = "2026-12-06T12:34:5é";
        assert_eq!(straddles_19.as_bytes()[10], b'T');
        assert!(!straddles_19.is_char_boundary(19));
        assert_eq!(format_timestamp(straddles_19), straddles_19);

        // Adversarial UTF-8: multi-byte chars precede byte 10 == b'T'.
        let multibyte_before_t = "éééééT1234567890123";
        assert_eq!(multibyte_before_t.as_bytes()[10], b'T');
        assert_eq!(format_timestamp(multibyte_before_t), multibyte_before_t);

        // Adversarial UTF-8: multi-byte chars straddle both byte 10 and byte 19.
        let straddles_10_and_19 = "ééééééééééé";
        assert_eq!(format_timestamp(straddles_10_and_19), straddles_10_and_19);
    }

    #[test]
    fn test_localize_outcome_en_id_and_fallback() {
        assert_eq!(
            localize_outcome("Applied", Language::En),
            tr(Language::En, TextKey::OutcomeApplied)
        );
        assert_eq!(
            localize_outcome("Applied", Language::Id),
            tr(Language::Id, TextKey::OutcomeApplied)
        );
        assert_eq!(
            localize_outcome("RebootRequired", Language::Id),
            tr(Language::Id, TextKey::OutcomeRebootRequired)
        );
        assert_eq!(
            localize_outcome("NeedsWin11Force", Language::Id),
            tr(Language::Id, TextKey::OutcomeNeedsWin11Force)
        );
        assert_eq!(
            localize_outcome("Failed", Language::Id),
            tr(Language::Id, TextKey::OutcomeFailed)
        );
        assert_eq!(
            localize_outcome("CustomLegacyOutcome", Language::Id),
            "CustomLegacyOutcome"
        );
    }
}
