//! The button on the WinRust bars, one for each bar, and the hidden window that runs the program.
use crate::bars::{self, Bar};
use crate::menu::{self, Choice};
use crate::tv::{self, Link, key};
use crate::{adb, cast, draw, panel, player, settings, startup, theme};
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

const MAIN: PCWSTR = w!("tvwell");
const VIEW: PCWSTR = w!("tvwell_view");
/// Other widgets that sit on the bar and do not show in its own picture.
const NEIGHBOURS: [PCWSTR; 1] = [w!("mediawell_view")];
// MediaWell sends these two as well: opens or closes the remote, and presses the key in WPARAM
const WM_OPEN: u32 = WM_APP + 2;
const WM_REMOTE: u32 = WM_APP + 3;
const TICK: usize = 1;
const HOTKEY: i32 = 1;
// sizes at 100% scale
const WIDTH: i32 = 48;
const MARGIN: i32 = 6;

/// The words after `--do`.
const REMOTE: [(&str, u32); 6] = [
    ("power", key::POWER),
    ("play", key::PLAY_PAUSE),
    ("mute", key::MUTE),
    ("louder", key::VOLUME_UP),
    ("quieter", key::VOLUME_DOWN),
    ("home", key::HOME),
];

#[derive(Clone)]
struct View {
    hwnd: HWND,
    bar: Bar,
    spans: Vec<(i32, i32)>,
}

#[derive(Clone, Copy)]
struct Drag {
    from: i32,
    right: i32,
    moved: bool,
}

thread_local! {
    static VIEWS: RefCell<Vec<View>> = const { RefCell::new(Vec::new()) };
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
}

pub fn close() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(MAIN, None) {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Sends one of the `REMOTE` keys to the running program. False for an unknown word or when it is not running.
pub fn remote(word: &str) -> bool {
    let Some((_, code)) = REMOTE.iter().find(|r| r.0 == word) else { return false };
    unsafe { FindWindowW(MAIN, None).and_then(|hwnd| PostMessageW(Some(hwnd), WM_REMOTE, WPARAM(*code as usize), LPARAM(0))).is_ok() }
}

/// `open`: shows the remote right away.
pub fn run(open: bool) -> Result<()> {
    unsafe {
        if let Ok(running) = FindWindowW(MAIN, None) {
            if open {
                let _ = AllowSetForegroundWindow(ASFW_ANY); // the remote needs the focus this new process has
                PostMessageW(Some(running), WM_OPEN, WPARAM(0), LPARAM(0))?;
            }
            return Ok(());
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        for (name, proc) in [(MAIN, main_proc as unsafe extern "system" fn(_, _, _, _) -> _), (VIEW, view_proc), (panel::CLASS, panel::proc)] {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: name,
                ..Default::default()
            });
        }
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, MAIN, w!("TVWell"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
        tv::start(hwnd);
        cast::start(hwnd);
        adb::start();
        set_hotkey(hwnd);
        follow_bars();
        place_all();
        SetTimer(Some(hwnd), TICK, 1000, None);
        if open {
            PostMessageW(Some(hwnd), WM_OPEN, WPARAM(0), LPARAM(0))?;
        }
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(focus_moved), 0, 0, WINEVENT_OUTOFCONTEXT);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg); // makes the characters typed in the remote
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

/// Takes or gives back the shortcut, as the settings say. False when another program has it.
fn set_hotkey(hwnd: HWND) -> bool {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY);
        !settings::get().hotkey || RegisterHotKey(Some(hwnd), HOTKEY, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 'R' as u32).is_ok()
    }
}

/// The bar rises above the button when it gets the focus: go back on top at once, not at the next tick.
unsafe extern "system" fn focus_moved(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    place_all();
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            follow_bars();
            place_all();
        }
        tv::WM_CHANGED => {
            panel::refresh();
            for view in VIEWS.with_borrow(Vec::clone) {
                let _ = unsafe { InvalidateRect(Some(view.hwnd), None, false) };
            }
        }
        cast::WM_PLAYING => player::refresh(hwnd),
        WM_OPEN | WM_HOTKEY => toggle(None),
        WM_REMOTE => tv::press(wp.0 as u32),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

unsafe extern "system" fn view_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => paint(hwnd),
            WM_LBUTTONDOWN => {
                DRAG.set(Some(Drag { from: cursor().x, right: index_of(hwnd).map_or(0, right_of), moved: false }));
                SetCapture(hwnd);
            }
            WM_MOUSEMOVE => drag_to(hwnd, cursor().x),
            WM_LBUTTONUP => {
                let drag = DRAG.take();
                let _ = ReleaseCapture();
                match drag {
                    Some(Drag { moved: true, .. }) => keep_place(hwnd),
                    Some(_) => toggle(Some(hwnd)),
                    None => {}
                }
            }
            WM_MOUSEWHEEL => tv::press(if (wp.0 >> 16) as i16 > 0 { key::VOLUME_UP } else { key::VOLUME_DOWN }),
            WM_RBUTTONUP => show_menu(hwnd),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

