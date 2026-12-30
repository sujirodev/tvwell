//! Shows what the TV plays in the Windows media controls, as if this program played it, and hands the buttons to the TV.
use crate::cast::{self, Command, Now, can};
use crate::settings;
use std::cell::RefCell;
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::*;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
use windows::core::{HSTRING, Result, factory, w};

/// Whether MediaWell is on this PC, open or installed. Without it the player stays off and out of the menu.
pub fn has_mediawell() -> bool {
    let installed = std::env::var_os("LOCALAPPDATA").map(|f| std::path::PathBuf::from(f).join(r"mediawell\mediawell.exe"));
    let open = unsafe { FindWindowW(w!("mediawell"), None) }.is_ok();
    open || installed.is_some_and(|f| f.is_file())
}

struct Player {
    controls: SystemMediaTransportControls,
    /// Title, artist, album, cover and TV on show.
    details: Option<[String; 5]>,
}

thread_local! {
    static PLAYER: RefCell<Option<Player>> = const { RefCell::new(None) };
}

/// Shows `cast::now()`. `window` is the program's own, on this thread.
pub fn refresh(window: HWND) {
    PLAYER.with_borrow_mut(|player| {
        let now = cast::now();
        if player.is_none() && now.is_some() {
            *player = create(window).ok();
        }
        if let Some(player) = player {
            let _ = show(player, now);
        }
    });
}

fn create(window: HWND) -> Result<Player> {
    let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
    let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(window)? };
    controls.ButtonPressed(&TypedEventHandler::new(|_, args: windows::core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
        match args.ok()?.Button()? {
            SystemMediaTransportControlsButton::Play => cast::send(Command::Play),
            SystemMediaTransportControlsButton::Pause => cast::send(Command::Pause),
            SystemMediaTransportControlsButton::Next => cast::send(Command::Next),
            SystemMediaTransportControlsButton::Previous => cast::send(Command::Previous),
            _ => {}
        }
        Ok(())
    }))?;
    controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(|_, args: windows::core::Ref<PlaybackPositionChangeRequestedEventArgs>| {
        cast::send(Command::Seek(args.ok()?.RequestedPlaybackPosition()?.ticks() as f64 / 1e7));
        Ok(())
    }))?;
    Ok(Player { controls, details: None })
}

fn show(player: &mut Player, now: Option<Now>) -> Result<()> {
    let controls = &player.controls;
    let display = controls.DisplayUpdater()?;
    let Some(now) = now else {
        player.details = None;
        controls.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
        display.ClearAll()?;
        display.Update()?;
        return controls.SetIsEnabled(false);
    };
    controls.SetIsEnabled(true)?;
    controls.SetIsPlayEnabled(true)?;
    controls.SetIsPauseEnabled(now.can & can::PAUSE != 0)?;
    controls.SetIsNextEnabled(now.can & can::NEXT != 0)?;
    controls.SetIsPreviousEnabled(now.can & can::PREVIOUS != 0)?;
    let settings = settings::get();
    let tv = settings.tvs.first().map(|t| t.name.clone()).unwrap_or_default();
    let picture = if settings.covers { now.picture } else { String::new() };
    let details = [now.title, now.artist, now.album, picture, tv];
    if player.details.as_ref() != Some(&details) {
        display.ClearAll()?;
        display.SetType(MediaPlaybackType::Music)?;
        let music = display.MusicProperties()?;
        music.SetTitle(&HSTRING::from(&details[0]))?;
        music.SetArtist(&HSTRING::from(&details[1]))?;
        music.SetAlbumTitle(&HSTRING::from(&details[2]))?;
        music.SetAlbumArtist(&HSTRING::from(&details[4]))?; // MediaWell reads the TV's name here
        if !details[3].is_empty() {
            let from = Uri::CreateUri(&HSTRING::from(&details[3]))?;
            display.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&from)?)?;
        }
        display.Update()?;
        player.details = Some(details);
    }
    controls.SetPlaybackStatus(if now.playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })?;
    let time = |seconds: f64| TimeSpan::from_ticks((seconds * 1e7) as i64);
    let line = SystemMediaTransportControlsTimelineProperties::new()?;
    line.SetEndTime(time(now.length))?;
    // without a range to move in, Windows tells the others that they cannot seek
    line.SetMaxSeekTime(time(if now.can & can::SEEK != 0 { now.length } else { 0.0 }))?;
    line.SetPosition(time(now.position.min(now.length)))?;
    controls.UpdateTimelineProperties(&line)
}
