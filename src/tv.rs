//! The conversation with the TV, on a thread of its own: pairing, keys, text, apps and voice.
use crate::line::{self, Line, Trouble};
use crate::settings::{self, Tv};
use crate::wire::{self, Message};
use crate::{discover, identity};
use schannel::cert_context::CertContext;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub mod key {
    pub const HOME: u32 = 3;
    pub const BACK: u32 = 4;
    pub const UP: u32 = 19;
    pub const DOWN: u32 = 20;
    pub const LEFT: u32 = 21;
    pub const RIGHT: u32 = 22;
    pub const OK: u32 = 23;
    pub const VOLUME_UP: u32 = 24;
    pub const VOLUME_DOWN: u32 = 25;
    pub const POWER: u32 = 26;
    pub const ENTER: u32 = 66;
    pub const DELETE: u32 = 67;
    pub const SEARCH: u32 = 84;
    pub const PLAY_PAUSE: u32 = 85;
    pub const NEXT: u32 = 87;
    pub const PREVIOUS: u32 = 88;
    pub const REWIND: u32 = 89;
    pub const FORWARD: u32 = 90;
    pub const PLAY: u32 = 126;
    pub const PAUSE: u32 = 127;
    pub const MUTE: u32 = 164;
    pub const CAPTIONS: u32 = 175;
    pub const SETTINGS: u32 = 176;
    pub const INPUT: u32 = 178;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Start = 1,
    End = 2,
    Short = 3,
}

#[derive(Debug)]
pub enum Command {
    /// Connects to this TV, pairing first when it is new.
    Choose(Tv),
    /// Connects to the TV in use.
    Wake,
    Key(u32, Press),
    Text(String),
    App(String),
    /// The microphone: start, sound (16 bits, one channel, 8000 Hz) and end.
    Listen,
    Sound(Vec<u8>),
    Heard,
    /// The code the TV shows while pairing.
    Code(String),
    Cancel,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    Idle,
    Connecting,
    Connected,
    /// The TV shows a code; `wrong` after one that was not it.
    Code { wrong: bool },
    /// The TV no longer knows this PC.
    Forgotten,
    Failed(&'static str),
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// The TVs seen on the network, paired or not.
    pub found: Vec<Tv>,
    pub searching: bool,
    /// The one in use.
    pub tv: Option<Tv>,
    pub link: Link,
    /// Level, highest level and whether it is muted.
    pub volume: Option<(u64, u64, bool)>,
    /// The package of the app on the screen.
    pub app: String,
    /// The TV waits for text.
    pub writing: bool,
}

pub const WM_CHANGED: u32 = WM_APP + 1;
/// How long the connection stays after the last command.
const STAY: Duration = Duration::from_secs(120);
const STEP: Duration = Duration::from_millis(20);
const CONNECT: Duration = Duration::from_secs(4);
/// The TV closes the connection for smaller and for much larger pieces of sound.
const SOUND: usize = 8192;

static STATE: Mutex<Option<State>> = Mutex::new(None);
static COMMANDS: OnceLock<Sender<Command>> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Set while the remote is on the screen: the connection stays.
pub static IN_USE: AtomicBool = AtomicBool::new(false);

pub fn state() -> State {
    STATE.lock().unwrap().clone().unwrap_or_default()
}

/// Changes the state and tells the windows.
pub fn update(change: impl FnOnce(&mut State)) {
    change(STATE.lock().unwrap().get_or_insert_default());
    let window = HWND(WINDOW.load(Ordering::Relaxed) as _);
    let _ = unsafe { PostMessageW(Some(window), WM_CHANGED, WPARAM(0), LPARAM(0)) };
}

pub fn send(command: Command) {
    if let Some(commands) = COMMANDS.get() {
        let _ = commands.send(command);
    }
}

pub fn press(code: u32) {
    send(Command::Key(code, Press::Short));
}

/// `window` gets WM_CHANGED whenever the state does.
pub fn start(window: HWND) {
    WINDOW.store(window.0 as isize, Ordering::Relaxed);
    update(|s| s.tv = settings::get().tvs.first().cloned());
    let (sender, receiver) = mpsc::channel();
    let _ = COMMANDS.set(sender);
    std::thread::spawn(move || {
        let mut next = None;
        while let Some(command) = next.take().or_else(|| receiver.recv().ok()) {
            next = serve(command, &receiver);
        }
    });
}

/// Does what one command asks, with the connection it needs. Returns the one that ended it, when that is for another TV.
fn serve(command: Command, commands: &Receiver<Command>) -> Option<Command> {
    let (tv, first) = match command {
        Command::Choose(tv) => (tv, None),
        Command::Code(_) | Command::Cancel => return None,
        command => (state().tv?, Some(command)),
    };
    let Ok(me) = identity::load() else {
        update(|s| s.link = Link::Failed("Windows could not create this PC's key"));
        return None;
    };
    update(|s| *s = State { found: std::mem::take(&mut s.found), searching: s.searching, tv: Some(tv.clone()), link: Link::Connecting, ..Default::default() });
    let chosen = first.is_none();
    let mut done = if settings::get().knows(&tv.id) { session(&me, &tv, first, commands) } else { Err(Link::Forgotten) };
    // only a TV picked from the list starts a pairing: a key would put a code on its screen out of nowhere
    if chosen && matches!(done, Err(Link::Forgotten)) {
        done = match pair(&me, &tv, commands) {
            Ok(None) => session(&me, &tv, None, commands),
            other => other,
        };
    }
    match done {
        Ok(next) => {
            update(|s| s.link = Link::Idle);
            next
        }
        Err(link) => {
            if link == Link::Failed(OFFLINE) {
                discover::start(); // it may have another address now
            }
            update(|s| s.link = link);
            pending(commands)
        }
    }
}

/// Forgets the keys pressed while there was no connection, or each would wait for one again.
fn pending(commands: &Receiver<Command>) -> Option<Command> {
    commands.try_iter().filter(|c| matches!(c, Command::Choose(_))).last()
}

const OFFLINE: &str = "The TV does not answer";
const LOST: &str = "The connection was lost";

/// Ok(None) once paired, or the command that interrupted it.
fn pair(me: &CertContext, tv: &Tv, commands: &Receiver<Command>) -> Result<Option<Command>, Link> {
    const CLOSED: Link = Link::Failed("The TV ended the pairing");
    let mut line = Line::open(Some(me), tv.address, line::PAIRING, CONNECT).map_err(|_| Link::Failed(OFFLINE))?;
    if line.fingerprint() != tv.id {
        return Err(Link::Failed(OFFLINE));
    }
    let message = || Message::new().int(1, 2).int(2, 200);
    let hexadecimal = || Message::new().int(1, 3).int(2, 6);
    line.send(&message().with(10, Message::new().text(1, "atvremote").text(2, "TVWell"))).map_err(|_| CLOSED)?;
    let limit = Instant::now() + Duration::from_secs(180);
    loop {
        while let Some(answer) = line.receive().map_err(|_| CLOSED)? {
            if wire::int(&answer, 2) != 200 {
                return Err(CLOSED);
            }
            let has = |field| wire::sub(&answer, field).is_some();
            if has(11) {
                line.send(&message().with(20, Message::new().with(1, hexadecimal()).int(3, 1))).map_err(|_| CLOSED)?;
            } else if has(20) {
                line.send(&message().with(30, Message::new().with(1, hexadecimal()).int(2, 1))).map_err(|_| CLOSED)?;
            } else if has(31) {
                update(|s| s.link = Link::Code { wrong: false });
            } else if has(41) {
                settings::change(|s| s.use_tv(tv));
                settings::save();
                return Ok(None);
            }
        }
        match commands.recv_timeout(STEP) {
            Ok(Command::Code(code)) => match line.peer().ok().and_then(|server| identity::secret(me, &server, &code)) {
                Some(secret) => line.send(&message().with(40, Message::new().bytes(1, &secret))).map_err(|_| CLOSED)?,
                None => update(|s| s.link = Link::Code { wrong: true }),
            },
            Ok(Command::Cancel) => return Err(Link::Idle),
            Ok(command @ Command::Choose(_)) => return Ok(Some(command)),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) if Instant::now() < limit => {}
            Err(_) => return Err(CLOSED),
        }
    }
}

