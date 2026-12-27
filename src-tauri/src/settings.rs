//! User settings, saved in `$XDG_CONFIG_HOME/olink/settings.json`
//! (default `~/.config/…`). The `OPLUS_*` environment variables still win
//! when set, for testing.
//!
//! Every field is a closed set of values (enums, bool), so the web page can
//! only pick among them: nothing it sends turns into a path or a command.
//! The one piece of text, the PC's name, is checked by `PcName` (length,
//! no control characters) before it's accepted.

use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CastQuality {
    /// 720 wide: for a weak Wi-Fi link.
    Smooth,
    /// 1080 wide (default).
    #[default]
    Balanced,
    /// The phone's full 1440 width.
    Sharp,
}

impl CastQuality {
    /// (width, height, fps) to ask the phone for (its screen is 1440×3168).
    pub fn size(self) -> (u32, u32, u32) {
        match self {
            CastQuality::Smooth => (720, 1584, 60),
            CastQuality::Balanced => (1080, 2376, 60),
            CastQuality::Sharp => (1440, 3168, 60),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScrollMode {
    /// Trackpad / wheel scrolling becomes a finger swipe (default).
    #[default]
    Swipe,
    /// Sent as scroll events (some apps ignore them).
    Scroll,
}

/// Which language the app speaks. `"system"` follows the desktop locale.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Language {
    /// `LC_ALL`, then `LC_MESSAGES`, then `LANG` (see `i18n`).
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-CN")]
    ZhCn,
}

impl Language {
    /// Catalog tag, or `"system"` when the locale should be detected.
    pub fn code(self) -> &'static str {
        match self {
            Language::System => "system",
            Language::En => "en",
            Language::ZhCn => "zh-CN",
        }
    }
}

/// The window's look (Streamline's two themes).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// Midnight when the desktop is dark, Classic when it's light.
    #[default]
    System,
    /// Black and green.
    Midnight,
    /// Light, with the bright accents.
    Classic,
}

/// The sidebar's drawing of the phone (`SHAPES` in `src/phones.js`).
/// Auto: from the phone's name.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum PhoneModel {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "find_x10_pro_max")]
    FindX10ProMax,
    #[serde(rename = "find_x10")]
    FindX10,
    #[serde(rename = "find_x9_ultra")]
    FindX9Ultra,
    #[serde(rename = "find_x9")]
    FindX9,
    #[serde(rename = "find_x8")]
    FindX8,
    #[serde(rename = "find_n")]
    FindN,
    #[serde(rename = "reno_16")]
    Reno16,
    #[serde(rename = "reno_15")]
    Reno15,
    #[serde(rename = "reno_12")]
    Reno12,
    #[serde(rename = "reno_11")]
    Reno11,
    #[serde(rename = "oppo_a")]
    OppoA,
    #[serde(rename = "oneplus_15")]
    Oneplus15,
    #[serde(rename = "oneplus_13")]
    Oneplus13,
    #[serde(rename = "oneplus_nord")]
    OneplusNord,
    #[serde(rename = "realme_gt_8")]
    RealmeGt8,
    #[serde(rename = "realme_gt_7")]
    RealmeGt7,
    #[serde(rename = "realme")]
    Realme,
    #[serde(rename = "plain")]
    Plain,
}

/// The drawing's colour (`COLORS` in `src/phones.js`). Auto: the model's own.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum PhoneColor {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "grey")]
    Grey,
    #[serde(rename = "black")]
    Black,
    #[serde(rename = "white")]
    White,
    #[serde(rename = "blue")]
    Blue,
    #[serde(rename = "green")]
    Green,
    #[serde(rename = "purple")]
    Purple,
    #[serde(rename = "pink")]
    Pink,
    #[serde(rename = "gold")]
    Gold,
    #[serde(rename = "orange")]
    Orange,
}

/// The name the phone shows for this PC. Empty = this computer's name.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct PcName(String);

impl PcName {
    pub const MAX_CHARS: usize = 40;
}

impl TryFrom<String> for PcName {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        let s = s.trim();
        if s.chars().count() > Self::MAX_CHARS {
            return Err(crate::i18n::t("error.pc_name_len", &[("max", &Self::MAX_CHARS.to_string())]));
        }
        // It goes into line-based protocols (the SDP announce) and JSON:
        // no line breaks or other control characters.
        if s.chars().any(char::is_control) {
            return Err(crate::i18n::t("error.pc_name_chars", &[]));
        }
        Ok(PcName(s.to_string()))
    }
}