/// Opens the remote beside this button, or beside the one on the screen where the mouse is. Closes it when it is open.
fn toggle(button: Option<HWND>) {
    if panel::is_open() {
        return panel::close();
    }
    let at = cursor();
    let screen = |area: &RECT| unsafe { MonitorFromRect(area, MONITOR_DEFAULTTONEAREST) };
    let views = VIEWS.with_borrow(Vec::clone);
    let here = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
    let view = views.iter().find(|v| button.map_or_else(|| screen(&v.bar.area) == here, |b| b == v.hwnd)).or(views.first());
    let Some(view) = view else {
        return panel::open(RECT { left: at.x, top: at.y, right: at.x, bottom: at.y }, unsafe { GetDpiForSystem() } as i32, 0x202020);
    };
    let place = window_rect(view.hwnd);
    let shown = unsafe { IsWindowVisible(view.hwnd).as_bool() };
    let back = if shown { beside(&place) } else { 0x202020 };
    panel::open(if shown { place } else { view.bar.area }, view.bar.dpi, back);
}

/// The colour of the bar next to the button.
fn beside(place: &RECT) -> u32 {
    unsafe {
        let screen = GetDC(None);
        let color = GetPixel(screen, place.left - 1, (place.top + place.bottom) / 2);
        ReleaseDC(None, screen);
        if color.0 == u32::MAX { 0x202020 } else { color.0.swap_bytes() >> 8 }
    }
}

fn cursor() -> POINT {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    point
}

fn window_rect(hwnd: HWND) -> RECT {
    let mut area = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut area) };
    area
}

fn index_of(hwnd: HWND) -> Option<usize> {
    VIEWS.with_borrow(|v| v.iter().position(|v| v.hwnd == hwnd))
}

/// Next to the clock and the tray until the user moves it.
fn right_of(index: usize) -> i32 {
    settings::get().right.get(index).copied().unwrap_or(0)
}

fn set_right(index: usize, right: i32) {
    settings::change(|s| {
        if s.right.len() <= index {
            s.right.resize(index + 1, 0);
        }
        s.right[index] = right;
    });
}

fn drag_to(hwnd: HWND, x: i32) {
    let (Some(mut drag), Some(index)) = (DRAG.get(), index_of(hwnd)) else { return };
    let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    drag.moved |= (x - drag.from).abs() > 4 * dpi / 96;
    DRAG.set(Some(drag));
    if drag.moved {
        set_right(index, drag.right + (drag.from - x) * 96 / dpi);
        place_all();
    }
}

/// Saves where the button really is, which may not be where the cursor went.
fn keep_place(hwnd: HWND) {
    let Some(index) = index_of(hwnd) else { return };
    let bar = VIEWS.with_borrow(|v| v[index].bar);
    set_right(index, (bar.area.right - window_rect(hwnd).right) * 96 / bar.dpi);
    settings::save();
}

/// One window for each bar, and the free room of each bar as it is now.
fn follow_bars() {
    let bars = bars::find();
    while VIEWS.with_borrow(Vec::len) > bars.len() {
        if let Some(view) = VIEWS.with_borrow_mut(Vec::pop) {
            let _ = unsafe { DestroyWindow(view.hwnd) };
        }
    }
    let others = neighbours();
    for (index, bar) in bars.into_iter().enumerate() {
        let gap = 8 * bar.dpi / 96; // also keeps the bar's own colour beside the button
        let on_it = others.iter().filter(|o| o.top < bar.area.bottom && o.bottom > bar.area.top);
        let spans = on_it.fold(bars::free_spans(&bar), |spans, o| bars::without(&spans, o.left - bar.area.left - gap, o.right - bar.area.left + gap));
        let known = VIEWS.with_borrow_mut(|v| v.get_mut(index).map(|v| (v.bar, v.spans) = (bar, spans.clone())).is_some());
        if !known && let Some(hwnd) = new_view() {
            VIEWS.with_borrow_mut(|v| v.push(View { hwnd, bar, spans }));
        }
    }
}

fn neighbours() -> Vec<RECT> {
    let mut found = Vec::new();
    for class in NEIGHBOURS {
        let mut last = None;
        while let Ok(hwnd) = unsafe { FindWindowExW(None, last, class, None) } {
            if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                found.push(window_rect(hwnd));
            }
            last = Some(hwnd);
        }
    }
    found
}

fn new_view() -> Option<HWND> {
    let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        CreateWindowExW(ex, VIEW, w!("TVWell"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None).ok()
    }
}

