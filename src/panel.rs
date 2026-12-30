//! The remote: a window that opens from the bar, with the buttons, the list of TVs and the code of a new one.
use crate::draw::{self, Canvas, Font, mix};
use crate::settings::{self, Tv};
use crate::theme::{self, Theme};
use crate::tv::{self, Command, Link, Press, State, key};
use crate::{discover, voice};
use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("tvwell_remote");
// sizes at 100% scale
const WIDTH: i32 = 264;
const HEIGHT: i32 = 500;
const PAD: i32 = 12;
const ROWS: usize = 6;

const HOLD: usize = 1;
/// How long a button is down before it counts as held, and how often one that repeats does.
const HELD_AFTER: u32 = 450;
const REPEAT: u32 = 110;

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Key(u32),
    App(usize),
    Voice,
    /// Opens or closes the list of TVs.
    List,
    Pick(Tv),
    Search,
    Cancel,
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// Shows only when the mouse is over it.
    Bare,
    Button,
    /// A quarter of the ring; the ring itself is drawn once.
    Arrow,
    Round,
}

struct Part {
    area: RECT,
    look: Look,
    icon: &'static str,
    text: String,
    note: String,
    action: Action,
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static LIST: Cell<bool> = const { Cell::new(false) };
    static OVER: RefCell<Option<Action>> = const { RefCell::new(None) };
    static DOWN: RefCell<Option<(Action, bool)>> = const { RefCell::new(None) };
    static TYPED: RefCell<String> = const { RefCell::new(String::new()) };
    static BACK: Cell<u32> = const { Cell::new(0) };
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Remote,
    List,
    Code,
}

fn view(state: &State) -> View {
    match state.link {
        Link::Code { .. } => View::Code,
        _ if LIST.get() || state.tv.is_none() => View::List,
        _ => View::Remote,
    }
}

pub fn is_open() -> bool {
    unsafe { IsWindowVisible(WINDOW.get()).as_bool() }
}

pub fn close() {
    release(false);
    tv::IN_USE.store(false, Ordering::Relaxed);
    if matches!(tv::state().link, Link::Code { .. }) {
        tv::send(Command::Cancel);
    }
    let _ = unsafe { ShowWindow(WINDOW.get(), SW_HIDE) };
}

/// Opens the remote beside `from` (a button on the bar, or a point), over a bar of the colour `back`.
pub fn open(from: RECT, dpi: i32, back: u32) {
    BACK.set(back);
    LIST.set(false);
    TYPED.take();
    OVER.take();
    let hwnd = match window() {
        Some(hwnd) => hwnd,
        None => return,
    };
    let px = |v: i32| v * dpi / 96;
    let (width, height) = (px(WIDTH), px(HEIGHT));
    unsafe {
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let middle = POINT { x: (from.left + from.right) / 2, y: (from.top + from.bottom) / 2 };
        let _ = GetMonitorInfoW(MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST), &mut screen);
        let all = screen.rcMonitor;
        let x = (middle.x - width / 2).clamp(all.left + px(8), (all.right - width - px(8)).max(all.left + px(8)));
        // on the side of the bar where the screen is
        let y = if middle.y < (all.top + all.bottom) / 2 { from.bottom + px(8) } else { from.top - height - px(8) };
        let y = y.clamp(all.top, (all.bottom - height).max(all.top));
        let corners = if theme::load().square { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corners).cast(), size_of_val(&corners) as u32);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    tv::IN_USE.store(true, Ordering::Relaxed);
    let state = tv::state();
    match state.tv {
        Some(_) if state.link != Link::Connected => tv::send(Command::Wake),
        Some(_) => {}
        None => discover::start(),
    }
    refresh();
}

fn window() -> Option<HWND> {
    if WINDOW.get().is_invalid() {
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, CLASS, w!("TVWell"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None).ok()?;
            WINDOW.set(hwnd);
        }
    }
    Some(WINDOW.get())
}

pub fn refresh() {
    let _ = unsafe { InvalidateRect(Some(WINDOW.get()), None, false) };
}

