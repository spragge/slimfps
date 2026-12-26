//! Writes settings back into config.toml. Only the values that changed are
//! touched, so comments and everything else in the file stay as they are.

use crate::config::{Config, Monitor, PresetContent, DEFAULT_FILE};

/// The text of the file with the settings of `config` in it.
pub fn apply(text: &str, config: &Config) -> String {
    edit(text, config)
        // The file has a mistake or is written in a way we don't edit, such as
        // `look = { size = 20 }`. Start again from our own file.
        .or_else(|| edit(DEFAULT_FILE, config))
        .expect("our own file can hold every setting")
}

/// None unless the result says exactly what `config` says.
fn edit(text: &str, config: &Config) -> Option<String> {
    let old = Config::parse(text).ok()?;
    let mut result = text.to_owned();
    for (before, after) in entries(&old).into_iter().zip(entries(config)) {
        if before != after {
            set(&mut result, after.0, after.1, &after.2);
        }
    }
    (Config::parse(&result).as_ref() == Ok(config)).then_some(result)
}

/// Section, name and value of every setting.
fn entries(c: &Config) -> Vec<(&'static str, &'static str, String)> {
    let (p, l, h) = (&c.position, &c.look, &c.hotkeys);
    let mut all = vec![
        ("", "preset", quote(c.preset.name())),
        ("", "refresh_ms", c.refresh_ms.to_string()),
        ("", "ignore", list(c.ignore.iter().map(|s| s.as_str()))),
        ("position", "corner", quote(p.corner.name())),
        (
            "position",
            "offset",
            format!("[{}, {}]", p.offset[0], p.offset[1]),
        ),
        (
            "position",
            "monitor",
            match p.monitor {
                Monitor::Game => quote("game"),
                Monitor::Number(n) => n.to_string(),
            },
        ),
        ("look", "font", quote(&l.font)),
        ("look", "size", l.size.to_string()),
        ("look", "text_color", quote(&l.text_color.to_string())),
        ("look", "label_color", quote(&l.label_color.to_string())),
        ("look", "graph_color", quote(&l.graph_color.to_string())),
        ("look", "background", l.background.to_string()),
        (
            "look",
            "background_color",
            quote(&l.background_color.to_string()),
        ),
        (
            "look",
            "background_opacity",
            l.background_opacity.to_string(),
        ),
        ("look", "opacity", l.opacity.to_string()),
        ("hotkeys", "show_hide", quote(&h.show_hide.text)),
        ("hotkeys", "next_preset", quote(&h.next_preset.text)),
        ("hotkeys", "next_corner", quote(&h.next_corner.text)),
    ];
    let mut preset = |section, content: &PresetContent| {
        let stats = list(content.stats.iter().map(|s| s.name()));
        all.push((section, "stats", stats));
        all.push((section, "graph", content.graph.to_string()));
    };
    preset("presets.fps", &c.presets.fps);
    preset("presets.row", &c.presets.row);
    preset("presets.panel", &c.presets.panel);
    all
}

fn quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => quoted.extend(['\\', c]),
            c if c.is_control() => quoted.push_str(&format!("\\u{:04X}", c as u32)),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

fn list<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let items: Vec<String> = items.map(quote).collect();
    format!("[{}]", items.join(", "))
}

/// Replaces one value, or adds it if the file does not have it.
fn set(text: &mut String, section: &str, name: &str, value: &str) {
    let mut current = String::new();
    // Where a missing setting goes: below the header of its section.
    let mut below_header = (section.is_empty()).then_some(bom_length(text));
    let mut at = bom_length(text);
    while at < text.len() {
        let line = text[at..].lines().next().unwrap_or_default();
        let next_line = text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
        let trimmed = line.trim_start();
        if let Some(header) = trimmed.strip_prefix('[') {
            current = header.split(']').next().unwrap_or_default().trim().into();
            if current == section {
                below_header = Some(next_line);
            }
        } else if !trimmed.starts_with('#') {
            if let Some(equals) = line.find('=') {
                let start = at + equals + 1;
                let start = start + (text[start..].len() - text[start..].trim_start().len());
                let end = value_end(text, start);
                if current == section && line[..equals].trim() == name {
                    text.replace_range(start..end, value);
                    return;
                }
                // The value may go over several lines.
                at = text[end..].find('\n').map_or(text.len(), |n| end + n + 1);
                continue;
            }
        }
        at = next_line;
    }
    let line_break = if text.contains("\r\n") { "\r\n" } else { "\n" };
    match below_header {
        Some(at) => {
            let before = if text[..at].is_empty() || text[..at].ends_with(['\n', '\u{feff}']) {
                ""
            } else {
                line_break
            };
            text.insert_str(at, &format!("{before}{name} = {value}{line_break}"));
        }
        None => text.push_str(&format!(
            "{line_break}{line_break}[{section}]{line_break}{name} = {value}{line_break}"
        )),
    }
}

