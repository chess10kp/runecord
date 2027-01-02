//! User configuration: `~/.config/runecord/config.toml` (override with `RUNECORD_CONFIG`).
//! It is created with documented defaults on first run and reloaded live when the file changes.

use crate::i18n::tf;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Follow the system light/dark setting.
    #[default]
    Auto,
    /// True-black surfaces with the dark theme's text and accents.
    Amoled,
    Dark,
    Light,
    /// A softer, lighter dark grey.
    Ash,
    /// Near-black surfaces, darker than dark.
    Onyx,
    CatppuccinMocha,
    CatppuccinLatte,
    Dracula,
    Nord,
    GruvboxDark,
    GruvboxLight,
    TokyoNight,
    SolarizedDark,
    SolarizedLight,
    OneDark,
    RosePine,
    Everforest,
}

/// In-app incoming-message alert policy. Unread badges are always tracked; this only controls
/// whether a temporary alert is shown for messages outside the open channel.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NotificationMode {
    /// Alert for every incoming message in another channel.
    #[default]
    All,
    /// Alert for direct messages and mentions only.
    Priority,
    /// Keep unread/mention badges, but do not show temporary alerts.
    Off,
}

impl NotificationMode {
    pub fn includes(self, is_dm: bool, is_mention: bool) -> bool {
        match self {
            Self::All => true,
            Self::Priority => is_dm || is_mention,
            Self::Off => false,
        }
    }
}

/// Spacing of the server rail, channel list and DM list. Independent of `compact` (messages)
/// and `scale` (zoom).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NavDensity {
    Compact,
    #[default]
    Default,
    Spacious,
}

/// A setting that the system has one of too.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Follow {
    #[default]
    System,
    On,
    Off,
}

impl Follow {
    pub fn or_system(self, system: bool) -> bool {
        match self {
            Self::System => system,
            Self::On => true,
            Self::Off => false,
        }
    }
}

/// Optional `#rrggbb` overrides for one theme.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Colors {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_hover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub online: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub danger: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// A corner of the screen.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub fn bottom(self) -> bool {
        matches!(self, Self::BottomLeft | Self::BottomRight)
    }

    pub fn right(self) -> bool {
        matches!(self, Self::TopRight | Self::BottomRight)
    }
}

/// When the microphone is sent.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Talk {
    Always,
    /// While you speak.
    #[default]
    Voice,
    /// While the push-to-talk key is held.
    Key,
}

/// What is behind the person in the camera's picture.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Background {
    /// The room as it is.
    #[default]
    None,
    LightBlur,
    StrongBlur,
    Studio,
    Sunset,
    Hills,
    /// The user's own picture, `camera_image`.
    Image,
}

/// A colour change of the whole camera picture.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tint {
    #[default]
    None,
    Grey,
    Sepia,
    Warm,
    Cool,
    Bright,
}

/// Which sounds to play.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Sounds {
    pub message: bool,
    pub call: bool,
    pub mute: bool,
    pub deafen: bool,
    /// People joining and leaving your call.
    pub people: bool,
}