/// Sound on its way to the TV.
#[derive(Default)]
struct Voice {
    session: Option<u64>,
    /// What was said before the TV was ready to listen.
    early: Vec<Vec<u8>>,
    over: bool,
}

/// What the TV can do and this program uses.
const FEATURES: u64 = 1 | 2 | 4 | 8 | 32 | 64 | 512; // ping, keys, text, voice, power, volume, apps

/// Ok with the command that ended it, None after a while without any.
fn session(me: &CertContext, tv: &Tv, first: Option<Command>, commands: &Receiver<Command>) -> Result<Option<Command>, Link> {
    let mut line = Line::open(Some(me), tv.address, line::REMOTE, CONNECT).map_err(|trouble| match trouble {
        Trouble::Offline => Link::Failed(OFFLINE),
        Trouble::Refused => Link::Forgotten,
    })?;
    if line.fingerprint() != tv.id {
        return Err(Link::Failed(OFFLINE)); // another device has its address now
    }
    let lost = |_: io::Error| Link::Failed(LOST);
    let opened = Instant::now();
    let (mut ready, mut heard, mut used) = (false, Instant::now(), Instant::now());
    let mut features = FEATURES;
    let (mut screen, mut place) = (0, 0); // the counters that say which text field is meant
    let mut voice: Option<Voice> = None;
    let mut waiting = first;
    let mut greeted = false;
    loop {
        // some TVs only turn a stranger away after the handshake
        while let Some(message) = line.receive().map_err(|e| if greeted { lost(e) } else { Link::Forgotten })? {
            (greeted, heard) = (true, Instant::now());
            if let Some(about) = wire::sub(&message, 1) {
                features = FEATURES & wire::int(about, 1);
                name_after(tv, wire::sub(about, 2).unwrap_or_default());
                let this = Message::new().int(3, 1).text(4, "1").text(5, "atvremote").text(6, "1.0.0");
                line.send(&Message::new().with(1, Message::new().int(1, features).with(2, this))).map_err(lost)?;
            } else if wire::sub(&message, 2).is_some() {
                line.send(&Message::new().with(2, Message::new().int(1, features))).map_err(lost)?;
            } else if let Some(ping) = wire::sub(&message, 8) {
                line.send(&Message::new().with(9, Message::new().int(1, wire::int(ping, 1)))).map_err(lost)?;
            } else if let Some(field) = wire::sub(&message, 20) {
                let app = wire::sub(field, 1).unwrap_or_default();
                screen = wire::int(app, 1);
                place = wire::sub(field, 2).map_or(0, |f| wire::int(f, 1));
                let name = wire::text(app, 12);
                update(|s| {
                    s.writing &= s.app == name;
                    s.app = name;
                });
            } else if let Some(edit) = wire::sub(&message, 21) {
                if screen == 0 {
                    screen = wire::int(edit, 1);
                }
                if place == 0 {
                    place = wire::int(edit, 2);
                }
            } else if let Some(show) = wire::sub(&message, 22) {
                if let Some(field) = wire::sub(show, 2) {
                    place = wire::int(field, 1);
                }
                update(|s| s.writing = true);
            } else if let Some(begin) = wire::sub(&message, 30) {
                if let Some(talk) = &mut voice {
                    let id = wire::int(begin, 1);
                    talk.session = Some(id);
                    line.send(&Message::new().with(30, Message::new().int(1, id))).map_err(lost)?;
                    for sound in talk.early.drain(..) {
                        line.send(&piece(id, sound)).map_err(lost)?;
                    }
                    if talk.over {
                        line.send(&Message::new().with(32, Message::new().int(1, id))).map_err(lost)?;
                        voice = None;
                    }
                }
            } else if wire::sub(&message, 40).is_some() && !ready {
                ready = true;
                settings::change(|s| s.use_tv(&s.tvs.iter().find(|t| t.id == tv.id).unwrap_or(tv).clone()));
                settings::save();
                update(|s| s.link = Link::Connected);
            } else if let Some(volume) = wire::sub(&message, 50) {
                let volume = (wire::int(volume, 7), wire::int(volume, 6), wire::int(volume, 8) != 0);
                update(|s| s.volume = Some(volume));
            }
        }
        if heard.elapsed() > Duration::from_secs(16) || !ready && opened.elapsed() > Duration::from_secs(8) {
            return Err(Link::Failed(LOST)); // it sends a ping every 5 seconds
        }
        if !ready {
            std::thread::sleep(STEP);
            continue;
        }
        let command = match waiting.take().map_or_else(|| commands.recv_timeout(STEP), Ok) {
            Ok(command) => command,
            Err(_) if used.elapsed() > STAY && !IN_USE.load(Ordering::Relaxed) => return Ok(None),
            Err(_) => continue,
        };
        used = Instant::now();
        let message = match command {
            Command::Choose(other) if other.id == tv.id => continue,
            Command::Choose(_) => return Ok(Some(command)),
            Command::Key(code, press) => Message::new().with(10, Message::new().int(1, code as u64).int(2, press as u64)),
            Command::Text(text) => {
                let end = text.encode_utf16().count() as u64;
                let edit = Message::new().int(1, 1).with(2, Message::new().int(1, end).int(2, end).text(3, &text));
                Message::new().with(21, Message::new().int(1, screen).int(2, place).with(3, edit))
            }
            Command::App(link) => Message::new().with(90, Message::new().text(1, &link)),
            Command::Listen => {
                voice = Some(Voice::default());
                Message::new().with(10, Message::new().int(1, key::SEARCH as u64).int(2, Press::Short as u64))
            }
            Command::Sound(sound) => match &mut voice {
                Some(Voice { session: Some(id), .. }) => piece(*id, sound),
                Some(talk) => {
                    talk.early.push(sound);
                    continue;
                }
                None => continue,
            },
            Command::Heard => match &mut voice {
                Some(Voice { session: Some(id), .. }) => {
                    let end = Message::new().with(32, Message::new().int(1, *id));
                    voice = None;
                    end
                }
                Some(talk) => {
                    talk.over = true;
                    continue;
                }
                None => continue,
            },
            Command::Wake | Command::Code(_) | Command::Cancel => continue,
        };
        line.send(&message).map_err(lost)?;
    }
}

fn piece(session: u64, mut sound: Vec<u8>) -> Message {
    sound.resize(sound.len().max(SOUND), 0);
    Message::new().with(31, Message::new().int(1, session).bytes(2, &sound))
}

/// A TV found by its address alone has no name until it says its model.
fn name_after(tv: &Tv, device: &[u8]) {
    let model = wire::text(device, 1);
    if tv.name != tv.address.to_string() || model.is_empty() {
        return;
    }
    settings::change(|s| s.tvs.iter_mut().filter(|t| t.id == tv.id).for_each(|t| t.name = model.clone()));
    update(|s| s.tv.iter_mut().chain(&mut s.found).filter(|t| t.id == tv.id).for_each(|t| t.name = model.clone()));
}