pub unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: (lp.0 >> 16 & 0xffff) as i16 as i32 };
    match msg {
        WM_PAINT => {
            let (over, down) = (OVER.with_borrow(Clone::clone), DOWN.with_borrow(Clone::clone));
            let typed = TYPED.with_borrow(Clone::clone);
            draw::paint(hwnd, |canvas| render(canvas, &tv::state(), &theme::load(), BACK.get(), over.as_ref(), down.map(|d| d.0).as_ref(), &typed));
        }
        WM_ACTIVATE if wp.0 & 0xffff == WA_INACTIVE as usize => close(),
        WM_MOUSEMOVE => {
            let over = hit(hwnd, at);
            if OVER.with_borrow(|o| *o != over) {
                OVER.set(over);
                refresh();
            }
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = unsafe { TrackMouseEvent(&mut track) };
        }
        WM_MOUSELEAVE => {
            OVER.take();
            refresh();
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            if let Some(action) = hit(hwnd, at) {
                unsafe {
                    SetCapture(hwnd);
                    if matches!(action, Action::Key(_)) {
                        SetTimer(Some(hwnd), HOLD, HELD_AFTER, None);
                    }
                }
                match action {
                    Action::Key(code) if repeats(code) => tv::press(code),
                    Action::Voice => voice::start(),
                    _ => {}
                }
                DOWN.set(Some((action, false)));
                refresh();
            }
        }
        WM_TIMER => {
            if let Some((Action::Key(code), held)) = DOWN.with_borrow(Clone::clone) {
                if repeats(code) {
                    tv::press(code);
                    unsafe { SetTimer(Some(hwnd), HOLD, REPEAT, None) };
                } else if !held {
                    tv::send(Command::Key(code, Press::Start));
                    DOWN.set(Some((Action::Key(code), true)));
                    let _ = unsafe { KillTimer(Some(hwnd), HOLD) };
                }
            }
        }
        WM_LBUTTONUP => {
            let same = DOWN.with_borrow(|d| d.as_ref().map(|d| d.0.clone())) == hit(hwnd, at);
            release(same);
        }
        WM_CAPTURECHANGED => release(false),
        WM_MOUSEWHEEL => {
            let up = (wp.0 >> 16) as i16 > 0;
            tv::press(if up { key::VOLUME_UP } else { key::VOLUME_DOWN });
        }
        WM_KEYDOWN => key_down(wp.0 as u16, lp.0 >> 30 & 1 == 1),
        WM_CHAR => typed(wp.0 as u16),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// These act while they are held; the others do something else on the TV when held.
fn repeats(code: u32) -> bool {
    use key::*;
    [UP, DOWN, LEFT, RIGHT, VOLUME_UP, VOLUME_DOWN].contains(&code)
}

/// The mouse button went up, over the same button of the remote or (`act` false) away from it.
fn release(act: bool) {
    let Some((action, held)) = DOWN.take() else { return };
    unsafe {
        let _ = KillTimer(Some(WINDOW.get()), HOLD);
        let _ = ReleaseCapture();
    }
    match action {
        Action::Voice => voice::stop(),
        Action::Key(code) if held => tv::send(Command::Key(code, Press::End)),
        Action::Key(code) if act && !repeats(code) => tv::press(code),
        Action::Key(_) => {}
        _ if !act => {}
        Action::App(index) => {
            if let Some((_, link)) = settings::get().apps.get(index) {
                tv::send(Command::App(link.clone()));
            }
        }
        Action::List => {
            LIST.set(!LIST.get());
            if LIST.get() {
                discover::start();
            }
        }
        Action::Pick(tv) => {
            LIST.set(false);
            TYPED.take();
            tv::send(Command::Choose(tv));
        }
        Action::Search => discover::start(),
        Action::Cancel => tv::send(Command::Cancel),
    }
    refresh();
}

fn key_down(code: u16, again: bool) {
    let view = view(&tv::state());
    let key = VIRTUAL_KEY(code);
    if key == VK_ESCAPE {
        let empty = TYPED.take().is_empty();
        match view {
            View::Code => tv::send(Command::Cancel),
            View::List if tv::state().tv.is_some() => LIST.set(false),
            _ if empty => close(),
            _ => {}
        }
        return refresh();
    }
    if view != View::Remote {
        return;
    }
    let code = match key {
        VK_UP => key::UP,
        VK_DOWN => key::DOWN,
        VK_LEFT => key::LEFT,
        VK_RIGHT => key::RIGHT,
        VK_HOME => key::HOME,
        VK_DELETE => key::DELETE,
        _ => return,
    };
    if !(again && code == key::HOME) {
        tv::press(code);
    }
}

/// A character from the keyboard. Text waits for Enter, so it goes to the TV in one piece.
fn typed(unit: u16) {
    let state = tv::state();
    let view = view(&state);
    thread_local!(static HALF: Cell<u16> = const { Cell::new(0) });
    let character = match unit {
        0xd800..0xdc00 => return HALF.set(unit),
        0xdc00..0xe000 => char::decode_utf16([HALF.take(), unit]).next().and_then(Result::ok),
        _ => char::from_u32(unit as u32),
    };
    match character {
        None => {}
        Some('\u{8}') => {
            if TYPED.with_borrow_mut(String::pop).is_none() && view == View::Remote {
                tv::press(if state.writing { key::DELETE } else { key::BACK });
            }
        }
        Some('\r') if view == View::Remote => {
            let text = TYPED.take();
            match text.is_empty() {
                true if state.writing => tv::press(key::ENTER),
                true => tv::press(key::OK),
                false => tv::send(Command::Text(text)),
            }
        }
        Some(' ') if view == View::Remote && !state.writing && TYPED.with_borrow(String::is_empty) => tv::press(key::PLAY_PAUSE),
        Some(c) if view == View::Code => {
            if c.is_ascii_hexdigit() {
                let code = TYPED.with_borrow_mut(|t| {
                    t.push(c.to_ascii_uppercase());
                    (t.len() == 6).then(|| std::mem::take(t))
                });
                if let Some(code) = code {
                    tv::send(Command::Code(code));
                }
            }
        }
        Some(c) if view == View::Remote && !c.is_control() => TYPED.with_borrow_mut(|t| t.push(c)),
        Some(_) => {}
    }
    refresh();
}

fn hit(hwnd: HWND, at: POINT) -> Option<Action> {
    let mut area = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut area) };
    let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    find(&tv::state(), dpi, at)
}