impl Default for Sounds {
    fn default() -> Self {
        Self { message: true, call: true, mute: true, deafen: true, people: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: Mode,
    /// Interface language, like "es" or "pt-BR"; empty or unknown follows the system.
    pub language: String,
    /// Temporary in-app alerts for messages outside the open channel.
    pub notification_mode: NotificationMode,
    /// Mutes from before they were kept on the account; moved there at the next login.
    pub muted: Vec<String>,
    /// Multiplies every size: text, spacing, avatars and panels.
    pub scale: f32,
    /// Message text size in points, before `scale`.
    pub font_size: f32,
    pub avatar_size: f32,
    pub rail_width: f32,
    pub sidebar_width: f32,
    /// Corner radius of inputs, buttons and rows.
    pub radius: f32,
    /// Vertical gap between message groups.
    pub message_spacing: f32,
    /// Hide avatars and tighten messages.
    pub compact: bool,
    /// Spacing of the navigation lists (rail, channels, DMs).
    pub nav_density: NavDensity,
    /// Show the online members panel on the right.
    pub show_members: bool,
    /// Show avatar decorations, nameplates and server tags.
    pub decorations: bool,
    /// Play animated stickers.
    pub animate_stickers: bool,
    /// Readable text and outlined controls in every theme.
    pub high_contrast: Follow,
    /// Nothing slides, and pictures play only under the pointer.
    pub reduce_motion: Follow,
    /// Mark misspelled words in the message box.
    pub spellcheck: bool,
    /// Its language, like "en_US"; empty follows the system.
    pub spellcheck_language: String,
    /// Show what local games and players report on the account.
    pub rich_presence: bool,
    /// Look for running games that report nothing.
    pub detect_games: bool,
    /// Names of games never shown on the account.
    pub hidden_games: Vec<String>,
    /// Draw who is in the call and new messages above running games.
    pub overlay: bool,
    pub overlay_corner: Corner,
    pub overlay_voice: bool,
    pub overlay_messages: bool,
    /// Names of games the overlay stays off.
    pub overlay_hidden_games: Vec<String>,
    /// Hide personal details and what notifications say.
    pub streamer_mode: bool,
    /// Do so while sharing a screen.
    pub streamer_auto: bool,
    /// Closing the window leaves runecord running in the tray.
    pub close_to_tray: bool,
    /// Maximum size of one composer attachment, in MiB.
    pub upload_file_limit_mb: u32,
    /// Maximum combined size of composer attachments, in MiB.
    pub upload_total_limit_mb: u32,
    /// Audio device ids; empty is the system's default.
    pub input_device: String,
    pub output_device: String,
    /// Path of the camera.
    pub camera_device: String,
    pub camera_background: Background,
    /// Name of the user's background picture, in the program's data directory.
    pub camera_image: String,
    pub camera_tint: Tint,
    /// Screen sharing; limited further by Nitro and boosts.
    pub share_height: u32,
    pub share_fps: u32,
    pub share_sound: bool,
    /// 1.0 leaves the sound as it is.
    pub input_volume: f32,
    pub output_volume: f32,
    /// For sounds people play in calls.
    pub soundboard_volume: f32,
    pub talk: Talk,
    /// How loud speech has to be to be sent, in dB below full scale.
    pub voice_threshold_db: f32,
    /// Works in other windows too, where the desktop allows it.
    pub push_to_talk_key: String,
    pub noise_suppression: bool,
    pub echo_cancellation: bool,
    pub automatic_gain: bool,
    pub sounds: Sounds,
    pub dark: Colors,
    pub light: Colors,
    /// For the named colour schemes.
    pub scheme: Colors,
    /// What the file has that this version can't use, written back so that a newer one still can.
    #[serde(skip)]
    pub skipped: toml::Table,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: Mode::Auto,
            language: String::new(),
            notification_mode: NotificationMode::All,
            muted: Vec::new(),
            scale: 1.0,
            font_size: 16.0,
            avatar_size: 40.0,
            rail_width: 72.0,
            sidebar_width: 240.0,
            radius: 8.0,
            message_spacing: 16.0,
            compact: false,
            nav_density: NavDensity::Default,
            show_members: true,
            decorations: true,
            animate_stickers: true,
            high_contrast: Follow::System,
            reduce_motion: Follow::System,
            spellcheck: true,
            spellcheck_language: String::new(),
            rich_presence: true,
            detect_games: false,
            hidden_games: Vec::new(),
            overlay: false,
            overlay_corner: Corner::default(),
            overlay_voice: true,
            overlay_messages: true,
            overlay_hidden_games: Vec::new(),
            streamer_mode: false,
            streamer_auto: true,
            close_to_tray: false,
            upload_file_limit_mb: 0,
            upload_total_limit_mb: 0,
            input_device: String::new(),
            output_device: String::new(),
            camera_device: "/dev/video0".into(),
            camera_background: Background::default(),
            camera_image: String::new(),
            camera_tint: Tint::default(),
            share_height: 720,
            share_fps: 30,
            share_sound: false,
            input_volume: 1.0,
            output_volume: 1.0,
            soundboard_volume: 0.5,
            talk: Talk::default(),
            voice_threshold_db: -50.0,
            push_to_talk_key: "F8".into(),
            noise_suppression: true,
            echo_cancellation: true,
            automatic_gain: true,
            sounds: Sounds::default(),
            dark: Colors::default(),
            light: Colors::default(),
            scheme: Colors::default(),
            skipped: toml::Table::new(),
        }
    }
}

