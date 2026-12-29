use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::controller::RecordingCommand;
use crate::preferences::ShortcutControl;

const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(350);
const HOLD_THRESHOLD: Duration = Duration::from_millis(250);
const POLL_INTERVAL: Duration = Duration::from_millis(8);

pub(crate) fn start(commands: mpsc::Sender<RecordingCommand>, control: ShortcutControl) {
    std::thread::Builder::new()
        .name("ctrl-shortcut".to_string())
        .spawn(move || platform::listen(commands, control))
        .expect("failed to start Ctrl shortcut listener");
}

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(not(target_os = "linux"))]
use polling as platform;

#[derive(Clone, Copy)]
enum Input {
    CtrlPressed,
    CtrlReleased,
    OtherKeyPressed,
    #[cfg(target_os = "linux")]
    EscapePressed,
    Tick,
}

#[derive(Default)]
struct Gesture {
    ctrl_down: bool,
    hold_started: bool,
    chorded: bool,
    second_press: bool,
    pressed_at: Option<Instant>,
    last_tap_at: Option<Instant>,
}

impl Gesture {
    fn update(&mut self, input: Input, now: Instant) -> Option<RecordingCommand> {
        match input {
            #[cfg(target_os = "linux")]
            Input::EscapePressed => Some(self.escape()),
            Input::CtrlPressed if !self.ctrl_down => {
                self.ctrl_down = true;
                self.hold_started = false;
                self.chorded = false;
                self.pressed_at = Some(now);
                self.second_press = self
                    .last_tap_at
                    .is_some_and(|last_tap| now.duration_since(last_tap) <= DOUBLE_TAP_WINDOW);

                if self.second_press {
                    self.last_tap_at = None;
                }
                None
            }
            Input::CtrlReleased if self.ctrl_down => {
                self.ctrl_down = false;

                let action = self.hold_started.then_some(RecordingCommand::StopHold);
                let was_quick_tap = self
                    .pressed_at
                    .is_some_and(|pressed| now.duration_since(pressed) < HOLD_THRESHOLD);
                if !self.hold_started && !self.chorded && !self.second_press && was_quick_tap {
                    self.last_tap_at = Some(now);
                }
                self.hold_started = false;
                self.chorded = false;
                self.second_press = false;
                self.pressed_at = None;
                action
            }
            Input::OtherKeyPressed if self.ctrl_down => {
                self.chorded = true;
                self.last_tap_at = None;
                if self.hold_started {
                    self.hold_started = false;
                    Some(RecordingCommand::StopHold)
                } else {
                    None
                }
            }
            Input::Tick
                if self.ctrl_down
                    && !self.hold_started
                    && !self.chorded
                    && self.second_press
                    && self
                        .pressed_at
                        .is_some_and(|pressed| now.duration_since(pressed) >= HOLD_THRESHOLD) =>
            {
                self.hold_started = true;
                self.last_tap_at = None;
                Some(RecordingCommand::StartHold)
            }
            _ => None,
        }
    }
}

impl Gesture {
    /// Esc throws the recording away, however it was started.
    fn escape(&mut self) -> RecordingCommand {
        *self = Self::default();
        RecordingCommand::Cancel
    }

    /// Forgets the gesture, stopping a recording it had started.
    fn cancel(&mut self) -> Option<RecordingCommand> {
        let action = self.hold_started.then_some(RecordingCommand::StopHold);
        *self = Self::default();
        action
    }
}

