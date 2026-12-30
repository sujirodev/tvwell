//! The look chosen in WinRust, read from its settings files. The background is not here: it is taken from the bar itself.
use std::path::PathBuf;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

/// WinRust's styles with their text, secondary text and accent colours (RRGGBB), so the widget reads like the rest of the bar.
pub const STYLES: [(&str, u32, u32, u32); 14] = [
    ("normal", 0xf5f5f7, 0x8e8e93, 0x0a84ff),
    ("terminal", 0xcce8d4, 0x62846c, 0x4ade80),
    ("dock", 0xf0f1f6, 0x8a8ea0, 0x7c86ff),
    ("tiling", 0xe0e2e7, 0x787d8a, 0xf5b652),
    ("road", 0x1c1a16, 0x7c7568, 0xb08634),
    ("ruby", 0xfceef1, 0xb27e8b, 0xe83454),
    ("win98", 0x000000, 0x404040, 0x000080),
    ("win7", 0xffffff, 0xb8c9de, 0x70c8ff),
    ("win7-dark", 0xf3f5f9, 0x969eae, 0x589cff),
    ("win11-light", 0x1a1a1a, 0x616161, 0x0067c0),
    ("win11-dark", 0xffffff, 0x9d9d9d, 0x60cdff),
    ("oxid", 0xf2f2f7, 0x98989e, 0x0a84ff),
    ("sakura", 0x3a1828, 0x8e5c70, 0xd63379),
    ("lagoon", 0xe2faf7, 0x80b0b2, 0x2dd4bf),
];

#[derive(Debug, PartialEq)]
pub struct Theme {
    pub text: u32,
    pub dim: u32,
    pub icon: u32,
    pub accent: u32,
    pub square: bool,
    pub font: String,
}

pub fn load() -> Theme {
    let folder = PathBuf::from(std::env::var_os("ProgramData").unwrap_or_default()).join("WinRust");
    parse(|name| std::fs::read_to_string(folder.join(name)).ok(), windows_is_light())
}

pub fn parse(read: impl Fn(&str) -> Option<String>, light: bool) -> Theme {
    let (style, colors) = followed_look(&read, light)
        .unwrap_or_else(|| (read("style.txt").unwrap_or_default(), read("colors.txt").unwrap_or_default()));
    let style = style.trim().to_lowercase();
    let &(style, text, dim, accent) = STYLES.iter().find(|s| s.0 == style).unwrap_or(&STYLES[0]);
    let color = |name: &str| {
        let value = colors.split(['\n', ';']).filter_map(|l| l.split_once('=')).find(|(key, _)| key.trim() == name)?.1;
        u32::from_str_radix(value.trim(), 16).ok().filter(|c| *c <= 0xffffff)
    };
    let own_text = color("text");
    let text = own_text.unwrap_or(text);
    let square = match read("corners.txt").unwrap_or_default().trim() {
        _ if style == "win98" => true,
        "round" => false,
        "square" => true,
        _ => style == "terminal",
    };
    let font = read("ui-font.txt").map(|f| f.trim().to_string()).filter(|f| !f.is_empty());
    let font = font.unwrap_or_else(|| {
        match style {
            "terminal" => "Consolas",
            "win98" => "Tahoma",
            _ => "Segoe UI",
        }
        .into()
    });
    Theme { text, dim: color("dim").or(own_text).unwrap_or(dim), icon: color("icon").unwrap_or(text), accent: color("accent").unwrap_or(accent), square, font }
}

/// "Follow Windows": a pair of looks, for light and dark. A name that starts with a tab is a built-in style, the others
/// are lines of themes.txt (name, style, opacity and colours, separated by tabs). Both must exist for the pair to count.
fn followed_look(read: &impl Fn(&str) -> Option<String>, light: bool) -> Option<(String, String)> {
    let pair = read("windows-looks.txt")?;
    let saved = read("themes.txt").unwrap_or_default();
    let look = |key: &str| {
        let name = pair.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| *k == key)?.1;
        if let Some(style) = name.strip_prefix('\t') {
            return Some((style.to_string(), String::new()));
        }
        let fields: Vec<&str> = saved.lines().map(|l| l.split('\t').collect()).find(|f: &Vec<&str>| f[0] == name)?;
        Some((fields.get(1)?.to_string(), fields.get(3).unwrap_or(&"").to_string()))
    };
    let (for_light, for_dark) = (look("light")?, look("dark")?);
    Some(if light { for_light } else { for_dark })
}

fn windows_is_light() -> bool {
    let mut value = 1u32;
    let mut size = 4u32;
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    unsafe {
        let _ = RegGetValueW(HKEY_CURRENT_USER, key, w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size));
    }
    value != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(files: &[(&str, &str)], light: bool) -> Theme {
        parse(|name| files.iter().find(|f| f.0 == name).map(|f| f.1.to_string()), light)
    }

    #[test]
    fn no_files_is_the_normal_style() {
        let t = theme(&[], false);
        assert_eq!((t.text, t.icon, t.square, t.font.as_str()), (0xf5f5f7, 0xf5f5f7, false, "Segoe UI"));
    }

    #[test]
    fn style_font_and_corners() {
        let t = theme(&[("style.txt", " Terminal\r\n")], false);
        assert_eq!((t.text, t.square, t.font.as_str()), (0xcce8d4, true, "Consolas"));
        let t = theme(&[("style.txt", "terminal"), ("corners.txt", "round"), ("ui-font.txt", "Inter")], false);
        assert_eq!((t.square, t.font.as_str()), (false, "Inter"));
    }

    #[test]
    fn own_colours_win() {
        let t = theme(&[("colors.txt", "text=FF0000\ndim=00ff00\nicon=0000FF\nbg=junk")], false);
        assert_eq!((t.text, t.dim, t.icon), (0xff0000, 0x00ff00, 0x0000ff));
    }

    #[test]
    fn follows_windows_light_and_dark() {
        let files = [("style.txt", "ruby"), ("windows-looks.txt", "light=\troad\ndark=Mine"), ("themes.txt", "Mine\tlagoon\t100\ttext=123456;")];
        assert_eq!(theme(&files, true).text, 0x1c1a16);
        assert_eq!(theme(&files, false).text, 0x123456);
        let broken = [("style.txt", "ruby"), ("windows-looks.txt", "light=\troad\ndark=Gone")];
        assert_eq!(theme(&broken, true).text, 0xfceef1);
    }
}