impl Config {
    pub(crate) const SIDEBAR_MIN: f32 = 120.0;
    pub(crate) const SIDEBAR_MAX: f32 = 480.0;

    fn clamped(mut self) -> Self {
        self.scale = self.scale.clamp(0.5, 3.0);
        self.font_size = self.font_size.clamp(8.0, 40.0);
        self.avatar_size = self.avatar_size.clamp(16.0, 96.0);
        self.rail_width = self.rail_width.clamp(40.0, 160.0);
        self.sidebar_width = self.sidebar_width.clamp(Self::SIDEBAR_MIN, Self::SIDEBAR_MAX);
        self.radius = self.radius.clamp(0.0, 24.0);
        self.message_spacing = self.message_spacing.clamp(0.0, 48.0);
        // Older versions wrote these into everyone's file; nobody chose them.
        if (self.upload_file_limit_mb, self.upload_total_limit_mb) == (8, 25) {
            (self.upload_file_limit_mb, self.upload_total_limit_mb) = (0, 0);
        }
        self.input_volume = self.input_volume.clamp(0.0, 2.0);
        self.output_volume = self.output_volume.clamp(0.0, 2.0);
        self.soundboard_volume = self.soundboard_volume.clamp(0.0, 1.0);
        self.voice_threshold_db = self.voice_threshold_db.clamp(-90.0, 0.0);
        self
    }
}

pub const DEFAULT_FILE: &str = r##"# runecord configuration. Saved changes apply immediately, no restart needed.

# "auto" follows the system, or force "light", "ash", "dark", "onyx" or "amoled".
# Or a colour scheme: "catppuccin-mocha", "catppuccin-latte", "dracula", "nord", "gruvbox-dark",
# "gruvbox-light", "tokyo-night", "solarized-dark", "solarized-light", "one-dark", "rose-pine"
# or "everforest".
theme = "auto"
language = ""             # like "de" or "pt-BR"; empty follows the system
notification_mode = "all" # "all", "priority" (DMs and mentions), or "off"
muted = []                # channel, DM or server ids with notifications blocked (use the Mute buttons)

# Multiplies every size (text, spacing, avatars). Try 1.25 on a high-density screen.
scale = 1.0

font_size = 16          # message text, before scale
avatar_size = 40
rail_width = 72         # server icon column
sidebar_width = 240     # channel list
radius = 8              # corners of inputs, buttons, rows
message_spacing = 16    # gap between groups of messages
compact = false         # true: no avatars, tighter messages
nav_density = "default" # "compact", "default" or "spacious": rail, channel and DM lists
show_members = true     # online members panel on the right
decorations = true      # avatar decorations, nameplates and server tags
animate_stickers = true
high_contrast = "system" # "on", "off" or "system": readable text and outlined controls
reduce_motion = "system" # "on", "off" or "system": nothing slides or plays by itself
spellcheck = true
spellcheck_language = ""  # like "en_US"; empty follows the system
rich_presence = true    # show what games and players on this computer report
detect_games = false    # also look for running games that report nothing
hidden_games = []       # names of games never to show
overlay = false         # draw your call and new messages above running games
overlay_corner = "top-left" # or "top-right", "bottom-left", "bottom-right"
overlay_voice = true    # who is in your call
overlay_messages = true # messages that alert you
overlay_hidden_games = [] # names of games the overlay stays off
streamer_mode = false   # hide email, invite links and what notifications say
streamer_auto = true    # ...while sharing a screen
upload_file_limit_mb = 0    # 0: as much as your account and the server allow
upload_total_limit_mb = 0   # all files of one message; 0: Discord's limit

