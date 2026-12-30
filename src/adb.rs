//! What the TV plays, for the apps that Cast does not announce: read over adb, only when the settings file names the
//! program. Needs a TV with debugging on that already trusts this PC.
use crate::cast::{self, Now, Source, can};
use crate::{player, settings};
use std::io::{BufRead, BufReader};
use std::net::Ipv4Addr;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const PORT: u16 = 5555;
/// Ends each reading, one every 2 seconds. The loop ends on the TV when nobody listens any more.
const END: &str = "=";
const READ: &str = "while dumpsys media_session | grep -E '^ +(package=|state=|metadata:)'; echo =; do sleep 2; done";

pub fn start() {
    std::thread::spawn(|| {
        let job = job();
        loop {
            let mut wait = Duration::from_secs(1);
            if let Some((program, address)) = wanted() {
                if let Some(mut child) = open(&program, address) {
                    if let Ok(job) = job {
                        let _ = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) };
                    }
                    follow(&mut child, || wanted().is_some_and(|w| w == (program.clone(), address)));
                    let _ = child.kill();
                    let _ = child.wait();
                }
                cast::tell(Source::Adb, None);
                wait = Duration::from_secs(15);
            }
            std::thread::sleep(wait);
        }
    });
}

/// Windows ends what is in it together with this program, however that ends.
fn job() -> windows::core::Result<HANDLE> {
    unsafe {
        let job = CreateJobObjectW(None, None)?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32)?;
        Ok(job)
    }
}

fn wanted() -> Option<(String, Ipv4Addr)> {
    let settings = settings::get();
    let tv = settings.tvs.first().filter(|_| settings.player && !settings.adb.is_empty() && player::has_mediawell())?;
    Some((settings.adb, tv.address))
}

fn open(program: &str, address: Ipv4Addr) -> Option<Child> {
    let device = format!("{address}:{PORT}");
    let run = |args: &[&str], out: Stdio| {
        Command::new(program).args(args).stdin(Stdio::null()).stdout(out).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn()
    };
    // may leave adb's own server running, which must not hold our pipe
    run(&["connect", &device], Stdio::null()).ok()?.wait().ok()?;
    run(&["-s", &device, "shell", READ], Stdio::piped()).ok()
}

fn follow(child: &mut Child, go_on: impl Fn() -> bool) {
    let Some(out) = child.stdout.take() else { return };
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
            if sender.send(String::from_utf8_lossy(&line).trim().to_string()).is_err() {
                return;
            }
        }
    });
    let (mut block, mut last) = (Vec::new(), String::new());
    // silence means that the TV is gone
    while let Ok(line) = lines.recv_timeout(Duration::from_secs(12)) {
        if line != END {
            block.push(line);
            continue;
        }
        if !go_on() {
            return;
        }
        cast::tell(Source::Adb, pick(&block, &mut last));
        block.clear();
    }
}

/// The app that plays, or the one in `last`, which did, while it is paused.
fn pick(lines: &[String], last: &mut String) -> Option<Now> {
    let mut sessions: Vec<(&str, Now)> = Vec::new();
    for line in lines {
        if let Some(package) = line.strip_prefix("package=") {
            sessions.push((package, Now::default()));
        }
        let Some((_, now)) = sessions.last_mut() else { continue };
        if let Some(state) = line.strip_prefix("state=PlaybackState {state=") {
            // PLAYING(3) in new versions of Android, 3 in old ones; 6 is buffering
            let state = state.split(',').next().unwrap_or_default();
            now.playing = ["3", "6"].contains(&state) || state.contains("(3)") || state.contains("(6)");
            let paused = state == "2" || state.contains("(2)");
            let actions: u32 = line.split("actions=").nth(1).and_then(|a| a.split(',').next()?.parse().ok()).unwrap_or(0);
            if now.playing || paused {
                now.can = can::PAUSE;
                now.can |= if actions & 32 != 0 { can::NEXT } else { 0 };
                now.can |= if actions & 16 != 0 { can::PREVIOUS } else { 0 };
            }
        } else if let Some((_, about)) = line.split_once("description=") {
            // "title, artist, album": an artist with a comma is more common than a title with one
            let about = about.rsplit_once(", ").map_or(about, |(about, _)| about);
            let (title, artist) = about.split_once(", ").unwrap_or((about, ""));
            let known = |text: &str| if text == "null" { String::new() } else { text.to_string() };
            (now.title, now.artist) = (known(title), known(artist));
        }
    }
    sessions.retain(|(_, now)| now.can != 0 && !now.title.is_empty());
    let place = sessions.iter().position(|(_, now)| now.playing).or_else(|| sessions.iter().position(|(package, _)| package == last))?;
    let (package, now) = sessions.swap_remove(place);
    *last = package.to_string();
    Some(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(package: &str, state: &str, about: &str) -> Vec<String> {
        vec![
            format!("package={package}"),
            format!("state=PlaybackState {{state={state}, position=20860, speed=0.0, actions=241660, custom actions=[], error=null}}"),
            format!("metadata: size=24, description={about}"),
        ]
    }

    #[test]
    fn the_app_that_plays_wins_and_stays_while_paused() {
        let youtube = session("youtube", "PAUSED(2)", "Clip, Someone, null");
        let mut last = String::new();
        let paused = [youtube.clone(), session("spotify", "PAUSED(2)", "Song, One, Two, null")].concat();
        assert_eq!(pick(&paused, &mut last), None); // may be old ones
        let playing = [youtube, session("spotify", "PLAYING(3)", "Song, One, Two, null")].concat();
        let now = pick(&playing, &mut last).unwrap();
        assert_eq!((now.title.as_str(), now.artist.as_str(), now.playing), ("Song", "One, Two", true));
        assert_eq!(now.can, can::PAUSE | can::NEXT | can::PREVIOUS);
        assert!(pick(&paused, &mut last).is_some_and(|n| n.title == "Song" && !n.playing));
    }

    #[test]
    fn sessions_without_a_song_do_not_count() {
        let lines = ["package=netflix", "state=null", "metadata: null", "package=bluetooth", "state=PlaybackState {state=ERROR(7), actions=0}"];
        assert_eq!(pick(&lines.map(String::from), &mut String::new()), None);
        assert_eq!(pick(&session("old", "3", "null, null, null"), &mut String::new()), None);
        assert!(pick(&session("old", "3", "Song, null, null"), &mut String::new()).is_some_and(|n| n.artist.is_empty()));
    }
}