/// Notepad can put a byte order mark at the start.
fn bom_length(text: &str) -> usize {
    text.len() - text.trim_start_matches('\u{feff}').len()
}

/// Where the value that begins at `start` ends: at the end of the line or at
/// a comment, but not inside a string or a list.
fn value_end(text: &str, start: usize) -> usize {
    let (mut depth, mut string, mut escaped, mut comment) = (0, None, false, false);
    let mut end = start;
    for (i, c) in text[start..].char_indices() {
        match (string, c) {
            _ if comment => comment = c != '\n',
            (Some('"'), _) if escaped => escaped = false,
            (Some('"'), '\\') => escaped = true,
            (Some(quote), _) if c == quote => string = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => string = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth -= 1,
            (None, '#') if depth > 0 => comment = true,
            (None, '#' | '\n') if depth <= 0 => break,
            _ => {}
        }
        if !c.is_whitespace() {
            end = start + i + c.len_utf8();
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Color, Corner, Hotkey, Preset, Stat};

    /// Every setting different from the default.
    fn all_changed() -> Config {
        let mut c = Config {
            preset: Preset::Panel,
            refresh_ms: 1000,
            ignore: vec!["paint.exe".into(), "odd \"name\" \\ #1.exe".into()],
            ..Config::default()
        };
        c.position.corner = Corner::BottomLeft;
        c.position.offset = [0, 40];
        c.position.monitor = Monitor::Number(2);
        c.look.font = "Consolas".into();
        c.look.size = 22.5;
        c.look.text_color = Color { r: 1, g: 2, b: 255 };
        c.look.label_color = Color { r: 9, g: 9, b: 9 };
        c.look.graph_color = Color { r: 8, g: 8, b: 8 };
        c.look.background = false;
        c.look.background_color = Color { r: 7, g: 7, b: 7 };
        c.look.background_opacity = 5;
        c.look.opacity = 80;
        c.hotkeys.show_hide = Hotkey::try_from("Alt+Home".to_owned()).unwrap();
        c.hotkeys.next_preset = Hotkey::try_from(String::new()).unwrap();
        c.hotkeys.next_corner = Hotkey::try_from("Ctrl+K".to_owned()).unwrap();
        for preset in [&mut c.presets.fps, &mut c.presets.row, &mut c.presets.panel] {
            preset.stats = vec![Stat::Ram, Stat::Low];
            preset.graph = !preset.graph;
        }
        c
    }

    #[test]
    fn every_setting_can_be_written_and_comments_stay() {
        let config = all_changed();
        let text = edit(DEFAULT_FILE, &config).unwrap();
        assert_eq!(Config::parse(&text).unwrap(), config);
        let comments = |t: &str| t.lines().filter(|l| l.starts_with('#')).count();
        assert_eq!(comments(&text), comments(DEFAULT_FILE));
        assert_eq!(text.lines().count(), DEFAULT_FILE.lines().count());
        assert_eq!(edit(&text, &Config::default()).unwrap(), DEFAULT_FILE);
    }

    #[test]
    fn nothing_changes_if_no_setting_did() {
        let text = "# mine\npreset='row'   # why\n[look]\n  size=20.0\n";
        assert_eq!(apply(text, &Config::parse(text).unwrap()), text);
    }

    #[test]
    fn keeps_the_users_own_layout_and_adds_what_is_missing() {
        let text = "\u{feff}# mine\r\nignore = [\r\n  \"a.exe\", # size = 3 ]\r\n]\r\n\
                    [look]\r\nsize = 20 # big\r\n";
        let mut config = Config::parse(text).unwrap();
        config.look.size = 24.0;
        config.look.opacity = 90;
        config.refresh_ms = 250;
        config.position.corner = Corner::TopLeft;
        let new = apply(text, &config);
        assert_eq!(Config::parse(&new).unwrap(), config);
        for kept in [
            "# mine\r\n",
            "\"a.exe\", # size = 3 ]\r\n",
            "size = 24 # big",
        ] {
            assert!(new.contains(kept), "{kept:?} is missing in {new}");
        }
        assert!(new.starts_with('\u{feff}') && !new.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn works_from_any_file() {
        let config = all_changed();
        for text in [
            "",
            "preset = \"row\"",
            "[look]",
            "look = { size = 20 }",
            "look.size = 20",
            "this is not a config",
            "[look]\nsize = \"big\"",
        ] {
            let new = apply(text, &config);
            assert_eq!(Config::parse(&new).as_ref(), Ok(&config), "{text:?}");
        }
    }
}