impl From<PcName> for String {
    fn from(n: PcName) -> String {
        n.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub cast_quality: CastQuality,
    pub scroll_mode: ScrollMode,
    /// Show phone notifications as desktop pop-ups.
    pub desktop_notifications: bool,
    /// Only phone notifications from these apps get through (label as the
    /// phone shows it, e.g. "WhatsApp", or package, e.g. "com.whatsapp";
    /// case ignored). Empty: every app.
    pub notification_apps: Vec<String>,
    /// Sync the clipboard both ways. Password-manager copies are never sent
    /// to the phone, whatever this says.
    pub share_clipboard: bool,
    /// Start (in the tray) when the user logs in.
    pub start_on_login: bool,
    pub theme: Theme,
    pub phone_model: PhoneModel,
    pub phone_color: PhoneColor,
    /// What the phone calls this PC (empty: the computer's name).
    pub pc_name: PcName,
    /// Display language. Missing from an older `settings.json` means System.
    pub language: Language,
    /// The first-start welcome (language choice) has been answered.
    pub setup_done: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { cast_quality: CastQuality::default(), scroll_mode: ScrollMode::default(), desktop_notifications: true, notification_apps: Vec::new(), share_clipboard: true, start_on_login: true, theme: Theme::System, phone_model: PhoneModel::Auto, phone_color: PhoneColor::Auto, pc_name: PcName::default(), language: Language::System, setup_done: false }
    }
}

fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("olink").join("settings.json")
}

/// Olink's copy of the user's photo of the phone (see `phonephoto`).
pub fn photo_path() -> PathBuf {
    path().with_file_name("phone-photo")
}

static CURRENT: LazyLock<RwLock<Settings>> = LazyLock::new(|| {
    let s: Settings = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    crate::i18n::note_preference(s.language.code());
    RwLock::new(s)
});

pub fn get() -> Settings {
    CURRENT.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// This computer's name (hostname without the domain), or "Linux".
pub fn computer_name() -> String {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let host = host.trim().split('.').next().unwrap_or_default();
    match PcName::try_from(host.to_string()) {
        Ok(n) if !n.0.is_empty() => n.0,
        _ => "Linux".into(),
    }
}

/// The name the phone sees: the setting, or the computer's name.
pub fn pc_name() -> String {
    let n = get().pc_name.0;
    if n.is_empty() { computer_name() } else { n }
}

/// The id the phone knows this PC by (12 hex digits). The phone keeps one
/// key per id, so two computers used with the same phone need different
/// ids, or pairing one makes the other's saved key stale. Read from
/// `$XDG_CONFIG_HOME/olink/pc-id` (the installer writes one per machine);
/// without that file it is the id Olink has always used.
pub fn pc_id() -> &'static str {
    static ID: LazyLock<String> = LazyLock::new(|| {
        let file = path().with_file_name("pc-id");
        let id = std::fs::read_to_string(file).unwrap_or_default().trim().to_ascii_uppercase();
        if id.len() == 12 && id.bytes().all(|b| b.is_ascii_hexdigit()) { id } else { "4C494E555801".into() }
    });
    &ID
}

/// Whether a phone notification from this app (label and package) passes
/// the user's app list.
pub fn notification_allowed(label: &str, pkg: &str) -> bool {
    get().allows_notification(label, pkg)
}

impl Settings {
    fn allows_notification(&self, label: &str, pkg: &str) -> bool {
        let mut list = self.notification_apps.iter().map(|a| a.trim()).filter(|a| !a.is_empty()).peekable();
        list.peek().is_none() || list.any(|a| a.eq_ignore_ascii_case(label.trim()) || a.eq_ignore_ascii_case(pkg.trim()))
    }
}

/// Keep a copy the window process was just told to save (the background
/// process writes the file). Used so later dialogs in this process speak
/// the language the user just picked.
pub fn adopt(s: Settings) {
    // `write()` may be the first touch of CURRENT, whose init records the
    // language from disk. Record this copy after that, so it wins.
    let code = s.language.code();
    *CURRENT.write().unwrap_or_else(|p| p.into_inner()) = s;
    crate::i18n::note_preference(code);
}

