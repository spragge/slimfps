//! config.toml: what it can say, its defaults, and clear messages when
//! something in it is wrong.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;

use crate::edit;

/// Written next to the program at the first start.
pub const DEFAULT_FILE: &str = include_str!("config.default.toml");
pub const FILE_NAME: &str = "config.toml";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub preset: Preset,
    pub refresh_ms: u32,
    pub ignore: Vec<String>,
    pub position: Position,
    pub look: Look,
    pub hotkeys: Hotkeys,
    pub presets: Presets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Fps,
    Row,
    Panel,
}

impl Preset {
    pub fn next(self) -> Self {
        match self {
            Self::Fps => Self::Row,
            Self::Row => Self::Panel,
            Self::Panel => Self::Fps,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fps => "fps",
            Self::Row => "row",
            Self::Panel => "panel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl Corner {
    /// Clockwise.
    pub fn next(self) -> Self {
        match self {
            Self::TopLeft => Self::TopRight,
            Self::TopRight => Self::BottomRight,
            Self::BottomRight => Self::BottomLeft,
            Self::BottomLeft => Self::TopLeft,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomRight => "bottom-right",
            Self::BottomLeft => "bottom-left",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Position {
    pub corner: Corner,
    pub offset: [u32; 2],
    pub monitor: Monitor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "MonitorValue")]
pub enum Monitor {
    Game,
    /// 1 is the main monitor.
    Number(u32),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MonitorValue {
    Number(i64),
    Text(String),
}

impl TryFrom<MonitorValue> for Monitor {
    type Error = String;

    fn try_from(value: MonitorValue) -> Result<Self, String> {
        match value {
            MonitorValue::Number(n @ 1..=16) => Ok(Self::Number(n as u32)),
            MonitorValue::Text(t) if t == "game" => Ok(Self::Game),
            _ => Err("monitor must be \"game\" or a number from 1".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Look {
    pub font: String,
    pub size: f32,
    pub text_color: Color,
    pub label_color: Color,
    pub graph_color: Color,
    pub background: bool,
    pub background_color: Color,
    pub background_opacity: u32,
    pub opacity: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let digits = text
            .strip_prefix('#')
            .filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()));
        let value = digits.and_then(|d| u32::from_str_radix(d, 16).ok());
        let [_, r, g, b] = value
            .ok_or_else(|| format!("\"{text}\" is not a color. Write it like \"#FFFFFF\""))?
            .to_be_bytes();
        Ok(Self { r, g, b })
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Hotkeys {
    pub show_hide: Hotkey,
    pub next_preset: Hotkey,
    pub next_corner: Hotkey,
}

/// Values are the ones Windows uses (MOD_* and virtual-key codes).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Hotkey {
    pub modifiers: u32,
    /// 0 = turned off.
    pub key: u32,
    pub text: String,
}

impl TryFrom<String> for Hotkey {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let mut hotkey = Self {
            modifiers: 0,
            key: 0,
            text: text.trim().to_owned(),
        };
        if hotkey.text.is_empty() {
            return Ok(hotkey);
        }
        for part in hotkey.text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "alt" => hotkey.modifiers |= 1,
                "ctrl" => hotkey.modifiers |= 2,
                "shift" => hotkey.modifiers |= 4,
                "win" => hotkey.modifiers |= 8,
                name if hotkey.key == 0 => {
                    hotkey.key = key_code(name).ok_or_else(|| {
                        format!("\"{part}\" in the hotkey \"{text}\" is not a key slimfps knows")
                    })?;
                }
                _ => return Err(format!("the hotkey \"{text}\" has more than one key")),
            }
        }
        if hotkey.key == 0 {
            return Err(format!("the hotkey \"{text}\" needs a key after the +"));
        }
        // Shift+letter is typing too.
        if hotkey.modifiers & !4 == 0 && matches!(hotkey.key, 0x30..=0x5A) {
            return Err(format!(
                "the hotkey \"{text}\" would block normal typing. Add Ctrl or Alt"
            ));
        }
        Ok(hotkey)
    }
}

impl Hotkey {
    /// From keys that were pressed. None if slimfps has no name for the key.
    pub fn from_keys(modifiers: u32, key: u32) -> Option<Result<Self, String>> {
        let key = key_name(key)?;
        let mut text = String::new();
        for (bit, name) in [(2, "Ctrl+"), (1, "Alt+"), (4, "Shift+"), (8, "Win+")] {
            if modifiers & bit != 0 {
                text.push_str(name);
            }
        }
        Some(Self::try_from(text + &key))
    }
}

const NAMED_KEYS: [(&str, u32); 8] = [
    ("Pause", 0x13),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("ScrollLock", 0x91),
];

fn key_name(code: u32) -> Option<String> {
    match code {
        0x30..=0x39 | 0x41..=0x5A => Some((code as u8 as char).to_string()),
        0x70..=0x87 => Some(format!("F{}", code - 0x6F)),
        _ => NAMED_KEYS
            .iter()
            .find(|(_, c)| *c == code)
            .map(|(name, _)| (*name).into()),
    }
}

fn key_code(name: &str) -> Option<u32> {
    if let [c] = name.as_bytes() {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_uppercase().into());
        }
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x6F + n);
    }
    NAMED_KEYS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, code)| *code)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Presets {
    pub fps: PresetContent,
    pub row: PresetContent,
    pub panel: PresetContent,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetContent {
    pub stats: Vec<Stat>,
    #[serde(default)]
    pub graph: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stat {
    Fps,
    FrameTime,
    #[serde(rename = "low_1_percent")]
    Low,
    GpuUse,
    GpuTemp,
    CpuUse,
    Ram,
}

impl Stat {
    pub const ALL: [Self; 7] = [
        Self::Fps,
        Self::FrameTime,
        Self::Low,
        Self::GpuUse,
        Self::GpuTemp,
        Self::CpuUse,
        Self::Ram,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Fps => "fps",
            Self::FrameTime => "frame_time",
            Self::Low => "low_1_percent",
            Self::GpuUse => "gpu_use",
            Self::GpuTemp => "gpu_temp",
            Self::CpuUse => "cpu_use",
            Self::Ram => "ram",
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            preset: Preset::Fps,
            refresh_ms: 500,
            ignore: Vec::new(),
            position: Position::default(),
            look: Look::default(),
            hotkeys: Hotkeys::default(),
            presets: Presets::default(),
        }
    }
}

impl Default for Position {
    fn default() -> Self {
        Self {
            corner: Corner::TopRight,
            offset: [12, 12],
            monitor: Monitor::Game,
        }
    }
}

impl Default for Look {
    fn default() -> Self {
        let color = |r, g, b| Color { r, g, b };
        Self {
            font: "Segoe UI".into(),
            size: 18.0,
            text_color: color(255, 255, 255),
            label_color: color(0xB4, 0xBE, 0xCD),
            graph_color: color(0x76, 0xD2, 0x75),
            background: true,
            background_color: color(0, 0, 0),
            background_opacity: 60,
            opacity: 100,
        }
    }
}

impl Default for Hotkeys {
    fn default() -> Self {
        let hotkey = |text: &str| Hotkey::try_from(text.to_owned()).expect("valid default");
        Self {
            show_hide: hotkey("Ctrl+Shift+F9"),
            next_preset: hotkey("Ctrl+Shift+F10"),
            next_corner: hotkey("Ctrl+Shift+F11"),
        }
    }
}

impl Default for Presets {
    fn default() -> Self {
        use Stat::*;
        let content = |stats: &[Stat], graph| PresetContent {
            stats: stats.to_vec(),
            graph,
        };
        Self {
            fps: content(&[Fps], false),
            row: content(&[Fps, Low, GpuUse, GpuTemp, CpuUse, Ram], false),
            panel: content(&[Fps, FrameTime, Low, GpuUse, GpuTemp, CpuUse, Ram], true),
        }
    }
}

/// The parser says `invalid type: string "big", expected f32`. This turns it
/// into `size must be a number, not "big"`.
fn plain_words(problem: &str, text: &str, span: std::ops::Range<usize>) -> Option<String> {
    let (kind, expected) = problem.split_once(", expected ")?;
    if !kind.starts_with("invalid ") {
        return None;
    }
    let expected = match expected {
        "f32" => "a number",
        "u8" | "u32" => "a whole number, 0 or higher",
        "a boolean" => "true or false",
        "a string" => "text in quotes",
        "a sequence" => "a list in [ ]",
        "an array of length 2" => "two numbers in [ ]",
        other => other,
    };
    let value = text.get(span.clone())?.lines().next()?;
    let line = text[..span.start].rsplit('\n').next()?;
    let name = line.split('=').next()?.trim();
    Some(format!("{name} must be {expected}, not {value}"))
}

impl Config {
    /// The error names the line or the setting, in words for the user.
    pub fn parse(text: &str) -> Result<Self, String> {
        // Notepad can put a byte order mark at the start.
        let text = text.trim_start_matches('\u{feff}');
        let config: Self = toml::from_str(text).map_err(|e| {
            let problem = e.message().trim().replace('\n', " ");
            match e.span() {
                Some(span) => {
                    let line = text[..span.start.min(text.len())].matches('\n').count() + 1;
                    let problem = plain_words(&problem, text, span).unwrap_or(problem);
                    format!("Line {line}: {problem}")
                }
                None => problem,
            }
        })?;
        config.check()?;
        Ok(config)
    }

    pub fn check(&self) -> Result<(), String> {
        fn within<T: PartialOrd + fmt::Display>(
            name: &str,
            value: T,
            low: T,
            high: T,
        ) -> Result<(), String> {
            if value >= low && value <= high {
                Ok(())
            } else {
                Err(format!(
                    "{name} is {value}, but it must be between {low} and {high}"
                ))
            }
        }
        within("refresh_ms", self.refresh_ms, 100, 5_000)?;
        within("offset (sides)", self.position.offset[0], 0, 5_000)?;
        within("offset (top or bottom)", self.position.offset[1], 0, 5_000)?;
        within("size", self.look.size, 8.0, 96.0)?;
        within("background_opacity", self.look.background_opacity, 0, 100)?;
        within("opacity", self.look.opacity, 10, 100)?;
        let presets = &self.presets;
        for (name, preset) in [
            ("fps", &presets.fps),
            ("row", &presets.row),
            ("panel", &presets.panel),
        ] {
            if preset.stats.is_empty() && !preset.graph {
                return Err(format!(
                    "presets.{name} is empty. Give it at least one stat or a graph"
                ));
            }
        }
        Ok(())
    }

    pub fn content(&self, preset: Preset) -> &PresetContent {
        match preset {
            Preset::Fps => &self.presets.fps,
            Preset::Row => &self.presets.row,
            Preset::Panel => &self.presets.panel,
        }
    }

    pub fn content_mut(&mut self, preset: Preset) -> &mut PresetContent {
        match preset {
            Preset::Fps => &mut self.presets.fps,
            Preset::Row => &mut self.presets.row,
            Preset::Panel => &mut self.presets.panel,
        }
    }
}

/// The file on disk, and when it last changed.
pub struct ConfigFile {
    pub path: PathBuf,
    seen: Option<(SystemTime, u64)>,
}

impl ConfigFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path, seen: None }
    }

    /// Writes the default file if there is none. True if it did.
    pub fn create_if_missing(&self) -> Result<bool, String> {
        if self.path.exists() {
            return Ok(false);
        }
        std::fs::write(&self.path, DEFAULT_FILE)
            .map(|()| true)
            .map_err(|e| format!("Can't write {}: {e}", self.path.display()))
    }

    /// Puts these settings into the file and leaves the rest of it alone.
    pub fn save(&mut self, config: &Config) -> Result<(), String> {
        let failed = |e| format!("Can't write {}: {e}", self.path.display());
        let old = std::fs::read(&self.path).unwrap_or_else(|_| DEFAULT_FILE.into());
        let new = edit::apply(&String::from_utf8_lossy(&old), config);
        // Written next to it and then swapped in, so a crash or a full disk
        // can't leave half a file, and slimfps never reads one.
        let temporary = self.path.with_extension("toml.new");
        std::fs::write(&temporary, new).map_err(failed)?;
        std::fs::rename(&temporary, &self.path).map_err(failed)?;
        self.seen = stamp(&self.path);
        Ok(())
    }

    /// None if the file has not changed since the last call. Only looks at the
    /// date and size, so it is cheap to call often.
    pub fn read_if_changed(&mut self) -> Option<Result<Config, String>> {
        let stamp = stamp(&self.path)?;
        if self.seen == Some(stamp) {
            return None;
        }
        // An editor may still be writing. Then try again at the next call.
        let text = std::fs::read(&self.path).ok()?;
        self.seen = Some(stamp);
        Some(match String::from_utf8(text) {
            Ok(text) => Config::parse(&text),
            Err(_) => Err("The file is not saved as UTF-8 text".into()),
        })
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(text: &str) -> String {
        Config::parse(text).unwrap_err()
    }

    #[test]
    fn wrong_kinds_of_values_are_explained_without_programmer_words() {
        for (text, problem) in [
            (
                "[look]\nsize = \"big\"",
                "Line 2: size must be a number, not \"big\"",
            ),
            (
                "refresh_ms = -5",
                "Line 1: refresh_ms must be a whole number, 0 or higher, not -5",
            ),
            (
                "[look]\nbackground = \"yes\"",
                "Line 2: background must be true or false, not \"yes\"",
            ),
            (
                "[look]\nfont = 3",
                "Line 2: font must be text in quotes, not 3",
            ),
            (
                "[position]\noffset = 12",
                "Line 2: offset must be two numbers in [ ], not 12",
            ),
        ] {
            assert_eq!(Config::parse(text).unwrap_err(), problem);
        }
    }

    #[test]
    fn the_file_we_write_says_the_same_as_the_built_in_defaults() {
        assert_eq!(Config::parse(DEFAULT_FILE).unwrap(), Config::default());
    }

    #[test]
    fn missing_settings_use_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
        let c = Config::parse("[look]\nsize = 30\n").unwrap();
        assert_eq!(c.look.size, 30.0);
        assert_eq!(c.look.font, "Segoe UI");
    }

    #[test]
    fn stats_keep_the_order_in_the_file() {
        let c = Config::parse("[presets.row]\nstats = [\"ram\", \"fps\"]").unwrap();
        assert_eq!(c.content(Preset::Row).stats, [Stat::Ram, Stat::Fps]);
    }

    #[test]
    fn reads_monitor_as_word_or_number() {
        let monitor = |v: &str| Config::parse(&format!("[position]\nmonitor = {v}"));
        assert_eq!(monitor("2").unwrap().position.monitor, Monitor::Number(2));
        assert_eq!(monitor("\"game\"").unwrap().position.monitor, Monitor::Game);
        assert!(monitor("0").is_err() && monitor("\"left\"").is_err());
    }

    #[test]
    fn errors_name_the_line_and_the_problem() {
        let e = error("preset = \"fps\"\n\n[position]\ncorner = \"middle\"\n");
        assert!(
            e.starts_with("Line 4:") && e.contains("middle") && e.contains("top-left"),
            "{e}"
        );
        let e = error("[look]\ntext_color = \"red\"\n");
        assert!(e.starts_with("Line 2:") && e.contains("#FFFFFF"), "{e}");
        let e = error("refresh = 500\n");
        assert!(e.starts_with("Line 1:") && e.contains("refresh_ms"), "{e}");
        let e = error("preset = \"fps\nrefresh_ms = 500");
        assert!(e.starts_with("Line 1:"), "{e}");
        assert!(!error("[look]\nsize = \"big\"").contains('\n'));
    }

    #[test]
    fn errors_name_the_setting_when_a_number_is_out_of_range() {
        assert_eq!(
            error("refresh_ms = 5"),
            "refresh_ms is 5, but it must be between 100 and 5000"
        );
        assert!(error("[look]\nsize = 500").contains("size is 500"));
        assert!(error("[look]\nsize = nan").contains("size"));
        assert!(error("[presets.row]\nstats = []").contains("presets.row"));
    }

    #[test]
    fn reads_hotkeys() {
        let hotkey = |t: &str| Hotkey::try_from(t.to_owned());
        let h = hotkey("ctrl + Shift+f10").unwrap();
        assert_eq!((h.modifiers, h.key), (2 | 4, 0x79));
        assert_eq!(hotkey("Alt+Home").unwrap().key, 0x24);
        assert_eq!(hotkey("").unwrap().key, 0);
        for bad in ["Ctrl+", "Ctrl+A+B", "Ctrl+Banana", "Shift+A", "F25", "Ctrl"] {
            assert!(hotkey(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn pressed_keys_become_hotkeys_that_read_back_the_same() {
        let h = Hotkey::from_keys(2 | 4, 0x78).unwrap().unwrap();
        assert_eq!(h.text, "Ctrl+Shift+F9");
        for key in (0x30..=0x39)
            .chain(0x41..=0x5A)
            .chain(0x70..=0x87)
            .chain([0x24, 0x91])
        {
            let h = Hotkey::from_keys(1 | 8, key).unwrap().unwrap();
            assert_eq!((h.modifiers, h.key), (1 | 8, key), "{}", h.text);
        }
        assert!(Hotkey::from_keys(0, 0x41).unwrap().is_err(), "a plain A");
        assert!(Hotkey::from_keys(2, 0x11).is_none(), "Ctrl alone");
    }

    #[test]
    fn accepts_a_byte_order_mark() {
        assert!(Config::parse("\u{feff}preset = \"row\"").is_ok());
    }

    #[test]
    fn notices_changes_to_the_file() {
        let dir = std::env::temp_dir().join(format!("slimfps-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = ConfigFile::new(dir.join(FILE_NAME));
        assert!(file.read_if_changed().is_none(), "no file yet");
        assert_eq!(file.create_if_missing(), Ok(true));
        assert_eq!(file.create_if_missing(), Ok(false));
        assert_eq!(file.read_if_changed(), Some(Ok(Config::default())));
        assert_eq!(file.read_if_changed(), None);
        std::fs::write(&file.path, "preset = \"row\"").unwrap();
        let changed = file.read_if_changed().unwrap().unwrap();
        assert_eq!(changed.preset, Preset::Row);
        std::fs::write(&file.path, "preset = \"nonsense\"").unwrap();
        assert!(file.read_if_changed().unwrap().is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
