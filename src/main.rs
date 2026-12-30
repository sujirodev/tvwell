#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod adb;
mod bars;
mod cast;
mod discover;
mod draw;
mod identity;
mod line;
mod menu;
mod panel;
mod player;
mod settings;
mod startup;
mod theme;
mod tv;
mod voice;
mod widget;
mod wire;

fn main() -> windows::core::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().any(|a| a == name);
    if has("--close") {
        widget::close();
        return Ok(());
    }
    if has("--list") {
        discover::start();
        while tv::state().searching {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for tv in tv::state().found {
            println!("{}  {}  {}", tv.address, tv.name, &tv.id[..16]);
        }
        return Ok(());
    }
    if let Some(word) = args.iter().position(|a| a == "--do").and_then(|i| args.get(i + 1)) {
        std::process::exit(!widget::remote(word) as i32);
    }
    widget::run(!has("--quiet"))
}
