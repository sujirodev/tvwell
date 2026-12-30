//! What the TV plays, on a thread of its own: the TV tells it to anyone who asks over Google Cast, whatever remote
//! started it, and takes commands there too.
use crate::line::{self, Line};
use crate::player;
use crate::settings::{self, Tv};
use crate::tv::{self, key};
use crate::wire::{self, Message};
use std::io;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Data::Json::JsonObject;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::HSTRING;

/// What the app lets others do, as Cast numbers it.
pub mod can {
    pub const PAUSE: u32 = 1;
    pub const SEEK: u32 = 2;
    pub const NEXT: u32 = 64;
    pub const PREVIOUS: u32 = 128;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The address of the cover, empty when the app gives none.
    pub picture: String,
    pub playing: bool,
    /// In seconds; `length` is 0 when unknown.
    pub position: f64,
    pub length: f64,
    pub can: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Command {
    Play,
    Pause,
    Next,
    Previous,
    /// To this second.
    Seek(f64),
}

pub const WM_PLAYING: u32 = WM_APP + 4;
const RECEIVER: &str = "receiver-0";
const CONNECTION: &str = "tp.connection";
const STEP: Duration = Duration::from_millis(100);
const AGAIN: Duration = Duration::from_secs(15);
const CONNECT: &str = r#"{"type":"CONNECT"}"#;
const ASK: &str = r#"{"type":"GET_STATUS","requestId":1}"#;

/// Who told what is playing. Cast knows more, adb sees more apps.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Cast,
    Adb,
}

static NOW: Mutex<[Option<Now>; 2]> = Mutex::new([None, None]);
static COMMANDS: OnceLock<mpsc::Sender<Command>> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);

pub fn now() -> Option<Now> {
    choose(&NOW.lock().unwrap()).map(|(_, now)| now.clone())
}

/// Cast, unless adb has another song and only that one plays. The same song means that adb is a moment behind.
fn choose([cast, adb]: &[Option<Now>; 2]) -> Option<(Source, &Now)> {
    let cast = cast.as_ref().map(|n| (Source::Cast, n));
    let adb = adb.as_ref().map(|n| (Source::Adb, n));
    cast.filter(|(_, c)| c.playing || adb.is_none_or(|(_, a)| !a.playing || a.title == c.title)).or(adb)
}

pub fn send(command: Command) {
    if choose(&NOW.lock().unwrap()).is_some_and(|(source, _)| source == Source::Adb) {
        return match command {
            Command::Play => tv::press(key::PLAY),
            Command::Pause => tv::press(key::PAUSE),
            Command::Next => tv::press(key::NEXT),
            Command::Previous => tv::press(key::PREVIOUS),
            Command::Seek(_) => {}
        };
    }
    if let Some(commands) = COMMANDS.get() {
        let _ = commands.send(command);
    }
}

/// `window` gets WM_PLAYING whenever `now` changes.
pub fn start(window: HWND) {
    WINDOW.store(window.0 as isize, Ordering::Relaxed);
    let (sender, receiver) = mpsc::channel();
    let _ = COMMANDS.set(sender);
    std::thread::spawn(move || {
        loop {
            let mut wait = Duration::from_secs(1);
            if let Some(tv) = wanted() {
                if follow(&tv, &receiver).is_err() {
                    wait = AGAIN;
                }
                tell(Source::Cast, None);
            }
            std::thread::sleep(wait);
            receiver.try_iter().for_each(drop); // pressed while there was nobody to hear it
        }
    });
}

/// The TV in use, when it is paired and the user wants to see what it plays.
fn wanted() -> Option<Tv> {
    let settings = settings::get();
    settings.tvs.into_iter().next().filter(|_| settings.player && player::has_mediawell())
}

pub fn tell(source: Source, now: Option<Now>) {
    let mut known = NOW.lock().unwrap();
    let known = &mut known[source as usize];
    if *known != now {
        *known = now;
        let window = HWND(WINDOW.load(Ordering::Relaxed) as _);
        let _ = unsafe { PostMessageW(Some(window), WM_PLAYING, WPARAM(0), LPARAM(0)) };
    }
}