# Voice. Devices are easiest to pick in the settings; empty is the system's default.
input_device = ""
output_device = ""
camera_device = "/dev/video0"
camera_background = "none" # "light-blur", "strong-blur", "studio", "sunset", "hills" or "image"
camera_image = ""          # your own background; choose it in the settings
camera_tint = "none"       # "grey", "sepia", "warm", "cool" or "bright"
share_height = 720
share_fps = 30
share_sound = false
input_volume = 1.0      # 0 to 2
output_volume = 1.0
soundboard_volume = 0.5 # sounds people play in calls, 0 to 1
talk = "voice"          # "voice" (while you speak), "key" (push-to-talk) or "always"
voice_threshold_db = -50.0
push_to_talk_key = "F8" # like "ctrl+shift+t"
noise_suppression = true
echo_cancellation = true
automatic_gain = true

# Turn single sounds off with false.
[sounds]
message = true
call = true
mute = true
deafen = true
people = true           # joining and leaving your call

# Colour overrides, as "#rrggbb". Uncomment any to change it.
[dark]
# rail = "#1e1f22"
# sidebar = "#2b2d31"
# chat = "#313338"
# panel = "#232428"
# input = "#1e1f22"
# composer = "#383a40"
# hover = "#35373c"
# selected = "#404249"
# text = "#f2f3f5"
# body = "#dbdee1"
# muted = "#949ba4"
# edge = "#1f2023"
# accent = "#5865f2"
# accent_hover = "#4752c4"
# online = "#23a55a"
# danger = "#fa777c"
# link = "#00a8fc"

[light]
# Same keys as [dark].

[scheme]
# The same for the colour schemes.
"##;

pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("RUNECORD_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_default();
    base.join("runecord").join("config.toml")
}

/// Settings that are unknown or don't fit are left out, into `skipped`; only broken TOML is an error.
pub fn parse(src: &str) -> Result<Config, String> {
    let table: toml::Table = src.parse().map_err(|e: toml::de::Error| format!("config.toml: {}", e.message()))?;
    if let Ok(c) = table.clone().try_into::<Config>() {
        return Ok(c.clamped());
    }
    let one = |key: &str, value: toml::Value| toml::Table::from_iter([(key.to_owned(), value)]);
    let fits = |t: toml::Table| t.try_into::<Config>().is_ok();
    let (mut good, mut skipped) = (toml::Table::new(), toml::Table::new());
    for (key, value) in table {
        if fits(one(&key, value.clone())) {
            good.insert(key, value);
            continue;
        }
        match value {
            // A section we know keeps its other settings.
            toml::Value::Table(section) if fits(one(&key, toml::Table::new().into())) => {
                let (fit, rest): (toml::Table, toml::Table) = section.into_iter().partition(|(k, v)| fits(one(&key, one(k, v.clone()).into())));
                good.insert(key.clone(), fit.into());
                skipped.insert(key, rest.into());
            }
            value => {
                skipped.insert(key, value);
            }
        }
    }
    let c: Config = good.try_into().map_err(|e: toml::de::Error| format!("config.toml: {}", e.message()))?;
    Ok(Config { skipped, ..c.clamped() })
}

/// Names what was skipped, like "theme, dark.glow".
fn warning(skipped: &toml::Table) -> Option<String> {
    let names = skipped.iter().flat_map(|(key, value)| match value {
        toml::Value::Table(section) if !section.is_empty() => section.keys().map(|k| format!("{key}.{k}")).collect(),
        _ => vec![key.clone()],
    });
    let names = names.collect::<Vec<_>>().join(", ");
    (!names.is_empty()).then(|| tf!("config.toml: ignored settings this version doesn't know or can't read: {names}", names = names))
}

/// The file for `next`, with what was skipped in `old` unless it has been set since.
fn written(old: &Config, next: &Config) -> Result<String, String> {
    let text = |c: &Config| toml::Table::try_from(c).map_err(|e| e.to_string());
    if next.skipped.is_empty() {
        return toml::to_string_pretty(next).map_err(|e| e.to_string());
    }
    let (before, mut out) = (text(old)?, text(next)?);
    for (key, value) in &next.skipped {
        match (value, out.get_mut(key)) {
            (toml::Value::Table(section), Some(toml::Value::Table(now))) => {
                let was = before.get(key).and_then(|v| v.as_table());
                for (k, v) in section {
                    if now.get(k) == was.and_then(|w| w.get(k)) {
                        now.insert(k.clone(), v.clone());
                    }
                }
            }
            (_, now) if now.as_deref() == before.get(key) => {
                out.insert(key.clone(), value.clone());
            }
            _ => {}
        }
    }
    toml::to_string_pretty(&out).map_err(|e| e.to_string())
}