/// Reads evdev devices, which works under both X11 and Wayland.
#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashSet;
    use std::io;
    use std::path::PathBuf;

    use evdev::{Device, EventSummary, KeyCode};

    use super::*;

    const SCAN_INTERVAL: Duration = Duration::from_secs(3);

    /// The connected keyboards. Rescanning picks up keyboards that are plugged
    /// in, wake up, or become readable while Rambler is running.
    #[derive(Default)]
    struct Keyboards {
        devices: Vec<(PathBuf, Device)>,
        other_devices: HashSet<PathBuf>,
    }

    impl Keyboards {
        fn scan(&mut self) {
            let present: HashSet<PathBuf> = std::fs::read_dir("/dev/input")
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("event"))
                .map(|entry| entry.path())
                .collect();
            self.other_devices.retain(|path| present.contains(path));

            for path in present {
                if self.other_devices.contains(&path)
                    || self.devices.iter().any(|(known, _)| *known == path)
                {
                    continue;
                }
                // Unreadable devices are tried again on the next scan.
                let Ok(device) = Device::open(&path) else {
                    continue;
                };
                let is_own = device.name() == Some(crate::output::keyboard::DEVICE_NAME);
                let has_ctrl = !is_own
                    && device.supported_keys().is_some_and(|keys| {
                        keys.contains(KeyCode::KEY_LEFTCTRL)
                            || keys.contains(KeyCode::KEY_RIGHTCTRL)
                    });
                if !has_ctrl {
                    self.other_devices.insert(path);
                } else if let Err(error) = device.set_nonblocking(true) {
                    eprintln!("Ctrl shortcut could not configure a keyboard: {error}");
                } else {
                    self.devices.push((path, device));
                }
            }
        }

        /// Passes on key events. Returns whether a keyboard was disconnected.
        fn read(&mut self, mut on_input: impl FnMut(Input)) -> bool {
            let connected = self.devices.len();
            self.devices
                .retain_mut(|(_, device)| match device.fetch_events() {
                    Ok(events) => {
                        events.filter_map(input).for_each(&mut on_input);
                        true
                    }
                    Err(error) => matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ),
                });
            self.devices.len() < connected
        }
    }

    fn input(event: evdev::InputEvent) -> Option<Input> {
        let EventSummary::Key(_, key, value) = event.destructure() else {
            return None;
        };
        let is_ctrl = matches!(key, KeyCode::KEY_LEFTCTRL | KeyCode::KEY_RIGHTCTRL);
        match (is_ctrl, value) {
            (true, 1) => Some(Input::CtrlPressed),
            (true, 0) => Some(Input::CtrlReleased),
            (false, 1) if key == KeyCode::KEY_ESC => Some(Input::EscapePressed),
            (false, 1) => Some(Input::OtherKeyPressed),
            _ => None,
        }
    }

    pub(super) fn listen(commands: mpsc::Sender<RecordingCommand>, control: ShortcutControl) {
        let send = |action: Option<RecordingCommand>| {
            if let Some(action) = action {
                let _ = commands.send(action);
            }
        };
        let mut keyboards = Keyboards::default();
        let mut gesture = Gesture::default();
        let mut next_scan = Instant::now();
        let mut warned = false;
        loop {
            if Instant::now() >= next_scan {
                keyboards.scan();
                next_scan = Instant::now() + SCAN_INTERVAL;
                if keyboards.devices.is_empty() && !warned {
                    warned = true;
                    eprintln!(
                        "Ctrl shortcut unavailable: Rambler cannot read any keyboard in /dev/input."
                    );
                }
            }
            // Also read while disabled, so old events are not replayed later.
            let enabled = control.is_enabled();
            let disconnected = keyboards.read(|input| {
                if enabled {
                    send(gesture.update(input, Instant::now()));
                }
            });
            if disconnected || !enabled {
                // A missing keyboard never reports that Ctrl was released.
                send(gesture.cancel());
            } else {
                send(gesture.update(Input::Tick, Instant::now()));
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Watches the state of the keyboard on Windows and macOS. Unlike a keyboard
/// hook, this cannot delay or swallow anyone's typing.
#[cfg(not(target_os = "linux"))]
mod polling {
    use super::*;

    /// One look at the keyboard.
    #[derive(Clone, Copy, Default)]
    pub(super) struct Keys {
        pub(super) ctrl: bool,
        /// A key other than Ctrl is part of a shortcut or was just pressed.
        pub(super) other: bool,
        /// Esc was just pressed.
        pub(super) escape: bool,
    }

    pub(super) fn listen(commands: mpsc::Sender<RecordingCommand>, control: ShortcutControl) {
        let mut keyboard = keyboard::Keyboard::default();
        let mut gesture = Gesture::default();
        loop {
            let action = if control.is_enabled() {
                step(&mut gesture, keyboard.read(), Instant::now())
            } else {
                gesture.cancel()
            };
            if let Some(action) = action {
                let _ = commands.send(action);
            }
            keyboard.hold_escape(gesture.hold_started);
            keyboard.wait();
        }
    }

    pub(super) fn step(
        gesture: &mut Gesture,
        keys: Keys,
        now: Instant,
    ) -> Option<RecordingCommand> {
        if keys.escape {
            return Some(gesture.escape());
        }
        if keys.ctrl != gesture.ctrl_down {
            let input = if keys.ctrl {
                Input::CtrlPressed
            } else {
                Input::CtrlReleased
            };
            // Pressing Ctrl never starts anything by itself.
            if let Some(action) = gesture.update(input, now) {
                return Some(action);
            }
        }
        let input = if keys.other {
            Input::OtherKeyPressed
        } else {
            Input::Tick
        };
        gesture.update(input, now)
    }

    #[cfg(windows)]
    pub(super) mod keyboard {
        use std::sync::atomic::{AtomicBool, Ordering};

        use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RCONTROL,
            VK_RWIN, VK_SHIFT,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_UP, MSG, MsgWaitForMultipleObjects,
            PM_REMOVE, PeekMessageW, QS_ALLINPUT, SetWindowsHookExW, UnhookWindowsHookEx,
            WH_KEYBOARD_LL,
        };

        use super::Keys;
        use crate::ctrl_shortcut::POLL_INTERVAL;

        /// Esc was pressed while Rambler held it back.
        static ESCAPE_PRESSED: AtomicBool = AtomicBool::new(false);
        /// Esc is still down, and Windows does not know.
        static ESCAPE_DOWN: AtomicBool = AtomicBool::new(false);

        /// Holds back Esc and passes on every other key.
        unsafe extern "system" fn hold_back(code: i32, event: WPARAM, key: LPARAM) -> LRESULT {
            if code >= 0 {
                // SAFETY: for these codes, Windows passes a live key event.
                let key = unsafe { &*(key as *const KBDLLHOOKSTRUCT) };
                if key.vkCode == u32::from(VK_ESCAPE) {
                    let down = key.flags & LLKHF_UP == 0;
                    let was_down = ESCAPE_DOWN.swap(down, Ordering::Relaxed);
                    if down && !was_down {
                        ESCAPE_PRESSED.store(true, Ordering::Relaxed);
                    }
                    return 1;
                }
            }
            // SAFETY: passes the event on unchanged.
            unsafe { CallNextHookEx(std::ptr::null_mut(), code, event, key) }
        }

        /// The codes below this one are mouse buttons.
        const FIRST_KEY: u16 = 0x08;

        pub(in super::super) struct Keyboard {
            ctrl: bool,
            escape: bool,
            down: [bool; 0xFF],
            hook: HHOOK,
        }

        impl Default for Keyboard {
            fn default() -> Self {
                Self {
                    ctrl: false,
                    escape: false,
                    down: [false; 0xFF],
                    hook: std::ptr::null_mut(),
                }
            }
        }

        impl Drop for Keyboard {
            fn drop(&mut self) {
                ESCAPE_DOWN.store(false, Ordering::Relaxed);
                self.hold_escape(false);
            }
        }

        impl Keyboard {
            /// Ctrl+Esc opens the Start menu. While Ctrl is held to record, Esc
            /// must reach only Rambler. Stops once Esc has been released.
            pub(in super::super) fn hold_escape(&mut self, wanted: bool) {
                if wanted && self.hook.is_null() {
                    ESCAPE_DOWN.store(false, Ordering::Relaxed);
                    // SAFETY: `hold_back` lives as long as the program, and this
                    // thread handles its messages in `wait`.
                    self.hook = unsafe {
                        let module = GetModuleHandleW(std::ptr::null());
                        SetWindowsHookExW(WH_KEYBOARD_LL, Some(hold_back), module, 0)
                    };
                } else if !wanted && !self.hook.is_null() && !ESCAPE_DOWN.load(Ordering::Relaxed) {
                    // SAFETY: the hook was set above and is removed once.
                    unsafe { UnhookWindowsHookEx(self.hook) };
                    self.hook = std::ptr::null_mut();
                }
            }

            /// Waits for the next look at the keyboard.
            pub(in super::super) fn wait(&self) {
                if self.hook.is_null() {
                    std::thread::sleep(POLL_INTERVAL);
                    return;
                }
                // SAFETY: waits for this thread's messages, during which Windows
                // calls `hold_back`, and removes them.
                unsafe {
                    let timeout = POLL_INTERVAL.as_millis() as u32;
                    MsgWaitForMultipleObjects(0, std::ptr::null(), 0, timeout, QS_ALLINPUT);
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {}
                }
            }

            pub(in super::super) fn read(&mut self) -> Keys {
                let was_ctrl = std::mem::replace(&mut self.ctrl, is_down(VK_CONTROL));
                let was_escape = std::mem::replace(&mut self.escape, is_down(VK_ESCAPE));
                let escape =
                    (self.escape && !was_escape) || ESCAPE_PRESSED.swap(false, Ordering::Relaxed);
                if !self.ctrl {
                    return Keys {
                        escape,
                        ..Keys::default()
                    };
                }
                // AltGr reports Ctrl and Alt together, so held modifiers count.
                let mut other = [VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
                    .into_iter()
                    .any(is_down);
                // Some input methods report a key as held forever. Count only
                // keys that went down after Ctrl did.
                for key in FIRST_KEY..self.down.len() as u16 {
                    if matches!(key, VK_CONTROL | VK_LCONTROL | VK_RCONTROL) {
                        continue;
                    }
                    let down = is_down(key);
                    let was_down = std::mem::replace(&mut self.down[usize::from(key)], down);
                    other |= was_ctrl && down && !was_down;
                }
                Keys {
                    ctrl: true,
                    other,
                    escape,
                }
            }
        }

        fn is_down(key: u16) -> bool {
            // SAFETY: takes any key code and only reads keyboard state.
            unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) mod keyboard {
        use super::Keys;

        const HID_SYSTEM_STATE: i32 = 1;
        const KEY_DOWN: u32 = 10;
        const ESCAPE: u16 = 53;
        const SHIFT: u64 = 0x2_0000;
        const CONTROL: u64 = 0x4_0000;
        const OPTION: u64 = 0x8_0000;
        const COMMAND: u64 = 0x10_0000;

        #[link(name = "ApplicationServices", kind = "framework")]
        unsafe extern "C" {
            safe fn CGEventSourceFlagsState(state: i32) -> u64;
            safe fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
            safe fn CGEventSourceCounterForEventType(state: i32, event_type: u32) -> u32;
        }

        /// Reads only Esc, the modifier keys, and how many keys were pressed,
        /// never which ones, so macOS asks for no keyboard permission.
        #[derive(Default)]
        pub(in super::super) struct Keyboard {
            ctrl: bool,
            escape: bool,
            presses: u32,
        }

        impl Keyboard {
            /// Ctrl+Esc means nothing to macOS.
            pub(in super::super) fn hold_escape(&mut self, _wanted: bool) {}

            pub(in super::super) fn wait(&self) {
                std::thread::sleep(crate::ctrl_shortcut::POLL_INTERVAL);
            }

            pub(in super::super) fn read(&mut self) -> Keys {
                let flags = CGEventSourceFlagsState(HID_SYSTEM_STATE);
                let presses = CGEventSourceCounterForEventType(HID_SYSTEM_STATE, KEY_DOWN);
                let was_ctrl = std::mem::replace(&mut self.ctrl, flags & CONTROL != 0);
                let pressed = std::mem::replace(&mut self.presses, presses) != presses;
                let escape = CGEventSourceKeyState(HID_SYSTEM_STATE, ESCAPE);
                let was_escape = std::mem::replace(&mut self.escape, escape);
                Keys {
                    ctrl: self.ctrl,
                    other: self.ctrl
                        && (flags & (SHIFT | OPTION | COMMAND) != 0 || (was_ctrl && pressed)),
                    escape: escape && !was_escape,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_tap_and_hold_records_until_release() {
        let start = Instant::now();
        let mut gesture = Gesture::default();
        assert_eq!(gesture.update(Input::CtrlPressed, start), None);
        assert_eq!(
            gesture.update(Input::CtrlReleased, start + Duration::from_millis(40)),
            None
        );
        assert_eq!(
            gesture.update(Input::CtrlPressed, start + Duration::from_millis(180)),
            None
        );
        assert_eq!(
            gesture.update(Input::Tick, start + Duration::from_millis(430)),
            Some(RecordingCommand::StartHold)
        );
        assert_eq!(
            gesture.update(Input::CtrlReleased, start + Duration::from_millis(600)),
            Some(RecordingCommand::StopHold)
        );
    }

    #[test]
    fn single_hold_does_nothing() {
        let start = Instant::now();
        let mut gesture = Gesture::default();
        assert_eq!(gesture.update(Input::CtrlPressed, start), None);
        assert_eq!(gesture.update(Input::Tick, start + HOLD_THRESHOLD), None);
        assert_eq!(
            gesture.update(Input::CtrlReleased, start + Duration::from_millis(600)),
            None
        );
    }

    #[test]
    fn plain_double_tap_does_nothing() {
        let start = Instant::now();
        let mut gesture = Gesture::default();
        assert_eq!(gesture.update(Input::CtrlPressed, start), None);
        assert_eq!(
            gesture.update(Input::CtrlReleased, start + Duration::from_millis(40)),
            None
        );
        assert_eq!(
            gesture.update(Input::CtrlPressed, start + Duration::from_millis(180)),
            None
        );
        assert_eq!(
            gesture.update(Input::CtrlReleased, start + Duration::from_millis(220)),
            None
        );
    }

    #[test]
    fn ctrl_chords_do_not_trigger_recording() {
        let start = Instant::now();
        let mut gesture = Gesture::default();
        assert_eq!(gesture.update(Input::CtrlPressed, start), None);
        assert_eq!(
            gesture.update(Input::OtherKeyPressed, start + Duration::from_millis(40)),
            None
        );
        assert_eq!(
            gesture.update(Input::Tick, start + Duration::from_millis(500)),
            None
        );
    }

    #[test]
    fn chord_after_one_tap_is_not_a_double_tap() {
        let start = Instant::now();
        let mut gesture = Gesture::default();
        assert_eq!(gesture.update(Input::CtrlPressed, start), None);
        assert_eq!(
            gesture.update(Input::CtrlReleased, start + Duration::from_millis(40)),
            None
        );
        assert_eq!(
            gesture.update(Input::CtrlPressed, start + Duration::from_millis(180)),
            None
        );
        assert_eq!(
            gesture.update(Input::OtherKeyPressed, start + Duration::from_millis(200)),
            None
        );
        assert_eq!(
            gesture.update(Input::CtrlReleased, start + Duration::from_millis(220)),
            None
        );
    }

    #[test]
    fn cancelling_stops_a_recording_only_if_one_started() {
        let mut gesture = Gesture::default();
        assert_eq!(gesture.cancel(), None);
        gesture.hold_started = true;
        assert_eq!(gesture.cancel(), Some(RecordingCommand::StopHold));
        assert_eq!(gesture.cancel(), None);
    }

    #[cfg(not(target_os = "linux"))]
    mod polling {
        use super::super::polling::{Keys, keyboard::Keyboard, step};
        use super::*;

        const NONE: Keys = Keys {
            ctrl: false,
            other: false,
            escape: false,
        };
        const CTRL: Keys = Keys { ctrl: true, ..NONE };
        const CHORD: Keys = Keys {
            other: true,
            ..CTRL
        };
        const ESCAPE: Keys = Keys {
            escape: true,
            ..CHORD
        };

        /// Feeds one snapshot every 10 ms and collects the commands.
        fn play(timeline: &[(Keys, u64)]) -> Vec<RecordingCommand> {
            let mut now = Instant::now();
            let mut gesture = Gesture::default();
            let mut commands = Vec::new();
            for &(keys, milliseconds) in timeline {
                for _ in 0..milliseconds / 10 {
                    commands.extend(step(&mut gesture, keys, now));
                    now += Duration::from_millis(10);
                }
            }
            commands
        }

        /// Drives the running listener with key events that go through Windows.
        #[cfg(windows)]
        #[test]
        #[ignore = "presses Ctrl, F24, and Esc on the real desktop for about three seconds"]
        fn real_key_presses_reach_the_listener() {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                KEYEVENTF_KEYUP, VK_ESCAPE, VK_F24, VK_LCONTROL, keybd_event,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
            let key = |key: u16, down: bool, then_wait: u64| {
                let flags = if down { 0 } else { KEYEVENTF_KEYUP };
                // SAFETY: only injects one key event.
                unsafe { keybd_event(key as u8, 0, flags, 0) };
                std::thread::sleep(Duration::from_millis(then_wait));
            };
            let (commands, received) = mpsc::channel();
            start(commands, ShortcutControl::new(true));
            std::thread::sleep(Duration::from_millis(100));

            key(VK_LCONTROL, true, 60);
            key(VK_LCONTROL, false, 100);
            key(VK_LCONTROL, true, 500);
            key(VK_LCONTROL, false, 500);
            let gesture: Vec<_> = received.try_iter().collect();

            // The same gesture with another key is an ordinary shortcut.
            key(VK_LCONTROL, true, 60);
            key(VK_LCONTROL, false, 100);
            key(VK_LCONTROL, true, 40);
            key(VK_F24, true, 40);
            key(VK_F24, false, 400);
            key(VK_LCONTROL, false, 100);
            let chord: Vec<_> = received.try_iter().collect();

            assert_eq!(
                gesture,
                [RecordingCommand::StartHold, RecordingCommand::StopHold]
            );
            assert_eq!(chord, []);

            // Esc during a recording throws it away. Together with Ctrl it must
            // not open the Start menu, not even while it repeats.
            // SAFETY: only asks which window is active.
            let active = || unsafe { GetForegroundWindow() } as usize;
            let before = active();
            key(VK_LCONTROL, true, 60);
            key(VK_LCONTROL, false, 100);
            key(VK_LCONTROL, true, 500);
            // A second press would close the menu again, so look after each one.
            let mut after = Vec::new();
            for _ in 0..3 {
                key(VK_ESCAPE, true, 500);
                after.push(active());
            }
            key(VK_ESCAPE, false, 300);
            key(VK_LCONTROL, false, 200);
            assert_eq!(after, [before; 3], "another window opened");
            let cancelled: Vec<_> = received.try_iter().collect();
            assert_eq!(
                cancelled,
                [RecordingCommand::StartHold, RecordingCommand::Cancel]
            );
        }

        #[test]
        fn tap_then_hold_records_until_release() {
            assert_eq!(
                play(&[(NONE, 50), (CTRL, 60), (NONE, 100), (CTRL, 900), (NONE, 50)]),
                [RecordingCommand::StartHold, RecordingCommand::StopHold]
            );
        }

        #[test]
        fn escape_cancels_instead_of_submitting() {
            assert_eq!(
                play(&[
                    (CTRL, 60),
                    (NONE, 100),
                    (CTRL, 400),
                    (ESCAPE, 10),
                    (CHORD, 100),
                    (CTRL, 400),
                    (NONE, 50)
                ]),
                [RecordingCommand::StartHold, RecordingCommand::Cancel]
            );
        }

        #[test]
        fn shortcuts_and_single_holds_do_nothing() {
            assert_eq!(play(&[(CTRL, 900), (NONE, 50)]), []);
            assert_eq!(
                play(&[
                    (CTRL, 60),
                    (NONE, 100),
                    (CTRL, 50),
                    (CHORD, 50),
                    (CTRL, 900),
                    (NONE, 50)
                ]),
                []
            );
        }

        #[test]
        fn another_key_during_a_hold_stops_once() {
            assert_eq!(
                play(&[
                    (CTRL, 60),
                    (NONE, 100),
                    (CTRL, 400),
                    (CHORD, 100),
                    (CTRL, 400),
                    (NONE, 50)
                ]),
                [RecordingCommand::StartHold, RecordingCommand::StopHold]
            );
        }

        #[test]
        fn the_keyboard_can_be_read() {
            let mut keyboard = Keyboard::default();
            for _ in 0..100 {
                keyboard.read();
            }
        }
    }
}
