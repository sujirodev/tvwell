# TVWell

A Google TV and Android TV remote that sits in the [WinRust](https://github.com/HuhDept/WinRust) taskbar. The sibling of [MediaWell](https://github.com/sujirodev/mediawell).

![The remote, and the code that pairs a TV](docs/remote.png)

It finds the TVs on your network and talks to them the way the Google TV app does, so there is nothing to install on the TV, no account and no developer mode. It does not go online, unless you ask it for covers.

## Features

- One click on the bar (or Ctrl+Alt+R) opens the remote; a click elsewhere closes it.
- Lists the TVs it finds. Pick one, type the code it shows, once, and it is paired.
- Arrows, OK, back, home, power, volume, mute, input, settings, captions, play / pause, rewind and forward. Holding a button works as on a real remote.
- Voice: hold the microphone button and speak.
- Type on the PC to write on the TV.
- Buttons that open apps.
- Shows the volume and the app on the screen, and follows your WinRust style.
- Shows what the TV plays on the bar, [with MediaWell](#with-mediawell).

![The remote in the 14 WinRust styles](docs/styles.png)

## Requirements

- Windows 11 and WinRust with `topbar`
- A TV or box with Google TV or Android TV, on the same network
- 64-bit Windows (x64) for the ready-made program

## Install

1. Download `tvwell.exe` from the [latest release](https://github.com/sujirodev/tvwell/releases/latest).
2. Open it. The program is not signed, so Windows may warn you the first time.
3. Pick your TV and type the code it shows.
4. Right-click the button on the bar and check **Start with WinRust**. This copies the program to `%LOCALAPPDATA%\tvwell` and adds a mod to `%APPDATA%\WinRust\mods`. Uncheck it to remove the mod.

The mod file alone is not enough: it only runs the program, so download the program first.

To update, close TVWell, open the new version, then uncheck and check the option again.

## Usage

On the bar:

| Action | Result |
|---|---|
| Click | Open or close the remote |
| Turn the mouse wheel | Change the TV's volume |
| Drag | Move the button; each bar keeps its own position |
| Right-click | Settings |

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

### With MediaWell

[MediaWell](https://github.com/sujirodev/mediawell) is a now-playing widget for the WinRust taskbar. With both open, what the TV plays shows there, beside the players of the PC:

![A song in Chrome, and one on the TV](docs/players.png)

Its buttons, progress line and mouse wheel control the TV, and a click on the title opens the remote. The media keys of the keyboard control the TV too.

With MediaWell open or installed, TVWell's menu has two more options:

- **Show what the TV plays in Windows**: on from the start.
- **Get its covers from the internet**: off until you check it. YouTube gives no cover.

Each one works without the other.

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

- Tried on one TV so far, a TCL with Android 14. Voice, writing and the app buttons were only tried on a simulated TV. If you use another one, [open an issue](https://github.com/sujirodev/tvwell/issues) and tell how it went.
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