#[cfg(not(test))]
fn cell() -> &'static RwLock<Arc<Config>> {
    static C: OnceLock<RwLock<Arc<Config>>> = OnceLock::new();
    C.get_or_init(|| RwLock::new(Arc::new(Config::default())))
}

/// Tests run side by side, so each has a configuration of its own.
#[cfg(test)]
fn cell() -> &'static RwLock<Arc<Config>> {
    thread_local! {
        static C: OnceLock<&'static RwLock<Arc<Config>>> = const { OnceLock::new() };
    }
    C.with(|c| *c.get_or_init(|| Box::leak(Box::new(RwLock::new(Arc::new(Config::default()))))))
}

pub fn get() -> Arc<Config> {
    cell().read().map(|g| g.clone()).unwrap_or_default()
}

pub fn set(c: Config) {
    if let Ok(mut g) = cell().write() {
        *g = Arc::new(c);
    }
}

fn read() -> Result<Config, String> {
    std::fs::read_to_string(path()).map_or_else(|_| Ok(Config::default()), |src| parse(&src))
}

/// Reads the file. A missing file means defaults. If it is broken the old config stays; settings
/// newly skipped are an error too, but the rest applies.
pub fn reload() -> Result<(), String> {
    let c = read()?;
    let news = if c.skipped == get().skipped { None } else { warning(&c.skipped) };
    set(c);
    news.map_or(Ok(()), Err)
}

/// What is wrong with the file, if anything.
pub fn problem() -> Option<String> {
    read().map_or_else(Some, |c| warning(&c.skipped))
}

/// Creates the default file if there is none, then loads.
pub fn init() -> Result<(), String> {
    let p = path();
    if !p.exists() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, DEFAULT_FILE);
    }
    reload()
}

/// Applies `f` to the current config, clamps, stores and writes it to disk.
/// Writing re-serialises the file, so hand-written comments are not kept. A broken file is left alone.
pub fn update(f: impl FnOnce(&mut Config)) -> Result<(), String> {
    let old = get();
    let mut next = (*old).clone();
    f(&mut next);
    let next = next.clamped();
    let text = written(&old, &next)?;
    set(next);
    read().map_err(|e| tf!("Not saved until you fix the file. {e}", e = e))?;
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&p, text).map_err(|e| tf!("could not save config: {e}", e = e))
}

