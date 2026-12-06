//! Windows system Light/Dark theme detection and custom KeyGuard `iced` palettes.

use iced::theme::Palette;
use iced::{Color, Theme};
use serde::{Deserialize, Serialize};

/// Persisted user theme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePref {
    /// Cycles through `System -> Light -> Dark -> System` for the header toggle button.
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }
}

/// Semantic surface, border, Raw Input pulse, and status color tokens for KeyGuard views.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteTokens {
    pub bg: Color,
    pub surface: Color,
    pub card: Color,
    pub border: Color,
    pub pulse_border: Color,
    pub pulse_bg: Color,
    pub text_muted: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    pub info: Color,
}

const DARK_PALETTE: Palette = Palette {
    background: Color::from_rgb8(0x11, 0x16, 0x1D),
    text: Color::from_rgb8(0xF1, 0xF5, 0xF9),
    primary: Color::from_rgb8(0x3B, 0x82, 0xF6),
    success: Color::from_rgb8(0x22, 0xC5, 0x5E),
    warning: Color::from_rgb8(0xF5, 0x9E, 0x0B),
    danger: Color::from_rgb8(0xEF, 0x44, 0x44),
};

const LIGHT_PALETTE: Palette = Palette {
    background: Color::from_rgb8(0xF3, 0xF5, 0xF8),
    text: Color::from_rgb8(0x0F, 0x17, 0x2A),
    primary: Color::from_rgb8(0x1D, 0x4E, 0xD8),
    success: Color::from_rgb8(0x16, 0x65, 0x34),
    warning: Color::from_rgb8(0x92, 0x40, 0x0E),
    danger: Color::from_rgb8(0xB9, 0x1C, 0x1C),
};

const DARK_TOKENS: PaletteTokens = PaletteTokens {
    bg: DARK_PALETTE.background,
    surface: Color::from_rgb8(0x17, 0x1D, 0x26),
    card: Color::from_rgb8(0x1E, 0x26, 0x31),
    border: Color::from_rgb8(0x33, 0x41, 0x55),
    pulse_border: Color::from_rgb8(0x22, 0xD3, 0xEE),
    pulse_bg: Color::from_rgb8(0x13, 0x2B, 0x38),
    text_muted: Color::from_rgb8(0x94, 0xA3, 0xB8),
    success: Color::from_rgb8(0x4A, 0xDE, 0x80),
    warning: Color::from_rgb8(0xFB, 0xBF, 0x24),
    danger: Color::from_rgb8(0xF8, 0x71, 0x71),
    info: Color::from_rgb8(0x38, 0xBD, 0xF8),
};

const LIGHT_TOKENS: PaletteTokens = PaletteTokens {
    bg: LIGHT_PALETTE.background,
    surface: Color::from_rgb8(0xEA, 0xEF, 0xF5),
    card: Color::from_rgb8(0xFF, 0xFF, 0xFF),
    border: Color::from_rgb8(0xCB, 0xD5, 0xE1),
    pulse_border: Color::from_rgb8(0x02, 0x84, 0xC7),
    pulse_bg: Color::from_rgb8(0xE0, 0xF2, 0xFE),
    text_muted: Color::from_rgb8(0x47, 0x55, 0x69),
    success: Color::from_rgb8(0x16, 0x65, 0x34),
    warning: Color::from_rgb8(0x92, 0x40, 0x0E),
    danger: Color::from_rgb8(0xB9, 0x1C, 0x1C),
    info: Color::from_rgb8(0x03, 0x69, 0xA1),
};

/// Maps the Windows `AppsUseLightTheme` DWORD registry value to `is_dark`.
///
/// `0` means Dark mode (`true`), `1` (or any non-zero DWORD) means Light mode (`false`),
/// and missing/unreadable values default safely to Dark mode (`true`).
pub(crate) fn dark_mode_from_apps_use_light_theme(value: Option<u32>) -> bool {
    match value {
        Some(0) | None => true,
        Some(_) => false,
    }
}

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.
///
/// Returns `true` for Dark mode (`0` or missing/error) and `false` for Light mode (`1`).
#[cfg(windows)]
pub fn detect_windows_dark_mode() -> bool {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
    };

    let subkey: Vec<u16> =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
            .encode_utf16()
            .collect();
    let value: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();

    let mut data: u32 = 0;
    let mut data_size: u32 = size_of::<u32>() as u32;

    // SAFETY: `subkey` and `value` are NUL-terminated UTF-16 strings; `data` points
    // to a writable `u32` whose byte size is passed in `data_size`.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut data as *mut u32).cast::<c_void>(),
            &mut data_size,
        )
    };

    if status == ERROR_SUCCESS && data_size == size_of::<u32>() as u32 {
        dark_mode_from_apps_use_light_theme(Some(data))
    } else {
        dark_mode_from_apps_use_light_theme(None)
    }
}