fn place_all() {
    if MENU_OPEN.get() {
        return; // the button would go over its own menu
    }
    let settings = settings::get();
    // a copy: moving a window can bring us back here
    let views = VIEWS.with_borrow(Vec::clone);
    let count = views.len();
    for (index, view) in views.into_iter().enumerate() {
        if !(settings.shows_on(index, count) && place(&view, right_of(index))) {
            let _ = unsafe { ShowWindow(view.hwnd, SW_HIDE) };
        }
    }
}

/// Whether this is a widget of MediaWell or TVWell. One beside the bar's free room, or this very one while it is dragged,
/// does not mean that something covers the bar.
fn is_widget(hwnd: HWND) -> bool {
    let mut name = [0u16; 32];
    let length = unsafe { GetClassNameW(hwnd, &mut name) } as usize;
    ["mediawell_view", "tvwell_view"].contains(&String::from_utf16_lossy(&name[..length]).as_str())
}

/// Puts the window in the free room of its bar. False when there is none or something covers the bar.
fn place(view: &View, right: i32) -> bool {
    let Bar { hwnd: bar, area, dpi } = view.bar;
    let px = |v: i32| v * dpi / 96;
    let wanted = area.right - area.left - px(right);
    let Some((left, width)) = bars::fit(&view.spans, wanted, px(WIDTH), px(WIDTH)) else { return false };
    let x = area.left + left.max(1);
    let beside = POINT { x: x - 1, y: (area.top + area.bottom) / 2 };
    unsafe {
        let there = GetAncestor(WindowFromPoint(beside), GA_ROOT);
        if !IsWindowVisible(bar).as_bool() || there != bar && !is_widget(there) {
            return false;
        }
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(view.hwnd, Some(HWND_TOPMOST), x, area.top, width, area.bottom - area.top, flags);
        let _ = InvalidateRect(Some(view.hwnd), None, false);
    }
    true
}

fn paint(hwnd: HWND) {
    let place = window_rect(hwnd);
    let theme = theme::load();
    let relief = settings::get().relief;
    let connected = tv::state().link == Link::Connected;
    draw::paint(hwnd, |c| {
        unsafe {
            // the bar's own pixels, one column wide, stretched: matches any style and gradient
            let screen = GetDC(None);
            let _ = StretchBlt(c.dc, 0, 0, c.width, c.height, Some(screen), place.left - 1, place.top, 1, c.height, SRCCOPY);
            ReleaseDC(None, screen);
            let _ = GdiFlush();
        }
        let back = u32::from_le_bytes(c.pixels[(c.height / 2 * c.width) as usize]) & 0xffffff;
        c.sink(MARGIN, draw::brightness(back) > 128, theme.square, relief);
        let color = if connected { theme.accent } else { theme.icon };
        c.icon("\u{e7f4}", RECT { left: 0, top: 0, right: c.width, bottom: c.height }, 16, draw::ink(color, back, 100));
    });
}

fn show_menu(hwnd: HWND) {
    let Some(index) = index_of(hwnd).filter(|_| !MENU_OPEN.get()) else { return };
    let settings = settings::get();
    let count = VIEWS.with_borrow(Vec::len);
    let alone = (0..count).filter(|i| settings.shows_on(*i, count)).count() < 2;
    MENU_OPEN.set(true);
    let choice = menu::ask(hwnd, window_rect(hwnd), &settings, alone);
    MENU_OPEN.set(false);
    let tell = |text: &str| {
        unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(text), w!("TVWell"), MB_ICONWARNING) };
    };
    match choice {
        Some(Choice::Relief(relief)) => settings::change(|s| s.relief = relief),
        Some(Choice::ResetPlace) => set_right(index, 0),
        Some(Choice::Hide) => settings::change(|s| s.hidden.push(index)),
        Some(Choice::ShowAll) => settings::change(|s| s.hidden.clear()),
        Some(Choice::Hotkey) => {
            settings::change(|s| s.hotkey = !s.hotkey);
            if let Ok(main) = unsafe { FindWindowW(MAIN, None) } && !set_hotkey(main) {
                tell("Another program already uses Ctrl+Alt+R.");
            }
        }
        Some(Choice::Player) => settings::change(|s| s.player = !s.player),
        Some(Choice::Covers) => {
            settings::change(|s| s.covers = !s.covers);
            if let Ok(main) = unsafe { FindWindowW(MAIN, None) } {
                player::refresh(main);
            }
        }
        Some(Choice::Startup) => {
            if let Err(error) = startup::set(!startup::is_on()) {
                tell(&format!("Could not change starting with WinRust.\n\n{error}"));
            }
        }
        Some(Choice::Quit) => return close(),
        None => {}
    }
    if choice.is_some() {
        settings::save();
    }
    place_all();
}
