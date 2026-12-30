//! The microphone, while the button is held.
use crate::tv::{self, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

static HELD: AtomicBool = AtomicBool::new(false);
/// Half a second, as the TV wants it.
const PIECE: usize = 8192;
const HEADER: u32 = size_of::<WAVEHDR>() as u32;

pub fn start() {
    if !HELD.swap(true, Ordering::Relaxed) {
        std::thread::spawn(|| {
            if unsafe { listen() }.is_none() {
                tv::press(tv::key::SEARCH); // without a microphone the button is the TV's search
            }
        });
    }
}

pub fn stop() {
    HELD.store(false, Ordering::Relaxed);
}

unsafe fn listen() -> Option<()> {
    unsafe {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: 8000,
            nAvgBytesPerSec: 16000,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let event = CreateEventW(None, false, false, None).ok()?;
        let mut device = HWAVEIN::default();
        if waveInOpen(Some(&mut device), WAVE_MAPPER, &format, Some(event.0 as usize), None, CALLBACK_EVENT) != 0 {
            let _ = CloseHandle(event);
            return None;
        }
        let mut sound = vec![[0u8; PIECE]; 4];
        let mut headers: Vec<WAVEHDR> =
            sound.iter_mut().map(|s| WAVEHDR { lpData: windows::core::PSTR(s.as_mut_ptr()), dwBufferLength: PIECE as u32, ..Default::default() }).collect();
        for header in &mut headers {
            waveInPrepareHeader(device, header, HEADER);
            waveInAddBuffer(device, header, HEADER);
        }
        tv::send(Command::Listen);
        waveInStart(device);
        let mut next = 0;
        // the driver writes to the headers, so each read must reach the memory
        let done = |header: &WAVEHDR| std::ptr::read_volatile(&raw const header.dwFlags) & WHDR_DONE != 0;
        let mut pass = |headers: &mut [WAVEHDR], again: bool| {
            while done(&headers[next]) {
                let header = &mut headers[next];
                let length = header.dwBytesRecorded as usize;
                if length > 0 {
                    tv::send(Command::Sound(std::slice::from_raw_parts(header.lpData.0, length).to_vec()));
                }
                header.dwFlags &= !WHDR_DONE;
                if again {
                    waveInAddBuffer(device, header, HEADER);
                }
                next = (next + 1) % headers.len();
            }
        };
        while HELD.load(Ordering::Relaxed) {
            WaitForSingleObject(event, 50);
            pass(&mut headers, true);
        }
        waveInReset(device); // gives back what is half full
        pass(&mut headers, false);
        for header in &mut headers {
            waveInUnprepareHeader(device, header, HEADER);
        }
        waveInClose(device);
        let _ = CloseHandle(event);
        tv::send(Command::Heard);
        Some(())
    }
}
