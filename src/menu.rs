//! The right-click menu of the button on the bar.
use crate::settings::Settings;
use crate::{player, startup};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result};

#[derive(Clone, Copy)]
pub enum Choice {
    Relief(u8),
    ResetPlace,
    Hide,
    ShowAll,
    Hotkey,
    Player,
    Covers,
    Startup,
    Quit,
}

/// Shows the menu beside `area`, the button's place, and waits for a choice. `alone`: it is the only button there is.
pub fn ask(owner: HWND, area: RECT, settings: &Settings, alone: bool) -> Option<Choice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let mut choices = Vec::new();
        let chosen = fill(menu, &mut choices, settings, alone).ok().map(|_| {
            // never over the bar: it may come to the front too
            let around = TPMPARAMS { cbSize: size_of::<TPMPARAMS>() as u32, rcExclude: area };
            let flags = (TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_VERTICAL).0;
            let _ = SetForegroundWindow(owner); // otherwise a click elsewhere does not close the menu
            TrackPopupMenuEx(menu, flags, area.left, area.top, owner, Some(&around)).0 as usize
        });
        let _ = DestroyMenu(menu);
        choices.get(chosen?.checked_sub(1)?).copied()
    }
}

/// The id of each item is its place in `choices` plus one.
fn fill(menu: HMENU, choices: &mut Vec<Choice>, s: &Settings, alone: bool) -> Result<()> {
    let mut item = |menu: HMENU, text: &str, checked: bool, choice: Choice| {
        choices.push(choice);
        let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
        unsafe { AppendMenuW(menu, flags, choices.len(), &HSTRING::from(text)) }
    };
    unsafe {
        let depth = CreatePopupMenu()?;
        AppendMenuW(menu, MF_POPUP, depth.0 as usize, &HSTRING::from("Depth"))?;
        for (relief, name) in ["Flat", "Subtle", "Strong"].into_iter().enumerate() {
            item(depth, name, s.relief as usize == relief, Choice::Relief(relief as u8))?;
        }
        item(menu, "Reset position", false, Choice::ResetPlace)?;
        if !alone {
            item(menu, "Hide on this bar", false, Choice::Hide)?;
        }
        if !s.hidden.is_empty() {
            item(menu, "Show on every bar", false, Choice::ShowAll)?;
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        if player::has_mediawell() {
            item(menu, "Show what the TV plays in Windows", s.player, Choice::Player)?;
            if s.player {
                item(menu, "Get its covers from the internet", s.covers, Choice::Covers)?;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        }
        item(menu, "Open with Ctrl+Alt+R", s.hotkey, Choice::Hotkey)?;
        item(menu, "Start with WinRust", startup::is_on(), Choice::Startup)?;
        item(menu, "Close TVWell", false, Choice::Quit)
    }
}
