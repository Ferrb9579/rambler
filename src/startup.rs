//! Starting Rambler with the computer, and keeping it to one running copy.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Whether this copy of Rambler starts when the user signs in.
pub(crate) fn starts_with_computer() -> bool {
    executable().is_ok_and(|executable| entry::is_enabled(&executable))
}

pub(crate) fn set_starts_with_computer(enabled: bool) -> Result<()> {
    if enabled {
        entry::enable(&executable()?)
    } else {
        entry::disable()
    }
}

fn executable() -> Result<PathBuf> {
    std::env::current_exe().context("could not find the Rambler program")
}

/// The per-user list of programs that Windows starts after sign-in.
#[cfg(windows)]
mod entry {
    use super::*;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
        RegGetValueW, RegSetKeyValueW,
    };
    use windows_sys::core::{PCWSTR, w};

    const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    /// Where Task Manager and Windows Settings note programs turned off there.
    const APPROVED: PCWSTR =
        w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
    const NAME: PCWSTR = w!("Rambler");

    pub(super) fn is_enabled(executable: &Path) -> bool {
        let mut value = [0u16; 1024];
        let mut size = size_of_val(&value) as u32;
        // SAFETY: `size` is the size of `value` in bytes, and both outlive the call.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        // The size includes the terminating zero.
        let length = (size as usize / 2).saturating_sub(1);
        result == ERROR_SUCCESS
            && value.get(..length) == Some(&command(executable)[..])
            && !turned_off_in_windows()
    }

    fn turned_off_in_windows() -> bool {
        let mut value = [0u8; 12];
        let mut size = value.len() as u32;
        // SAFETY: `size` is the size of `value` in bytes, and both outlive the call.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                APPROVED,
                NAME,
                RRF_RT_REG_BINARY,
                std::ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        result == ERROR_SUCCESS && value[0] & 1 == 1
    }

    pub(super) fn enable(executable: &Path) -> Result<()> {
        let mut value = command(executable);
        value.push(0);
        // SAFETY: `value` ends with a zero, and its size in bytes is passed along.
        let result = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ,
                value.as_ptr().cast(),
                size_of_val(&value[..]) as u32,
            )
        };
        check(result)?;
        delete(APPROVED)
    }

    pub(super) fn disable() -> Result<()> {
        delete(RUN)
    }

    fn delete(key: PCWSTR) -> Result<()> {
        // SAFETY: both names are constants that end with a zero.
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, NAME) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            result => check(result),
        }
    }

    fn check(result: u32) -> Result<()> {
        if result == ERROR_SUCCESS {
            return Ok(());
        }
        Err(std::io::Error::from_raw_os_error(result as i32))
            .context("could not change the Windows startup list")
    }

    fn command(executable: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        let quote = u16::from(b'"');
        std::iter::once(quote)
            .chain(executable.as_os_str().encode_wide())
            .chain([quote])
            .collect()
    }
}

/// A small file that the desktop reads after sign-in.
#[cfg(not(windows))]
mod entry {
    use super::*;

    pub(super) fn is_enabled(executable: &Path) -> bool {
        path()
            .and_then(|path| Ok(std::fs::read_to_string(path)?))
            .is_ok_and(|found| found == contents(executable))
    }

    pub(super) fn enable(executable: &Path) -> Result<()> {
        let path = path()?;
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)
                .with_context(|| format!("could not create {}", directory.display()))?;
        }
        std::fs::write(&path, contents(executable))
            .with_context(|| format!("could not write {}", path.display()))
    }

    pub(super) fn disable() -> Result<()> {
        let path = path()?;
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(error).with_context(|| format!("could not remove {}", path.display()))
            }
            _ => Ok(()),
        }
    }

    fn directory(variable: &str) -> Option<PathBuf> {
        std::env::var_os(variable)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    }

    #[cfg(target_os = "macos")]
    fn path() -> Result<PathBuf> {
        let home = directory("HOME").context("could not find the home directory")?;
        Ok(home.join("Library/LaunchAgents/io.github.ferrb9579.rambler.plist"))
    }

    #[cfg(target_os = "macos")]
    fn contents(executable: &Path) -> String {
        let executable = executable
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>io.github.ferrb9579.rambler</string>
    <key>ProgramArguments</key>
    <array>
        <string>{executable}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
        )
    }

    #[cfg(not(target_os = "macos"))]
    fn path() -> Result<PathBuf> {
        let config = directory("XDG_CONFIG_HOME")
            .or_else(|| Some(directory("HOME")?.join(".config")))
            .context("could not find the configuration directory")?;
        Ok(config.join("autostart/rambler.desktop"))
    }

    #[cfg(not(target_os = "macos"))]
    fn contents(executable: &Path) -> String {
        // The path is quoted once for the command and once for the file.
        let mut quoted = String::new();
        for character in executable.to_string_lossy().chars() {
            match character {
                '"' | '`' | '$' => quoted.extend(["\\\\", &character.to_string()]),
                '\\' => quoted.push_str("\\\\\\\\"),
                '%' => quoted.push_str("%%"),
                _ => quoted.push(character),
            }
        }
        format!(
            "[Desktop Entry]\nType=Application\nName=Rambler\n\
             Comment=Private voice typing\nExec=\"{quoted}\"\nTerminal=false\n"
        )
    }

    #[cfg(all(test, target_os = "linux"))]
    mod tests {
        use super::*;

        #[test]
        fn unusual_paths_are_quoted() {
            let entry = contents(Path::new("/home/a b/100%/$x/rambler"));
            assert!(entry.contains("\nExec=\"/home/a b/100%%/\\\\$x/rambler\"\n"));
        }
    }
}

/// Two copies would both hear the shortcut and paste everything twice. The
/// first copy holds on to this until it exits.
#[cfg(windows)]
pub(crate) fn is_only_copy() -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    // SAFETY: the name is a constant that ends with a zero. The handle is kept
    // open on purpose.
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, windows_sys::core::w!("Local\\Rambler"));
        mutex.is_null() || GetLastError() != ERROR_ALREADY_EXISTS
    }
}

#[cfg(not(windows))]
pub(crate) fn is_only_copy() -> bool {
    let directory =
        std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let Ok(file) = std::fs::File::create(directory.join("rambler.lock")) else {
        return true;
    };
    let is_free = !matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock));
    // Closing the file would release the lock.
    std::mem::forget(file);
    is_free
}

/// Shows messages in the terminal that started Rambler, if there was one.
/// Release builds have no console of their own on Windows.
pub(crate) fn use_parent_terminal() {
    #[cfg(windows)]
    // SAFETY: fails without side effects when there is no terminal.
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "changes which programs start with this computer"]
    fn starting_with_the_computer_can_be_turned_on_and_off() {
        assert!(!starts_with_computer(), "turn it off in Settings first");
        set_starts_with_computer(true).unwrap();
        assert!(starts_with_computer());
        set_starts_with_computer(false).unwrap();
        assert!(!starts_with_computer());
        // Turning it off twice is fine.
        set_starts_with_computer(false).unwrap();
    }
}
