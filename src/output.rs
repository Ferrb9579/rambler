//! Puts a transcript into the app the user is working in.

use std::sync::Mutex;
use std::time::Duration;

use arboard::{Clipboard, ImageData};

/// How long the other app gets to read the clipboard before it is restored.
const PASTE_TIME: Duration = Duration::from_millis(400);

// X11 and Wayland serve the clipboard from the process that set it, so the
// connection stays open as long as Rambler runs.
static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

pub(crate) const PASTE_KEYS: &str = if cfg!(target_os = "macos") {
    "Cmd+V"
} else {
    "Ctrl+V"
};

/// Gets the simulated keyboard ready, which takes a moment on Linux.
pub(crate) fn prepare() {
    let _ = std::thread::Builder::new()
        .name("paste-setup".to_string())
        .spawn(|| {
            if let Err(error) = keyboard::prepare() {
                eprintln!("Rambler will copy text instead of pasting it: {error}");
            }
        });
}

pub(crate) fn copy(text: &str) -> Result<(), String> {
    with_clipboard(|clipboard| clipboard.set_text(text))
}

/// Pastes `text` at the cursor and puts back what was on the clipboard. After
/// an error, `text` stays on the clipboard so that it can be pasted by hand.
pub(crate) fn paste(text: &str) -> Result<(), String> {
    let previous = with_clipboard(|clipboard| {
        let previous = Previous::read(clipboard);
        set_temporarily(clipboard, text)?;
        Ok(previous)
    })?;
    keyboard::press_paste()?;
    std::thread::sleep(PASTE_TIME);
    // The text has arrived, so failing to restore is not worth an error.
    let _ = with_clipboard(|clipboard| previous.restore(clipboard));
    Ok(())
}

fn with_clipboard<T>(
    action: impl FnOnce(&mut Clipboard) -> Result<T, arboard::Error>,
) -> Result<T, String> {
    let mut slot = CLIPBOARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let result = match slot.as_mut() {
        Some(clipboard) => action(clipboard),
        None => Clipboard::new().and_then(|clipboard| action(slot.insert(clipboard))),
    };
    result.map_err(|error| format!("Could not use the clipboard: {error}"))
}

/// Keeps the transcript out of the Windows clipboard history and cloud sync.
fn set_temporarily(clipboard: &mut Clipboard, text: &str) -> Result<(), arboard::Error> {
    #[cfg(windows)]
    {
        use arboard::SetExtWindows;
        clipboard
            .set()
            .exclude_from_monitoring()
            .exclude_from_cloud()
            .exclude_from_history()
            .text(text)
    }
    #[cfg(not(windows))]
    clipboard.set_text(text)
}

/// What was on the clipboard before Rambler borrowed it.
enum Previous {
    Files(Vec<std::path::PathBuf>),
    Html(String, Option<String>),
    Image(ImageData<'static>),
    Text(String),
    Unknown,
}

impl Previous {
    fn read(clipboard: &mut Clipboard) -> Self {
        if let Ok(files) = clipboard.get().file_list()
            && !files.is_empty()
        {
            return Self::Files(files);
        }
        let text = clipboard.get_text().ok();
        if let Ok(html) = clipboard.get().html() {
            return Self::Html(html, text);
        }
        match text {
            Some(text) => Self::Text(text),
            None => clipboard
                .get_image()
                .map_or(Self::Unknown, |image| Self::Image(image.to_owned_img())),
        }
    }

    fn restore(self, clipboard: &mut Clipboard) -> Result<(), arboard::Error> {
        match self {
            Self::Files(files) => {
                // On Windows, files are added to what is already there.
                clipboard.clear()?;
                clipboard.set().file_list(&files)
            }
            Self::Html(html, text) => clipboard.set_html(html, text),
            Self::Image(image) => clipboard.set_image(image),
            Self::Text(text) => clipboard.set_text(text),
            // Nothing readable to put back, so the transcript stays available.
            Self::Unknown => Ok(()),
        }
    }
}

#[cfg(windows)]
mod keyboard {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CONTROL, VK_V,
    };

    pub(super) fn prepare() -> Result<(), String> {
        Ok(())
    }