/// Replace the settings and save them (write a temp file, then rename).
pub fn set(s: Settings) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(&s)?;
    let code = s.language.code();
    *CURRENT.write().unwrap_or_else(|p| p.into_inner()) = s;
    crate::i18n::note_preference(code);
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults_and_unknown_values_fail() {
        let s: Settings = serde_json::from_str(r#"{"scroll_mode":"scroll"}"#).unwrap();
        assert_eq!(s, Settings { scroll_mode: ScrollMode::Scroll, ..Settings::default() });
        assert!(serde_json::from_str::<Settings>(r#"{"cast_quality":"/etc/passwd"}"#).is_err());
    }

    #[test]
    fn phone_picture_matches_the_page() {
        // Every drawing and colour the page offers can be saved.
        let page = include_str!("../../src/index.html");
        for (field, count) in [("phone_model", 19), ("phone_color", 10)] {
            let list = page.split(&format!("name=\"{field}\"")).nth(1).unwrap().split("</select>").next().unwrap();
            let values: Vec<&str> = list.split("value=\"").skip(1).map(|v| v.split('"').next().unwrap()).collect();
            assert_eq!(values.len(), count);
            for v in values {
                let saved = serde_json::to_value(serde_json::from_value::<Settings>(serde_json::json!({ field: v })).unwrap()).unwrap();
                assert_eq!(saved[field], v);
            }
        }
        assert!(serde_json::from_str::<Settings>(r#"{"phone_model":"../x"}"#).is_err());
    }

    #[test]
    fn notification_app_list_matches_label_or_package() {
        let s: Settings = serde_json::from_str(r#"{"notification_apps":["WhatsApp","com.instagram.android"]}"#).unwrap();
        assert!(s.allows_notification("whatsapp", "com.whatsapp"));
        assert!(s.allows_notification("Instagram", "com.instagram.android"));
        assert!(!s.allows_notification("Some Shop", "com.example.shop"));
        assert!(!s.allows_notification("True Battery Health", ""));
        assert!(Settings::default().allows_notification("Anything", "any.pkg"));
    }

    #[test]
    fn pc_name_is_checked() {
        let s: Settings = serde_json::from_str(r#"{"pc_name":"  Sam's desktop  "}"#).unwrap();
        assert_eq!(String::from(s.pc_name), "Sam's desktop");
        assert!(serde_json::from_str::<Settings>(r#"{"pc_name":"evil\r\nDN: x"}"#).is_err());
        assert!(serde_json::from_str::<Settings>(&format!(r#"{{"pc_name":"{}"}}"#, "x".repeat(41))).is_err());
        assert_eq!(serde_json::from_str::<Settings>(r#"{"pc_name":""}"#).unwrap().pc_name, PcName::default());
    }

    #[test]
    fn welcome_shows_until_answered() {
        // A fresh install, and settings saved before the welcome existed.
        assert!(!Settings::default().setup_done);
        assert!(!serde_json::from_str::<Settings>(r#"{"theme":"midnight"}"#).unwrap().setup_done);
        assert!(serde_json::from_str::<Settings>(r#"{"setup_done":true}"#).unwrap().setup_done);
    }

    #[test]
    fn language_defaults_to_system_and_rejects_unknown_tags() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.language, Language::System);
        let s: Settings = serde_json::from_str(r#"{"scroll_mode":"scroll"}"#).unwrap();
        assert_eq!(s.language, Language::System);
        assert_eq!(serde_json::from_str::<Settings>(r#"{"language":"en"}"#).unwrap().language, Language::En);
        assert_eq!(serde_json::from_str::<Settings>(r#"{"language":"zh-CN"}"#).unwrap().language, Language::ZhCn);
        assert_eq!(serde_json::from_str::<Settings>(r#"{"language":"system"}"#).unwrap().language, Language::System);
        let saved = serde_json::to_value(Settings { language: Language::ZhCn, ..Settings::default() }).unwrap();
        assert_eq!(saved["language"], "zh-CN");
        assert!(serde_json::from_str::<Settings>(r#"{"language":"fr"}"#).is_err());
        assert!(serde_json::from_str::<Settings>(r#"{"language":"zh_CN"}"#).is_err());
        assert!(serde_json::from_str::<Settings>(r#"{"language":"ZH-CN"}"#).is_err());
        assert!(serde_json::from_str::<Settings>(r#"{"language":""}"#).is_err());
    }
}
