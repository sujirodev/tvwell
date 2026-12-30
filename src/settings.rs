//! What the user chose and the paired TVs, in %LOCALAPPDATA%\tvwell\settings.txt, one `name=value` per line.
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct Tv {
    /// See `identity::fingerprint`.
    pub id: String,
    pub address: Ipv4Addr,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// How deep the well looks: 0 flat, 1 subtle, 2 strong.
    pub relief: u8,
    /// Ctrl+Alt+R opens the remote.
    pub hotkey: bool,
    /// What the TV plays shows in the Windows media controls.
    pub player: bool,
    /// Its covers too, which come from the internet.
    pub covers: bool,
    /// The adb program, to see the apps that the TV does not announce. Empty: not used.
    pub adb: String,
    /// Distance of the button from the right edge of each bar at 100% scale, the main bar first.
    pub right: Vec<i32>,
    /// The bars without a button, 0 = the main one.
    pub hidden: Vec<usize>,
    /// The paired TVs, the last used first.
    pub tvs: Vec<Tv>,
    /// Where to look for TVs besides this network, for those behind a VPN.
    pub addresses: Vec<Ipv4Addr>,
    /// Name and link of each app button.
    pub apps: Vec<(String, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        let app = |name: &str, link: &str| (name.to_string(), link.to_string());
        Self {
            relief: 1,
            hotkey: true,
            player: true,
            covers: false,
            adb: String::new(),
            right: Vec::new(),
            hidden: Vec::new(),
            tvs: Vec::new(),
            addresses: Vec::new(),
            apps: vec![
                app("YouTube", "https://www.youtube.com"),
                app("Netflix", "market://launch?id=com.netflix.ninja"),
                app("Prime", "https://app.primevideo.com"),
                app("Disney+", "market://launch?id=com.disney.disneyplus"),
            ],
        }
    }
}

static SETTINGS: LazyLock<Mutex<Settings>> =
    LazyLock::new(|| Mutex::new(Settings::parse(&std::fs::read_to_string(file()).unwrap_or_default())));

pub fn get() -> Settings {
    SETTINGS.lock().unwrap().clone()
}

/// Changes the settings without saving them, for what changes many times in a row.
pub fn change(change: impl FnOnce(&mut Settings)) {
    change(&mut SETTINGS.lock().unwrap());
}

pub fn save() {
    let text = get().text();
    let _ = std::fs::create_dir_all(folder());
    let _ = std::fs::write(file(), text);
}

pub fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("tvwell")
}

fn file() -> PathBuf {
    folder().join("settings.txt")
}

impl Settings {
    /// Whether bar `index` of `count` shows the button. With all of them hidden (a screen was unplugged) all show it.
    pub fn shows_on(&self, index: usize, count: usize) -> bool {
        !self.hidden.contains(&index) || (0..count).all(|i| self.hidden.contains(&i))
    }

    pub fn knows(&self, id: &str) -> bool {
        self.tvs.iter().any(|t| t.id == id)
    }

    /// Adds the TV, or brings it to the front with what is known of it now.
    pub fn use_tv(&mut self, tv: &Tv) {
        self.tvs.retain(|t| t.id != tv.id);
        self.tvs.insert(0, tv.clone());
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let mut apps = Vec::new();
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            match name.trim() {
                "relief" => s.relief = value.parse().ok().filter(|r| *r <= 2).unwrap_or(s.relief),
                "hotkey" => s.hotkey = value != "0",
                "player" => s.player = value != "0",
                "covers" => s.covers = value == "1",
                "adb" => s.adb = value.to_string(),
                "right" => s.right = list(value),
                "hidden" => s.hidden = list(value),
                "addresses" => s.addresses = list(value),
                "tv" => s.tvs.extend(tv(value)),
                "app" => apps.extend(value.split_once('|').map(|(name, link)| (name.trim().to_string(), link.trim().to_string()))),
                _ => {}
            }
        }
        if !apps.is_empty() {
            s.apps = apps;
        }
        s
    }

    fn text(&self) -> String {
        let mut text = format!(
            "relief={}\nhotkey={}\nplayer={}\ncovers={}\nadb={}\nright={}\nhidden={}\naddresses={}\n",
            self.relief,
            self.hotkey as u8,
            self.player as u8,
            self.covers as u8,
            self.adb,
            join(&self.right),
            join(&self.hidden),
            join(&self.addresses)
        );
        for (name, link) in &self.apps {
            text += &format!("app={name}|{link}\n");
        }
        for tv in &self.tvs {
            text += &format!("tv={}|{}|{}\n", tv.id, tv.address, tv.name);
        }
        text
    }
}

fn tv(text: &str) -> Option<Tv> {
    let mut parts = text.splitn(3, '|');
    let (id, address, name) = (parts.next()?, parts.next()?, parts.next()?);
    Some(Tv { id: id.trim().to_string(), address: address.trim().parse().ok()?, name: name.to_string() })
}

fn list<T: std::str::FromStr>(text: &str) -> Vec<T> {
    text.split(',').filter_map(|v| v.trim().parse().ok()).collect()
}

fn join<T: ToString>(values: &[T]) -> String {
    values.iter().map(T::to_string).collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let tv = |id: &str, name: &str| Tv { id: id.into(), address: Ipv4Addr::new(10, 0, 0, 7), name: name.into() };
        let mut settings = Settings {
            relief: 2,
            hotkey: false,
            player: false,
            covers: true,
            adb: r"C:\sdk\adb.exe".into(),
            right: vec![40, 0],
            hidden: vec![1],
            tvs: vec![tv("aa", "Bedroom"), tv("bb", "Living | room")],
            addresses: vec![Ipv4Addr::new(10, 1, 0, 9)],
            apps: vec![("Plex".into(), "https://example.com/?a=b".into())],
        };
        assert_eq!(Settings::parse(&settings.text()), settings);
        settings.use_tv(&tv("bb", "Den"));
        assert_eq!(settings.tvs, [tv("bb", "Den"), tv("aa", "Bedroom")]);
        assert_eq!(Settings::parse("relief=9\ntv=aa|nowhere|x\njunk"), Settings::default());
    }
}