    pub(super) fn press_paste() -> Result<(), String> {
        let key = |key: u16, flags: u32| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let events = [
            key(VK_CONTROL, 0),
            key(VK_V, 0),
            key(VK_V, KEYEVENTF_KEYUP),
            key(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        // SAFETY: the pointer, count, and size all describe `events`.
        let sent = unsafe {
            SendInput(
                events.len() as u32,
                events.as_ptr(),
                size_of::<INPUT>() as i32,
            )
        };
        if sent as usize == events.len() {
            Ok(())
        } else {
            Err("Windows blocked the paste.".into())
        }
    }
}

#[cfg(target_os = "macos")]
mod keyboard {
    use std::ffi::c_void;

    const HID_EVENT_TAP: u32 = 0;
    const COMMAND: u64 = 0x10_0000;
    const KEY_V: u16 = 9;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        safe fn CGPreflightPostEventAccess() -> bool;
        safe fn CGRequestPostEventAccess() -> bool;
        fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CFRelease(object: *const c_void);
    }

    /// Asks for the permission now rather than after the first dictation.
    pub(super) fn prepare() -> Result<(), String> {
        if CGPreflightPostEventAccess() || CGRequestPostEventAccess() {
            Ok(())
        } else {
            Err("macOS has not allowed Rambler under Privacy & Security > Accessibility.".into())
        }
    }

    pub(super) fn press_paste() -> Result<(), String> {
        prepare()?;
        for down in [true, false] {
            // SAFETY: a null source is allowed, and the event is checked,
            // used only here, and released once.
            unsafe {
                let event = CGEventCreateKeyboardEvent(std::ptr::null(), KEY_V, down);
                if event.is_null() {
                    return Err("macOS could not create a key press.".into());
                }
                CGEventSetFlags(event, COMMAND);
                CGEventPost(HID_EVENT_TAP, event);
                CFRelease(event);
            }
        }
        Ok(())
    }
}

/// A virtual keyboard works under both X11 and Wayland.
#[cfg(target_os = "linux")]
pub(crate) mod keyboard {
    use std::sync::Mutex;
    use std::time::Duration;

    use evdev::uinput::VirtualDevice;
    use evdev::{AttributeSet, EventType, InputEvent, KeyCode};

    pub(crate) const DEVICE_NAME: &str = "Rambler paste keyboard";

    static DEVICE: Mutex<Option<VirtualDevice>> = Mutex::new(None);

    pub(super) fn prepare() -> Result<(), String> {
        with_device(|_| Ok(()))
    }

    pub(super) fn press_paste() -> Result<(), String> {
        with_device(|device| {
            for (key, value) in [
                (KeyCode::KEY_LEFTCTRL, 1),
                (KeyCode::KEY_V, 1),
                (KeyCode::KEY_V, 0),
                (KeyCode::KEY_LEFTCTRL, 0),
            ] {
                device.emit(&[InputEvent::new(EventType::KEY.0, key.0, value)])?;
                std::thread::sleep(Duration::from_millis(8));
            }
            Ok(())
        })
    }

    fn with_device(
        action: impl FnOnce(&mut VirtualDevice) -> std::io::Result<()>,
    ) -> Result<(), String> {
        let mut slot = DEVICE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let result = match slot.as_mut() {
            Some(device) => action(device),
            None => create().and_then(|device| action(slot.insert(device))),
        };
        result.map_err(|error| format!("could not use /dev/uinput: {error}"))
    }

    fn create() -> std::io::Result<VirtualDevice> {
        // Desktops ignore a device with too few keys to look like a keyboard.
        let keys: AttributeSet<KeyCode> = (1..=120).map(KeyCode).collect();
        let device = VirtualDevice::builder()?
            .name(DEVICE_NAME)
            .with_keys(&keys)?
            .build()?;
        // The desktop needs a moment to notice a new keyboard.
        std::thread::sleep(Duration::from_millis(500));
        Ok(device)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};

    /// Needs a focused text field in a window with this title. Anything else
    /// that has the focus is left alone.
    const TARGET: &str = "Rambler paste target";

    #[test]
    #[ignore = "pastes into a real window"]
    fn pastes_into_the_focused_window() {
        let mut title = [0u16; 64];
        // SAFETY: The buffer outlives the call and its length is passed along.
        let length = unsafe {
            GetWindowTextW(
                GetForegroundWindow(),
                title.as_mut_ptr(),
                title.len() as i32,
            )
        };
        assert_eq!(String::from_utf16_lossy(&title[..length as usize]), TARGET);
        super::paste("Pasted by Rambler: déjà vu ✓").unwrap();
    }
}