pub fn mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muted_ids_round_trip() {
        let c = parse("muted = [\"1\", \"2\"]").unwrap();
        assert_eq!(c.muted, ["1", "2"]);
        let back = parse(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(back.muted, c.muted);
    }

    #[test]
    fn config_round_trips_through_toml() {
        let mut c = Config { compact: true, scale: 1.25, ..Config::default() };
        c.dark.accent = Some("#ff0000".into());
        let text = toml::to_string_pretty(&c).unwrap();
        let back = parse(&text).unwrap();
        assert!(back.compact && back.scale == 1.25 && back.show_members);
        assert_eq!(back.dark.accent.as_deref(), Some("#ff0000"));
        assert!(back.light.accent.is_none());
    }

    #[test]
    fn default_file_parses_to_defaults() {
        let c = parse(DEFAULT_FILE).unwrap();
        assert_eq!(c.theme, Mode::Auto);
        assert_eq!(c.notification_mode, NotificationMode::All);
        assert_eq!(c.font_size, 16.0);
        assert_eq!((c.upload_file_limit_mb, c.upload_total_limit_mb), (0, 0));
        let old = parse("upload_file_limit_mb = 8\nupload_total_limit_mb = 25").unwrap();
        assert_eq!((old.upload_file_limit_mb, old.upload_total_limit_mb), (0, 0));
        assert!(c.dark.rail.is_none());
    }

    #[test]
    fn overrides_parse_and_clamp() {
        let c = parse("scale = 9.0\ncompact = true\nnotification_mode = \"priority\"\nupload_file_limit_mb = 300\nupload_total_limit_mb = 0\n[dark]\naccent = \"#ff0000\"").unwrap();
        assert_eq!(c.scale, 3.0);
        assert!(c.compact);
        assert_eq!((c.upload_file_limit_mb, c.upload_total_limit_mb), (300, 0));
        assert_eq!(c.notification_mode, NotificationMode::Priority);
        assert_eq!(c.dark.accent.as_deref(), Some("#ff0000"));
    }

    #[test]
    fn unusable_settings_are_skipped_named_and_kept_in_the_file() {
        let src = "scal = 1\ntheme = \"neon\"\ncompact = true\n[dark]\naccent = \"#ff0000\"\nglow = \"#00ff00\"\n[hud]\non = true";
        let c = parse(src).unwrap();
        assert!(c.compact && c.theme == Mode::Auto);
        assert_eq!(c.dark.accent.as_deref(), Some("#ff0000"));
        let said = warning(&c.skipped).unwrap();
        for name in ["scal", "theme", "dark.glow", "hud.on"] {
            assert!(said.contains(name), "{said}");
        }
        assert!(!said.contains("accent"));

        // Changing something else keeps them all; choosing a theme replaces the unknown one.
        let next = Config { compact: false, ..c.clone() };
        let back: toml::Table = written(&c, &next).unwrap().parse().unwrap();
        assert_eq!((back["scal"].as_integer(), back["theme"].as_str(), back["compact"].as_bool()), (Some(1), Some("neon"), Some(false)));
        assert_eq!((back["dark"]["glow"].as_str(), back["dark"]["accent"].as_str()), (Some("#00ff00"), Some("#ff0000")));
        assert_eq!(back["hud"]["on"].as_bool(), Some(true));
        let next = Config { theme: Mode::Nord, ..c.clone() };
        let back = parse(&written(&c, &next).unwrap()).unwrap();
        assert!(back.theme == Mode::Nord && back.skipped.contains_key("scal") && !back.skipped.contains_key("theme"));
        assert!(warning(&parse(DEFAULT_FILE).unwrap().skipped).is_none());
        assert!(parse("theme = ").is_err());
    }

    #[test]
    fn notification_modes_keep_priority_and_off_semantics_explicit() {
        assert!(NotificationMode::All.includes(false, false));
        assert!(NotificationMode::Priority.includes(true, false));
        assert!(NotificationMode::Priority.includes(false, true));
        assert!(!NotificationMode::Priority.includes(false, false));
        assert!(!NotificationMode::Off.includes(true, true));
    }

    #[test]
    fn nav_density_is_independent_of_compact_messages() {
        for density in [NavDensity::Compact, NavDensity::Default, NavDensity::Spacious] {
            for compact in [false, true] {
                let c = Config { nav_density: density, compact, ..Config::default() };
                let back = parse(&written(&Config::default(), &c).unwrap()).unwrap();
                assert_eq!((back.nav_density, back.compact, back.scale), (density, compact, 1.0));
            }
        }
        assert_eq!(parse(DEFAULT_FILE).unwrap().nav_density, NavDensity::Default);
        assert_eq!(parse("").unwrap().nav_density, NavDensity::Default);
    }

    #[test]
    fn contrast_and_motion_follow_the_system_until_chosen() {
        let c = parse(DEFAULT_FILE).unwrap();
        assert_eq!((c.high_contrast, c.reduce_motion), (Follow::System, Follow::System));
        let c = parse("high_contrast = \"on\"\nreduce_motion = \"off\"").unwrap();
        for system in [false, true] {
            assert!(c.high_contrast.or_system(system) && !c.reduce_motion.or_system(system));
            assert_eq!(Follow::System.or_system(system), system);
        }
        let back = parse(&written(&Config::default(), &c).unwrap()).unwrap();
        assert_eq!((back.high_contrast, back.reduce_motion), (Follow::On, Follow::Off));
    }

    #[test]
    fn invalid_nav_density_is_skipped_and_named() {
        for bad in ["nav_density = \"huge\"", "nav_density = 2", "nav_density = \"Compact\""] {
            let c = parse(&format!("{bad}\ncompact = true")).unwrap();
            assert_eq!((c.nav_density, c.compact), (NavDensity::Default, true));
            assert!(warning(&c.skipped).unwrap().contains("nav_density"), "{bad}");
        }
    }
}