fn find(state: &State, dpi: i32, at: POINT) -> Option<Action> {
    let view = view(state);
    if view == View::Remote {
        let ring = scale(RING, dpi);
        let (x, y) = (at.x - (ring.left + ring.right) / 2, at.y - (ring.top + ring.bottom) / 2);
        let away = (x as f64).hypot(y as f64) * 96.0 / dpi as f64;
        if away <= (CENTER.right - CENTER.left) as f64 / 2.0 {
            return Some(Action::Key(key::OK));
        }
        if away <= (RING.right - RING.left) as f64 / 2.0 {
            return Some(Action::Key(match (x.abs() > y.abs(), x > 0, y > 0) {
                (true, true, _) => key::RIGHT,
                (true, false, _) => key::LEFT,
                (false, _, true) => key::DOWN,
                (false, _, false) => key::UP,
            }));
        }
    }
    let inside = |a: RECT| (a.left..a.right).contains(&at.x) && (a.top..a.bottom).contains(&at.y);
    layout(state, view).into_iter().find(|p| !matches!(p.look, Look::Arrow | Look::Round) && inside(scale(p.area, dpi))).map(|p| p.action)
}

const fn rect(left: i32, top: i32, width: i32, height: i32) -> RECT {
    RECT { left, top, right: left + width, bottom: top + height }
}

fn scale(area: RECT, dpi: i32) -> RECT {
    let px = |v: i32| v * dpi / 96;
    RECT { left: px(area.left), top: px(area.top), right: px(area.right), bottom: px(area.bottom) }
}

const RING: RECT = rect(46, 62, 172, 172);
const CENTER: RECT = rect(98, 114, 68, 68);

