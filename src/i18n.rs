//! Bilingual English / Indonesian localization and Windows locale detection.

use serde::{Deserialize, Serialize};

/// Win32 `LOCALE_NAME_MAX_LENGTH` (`85`, including terminating NUL).
#[cfg(windows)]
const LOCALE_NAME_MAX_LENGTH: usize = 85;

/// Resolved runtime UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    En,
    Id,
}

/// Persisted user language preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LocalePref {
    #[default]
    Auto,
    En,
    Id,
}

macro_rules! define_text_keys {
    (
        $(
            $(#[$meta:meta])*
            $variant:ident => ($en:literal, $id:literal),
        )+
    ) => {
        /// Complete catalog of UI copy keys used across KeyGuard.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum TextKey {
            $(
                $(#[$meta])*
                $variant,
            )+
        }

        impl TextKey {
            /// Exhaustive list of every [`TextKey`] variant for coverage verification.
            pub const ALL: &'static [TextKey] = &[
                $(TextKey::$variant,)+
            ];
        }

        /// Returns the localized UI copy string for `key` in `lang`.
        pub fn tr(lang: Language, key: TextKey) -> &'static str {
            match (lang, key) {
                $(
                    (Language::En, TextKey::$variant) => $en,
                    (Language::Id, TextKey::$variant) => $id,
                )+
            }
        }
    };
}

