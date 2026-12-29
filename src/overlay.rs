//! Keeps the indicator from taking focus away from the app being typed in.

use incular::prelude::Size;

/// Whether part of a window can be switched off, as `area` below does.
pub(crate) const CAN_LIMIT_AREA: bool = cfg!(windows);

/// A passive window never becomes active when clicked. A hidden taskbar button
/// also hides it from Alt+Tab. `area` limits the window to the size given
/// first, on the middle of its bottom edge; the second is its full size.
/// Returns false while there is no visible window.
#[cfg(windows)]
pub(crate) fn set_passive(passive: bool, taskbar_button: bool, area: Option<(Size, Size)>) -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GWL_EXSTYLE, GetWindowLongPtrW, IsWindowVisible, SW_HIDE,
        SW_SHOWNOACTIVATE, SetWindowLongPtrW, ShowWindow, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };

    const TASKBAR: u32 = WS_EX_APPWINDOW | WS_EX_TOOLWINDOW;

    struct Wanted {
        style: u32,
        area: Option<(Size, Size)>,
        found: bool,
    }

    unsafe extern "system" fn apply(window: HWND, wanted: LPARAM) -> i32 {
        // SAFETY: `wanted` points to a value that outlives the enumeration, and
        // the system passes a live window of this thread.
        unsafe {
            let wanted = &mut *(wanted as *mut Wanted);
            let current = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
            // The window system keeps an invisible helper window that counts as
            // visible but lets every click through.
            if IsWindowVisible(window) != 0 && current & WS_EX_TRANSPARENT == 0 {
                wanted.found = true;
                let next = (current & !(TASKBAR | WS_EX_NOACTIVATE)) | wanted.style;
                // The taskbar notices a change only when the window reappears.
                let reappear = (current ^ next) & TASKBAR != 0;
                if reappear {
                    ShowWindow(window, SW_HIDE);
                }
                if next != current {
                    SetWindowLongPtrW(window, GWL_EXSTYLE, next as isize);
                }
                hide_frame(window);
                limit_area(window, wanted.area);
                if reappear {
                    ShowWindow(window, SW_SHOWNOACTIVATE);
                }
            }
        }
        1
    }

    let mut style = if taskbar_button {
        WS_EX_APPWINDOW
    } else {
        WS_EX_TOOLWINDOW
    };
    if passive {
        style |= WS_EX_NOACTIVATE;
    }
    let mut wanted = Wanted {
        style,
        area,
        found: false,
    };
    // SAFETY: called on the UI thread, and `wanted` outlives the call.
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), Some(apply), &raw mut wanted as LPARAM);
    }
    wanted.found
}

/// The window has a title bar and border that are never drawn. But once part of
/// a window is switched off, Windows draws them the old way whenever it moves,
/// and they show through around the indicator. So the window goes without them,
/// and Windows is kept from drawing them anyway.
#[cfg(windows)]
fn hide_frame(window: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SetWindowLongPtrW, WM_NCACTIVATE, WM_NCPAINT, WS_CAPTION,
        WS_SYSMENU, WS_THICKFRAME,
    };

    /// Windows sends itself these to draw a themed title bar and border. They
    /// are not in its documentation, but browsers discard them the same way.
    const DRAW_CAPTION: u32 = 0xAE;
    const DRAW_FRAME: u32 = 0xAF;

    unsafe extern "system" fn discard_frame(
        window: HWND,
        message: u32,
        first: WPARAM,
        second: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match message {
            WM_NCPAINT | DRAW_CAPTION | DRAW_FRAME => 0,
            // -1 asks for the usual handling without drawing.
            // SAFETY: passes the message on to the window's own handler.
            WM_NCACTIVATE => unsafe { DefSubclassProc(window, message, first, -1) },
            // SAFETY: as above.
            _ => unsafe { DefSubclassProc(window, message, first, second) },
        }
    }

    // SAFETY: called on the window's thread. Setting it again changes nothing.
    unsafe {
        SetWindowSubclass(window, Some(discard_frame), 1, 0);
        let current = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let next = current & !(WS_CAPTION | WS_SYSMENU | WS_THICKFRAME);
        if next != current {
            SetWindowLongPtrW(window, GWL_STYLE, next as isize);
        }
    }
}

#[cfg(windows)]
fn limit_area(window: windows_sys::Win32::Foundation::HWND, area: Option<(Size, Size)>) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateRectRgn, DeleteObject, GetWindowRgnBox, RGN_ERROR, SetWindowRgn,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

    // SAFETY: the window is alive, and both rectangles outlive the calls.
    unsafe {
        let mut current = RECT::default();
        let is_limited = GetWindowRgnBox(window, &mut current) != RGN_ERROR;
        let mut outer = RECT::default();
        GetWindowRect(window, &mut outer);
        let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
        let wanted = area.and_then(|(size, full)| {
            let scale = width as f32 / full.width;
            // Until the window has its full size, all of it stays on.
            if (height as f32 - full.height * scale).abs() > 2.0 {
                return None;
            }
            let side = ((full.width - size.width) / 2.0 * scale).floor() as i32;
            Some(RECT {
                left: side,
                top: height - (size.height * scale).ceil() as i32,
                right: width - side,
                bottom: height,
            })
        });
        match wanted {
            Some(area) => {
                let same = is_limited
                    && (area.left, area.top, area.right, area.bottom)
                        == (current.left, current.top, current.right, current.bottom);
                if !same {
                    let region = CreateRectRgn(area.left, area.top, area.right, area.bottom);
                    // The window owns the region once it has been set.
                    if SetWindowRgn(window, region, 1) == 0 {
                        DeleteObject(region);
                    }
                }
            }
            None if is_limited => {
                SetWindowRgn(window, std::ptr::null_mut(), 1);
            }
            None => {}
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn set_passive(
    _passive: bool,
    _taskbar_button: bool,
    _area: Option<(Size, Size)>,
) -> bool {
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