/// The parts of the window, in sizes at 100% scale.
fn layout(state: &State, view: View) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut add = |area: RECT, look: Look, icon: &'static str, text: String, note: String, action: Action| {
        parts.push(Part { area, look, icon, text, note, action });
    };
    let none = String::new;
    match view {
        View::Remote => {
            let name = state.tv.as_ref().map(|t| t.name.clone()).unwrap_or_default();
            add(rect(PAD - 4, 8, 200, 44), Look::Bare, "\u{e70d}", name, status(state), Action::List);
            add(rect(WIDTH - PAD - 40, 10, 40, 40), Look::Button, "\u{e7e8}", none(), none(), Action::Key(key::POWER));
            let (middle, side) = (RING.left + 66, RING.top + 66);
            for (area, icon, code) in [
                (rect(middle, RING.top + 6, 40, 40), "\u{e70e}", key::UP),
                (rect(middle, RING.bottom - 46, 40, 40), "\u{e70d}", key::DOWN),
                (rect(RING.left + 6, side, 40, 40), "\u{e76b}", key::LEFT),
                (rect(RING.right - 46, side, 40, 40), "\u{e76c}", key::RIGHT),
            ] {
                add(area, Look::Arrow, icon, none(), none(), Action::Key(code));
            }
            add(CENTER, Look::Round, "", "OK".into(), none(), Action::Key(key::OK));
            let keys = [
                [("\u{e72b}", key::BACK), ("\u{e80f}", key::HOME), ("\u{e720}", 0), ("\u{e713}", key::SETTINGS)],
                [("\u{e993}", key::VOLUME_DOWN), ("\u{e995}", key::VOLUME_UP), ("\u{e74f}", key::MUTE), ("\u{e8ab}", key::INPUT)],
                [("\u{eb9e}", key::REWIND), ("\u{e768}", key::PLAY_PAUSE), ("\u{eb9d}", key::FORWARD), ("\u{e7f0}", key::CAPTIONS)],
            ];
            for (row, line) in keys.into_iter().enumerate() {
                for (column, (icon, code)) in line.into_iter().enumerate() {
                    let action = if code == 0 { Action::Voice } else { Action::Key(code) };
                    add(cell(column as i32, 246 + 46 * row as i32, 40), Look::Button, icon, none(), none(), action);
                }
            }
            for (index, (name, _)) in settings::get().apps.into_iter().take(4).enumerate() {
                add(cell(index as i32, 388, 34), Look::Button, "", name, none(), Action::App(index));
            }
        }
        View::List => {
            let back = if state.tv.is_some() { Action::List } else { Action::Search };
            if state.tv.is_some() {
                add(rect(PAD - 4, 10, 40, 40), Look::Bare, "\u{e72b}", none(), none(), back);
            }
            let saved = settings::get().tvs;
            let new = state.found.iter().filter(|f| saved.iter().all(|s| s.id != f.id));
            for (row, tv) in saved.iter().chain(new).take(ROWS).enumerate() {
                let here = state.found.iter().any(|f| f.id == tv.id);
                let paired = row < saved.len();
                let note = match (paired, here) {
                    (true, true) => "Paired",
                    (true, false) if state.searching => "Paired, looking for it",
                    (true, false) => "Paired, not found now",
                    (false, _) => "New: pick it to pair",
                };
                let icon = if state.tv.as_ref().is_some_and(|t| t.id == tv.id) { "\u{e73e}" } else { "\u{e7f4}" };
                add(rect(PAD, 62 + 56 * row as i32, WIDTH - 2 * PAD, 50), Look::Button, icon, tv.name.clone(), note.into(), Action::Pick(tv.clone()));
            }
            let text = if state.searching { "Searching..." } else { "Search again" };
            add(rect(PAD, HEIGHT - PAD - 38, WIDTH - 2 * PAD, 38), Look::Button, "", text.into(), none(), Action::Search);
        }
        View::Code => add(rect(PAD, HEIGHT - PAD - 38, WIDTH - 2 * PAD, 38), Look::Button, "", "Cancel".into(), none(), Action::Cancel),
    }
    if let (View::Remote, Link::Forgotten, Some(tv)) = (view, &state.link, &state.tv) {
        // in the place of the text line
        parts.push(Part { area: TEXT, look: Look::Button, icon: "", text: "Pair with this TV".into(), note: none(), action: Action::Pick(tv.clone()) });
    }
    parts
}