define_text_keys! {
    // Header & application identity
    AppTitle => ("KeyGuard", "KeyGuard"),
    AppSubtitle => ("Laptop Keyboard Manager", "Pengelola Keyboard Laptop"),
    OsCapWin11ForceOk => ("Win 11 • /force OK", "Win 11 • /force OK"),
    OsCapWin11NoForce => ("Win 11 • No /force", "Win 11 • Tanpa /force"),
    OsCapWin10NoForce => ("Win 10 • No /force", "Win 10 • Tanpa /force"),
    OsCapForceOk => ("/force OK", "/force OK"),
    OsCapNoForce => ("No /force", "Tanpa /force"),
    BtnOsk => ("OSK", "OSK"),
    TooltipOsk => (
        "Open Windows On-Screen Keyboard",
        "Buka Keyboard Layar Windows (OSK)"
    ),
    BtnRefresh => ("Refresh", "Muat Ulang"),
    ThemeSystem => ("Theme: System", "Tema: Sistem"),
    ThemeLight => ("Theme: Light", "Tema: Terang"),
    ThemeDark => ("Theme: Dark", "Tema: Gelap"),
    LangToggleEn => ("EN", "EN"),
    LangToggleId => ("ID", "ID"),
    LangSwitchLabel => ("Language", "Bahasa"),

    // Tabs
    TabDevices => ("Devices", "Perangkat"),
    TabHistoryRestore => ("History & Restore", "Histori & Restore"),

    // Devices toolbar, filters & fallbacks
    ActiveKeyboardsLabel => ("Active keyboards", "Keyboard aktif"),
    RawInputHint => (
        "Press any key to highlight keyboard",
        "Tekan tombol apa saja untuk sorot keyboard"
    ),
    ShowDisconnectedToggle => (
        "Show disconnected devices",
        "Tampilkan perangkat terputus"
    ),
    UnnamedKeyboard => ("(Unnamed Keyboard)", "(Nama tidak tersedia)"),
    EmptyDevicesTitle => (
        "No connected keyboards found",
        "Tidak ada keyboard terhubung yang ditemukan"
    ),
    EmptyDevicesHint => (
        "Try clicking Refresh or enable 'Show disconnected devices'.",
        "Coba klik Muat Ulang atau aktifkan 'Tampilkan perangkat terputus'."
    ),

    // Device origin badges
    OriginInternalPs2 => ("Internal PS/2", "Internal PS/2"),
    OriginExternalUsb => ("External USB", "USB Eksternal"),
    OriginBluetooth => ("Bluetooth", "Bluetooth"),
    OriginHid => ("HID", "HID"),

    // Device status badges & live Raw Input pulse
    StatusActive => ("Active", "Aktif"),
    StatusDisabled => ("Disabled", "Nonaktif"),
    StatusPendingRestart => ("Pending Restart", "Menunggu Restart"),
    StatusDisconnected => ("Disconnected", "Terputus"),
    StatusProblem => ("Problem", "Bermasalah"),
    PulseKeyPressed => ("Key Pressed!", "Tombol Ditekan!"),

    // Device card actions & inline alias editor
    BtnDisable => ("Disable", "Nonaktifkan"),
    BtnEnable => ("Enable", "Aktifkan"),
    BtnRenameAlias => ("Rename Alias", "Ubah Alias"),
    AliasPlaceholder => (
        "Enter custom name (leave empty to clear)...",
        "Masukkan nama kustom (kosongkan untuk hapus)..."
    ),
    BtnSave => ("Save", "Simpan"),
    BtnCancel => ("Cancel", "Batal"),
    BtnDetails => ("Details", "Detail"),
    BtnHideDetails => ("Hide Details", "Tutup Detail"),
    BtnCopyDiagnostics => ("Copy Diagnostics", "Salin Diagnostik"),
    BtnCopied => ("Copied", "Tersalin"),
    DiagnosticsCopied => (
        "Copied diagnostics to clipboard.",
        "Diagnostik disalin ke clipboard."
    ),

    // Diagnostic drawer field labels
    DiagInstanceId => ("Instance ID", "Instance ID"),
    DiagFriendlyName => ("Friendly Name", "Nama Perangkat"),
    DiagParentProduct => ("Parent Product", "Produk Induk"),
    DiagManufacturer => ("Manufacturer", "Produsen"),
    DiagEnumerator => ("Bus / Enumerator", "Bus / Enumerator"),
    DiagProblemCode => ("Problem Code", "Kode Masalah"),
    DiagHardwareIds => ("Hardware IDs", "Hardware ID"),
    DiagNone => ("None", "Tidak ada"),

    // Adaptive Disable Confirmation Modal (normal, /force, and last-keyboard guard)
    ModalDisableTitle => (
        "Confirm Disable Keyboard",
        "Konfirmasi Nonaktifkan Keyboard"
    ),
    ModalDisableLastTitle => (
        "Warning: Last Active Keyboard!",
        "Peringatan: Keyboard Aktif Terakhir!"
    ),
    ModalDisableTargetLabel => ("Target keyboard:", "Keyboard target:"),
    ModalDisableRemainingPrefix => (
        "Remaining active keyboards after disable:",
        "Sisa keyboard aktif setelah dinonaktifkan:"
    ),
    ModalDisableSafeHint => (
        "If Windows disables immediately, KeyGuard starts a 15-second auto-revert countdown so you can verify typing safely.",
        "Jika Windows langsung menonaktifkan, KeyGuard akan menjalankan hitung mundur 15 detik agar Anda bisa menguji pengetikan dengan aman."
    ),
    ModalForceAckCheckbox => (
        "I understand /force bypasses Windows critical-input protection",
        "Saya mengerti /force melewati perlindungan input kritis Windows"
    ),
    ModalLastKeyboardWarning => (
        "This is your ONLY active keyboard. Disabling it without another keyboard or On-Screen Keyboard can lock you out of Windows.",
        "Ini adalah SATU-SATUNYA keyboard aktif Anda. Menonaktifkannya tanpa keyboard lain atau Keyboard Layar dapat membuat Anda terkunci dari Windows."
    ),
    ModalOpenOskButton => (
        "Open On-Screen Keyboard (OSK)",
        "Buka Keyboard Layar (OSK)"
    ),
    ModalTypeDisablePrompt => (
        "Type DISABLE to unlock the Disable button:",
        "Ketik DISABLE untuk membuka tombol Nonaktifkan:"
    ),
    ModalTypeDisablePlaceholder => ("Type DISABLE", "Ketik DISABLE"),
    ModalConfirmDisableBtn => ("Disable Keyboard", "Nonaktifkan Keyboard"),

    // 15-second Auto-Revert countdown banner
    CountdownTitle => ("Auto-revert active", "Pengembalian otomatis aktif"),
    CountdownMessagePrefix => (
        "Re-enabling automatically in",
        "Mengaktifkan kembali otomatis dalam"
    ),
    CountdownSecondsSuffix => ("s", "dtk"),
    BtnKeepDisabled => ("Keep Disabled", "Pertahankan"),
    BtnRevertNow => ("Revert Now", "Batalkan Sekarang"),
    ToastCountdownBlocked => (
        "Resolve the active auto-revert countdown before disabling another keyboard.",
        "Selesaikan hitung mundur aktif sebelum menonaktifkan keyboard lain."
    ),
    ToastAutoReverted => (
        "Auto-reverted keyboard back to active.",
        "Keyboard dikembalikan aktif secara otomatis."
    ),
    ToastKeptDisabled => (
        "Keyboard kept disabled and saved to recovery list.",
        "Keyboard dipertahankan nonaktif dan disimpan ke daftar pemulihan."
    ),

    // Pending Restart banner & Restart confirmation modal
    PendingRestartTitle => (
        "Restart required to finish disabling",
        "Restart diperlukan untuk menyelesaikan penonaktifan"
    ),
    PendingRestartBody => (
        "Windows scheduled this keyboard to stop after the next restart. You can undo now or restart Windows.",
        "Windows menjadwalkan keyboard ini berhenti setelah restart berikutnya. Anda dapat membatalkan sekarang atau restart Windows."
    ),
    BtnUndoEnable => ("Undo (Enable Back)", "Batalkan (Aktifkan Kembali)"),
    BtnRestartWindows => ("Restart Windows", "Restart Windows"),
    ModalRestartTitle => ("Restart Windows Now?", "Restart Windows Sekarang?"),
    ModalRestartBody => (
        "Unsaved work in other applications may be lost. Are you sure you want to restart Windows immediately?",
        "Pekerjaan yang belum disimpan di aplikasi lain dapat hilang. Yakin ingin me-restart Windows sekarang?"
    ),
    ModalRestartConfirmBtn => ("Restart Now", "Restart Sekarang"),

    // 1-Click Restore section
    RestoreSectionTitle => (
        "Disabled Keyboards Recovery",
        "Pemulihan Keyboard Nonaktif"
    ),
    RestoreSectionDesc => (
        "All keyboards currently disabled in Windows appear below, including devices disabled outside KeyGuard.",
        "Semua keyboard yang sedang nonaktif di Windows tercantum di bawah, termasuk perangkat yang dinonaktifkan di luar KeyGuard."
    ),
    TagDisabledByKeyGuard => (
        "Disabled by KeyGuard",
        "Dinonaktifkan oleh KeyGuard"
    ),
    TagDisabledExternally => (
        "Disabled externally",
        "Dinonaktifkan secara eksternal"
    ),
    BtnRestoreAll => (
        "1-Click Restore All Disabled Keyboards",
        "Pulihkan Semua Keyboard Nonaktif (1-Klik)"
    ),
    EmptyRestoreState => (
        "All connected keyboards are currently active. Nothing to restore.",
        "Semua keyboard terhubung sedang aktif. Tidak ada yang perlu dipulihkan."
    ),
    ToastRestoreAllSuccess => (
        "All disabled keyboards have been restored.",
        "Semua keyboard nonaktif telah dipulihkan."
    ),
    ToastRestoreAllPartial => (
        "Some keyboards could not be restored. Check the history log for details.",
        "Sebagian keyboard gagal dipulihkan. Periksa log histori untuk detailnya."
    ),

    // History log & export
    HistorySectionTitle => ("Action History", "Histori Aksi"),
    HistoryColTime => ("Time", "Waktu"),
    HistoryColAction => ("Action", "Aksi"),
    HistoryColDevice => ("Keyboard", "Keyboard"),
    HistoryColOutcome => ("Outcome", "Hasil"),
    ActionDisable => ("Disable", "Nonaktifkan"),
    ActionEnable => ("Enable", "Aktifkan"),
    OutcomeApplied => ("Applied", "Berhasil"),
    OutcomeRebootRequired => ("Restart Required", "Perlu Restart"),
    OutcomeNeedsWin11Force => ("Requires /force (Win 11)", "Perlu /force (Win 11)"),
    OutcomeFailed => ("Failed", "Gagal"),
    HistoryExitCodePrefix => ("exit", "kode"),
    BtnExportJson => ("Export JSON", "Ekspor JSON"),
    BtnExportTxt => ("Export TXT", "Ekspor TXT"),
    EmptyHistoryState => (
        "No actions recorded yet.",
        "Belum ada aksi yang tercatat."
    ),
    ToastExportSuccess => (
        "Exported diagnostics and history successfully.",
        "Diagnostik dan histori berhasil diekspor."
    ),
    ToastExportFailed => (
        "Failed to export log file.",
        "Gagal mengekspor file log."
    ),

    // Compatibility, corruption recovery, close-guard alerts & general toasts
    Win10NeedsForceBanner => (
        "Windows refused to disable this critical internal keyboard because pnputil /force is unavailable on this OS build. Windows 11 22H2 or newer is required for /force.",
        "Windows menolak menonaktifkan keyboard internal kritis ini karena pnputil /force tidak tersedia di versi Windows ini. Diperlukan Windows 11 22H2 atau lebih baru untuk /force."
    ),
    CorruptStateWarning => (
        "Saved settings file was corrupted and backed up to state.json.corrupt.bak. Clean defaults were restored.",
        "File pengaturan tersimpan rusak dan dicadangkan ke state.json.corrupt.bak. Pengaturan bawaan telah dipulihkan."
    ),
    CloseGuardRevertFailedAlert => (
        "Closing blocked! KeyGuard failed to re-enable the pending keyboard automatically. Click Retry or open OSK to avoid lockout.",
        "Penutupan dibatalkan! KeyGuard gagal mengaktifkan kembali keyboard secara otomatis. Klik Coba Lagi atau buka OSK agar tidak terkunci."
    ),
    AutoRevertFailedAlert => (
        "Auto-revert failed! KeyGuard could not re-enable this keyboard automatically after the countdown expired. Click Retry Re-Enable or open OSK to avoid lockout.",
        "Pengembalian otomatis gagal! KeyGuard tidak dapat mengaktifkan kembali keyboard ini setelah hitung mundur habis. Klik Coba Aktifkan Lagi atau buka OSK agar tidak terkunci."
    ),
    BtnRetryRevert => ("Retry Re-Enable", "Coba Aktifkan Lagi"),
    BtnDismiss => ("Dismiss", "Tutup"),
    ToastEnableSuccess => (
        "Keyboard enabled successfully.",
        "Keyboard berhasil diaktifkan."
    ),
    ToastActionFailed => ("Device action failed.", "Aksi perangkat gagal."),
    ToastOskFailed => (
        "Failed to launch Windows On-Screen Keyboard (osk.exe).",
        "Gagal membuka Keyboard Layar Windows (osk.exe)."
    ),
    ToastRestartFailed => (
        "Failed to trigger Windows restart.",
        "Gagal memulai restart Windows."
    ),
    ToastEnumerateFailed => (
        "Failed to enumerate Windows keyboard devices.",
        "Gagal membaca daftar perangkat keyboard Windows."
    ),
    ToastSaveStateFailed => (
        "Could not save settings to disk.",
        "Gagal menyimpan pengaturan ke disk."
    ),
    ToastAliasSaved => ("Custom alias saved.", "Alias kustom disimpan."),
    ToastAliasCleared => ("Custom alias cleared.", "Alias kustom dihapus."),
    ToastUndoPendingSuccess => (
        "Pending disable undone; keyboard re-enabled.",
        "Penonaktifan tertunda dibatalkan; keyboard diaktifkan kembali."
    ),
}

