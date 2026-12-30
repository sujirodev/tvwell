# TVWell

A Google TV and Android TV remote that sits in the [WinRust](https://github.com/HuhDept/WinRust) taskbar. The sibling of [MediaWell](https://github.com/sujirodev/mediawell).

It finds the TVs on your network and talks to them the way the Google TV app does, so there is nothing to install on the TV, no account and no developer mode. It does not go online, unless you ask it for covers.

## Features

- One click on the bar (or Ctrl+Alt+R) opens the remote; a click elsewhere closes it.
- Lists the TVs it finds. Pick one, type the code it shows, once, and it is paired.
- Arrows, OK, back, home, power, volume, mute, input, settings, captions, play / pause, rewind and forward. Holding a button works as on a real remote.
- Voice: hold the microphone button and speak.
- Type on the PC to write on the TV.
- Buttons that open apps.
- Shows the volume and the app on the screen, and follows your WinRust style.
- With [MediaWell](https://github.com/sujirodev/mediawell) on the PC, what the TV plays shows there and in the Windows media controls, with working buttons. The media keys control the TV too.

## Requirements

- Windows 11 and WinRust with `topbar`
- A TV or box with Google TV or Android TV, on the same network

## Install

Build it (see Development) and open `tvwell.exe`. Right-click the button on the bar and check **Start with WinRust**: this copies the program to `%LOCALAPPDATA%\tvwell` and adds a mod to `%APPDATA%\WinRust\mods`. Uncheck it to remove the mod.

## Usage

On the bar:

| Action | Result |
|---|---|
| Click | Open or close the remote |
| Turn the mouse wheel | Change the TV's volume |
| Drag | Move the button; each bar keeps its own position |
| Right-click | Settings |

With MediaWell open or installed, the menu has two more options: **Show what the TV plays in Windows** turns the player off and on. **Get its covers from the internet** is off until you check it; YouTube gives no cover.

With the remote open:

| Key | Result |
|---|---|
| Arrows, Enter | Move, OK |
| Backspace | Back, or delete while the TV waits for text |
| Home | Home |
| Space | Play or pause |
| Letters, then Enter | Write on the TV |
| Esc | Clear the text, or close |

Click the TV's name to change to another one.

### Command line

| Option | Result |
|---|---|
| `--quiet` | Start without opening the remote |
| `--do power` | Press a key: `power`, `play`, `mute`, `louder`, `quieter` or `home` |
| `--list` | List the TVs on the network (use `cargo run -- --list`) |
| `--close` | Close the program |

### Settings file

`%LOCALAPPDATA%\tvwell\settings.txt`. Close TVWell before changing it.

- `app=Name|link`, one line per button, up to four. A link the app opens, or `market://launch?id=` and the app's package.
- `adb=C:\path\to\adb.exe`: also sees the apps that the TV does not announce, such as Spotify. For a TV with network debugging on (port 5555) that already trusts this PC. These songs have no cover and no progress.
- `addresses=10.0.0.5,10.0.0.6`: TVs that the search does not reach, such as those behind a VPN.

## Known limits

- The TV must answer on ports 6466 and 6467 (the Android TV Remote Service). Some TVs leave the network when off, and then power only turns them off.
- The player needs port 8009 (Google Cast) and shows only what the TV announces there. YouTube works; Spotify opened on the TV itself was not announced in our tests: see `adb=` above. A song that was already paused when TVWell started shows once it plays.
- On YouTube, previous starts the video over.
- Some apps have their own keyboard on the screen and do not take text.
- Horizontal bars only.

## Development

You need [Rust](https://rustup.rs) with the Visual Studio C++ build tools.

```powershell
cargo build --release              # target\release\tvwell.exe
cargo test
cargo test preview -- --ignored    # draws every style to target\preview.bmp
```

`examples/fake_tv.py` is a TV to test with; it says how to use it.

The private key of the PC is made and kept by Windows and cannot be exported. The TV's certificate is checked against the one it had when it was paired.

## Credits

The protocol was learned from [androidtvremote2](https://github.com/tronikos/androidtvremote2). The text and accent colors of each style are WinRust's.

TVWell is an independent project, not affiliated with WinRust or Google.

## License

[MIT](LICENSE)
