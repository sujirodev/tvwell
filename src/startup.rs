//! Starting together with WinRust: a copy of the program in a fixed place and a mod file that runs it at logon.
use std::path::PathBuf;
use std::{env, fs, io};

const MOD: &str = include_str!("../tvwell.txt");

fn mod_file() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("APPDATA")?).join(r"WinRust\mods\tvwell.txt"))
}

/// Where the mod file expects the program.
fn installed() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join(r"tvwell\tvwell.exe"))
}

pub fn is_on() -> bool {
    mod_file().is_some_and(|f| f.is_file())
}

pub fn set(on: bool) -> io::Result<()> {
    let missing = || io::Error::from(io::ErrorKind::NotFound);
    let file = mod_file().ok_or_else(missing)?;
    if !on {
        return fs::remove_file(file);
    }
    let (program, copy) = (env::current_exe()?, installed().ok_or_else(missing)?);
    if !program.as_os_str().eq_ignore_ascii_case(copy.as_os_str()) {
        fs::create_dir_all(copy.parent().unwrap())?;
        fs::copy(program, copy)?;
    }
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, MOD)
}