/// Parses a BCP-47 / Windows locale tag (such as `"id-ID"` or `"en-US"`) into
/// [`Language::Id`] for Indonesian primary subtags (`"id"`), defaulting all
/// other tags to [`Language::En`].
pub fn parse_locale_tag(tag: &str) -> Language {
    let primary = tag
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or_default();

    if primary.eq_ignore_ascii_case("id") {
        Language::Id
    } else {
        Language::En
    }
}

/// Detects the current Windows user UI locale via `GetUserDefaultLocaleName`.
///
/// Falls back safely to [`Language::En`] if the Win32 call fails or on non-Windows targets.
#[cfg(windows)]
pub fn detect_windows_language() -> Language {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;

    let mut buf = [0u16; LOCALE_NAME_MAX_LENGTH];
    // SAFETY: `buf` is a writable UTF-16 buffer of `LOCALE_NAME_MAX_LENGTH` code units.
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return Language::En;
    }

    let bounded = (len as usize).min(buf.len());
    let slice = &buf[..bounded];
    let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let tag = String::from_utf16_lossy(&slice[..nul_pos]);
    parse_locale_tag(&tag)
}

#[cfg(not(windows))]
pub fn detect_windows_language() -> Language {
    Language::En
}

/// Resolves the effective [`Language`] from the persisted [`LocalePref`] and OS locale.
pub fn resolve_language(pref: LocalePref, system: Language) -> Language {
    match pref {
        LocalePref::Auto => system,
        LocalePref::En => Language::En,
        LocalePref::Id => Language::Id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_locale_tag_indonesia_vs_english() {
        assert_eq!(parse_locale_tag("id-ID"), Language::Id);
        assert_eq!(parse_locale_tag("id"), Language::Id);
        assert_eq!(parse_locale_tag("ID-id"), Language::Id);
        assert_eq!(parse_locale_tag("id_ID"), Language::Id);
        assert_eq!(parse_locale_tag("  id-Latn-ID  "), Language::Id);

        assert_eq!(parse_locale_tag("en-US"), Language::En);
        assert_eq!(parse_locale_tag("ja-JP"), Language::En);
        assert_eq!(parse_locale_tag(""), Language::En);
        assert_eq!(parse_locale_tag("   "), Language::En);
        assert_eq!(parse_locale_tag("ido"), Language::En);
    }

    #[test]
    fn test_resolve_language_respects_override() {
        assert_eq!(LocalePref::default(), LocalePref::Auto);
        assert_eq!(resolve_language(LocalePref::Auto, Language::En), Language::En);
        assert_eq!(resolve_language(LocalePref::Auto, Language::Id), Language::Id);
        assert_eq!(resolve_language(LocalePref::En, Language::Id), Language::En);
        assert_eq!(resolve_language(LocalePref::Id, Language::En), Language::Id);

        for pref in [LocalePref::Auto, LocalePref::En, LocalePref::Id] {
            let serialized = serde_json::to_string(&pref).expect("serialize LocalePref");
            let parsed: LocalePref =
                serde_json::from_str(&serialized).expect("deserialize LocalePref");
            assert_eq!(parsed, pref);
        }
    }

    #[test]
    fn test_all_text_keys_non_empty_in_both_languages() {
        assert!(!TextKey::ALL.is_empty());

        for (idx, &key) in TextKey::ALL.iter().enumerate() {
            assert!(
                !TextKey::ALL[..idx].contains(&key),
                "duplicate TextKey in TextKey::ALL: {key:?}"
            );

            let en = tr(Language::En, key);
            let id = tr(Language::Id, key);
            assert!(
                !en.trim().is_empty(),
                "English translation empty for {key:?}"
            );
            assert!(
                !id.trim().is_empty(),
                "Indonesian translation empty for {key:?}"
            );
        }

        // Spot-check that Indonesian copy is genuinely localized rather than copied from English.
        assert_ne!(tr(Language::En, TextKey::TabDevices), tr(Language::Id, TextKey::TabDevices));
        assert_ne!(tr(Language::En, TextKey::BtnDisable), tr(Language::Id, TextKey::BtnDisable));
        assert_ne!(
            tr(Language::En, TextKey::RawInputHint),
            tr(Language::Id, TextKey::RawInputHint)
        );
        assert_ne!(
            tr(Language::En, TextKey::Win10NeedsForceBanner),
            tr(Language::Id, TextKey::Win10NeedsForceBanner)
        );
    }

    #[test]
    fn test_detect_windows_language_smoke() {
        let detected = detect_windows_language();
        assert!(matches!(detected, Language::En | Language::Id));
    }
}
