//! Keeps the indicator from taking focus away from the app being typed in.

/// A passive window never becomes active when clicked. A hidden taskbar button
/// also hides it from Alt+Tab. Returns false while there is no visible window.
#[cfg(windows)]
pub(crate) fn set_passive(passive: bool, taskbar_button: bool) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GWL_EXSTYLE, GetWindowLongPtrW, IsWindowVisible, SW_HIDE,
        SW_SHOWNOACTIVATE, SetWindowLongPtrW, ShowWindow, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };

    static FOUND: AtomicBool = AtomicBool::new(false);
    const TASKBAR: u32 = WS_EX_APPWINDOW | WS_EX_TOOLWINDOW;

    unsafe extern "system" fn apply(window: HWND, wanted: LPARAM) -> i32 {
        let wanted = wanted as u32;
        // SAFETY: the system passes a live window of this thread.
        unsafe {
            let current = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
            // The window system keeps an invisible helper window that counts as
            // visible but lets every click through.
            if IsWindowVisible(window) != 0 && current & WS_EX_TRANSPARENT == 0 {
                FOUND.store(true, Ordering::Relaxed);
                let next = (current & !(TASKBAR | WS_EX_NOACTIVATE)) | wanted;
                // The taskbar notices a change only when the window reappears.
                let reappear = (current ^ next) & TASKBAR != 0;
                if reappear {
                    ShowWindow(window, SW_HIDE);
                }
                if next != current {
                    SetWindowLongPtrW(window, GWL_EXSTYLE, next as isize);
                }
                if reappear {
                    ShowWindow(window, SW_SHOWNOACTIVATE);
                }
            }
        }
        1
    }

    let mut wanted = if taskbar_button {
        WS_EX_APPWINDOW
    } else {
        WS_EX_TOOLWINDOW
    };
    if passive {
        wanted |= WS_EX_NOACTIVATE;
    }
    FOUND.store(false, Ordering::Relaxed);
    // SAFETY: called on the UI thread; `apply` only gets a plain number.
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), Some(apply), wanted as LPARAM);
    }
    FOUND.load(Ordering::Relaxed)
}

#[cfg(not(windows))]
pub(crate) fn set_passive(_passive: bool, _taskbar_button: bool) -> bool {
    true
}

/// The window that had the focus before Settings took it.
#[cfg(windows)]
static ACTIVE_APP: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
pub(crate) fn remember_active_app() {
    let (window, is_own) = foreground();
    if !is_own {
        ACTIVE_APP.store(window as isize, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Focuses the earlier app again, so the next dictation lands there.
#[cfg(windows)]
pub(crate) fn return_to_active_app() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};

    let previous = ACTIVE_APP.swap(0, std::sync::atomic::Ordering::Relaxed);
    let (_, is_own) = foreground();
    // SAFETY: both calls accept a handle whose window is already gone.
    unsafe {
        if is_own && previous != 0 && IsWindow(previous as _) != 0 {
            SetForegroundWindow(previous as _);
        }
    }
}

/// The focused window, and whether it belongs to Rambler.
#[cfg(windows)]
fn foreground() -> (windows_sys::Win32::Foundation::HWND, bool) {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    // SAFETY: a null process pointer is allowed, as is a null window.
    unsafe {
        let window = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(window, std::ptr::null_mut());
        (window, thread == GetCurrentThreadId())
    }
}

#[cfg(not(windows))]
pub(crate) fn remember_active_app() {}

#[cfg(not(windows))]
pub(crate) fn return_to_active_app() {}