/// Ok when this TV is not `wanted` any more.
fn follow(tv: &Tv, commands: &Receiver<Command>) -> io::Result<()> {
    let offline = |_| io::Error::from(io::ErrorKind::NotConnected);
    let mut line = Line::open(None, tv.address, line::CAST, Duration::from_secs(4)).map_err(offline)?;
    line.send(&message(RECEIVER, CONNECTION, CONNECT))?;
    line.send(&message(RECEIVER, "receiver", ASK))?;
    let mut watch = Watch::default();
    let (mut heard, mut checked) = (Instant::now(), Instant::now());
    loop {
        while let Some(data) = line.receive()? {
            heard = Instant::now();
            let Ok(news) = JsonObject::Parse(&HSTRING::from(wire::text(&data, 6))) else { continue };
            if text(&news, "type") == "PING" {
                line.send(&message(RECEIVER, "tp.heartbeat", r#"{"type":"PONG"}"#))?;
            } else if watch.hear(&news) {
                line.send(&message(&watch.app, CONNECTION, CONNECT))?;
                line.send(&message(&watch.app, "media", ASK))?;
            }
            tell(Source::Cast, watch.shown().cloned());
        }
        if heard.elapsed() > Duration::from_secs(20) {
            return Err(io::ErrorKind::TimedOut.into()); // it sends a ping every 5 seconds
        }
        if checked.elapsed() > Duration::from_secs(1) {
            if wanted().is_none_or(|t| t.id != tv.id || t.address != tv.address) {
                return Ok(());
            }
            checked = Instant::now();
        }
        if let Ok(command) = commands.recv_timeout(STEP)
            && watch.shown().is_some()
        {
            line.send(&message(&watch.app, "media", &order(command, watch.media)))?;
        }
    }
}

fn message(to: &str, space: &str, json: &str) -> Message {
    let space = format!("urn:x-cast:com.google.cast.{space}");
    Message::new().int(1, 0).text(2, "sender-0").text(3, to).text(4, &space).int(5, 0).text(6, json)
}

fn order(command: Command, media: i64) -> String {
    let (name, more) = match command {
        Command::Play => ("PLAY", String::new()),
        Command::Pause => ("PAUSE", String::new()),
        Command::Next => ("QUEUE_UPDATE", r#","jump":1"#.into()),
        Command::Previous => ("QUEUE_UPDATE", r#","jump":-1"#.into()),
        Command::Seek(to) => ("SEEK", format!(r#","currentTime":{to:.3}"#)),
    };
    format!(r#"{{"type":"{name}","requestId":2,"mediaSessionId":{media}{more}}}"#)
}

/// What the TV has said so far.
#[derive(Default)]
struct Watch {
    /// Where to reach the app, empty without one.
    app: String,
    media: i64,
    now: Option<Now>,
    /// The app has played since it is here. Until then a paused song may be one left behind by an app that is not even
    /// on the screen.
    played: bool,
}

impl Watch {
    fn shown(&self) -> Option<&Now> {
        self.now.as_ref().filter(|n| self.played && !n.title.is_empty())
    }

    /// True when there is another app to connect to.
    fn hear(&mut self, news: &JsonObject) -> bool {
        match text(news, "type").as_str() {
            "RECEIVER_STATUS" => {
                let app = object(news, "status").and_then(|s| first(&s, "applications"));
                let app = app.map(|a| text(&a, "transportId")).unwrap_or_default();
                if app == self.app {
                    return false;
                }
                *self = Self { app, ..Default::default() };
                !self.app.is_empty()
            }
            "MEDIA_STATUS" => {
                self.now = first(news, "status").and_then(|status| self.read(&status));
                self.played |= self.now.as_ref().is_some_and(|n| n.playing);
                false
            }
            _ => false,
        }
    }

    fn read(&mut self, status: &JsonObject) -> Option<Now> {
        let state = text(status, "playerState");
        if state == "IDLE" {
            return None;
        }
        let media = number(status, "mediaSessionId") as i64;
        // the TV may leave out the details that did not change
        let mut now = self.now.take().filter(|_| media == self.media).unwrap_or_default();
        self.media = media;
        if let Some(about) = object(status, "media") {
            now.length = number(&about, "duration").max(0.0);
            if let Some(details) = object(&about, "metadata") {
                now.title = text(&details, "title");
                now.artist = [text(&details, "artist"), text(&details, "subtitle")].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
                now.album = text(&details, "albumName");
                now.picture = first(&details, "images").map(|i| text(&i, "url")).filter(|u| u.starts_with("https://")).unwrap_or_default();
            }
        }
        now.playing = state != "PAUSED";
        now.position = number(status, "currentTime").max(0.0);
        now.can = number(status, "supportedMediaCommands") as u32;
        Some(now)
    }
}

// what is missing, or not what it should be, reads as empty

fn text(from: &JsonObject, name: &str) -> String {
    from.GetNamedString(&HSTRING::from(name)).map(|t| t.to_string_lossy()).unwrap_or_default()
}

fn number(from: &JsonObject, name: &str) -> f64 {
    from.GetNamedNumber(&HSTRING::from(name)).unwrap_or_default()
}

fn object(from: &JsonObject, name: &str) -> Option<JsonObject> {
    from.GetNamedObject(&HSTRING::from(name)).ok()
}

fn first(from: &JsonObject, name: &str) -> Option<JsonObject> {
    from.GetNamedArray(&HSTRING::from(name)).and_then(|a| a.GetObjectAt(0)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hear(watch: &mut Watch, json: &str) -> bool {
        watch.hear(&JsonObject::Parse(&HSTRING::from(json)).unwrap())
    }

    const APP: &str = r#"{"type":"RECEIVER_STATUS","status":{"applications":[{"displayName":"YouTube","transportId":"t1"}]}}"#;
    const PAUSED: &str = r#"{"type":"MEDIA_STATUS","status":[{"mediaSessionId":7,"playerState":"PAUSED","currentTime":12.5,
        "supportedMediaCommands":207,"media":{"duration":60,"metadata":{"title":"Song","artist":"","subtitle":"Band",
        "images":[{"url":"https://example.com/a"}]}}}]}"#;

    #[test]
    fn a_song_shows_once_it_has_played() {
        let mut watch = Watch::default();
        assert!(hear(&mut watch, APP));
        assert!(!hear(&mut watch, APP));
        hear(&mut watch, PAUSED);
        assert_eq!(watch.shown(), None); // may be an old one
        hear(&mut watch, r#"{"type":"MEDIA_STATUS","status":[{"mediaSessionId":7,"playerState":"PLAYING","currentTime":13}]}"#);
        let now = watch.shown().unwrap();
        assert_eq!((now.title.as_str(), now.artist.as_str(), now.length, now.position, now.playing), ("Song", "Band", 60.0, 13.0, true));
        hear(&mut watch, PAUSED);
        assert!(watch.shown().is_some_and(|n| !n.playing && n.picture == "https://example.com/a" && n.can & can::NEXT != 0));
        hear(&mut watch, r#"{"type":"MEDIA_STATUS","status":[]}"#);
        assert_eq!(watch.shown(), None);
    }

    #[test]
    fn another_app_starts_over() {
        let mut watch = Watch::default();
        hear(&mut watch, APP);
        hear(&mut watch, &PAUSED.replace("PAUSED", "PLAYING"));
        assert!(watch.shown().is_some());
        assert!(!hear(&mut watch, r#"{"type":"RECEIVER_STATUS","status":{"volume":{"level":1}}}"#));
        assert_eq!((watch.shown(), watch.app.as_str()), (None, ""));
    }

    #[test]
    fn what_plays_wins() {
        let song = |title: &str, playing| Some(Now { title: title.into(), playing, ..Default::default() });
        let now = |playing| song("Song", playing);
        let source = |cast, adb| choose(&[cast, adb]).map(|(s, _)| s as usize);
        assert_eq!(source(now(true), song("Other", true)), Some(0));
        assert_eq!(source(now(false), song("Other", true)), Some(1));
        assert_eq!(source(now(false), now(true)), Some(0));
        assert_eq!(source(now(false), now(false)), Some(0));
        assert_eq!(source(None, now(false)), Some(1));
        assert_eq!(source(None, None), None);
    }

    #[test]
    fn orders_are_json() {
        for command in [Command::Play, Command::Next, Command::Previous, Command::Seek(1.5)] {
            let json = JsonObject::Parse(&HSTRING::from(order(command, 7))).unwrap();
            assert_eq!(number(&json, "mediaSessionId"), 7.0);
        }
        assert!(order(Command::Seek(1.5), 7).contains(r#""currentTime":1.500"#));
    }
}