const TEXT: RECT = rect(PAD, 434, WIDTH - 2 * PAD, 36);

fn cell(column: i32, top: i32, height: i32) -> RECT {
    rect(PAD + column * 61, top, 57, height)
}

fn status(state: &State) -> String {
    match &state.link {
        Link::Idle => "Not connected".into(),
        Link::Connecting => "Connecting...".into(),
        Link::Code { .. } => String::new(),
        Link::Forgotten => "Not paired with this PC".into(),
        Link::Failed(why) => why.to_string(),
        Link::Connected => {
            let app = match state.app.as_str() {
                "com.google.android.youtube.tv" => "YouTube",
                "com.netflix.ninja" => "Netflix",
                "com.amazon.amazonvideo.livingroom" => "Prime Video",
                "com.disney.disneyplus" => "Disney+",
                "com.spotify.tv.android" => "Spotify",
                _ => "Connected",
            };
            match state.volume {
                Some((_, _, true)) => format!("{app} \u{b7} Muted"),
                Some((level, most, _)) if most > 0 => format!("{app} \u{b7} Volume {level}"),
                _ => app.into(),
            }
        }
    }
}

fn render(c: &mut Canvas, state: &State, theme: &Theme, back: u32, over: Option<&Action>, down: Option<&Action>, typed: &str) {
    let view = view(state);
    let (text, dim, icon) = (draw::ink(theme.text, back, 100), draw::ink(theme.dim, back, 65), draw::ink(theme.icon, back, 100));
    let on_accent = if draw::brightness(theme.accent) > 150 { 0x101010 } else { 0xffffff };
    let face = Some(theme.font.as_str());
    let dpi = c.dpi;
    let px = |v: i32| v * dpi / 96;
    let round = |v: i32| if theme.square { 0 } else { px(v) };
    let shade = |action: &Action, bare: u32| match action {
        a if down == Some(a) => theme.accent,
        a if over == Some(a) => mix(back, text, 20),
        _ => bare,
    };
    c.fill(back);
    if view == View::Remote {
        let ring = scale(RING, dpi);
        c.shape(ring, (ring.right - ring.left) / 2, mix(back, text, 9));
    }
    let title = Font { face, size: 15, weight: 600 };
    match view {
        View::Remote => {}
        View::List => {
            let left = if state.tv.is_some() { 48 } else { PAD + 2 };
            c.text("Choose a TV", scale(rect(left, 10, 200, 40), dpi), title, text, DT_LEFT);
            if state.found.is_empty() && settings::get().tvs.is_empty() && !state.searching {
                let area = scale(rect(PAD, 120, WIDTH - 2 * PAD, 24), dpi);
                c.text("No TV found", area, Font { face, size: 14, weight: 600 }, text, DT_CENTER);
                let area = scale(rect(PAD, 146, WIDTH - 2 * PAD, 20), dpi);
                c.text("Is it on, and on this network?", area, Font { face, size: 12, weight: 400 }, dim, DT_CENTER);
            }
        }
        View::Code => {
            let wrong = state.link == Link::Code { wrong: true };
            let name = state.tv.as_ref().map(|t| t.name.as_str()).unwrap_or_default();
            c.text(name, scale(rect(PAD, 60, WIDTH - 2 * PAD, 28), dpi), title, text, DT_CENTER);
            let note = if wrong { "That was not the code. Try again" } else { "Type the code shown on the TV" };
            c.text(note, scale(rect(PAD, 90, WIDTH - 2 * PAD, 22), dpi), Font { face, size: 13, weight: 400 }, if wrong { text } else { dim }, DT_CENTER);
            for i in 0..6 {
                let area = scale(rect(PAD + 3 + i * 40, 134, 34, 44), dpi);
                let next = i as usize == typed.len();
                c.shape(area, round(6), if next { theme.accent } else { mix(back, text, 12) });
                if next {
                    let inner = RECT { left: area.left + px(2), top: area.top + px(2), right: area.right - px(2), bottom: area.bottom - px(2) };
                    c.shape(inner, round(4), mix(back, text, 6));
                }
                if let Some(letter) = typed.get(i as usize..i as usize + 1) {
                    c.text(letter, area, Font { face, size: 20, weight: 600 }, text, DT_CENTER);
                }
            }
        }
    }
    for part in layout(state, view) {
        let area = scale(part.area, dpi);
        let active = down == Some(&part.action);
        let bare = if part.look == Look::Round { mix(back, text, 17) } else { mix(back, text, 9) };
        let mut color = shade(&part.action, bare);
        if part.action == Action::Key(key::MUTE) && state.volume.is_some_and(|v| v.2) {
            color = theme.accent; // like a lit key while the TV is muted
        }
        let lit = active || color == theme.accent;
        let radius = if part.look == Look::Button { round(8) } else { (area.bottom - area.top) / 2 };
        let shown = match part.look {
            Look::Button | Look::Round => true,
            Look::Arrow => color != bare,
            Look::Bare => false,
        };
        if shown {
            c.shape(area, radius, color);
        }
        let (ink, soft) = if lit && shown { (on_accent, on_accent) } else { (text, dim) };
        let glyph = if lit && shown { on_accent } else { icon };
        if part.text.is_empty() {
            c.icon(part.icon, area, 16, glyph);
        } else if part.look == Look::Bare {
            // the name of the TV and what goes on there
            let row = |top: i32, bottom: i32| RECT { left: area.left + px(6), top: area.top + px(top), right: area.right, bottom: area.top + px(bottom) };
            c.text(&format!("{}  \u{25be}", part.text), row(2, 23), Font { face, size: 15, weight: 600 }, ink, DT_LEFT);
            c.text(&part.note, row(23, 42), Font { face, size: 12, weight: 400 }, soft, DT_LEFT);
        } else if part.note.is_empty() {
            let size = if matches!(part.action, Action::App(_)) { 11 } else { 13 };
            c.text(&part.text, area, Font { face, size, weight: 600 }, ink, DT_CENTER);
        } else {
            c.icon(part.icon, RECT { right: area.left + px(46), ..area }, 18, glyph);
            let row = |top: i32, bottom: i32| RECT { left: area.left + px(46), top: area.top + px(top), right: area.right - px(8), bottom: area.top + px(bottom) };
            c.text(&part.text, row(6, 26), Font { face, size: 14, weight: 600 }, ink, DT_LEFT);
            c.text(&part.note, row(26, 44), Font { face, size: 12, weight: 400 }, soft, DT_LEFT);
        }
    }
    if view == View::Remote && state.link != Link::Forgotten {
        let area = scale(TEXT, dpi);
        if state.writing || !typed.is_empty() {
            c.shape(area, round(8), theme.accent);
        }
        let inner = RECT { left: area.left + px(1), top: area.top + px(1), right: area.right - px(1), bottom: area.bottom - px(1) };
        c.shape(inner, round(7), mix(back, text, 5));
        let words = RECT { left: area.left + px(10), right: area.right - px(10), ..area };
        match typed {
            "" => c.text("Type here to write on the TV", words, Font { face, size: 12, weight: 400 }, dim, DT_LEFT),
            _ => {
                // the end is what matters while typing
                let tail: String = typed.chars().skip(typed.chars().count().saturating_sub(28)).collect();
                c.text(&format!("{tail}|"), words, Font { face, size: 13, weight: 400 }, text, DT_LEFT);
            }
        }
        let hint = if typed.is_empty() { "Arrows, Enter and Backspace work too" } else { "Enter sends, Esc clears" };
        c.text(hint, scale(rect(PAD, 473, WIDTH - 2 * PAD, 18), dpi), Font { face, size: 11, weight: 400 }, dim, DT_CENTER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn tv(name: &str) -> Tv {
        Tv { id: name.into(), address: Ipv4Addr::LOCALHOST, name: name.into() }
    }

    fn connected() -> State {
        State {
            tv: Some(tv("Living room")),
            link: Link::Connected,
            volume: Some((12, 100, false)),
            app: "com.google.android.youtube.tv".into(),
            found: vec![tv("Living room"), tv("Bedroom")],
            ..Default::default()
        }
    }

    #[test]
    fn clicks_reach_the_right_button() {
        for dpi in [96, 144] {
            let at = |x: i32, y: i32| find(&connected(), dpi, POINT { x: x * dpi / 96, y: y * dpi / 96 });
            assert_eq!(at(132, 148), Some(Action::Key(key::OK)));
            assert_eq!(at(132, 75), Some(Action::Key(key::UP)));
            assert_eq!(at(132, 222), Some(Action::Key(key::DOWN)));
            assert_eq!(at(60, 148), Some(Action::Key(key::LEFT)));
            assert_eq!(at(205, 148), Some(Action::Key(key::RIGHT)));
            assert_eq!(at(30, 260), Some(Action::Key(key::BACK)));
            assert_eq!(at(150, 260), Some(Action::Voice));
            assert_eq!(at(30, 400), Some(Action::App(0)));
            assert_eq!(at(230, 30), Some(Action::Key(key::POWER)));
            assert_eq!(at(1, 1), None);
        }
    }

    #[test]
    fn parts_do_not_overlap_or_leave_the_window() {
        let forgotten = State { link: Link::Forgotten, ..connected() };
        for (state, view) in [(&connected(), View::Remote), (&forgotten, View::Remote), (&connected(), View::List), (&connected(), View::Code)] {
            let parts = layout(state, view);
            for (i, a) in parts.iter().enumerate() {
                let r = a.area;
                assert!(r.left >= 0 && r.top >= 0 && r.right <= WIDTH && r.bottom <= HEIGHT, "{:?}", a.action);
                for b in &parts[..i] {
                    let apart = r.left >= b.area.right || b.area.left >= r.right || r.top >= b.area.bottom || b.area.top >= r.bottom;
                    assert!(apart, "{:?} and {:?}", a.action, b.action);
                }
            }
        }
    }

    /// Every view in every WinRust style: `cargo test preview -- --ignored`, then open target\preview.bmp.
    #[test]
    #[ignore = "writes a picture to look at"]
    fn preview() {
        // the styles' backgrounds, in the order of theme::STYLES
        let backs = [
            0x161618u32, 0x080b09, 0x111219, 0x101114, 0xf7f5f0, 0x1a070d, 0xc0c0c0, 0x263e5c, 0x12141a, 0xf3f3f3, 0x202020, 0x1e1e20, 0xfdf0f5, 0x061e22,
        ];
        let views = [(connected(), false, ""), (connected(), true, ""), (State { link: Link::Code { wrong: false }, ..connected() }, false, "4F2")];
        let (dpi, gap) = (120, 10);
        let (width, height) = (WIDTH * dpi / 96, HEIGHT * dpi / 96);
        let columns = 7;
        let tiles: Vec<_> = theme::STYLES.iter().zip(backs).map(|s| (s, &views[0])).chain(views.iter().map(|v| ((&theme::STYLES[10], backs[10]), v))).collect();
        let (across, down) = ((width + gap) * columns, (height + gap) * tiles.len().div_ceil(columns as usize) as i32);
        draw::on_bitmap(None, across, down, dpi, |sheet| {
            for (i, ((style, back), (state, list, typed))) in tiles.into_iter().enumerate() {
                let theme = theme::parse(|name| (name == "style.txt").then(|| style.0.to_string()), false);
                LIST.set(*list);
                let (x, y) = (i as i32 % columns * (width + gap), i as i32 / columns * (height + gap));
                draw::on_bitmap(None, width, height, dpi, |canvas| {
                    render(canvas, state, &theme, back, Some(&Action::Key(key::RIGHT)), Some(&Action::Key(key::HOME)), typed);
                    let _ = unsafe { BitBlt(sheet.dc, x, y, width, height, Some(canvas.dc), 0, 0, SRCCOPY) };
                });
            }
            let _ = unsafe { GdiFlush() };
            let mut file = b"BM".to_vec();
            file.extend((54 + sheet.pixels.len() as u32 * 4).to_le_bytes());
            file.extend([0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
            file.extend(across.to_le_bytes());
            file.extend((-down).to_le_bytes());
            file.extend([1, 0, 32, 0]);
            file.extend([0; 24]);
            file.extend(sheet.pixels.iter().flatten());
            std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), r"\target\preview.bmp"), file).unwrap();
        });
    }
}