#[cfg(not(windows))]
pub fn detect_windows_dark_mode() -> bool {
    true
}

/// Resolves whether Dark mode should be active from `pref` and the detected OS mode.
pub fn resolve_is_dark(pref: ThemePref, system_dark: bool) -> bool {
    match pref {
        ThemePref::System => system_dark,
        ThemePref::Light => false,
        ThemePref::Dark => true,
    }
}

/// Constructs KeyGuard's custom high-contrast Light or Dark [`iced::Theme`].
pub fn keyguard_theme(pref: ThemePref, system_dark: bool) -> Theme {
    if resolve_is_dark(pref, system_dark) {
        Theme::custom("KeyGuard Dark", DARK_PALETTE)
    } else {
        Theme::custom("KeyGuard Light", LIGHT_PALETTE)
    }
}

/// Returns KeyGuard's semantic surface and accent color tokens for Dark or Light mode.
pub fn palette_tokens(is_dark: bool) -> PaletteTokens {
    if is_dark {
        DARK_TOKENS
    } else {
        LIGHT_TOKENS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_is_dark_and_palette_contrast() {
        assert_eq!(ThemePref::default(), ThemePref::System);
        assert_eq!(ThemePref::System.next(), ThemePref::Light);
        assert_eq!(ThemePref::Light.next(), ThemePref::Dark);
        assert_eq!(ThemePref::Dark.next(), ThemePref::System);

        assert!(resolve_is_dark(ThemePref::System, true));
        assert!(!resolve_is_dark(ThemePref::System, false));
        assert!(!resolve_is_dark(ThemePref::Light, true));
        assert!(!resolve_is_dark(ThemePref::Light, false));
        assert!(resolve_is_dark(ThemePref::Dark, true));
        assert!(resolve_is_dark(ThemePref::Dark, false));

        for is_dark in [false, true] {
            let pref = if is_dark {
                ThemePref::Dark
            } else {
                ThemePref::Light
            };
            let theme = keyguard_theme(pref, !is_dark);
            let palette = theme.palette();
            let extended = theme.extended_palette();
            let tokens = palette_tokens(is_dark);

            assert_eq!(
                theme.to_string(),
                if is_dark {
                    "KeyGuard Dark"
                } else {
                    "KeyGuard Light"
                }
            );
            assert_eq!(
                extended.is_dark, is_dark,
                "extended_palette().is_dark mismatch for is_dark={is_dark}"
            );

            let surfaces = [
                ("background", palette.background),
                ("surface", tokens.surface),
                ("card", tokens.card),
                ("pulse_bg", tokens.pulse_bg),
            ];

            // WCAG AA (>= 4.5:1) checks across ALL four text-bearing surfaces for primary text,
            // muted text, and every semantic accent token.
            for (fg_name, fg) in [
                ("text", palette.text),
                ("text_muted", tokens.text_muted),
                ("success", tokens.success),
                ("warning", tokens.warning),
                ("danger", tokens.danger),
                ("info", tokens.info),
            ] {
                for (bg_name, bg) in surfaces {
                    let ratio = fg.relative_contrast(bg);
                    assert!(
                        ratio >= 4.5,
                        "{fg_name} contrast too low on {bg_name} (is_dark={is_dark}): {ratio:.2}"
                    );
                }
            }

            // Extended palette base button/badge pairs also maintain WCAG AA (>= 4.5:1) contrast.
            for (pair_name, pair) in [
                ("primary.base", extended.primary.base),
                ("success.base", extended.success.base),
                ("warning.base", extended.warning.base),
                ("danger.base", extended.danger.base),
            ] {
                let ratio = pair.text.relative_contrast(pair.color);
                assert!(
                    ratio >= 4.5,
                    "extended {pair_name} text/color contrast too low (is_dark={is_dark}): {ratio:.2}"
                );
            }
        }
    }

    #[test]
    fn test_parse_apps_use_light_theme_registry_values() {
        assert!(dark_mode_from_apps_use_light_theme(Some(0)));
        assert!(!dark_mode_from_apps_use_light_theme(Some(1)));
        assert!(!dark_mode_from_apps_use_light_theme(Some(2)));
        assert!(dark_mode_from_apps_use_light_theme(None));
    }

    #[test]
    fn test_theme_pref_serde_round_trip() {
        for pref in [ThemePref::System, ThemePref::Light, ThemePref::Dark] {
            let json = serde_json::to_string(&pref).expect("serialize ThemePref");
            let parsed: ThemePref = serde_json::from_str(&json).expect("deserialize ThemePref");
            assert_eq!(parsed, pref);
        }
    }

    #[test]
    fn test_detect_windows_dark_mode_smoke() {
        let _is_dark: bool = detect_windows_dark_mode();
    }
}
