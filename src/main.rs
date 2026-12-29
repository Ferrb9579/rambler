// Without this, Windows opens a console window next to the indicator.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod controller;
mod ctrl_shortcut;
mod model_download;
mod motion;
mod output;
mod overlay;
mod pill;
mod preferences;
mod startup;

#[cfg(test)]
#[path = "../tests/ui/mod.rs"]
mod ui_tests;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant},
};

use incular::config::{Clip, TransparencyMode, WindowSizePolicy};
use incular::controls::{Switch, TextArea, TextFieldStyle};
use incular::platform::PhysicalScreenPosition;
use incular::prelude::*;
use incular::widgets::HitTestBehavior;

use controller::{Phase, RecordingCommand, RecordingController, RecordingEvent};
use model_download::DownloadEvent;
use motion::Motion;
use pill::Pill;
use preferences::{Preferences, ShortcutControl, ThemePreference};

// Shared four-point spacing scale for both windows.
const SPACE_XS: f32 = 4.0;
const SPACE_SM: f32 = 8.0;
const SPACE_MD: f32 = 12.0;
const SPACE_LG: f32 = 16.0;
const WINDOW_INSET: f32 = SPACE_XS;
const BORDER: f32 = 1.0;
const ROUND_BUTTON: f32 = 40.0;
const ACTION_HEIGHT: f32 = 36.0;
/// Space between the indicator and the bottom of the screen.
const SCREEN_MARGIN: f32 = SPACE_SM;
const ACTION_ICON: f32 = 20.0;
const SETTINGS: Size = Size {
    width: 400.0,
    height: 648.0,
};

#[derive(Clone, Copy, Default, PartialEq)]
enum View {
    #[default]
    Pill,
    Settings,
}

#[derive(Clone)]
struct State {
    view: Signal<View>,
    phase: Signal<Phase>,
    transcript: Signal<String>,
    error: Signal<String>,
    /// A short hint on the indicator.
    notice: Signal<String>,
    motion: Motion,
    /// Whether transcripts go to the active app. Off in tests and captures.
    delivers: Rc<Cell<bool>>,
    preferences: Signal<Preferences>,
    shortcut: ShortcutControl,
    vocabulary: TextEditingController,
    vocabulary_status: Signal<String>,
    settings_status: Signal<String>,
    model_status: Signal<model_download::ModelStatus>,
    download: Signal<Download>,
    model_check: Signal<String>,
    hands_free: Signal<bool>,
    hovered: Signal<bool>,
    hover_change: Rc<Cell<u64>>,
    window_focused: Rc<Cell<bool>>,
    starts_with_computer: Signal<bool>,
    placement: Placement,
    room: pill::Room,
}

/// Where the window stands on the screen.
#[derive(Clone, Default)]
struct Placement {
    /// The middle of the bottom edge, once the user has moved the window.
    anchor: Rc<Cell<Option<PhysicalScreenPosition>>>,
    dragged: Rc<Cell<bool>>,
    /// The size the native window was last told to have.
    fitted: Rc<Cell<Option<Size>>>,
    waits_for_window: Rc<Cell<bool>>,
    /// Resizing a window flickers. Where part of a window can be switched off,
    /// the indicator's window keeps one size.
    keeps_size: Rc<Cell<bool>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Download {
    #[default]
    Idle,
    Running {
        done: u64,
        total: u64,
    },
    Failed(String),
}

impl Download {
    fn fraction(&self) -> Option<f32> {
        match *self {
            Self::Running { done, total } if total > 0 => {
                Some((done as f64 / total as f64).min(1.0) as f32)
            }
            _ => None,
        }
    }

    fn progress(&self) -> String {
        match *self {
            Self::Running { done, total } if total > 0 => {
                format!("{:.1} of {:.1} GB", done as f64 / 1e9, total as f64 / 1e9)
            }
            _ => "Connecting…".into(),
        }
    }
}

#[derive(Clone)]
struct UiWindow {
    handle: Rc<RefCell<Option<WindowHandle>>>,
    state: State,
    icons: Icons,
    commands: Sender<RecordingCommand>,
}

impl State {
    fn new() -> Self {
        let preferences = Preferences::load();
        Self {
            view: Signal::new(View::Pill),
            phase: Signal::new(Phase::Ready),
            transcript: Signal::new(String::new()),
            error: Signal::new(String::new()),
            motion: Motion::default(),
            notice: Signal::new(String::new()),
            delivers: Default::default(),
            shortcut: ShortcutControl::new(preferences.shortcut_enabled),
            preferences: Signal::new(preferences),
            vocabulary: TextEditingController::with_text(
                rambler::models::load_vocabulary_source().unwrap_or_default(),
            ),
            vocabulary_status: Signal::new(String::new()),
            settings_status: Signal::new(String::new()),
            model_status: Signal::new(model_download::status().unwrap_or_default()),
            download: Signal::new(Download::Idle),
            model_check: Signal::new(String::new()),
            hands_free: Signal::new(false),
            hovered: Signal::new(false),
            hover_change: Default::default(),
            window_focused: Default::default(),
            starts_with_computer: Signal::new(startup::starts_with_computer()),
            placement: Placement::default(),
            room: Default::default(),
        }
    }

    /// The window size while the indicator is showing.
    fn pill_window(&self) -> Size {
        if self.placement.keeps_size.get() {
            pill::LARGEST
        } else {
            self.room.size()
        }
    }

    /// Shows a problem on the indicator for a while.
    fn fail(&self, message: String) {
        self.error.set(message.clone());
        clear_later(self, self.error.clone(), message);
    }

    fn notify(&self, message: String) {
        self.notice.set(message.clone());
        clear_later(self, self.notice.clone(), message);
    }
}

/// Applies the native style that keeps focus in the user's app. Showing the
/// window resets the style, so this waits until the window is visible.
fn keep_passive(state: &State) {
    let applied = overlay::set_passive(
        state.view.get() == View::Pill,
        // Without a taskbar button, a covered window could not be found.
        !state.preferences.get().always_on_top,
        // The rest of the window lets clicks through to the app below.
        (state.view.get() == View::Pill && state.placement.keeps_size.get())
            .then(|| (state.room.size(), pill::LARGEST)),
    );
    if !applied && !state.placement.waits_for_window.replace(true) {
        let next = state.clone();
        state.motion.after(Duration::from_millis(50), move || {
            next.placement.waits_for_window.set(false);
            keep_passive(&next);
        });
    }
}

fn clear_later(state: &State, signal: Signal<String>, message: String) {
    state.motion.after(Duration::from_secs(6), move || {
        if signal.get_untracked() == message {
            signal.set(String::new());
        }
    });
}

#[derive(Clone, Copy)]
struct Palette {
    text: Color,
    muted: Color,
    surface: Color,
    soft: Color,
    strong: Color,
    border: Color,
    accent: Color,
    accent_soft: Color,
    danger: Color,
    success: Color,
    success_soft: Color,
    dark: bool,
}

impl Palette {
    fn light() -> Self {
        Self {
            text: rgb(0x17, 0x18, 0x17),
            muted: rgb(0x6f, 0x71, 0x6f),
            surface: Color::WHITE,
            soft: rgb(0xf2, 0xf3, 0xf2),
            strong: rgb(0xe8, 0xe9, 0xe8),
            border: Color::rgba(0, 0, 0, 23),
            accent: rgb(0x31, 0x5f, 0xdb),
            accent_soft: rgb(0xe8, 0xee, 0xff),
            danger: rgb(0xb1, 0x2f, 0x2a),
            success: rgb(0x27, 0x7c, 0x43),
            success_soft: rgb(0xe5, 0xf3, 0xe9),
            dark: false,
        }
    }

    fn dark() -> Self {
        Self {
            text: rgb(0xf1, 0xf3, 0xf1),
            muted: rgb(0xa7, 0xaa, 0xa7),
            surface: rgb(0x20, 0x22, 0x20),
            soft: rgb(0x2d, 0x30, 0x2d),
            strong: rgb(0x35, 0x38, 0x35),
            border: Color::rgba(255, 255, 255, 28),
            accent: rgb(0x91, 0xac, 0xff),
            accent_soft: rgb(0x29, 0x37, 0x5f),
            danger: rgb(0xff, 0x93, 0x8b),
            success: rgb(0x7b, 0xd5, 0x98),
            success_soft: rgb(0x25, 0x3d, 0x2d),
            dark: true,
        }
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::rgba(r, g, b, 255)
}

#[derive(Clone)]
struct ThemedIcon {
    light: ImageHandle,
    dark: ImageHandle,
}

impl ThemedIcon {
    fn load(bytes: &'static [u8]) -> Self {
        Self::with_colors(bytes, [23, 24, 23], [241, 243, 241])
    }

    fn with_colors(bytes: &'static [u8], light: [u8; 3], dark: [u8; 3]) -> Self {
        Self {
            light: tint(bytes, light),
            dark: tint(bytes, dark),
        }
    }

    fn widget(&self, p: Palette, size: f32) -> Widget {
        self.with_light_foreground(p.dark, size)
    }

    fn on_accent(&self, p: Palette, size: f32) -> Widget {
        self.with_light_foreground(!p.dark, size)
    }

    fn with_light_foreground(&self, light: bool, size: f32) -> Widget {
        let image = if light { &self.dark } else { &self.light };
        Image::new(image.clone())
            .width(size)
            .height(size)
            .fit(BoxFit::Contain)
            .into()
    }
}

fn tint(bytes: &'static [u8], color: [u8; 3]) -> ImageHandle {
    let source = ImageHandle::embedded(bytes).expect("icon PNG");
    let decoded = source.decoded();
    let mut pixels = decoded.pixels().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if pixel[3] != 0 {
            pixel[..3].copy_from_slice(&color);
        }
    }
    ImageHandle::from_rgba8(decoded.width(), decoded.height(), pixels).expect("tinted icon")
}

#[derive(Clone)]
struct Icons {
    copy: ThemedIcon,
    check: ThemedIcon,
    done: ThemedIcon,
    mic: ThemedIcon,
    settings: ThemedIcon,
    close: ThemedIcon,
    download: ThemedIcon,
    back: ThemedIcon,
}

impl Icons {
    fn load() -> Self {
        macro_rules! icon {
            ($file:literal) => {
                ThemedIcon::load(include_bytes!(concat!(
                    "../assets/icons/rounded/",
                    $file,
                    ".png"
                )))
            };
        }
        Self {
            copy: icon!("content_copy"),
            check: ThemedIcon::with_colors(
                include_bytes!("../assets/icons/rounded/check.png"),
                [39, 124, 67],
                [123, 213, 152],
            ),
            done: icon!("check"),
            mic: icon!("mic"),
            settings: icon!("settings"),
            close: icon!("close"),
            download: icon!("download"),
            back: icon!("arrow_back"),
        }
    }
}

fn main() {
    startup::use_parent_terminal();
    if std::env::var_os("RAMBLER_CAPTURE").is_none() && !startup::is_only_copy() {
        eprintln!("Rambler is already running.");
        return;
    }
    let state = State::new();
    let icons = Icons::load();
    let controller = RecordingController::start();
    ctrl_shortcut::start(controller.commands(), state.shortcut.clone());
    let app = create_application(state.clone(), icons, controller);
    if std::env::var_os("RAMBLER_CAPTURE").is_none() {
        state.delivers.set(true);
        state.placement.keeps_size.set(overlay::CAN_LIMIT_AREA);
        if state.preferences.get().paste {
            output::prepare();
        }
    }
    // Visual QA uses the same success animation without changing the clipboard
    // or loading either model.
    if std::env::var_os("RAMBLER_CAPTURE").is_some()
        && std::env::var_os("RAMBLER_CAPTURE_COPY").is_some()
    {
        state.transcript.set("Copy animation preview".into());
        state.hovered.set(true);
        let motion = state.motion.clone();
        app.spawn_into(
            async {
                tokio::time::sleep(Duration::from_millis(250)).await;
            },
            move |result, _| {
                if result.is_ok() {
                    motion.copied();
                }
            },
        );
    }
    show_requested_state(&state);
    spawn_capture_if_requested(app.simulation(), Pill::of(&state).size());
    incular::run(app).expect("native Rambler application");
}

fn create_application(state: State, icons: Icons, controller: RecordingController) -> Application {
    let handle_slot = Rc::new(RefCell::new(None::<WindowHandle>));
    let started = Cell::new(false);
    let window_state = state.clone();
    let window_commands = controller.commands();
    let window_handle = handle_slot.clone();
    let app = Application::new_with_options(
        window_options(pill::IDLE, state.preferences.get().always_on_top),
        move |cx| {
            if !started.replace(true) {
                listen(cx, controller.clone(), window_state.clone());
            }
            build(
                cx,
                window_state.clone(),
                icons.clone(),
                window_commands.clone(),
                window_handle.clone(),
            )
        },
    )
    .expect("Rambler window");
    *handle_slot.borrow_mut() = Some(
        app.window_handle(app.primary_window())
            .expect("Rambler window handle"),
    );
    app
}

fn window_options(size: Size, always_on_top: bool) -> WindowOptions {
    WindowOptions {
        title: "Rambler".into(),
        initial_logical_size: size,
        minimum_logical_size: Some(size),
        maximum_logical_size: Some(size),
        // Retained content owns the fixed sizes. This also reconciles late
        // native configure events when the size changes quickly.
        size_policy: WindowSizePolicy::Content,
        resizable: true,
        decorations: false,
        transparency_mode: TransparencyMode::Transparent,
        background_color: Color::TRANSPARENT,
        window_level: window_level(always_on_top),
        ..WindowOptions::default()
    }
}

fn window_level(always_on_top: bool) -> WindowLevel {
    if always_on_top {
        WindowLevel::AlwaysOnTop
    } else {
        WindowLevel::Normal
    }
}

fn listen(cx: &BuildContext, controller: RecordingController, state: State) {
    cx.spawn_blocking(
        move || controller.next_event().map(|event| (event, controller)),
        move |result, runtime| {
            if let Ok(Some((event, controller))) = result {
                apply_event(event, &state);
                listen_again(runtime, controller, state);
            }
        },
    );
}

fn listen_again(runtime: &mut Runtime, controller: RecordingController, state: State) {
    runtime.spawn_blocking(
        move || controller.next_event().map(|event| (event, controller)),
        move |result, runtime| {
            if let Ok(Some((event, controller))) = result {
                apply_event(event, &state);
                listen_again(runtime, controller, state);
            }
        },
    );
}

fn apply_event(event: RecordingEvent, state: &State) {
    match event {
        RecordingEvent::Started { hands_free } => {
            state.motion.reset_copy();
            state.error.set(String::new());
            state.notice.set(String::new());
            state.hands_free.set(hands_free);
            state.phase.set(Phase::Recording);
        }
        RecordingEvent::Phase(value) => {
            state.phase.set(value);
        }
        RecordingEvent::Transcript(value) => {
            state.transcript.set(value.clone());
            state.motion.reset_copy();
            if state.delivers.get() {
                deliver(state, value);
            }
        }
        RecordingEvent::Error(value) => state.fail(value),
    }
}

/// Hands a transcript to the app the user is working in.
fn deliver(state: &State, text: String) {
    // On some systems clicking the indicator focuses it. Pasting would then go
    // nowhere, so leave the text ready to be pasted by hand.
    let paste = state.preferences.get().paste
        && !(state.window_focused.get() && state.view.get() == View::Pill);
    let done = state.clone();
    state.motion.background(
        move || {
            if paste {
                output::paste(&text)
                    .map(|()| true)
                    .inspect_err(|error| eprintln!("Could not paste: {error}"))
                    .or(Ok(false))
            } else {
                output::copy(&text).map(|()| false)
            }
        },
        move |result: Result<bool, String>, _| match result {
            Ok(true) => {}
            Ok(false) => done.notify(format!("Copied. Press {} to paste it.", output::PASTE_KEYS)),
            Err(error) => done.fail(error),
        },
    );
}

fn start_download(state: &State) {
    if matches!(state.download.get(), Download::Running { .. }) {
        return;
    }
    state.error.set(String::new());
    state.download.set(Download::Running { done: 0, total: 0 });
    let events = model_download::start();
    let state = state.clone();
    state.motion.clone().background(
        move || (events.recv().ok(), events),
        move |(event, events), runtime| follow_download(runtime, event, events, state),
    );
}

fn follow_download(
    runtime: &mut Runtime,
    event: Option<DownloadEvent>,
    events: Receiver<DownloadEvent>,
    state: State,
) {
    match event {
        Some(DownloadEvent::Progress { done, total }) => {
            state.download.set(Download::Running { done, total });
            runtime.spawn_blocking(
                move || (events.recv().ok(), events),
                move |result, runtime| match result {
                    Ok((event, events)) => follow_download(runtime, event, events, state),
                    Err(_) => finish_download(&state, Some("The download stopped.".into())),
                },
            );
        }
        Some(DownloadEvent::Complete) => {
            finish_download(&state, None);
            state.notify(if state.preferences.get().shortcut_enabled {
                "Ready. Tap Ctrl, then hold it while you speak.".into()
            } else {
                "Ready. Point here and click the microphone.".into()
            });
        }
        Some(DownloadEvent::Error(error)) => finish_download(&state, Some(error)),
        None => finish_download(&state, Some("The download stopped.".into())),
    }
}

fn finish_download(state: &State, error: Option<String>) {
    state
        .model_status
        .set(model_download::status().unwrap_or_default());
    state
        .download
        .set(error.map_or(Download::Idle, Download::Failed));
}

fn build(
    cx: &BuildContext,
    state: State,
    icons: Icons,
    commands: Sender<RecordingCommand>,
    handle: Rc<RefCell<Option<WindowHandle>>>,
) -> Widget {
    state.motion.bind(cx, state.phase.get());
    state.window_focused.set(cx.window_focused());
    let preference = state.preferences.get().theme;
    let palette = match preference {
        ThemePreference::Light => Palette::light(),
        ThemePreference::Dark => Palette::dark(),
        ThemePreference::System if system_prefers_dark(cx) => Palette::dark(),
        ThemePreference::System => Palette::light(),
    };
    let window = UiWindow {
        handle,
        state,
        icons,
        commands,
    };
    let view = window.state.view.get();
    let mut pill = Pill::of(&window.state);
    let expected = match view {
        View::Pill => {
            pill = window.state.room.present(pill, &window.state.motion);
            window.state.room.follow(pill.size(), &window.state.motion);
            window.state.pill_window()
        }
        View::Settings => {
            window.state.room.leave();
            SETTINGS
        }
    };
    keep_passive(&window.state);
    let viewport = cx.viewport();
    let tolerance = 1.0 / cx.scale_factor() as f32;
    let resized = (viewport.width - expected.width).abs() > tolerance
        || (viewport.height - expected.height).abs() > tolerance;
    if resized || window.state.placement.fitted.get() != Some(expected) {
        // The content decides the size, and a late compositor configure may
        // restore an earlier one. Reconcile after this build, accepting one
        // physical pixel of rounding.
        let reconcile = window.clone();
        cx.spawn_into(async {}, move |result, _| {
            if result.is_ok() {
                reconcile.fit();
            }
        });
    }
    let page_opacity = window.state.motion.page_opacity.clone();
    let content = match view {
        View::Settings => settings(window, palette),
        View::Pill => pill::view(window, pill),
    };
    // Incular does not assume a text direction, and Rambler's UI is English only.
    Directionality::new(
        TextDirection::Ltr,
        FadeTransition::new(page_opacity, content),
    )
    .into()
}

fn system_prefers_dark(cx: &BuildContext) -> bool {
    #[cfg(target_os = "linux")]
    {
        static DARK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *DARK.get_or_init(|| {
            let gtk_theme = std::env::var("GTK_THEME").unwrap_or_default();
            if gtk_theme.to_ascii_lowercase().contains("dark") {
                return true;
            }
            std::process::Command::new("gsettings")
                .args(["get", "org.gnome.desktop.interface", "color-scheme"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .is_some_and(|output| {
                    String::from_utf8_lossy(&output.stdout)
                        .to_ascii_lowercase()
                        .contains("dark")
                })
                || cx.brightness() == Brightness::Dark
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        cx.brightness() == Brightness::Dark
    }
}

fn progress_bar(fraction: f32, p: Palette) -> Widget {
    let bar = |color, child: Option<Widget>| {
        let bar = Container::new().height(SPACE_XS).decoration(
            BoxDecoration::new()
                .color(color)
                .border_radius(BorderRadius::circular(SPACE_XS / 2.0)),
        );
        match child {
            Some(child) => bar.child(child),
            None => bar,
        }
    };
    let filled = FractionallySizedBox::new(bar(p.accent, None))
        .width_factor(fraction.clamp(0.02, 1.0))
        .alignment(Alignment::CENTER_LEFT);
    bar(p.strong, Some(filled.into())).into()
}

/// Text that ends in an ellipsis when it needs more than `lines` lines.
fn label(
    value: impl Into<String>,
    size: f32,
    color: Color,
    weight: FontWeight,
    lines: usize,
) -> Widget {
    Text::new(value)
        .style(
            TextStyle::new()
                .font_size(size)
                .font_weight(weight)
                .color(color),
        )
        .max_lines(Some(lines))
        .overflow(TextOverflow::Ellipsis)
        .into()
}

fn settings(window: UiWindow, p: Palette) -> Widget {
    let state = window.state.clone();
    let icons = window.icons.clone();
    let back_window = window.clone();
    let back = Semantics::new(round_button(
        "Back",
        &state.motion,
        icons.back.widget(p, ACTION_ICON),
        p.surface,
        true,
        move || {
            back_window.show(View::Pill);
        },
    ))
    .button(true)
    .label("Back")
    .enabled(true)
    .into();
    let quit_window = window.clone();
    let quit = action_button(None, "Quit", p, false, true, &state.motion, move || {
        if let Some(handle) = quit_window.handle.borrow().as_ref()
            && let Err(error) = handle.close()
        {
            quit_window
                .state
                .fail(format!("Could not close Rambler: {error}"));
        }
    });
    let header = Container::new()
        .height(56.0)
        .padding(EdgeInsets::symmetric(SPACE_SM, 0.0))
        .child(
            Row::new([
                back,
                Expanded::new(text("Settings", 16.0, p.text, FontWeight::W600)).into(),
                text(
                    state.settings_status.get(),
                    12.0,
                    p.success,
                    FontWeight::W500,
                ),
                quit,
            ])
            .spacing(SPACE_SM)
            .cross_axis_alignment(CrossAxisAlignment::Center),
        );

    let current = state.preferences.get();
    let shortcut_state = state.clone();
    let paste_state = state.clone();
    let dictation = card(
        [
            setting_row(
                "Ctrl shortcut",
                "Tap Ctrl, then hold it and speak. Esc cancels.",
                switch(current.shortcut_enabled, p)
                    .on_changed(move |value| {
                        let mut next = shortcut_state.preferences.get();
                        next.shortcut_enabled = value;
                        persist(&shortcut_state, next);
                    })
                    .into(),
                p,
            ),
            setting_row(
                "Paste automatically",
                "Put the text at your cursor, not only on the clipboard.",
                switch(current.paste, p)
                    .on_changed(move |value| {
                        let mut next = paste_state.preferences.get();
                        next.paste = value;
                        persist(&paste_state, next);
                        if value && paste_state.delivers.get() {
                            output::prepare();
                        }
                    })
                    .into(),
                p,
            ),
        ],
        p,
    );

    let save_state = state.clone();
    let vocabulary = state.vocabulary.clone();
    let vocabulary_error = state.vocabulary_status.get();
    let vocabulary = card(
        [
            setting_row(
                "Vocabulary",
                if vocabulary_error.is_empty() {
                    "Names and words to spell your way, one per line.".into()
                } else {
                    vocabulary_error
                },
                action_button(
                    state
                        .motion
                        .confirmed("Save")
                        .then(|| icons.check.widget(p, ACTION_ICON)),
                    "Save",
                    p,
                    false,
                    true,
                    &state.motion,
                    move || {
                        match rambler::models::save_vocabulary_source(&vocabulary.text()) {
                            Ok(()) => {
                                save_state.motion.confirm("Save");
                                save_state.vocabulary_status.set(String::new())
                            }
                            Err(error) => save_state.vocabulary_status.set(format!("{error:#}")),
                        };
                    },
                ),
                p,
            ),
            TextArea::new(state.vocabulary.clone())
                .size(Size::new(0.0, 84.0))
                .style(TextFieldStyle {
                    background: Some(p.surface),
                    foreground: Some(p.text),
                    placeholder_color: Some(p.muted),
                    border: Some(Border::new(1.0, p.border)),
                    border_focused: Some(Border::new(1.0, p.accent)),
                    border_radius: Some(SPACE_SM),
                    padding: Some(EdgeInsets::all(SPACE_SM)),
                })
                .placeholder("Fanisus\nRambler Desktop\nQwen3-ASR")
                .into(),
        ],
        p,
    );

    let always_state = state.clone();
    let always_window = window.clone();
    let theme = setting_row(
        "Theme",
        "",
        Row::new([
            theme_button("System", ThemePreference::System, &state, p),
            theme_button("Light", ThemePreference::Light, &state, p),
            theme_button("Dark", ThemePreference::Dark, &state, p),
        ])
        .spacing(SPACE_XS)
        .main_axis_size(MainAxisSize::Min)
        .into(),
        p,
    );
    let always_on_top = setting_row(
        "Always on top",
        "Keep the indicator above other windows.",
        switch(current.always_on_top, p)
            .on_changed(move |value| {
                if let Some(handle) = always_window.handle.borrow().as_ref()
                    && let Err(error) = handle.set_window_level(window_level(value))
                {
                    always_state.fail(format!("Could not change window level: {error}"));
                    return;
                }
                let mut next = always_state.preferences.get();
                next.always_on_top = value;
                persist(&always_state, next);
            })
            .into(),
        p,
    );
    let startup_state = state.clone();
    let startup = setting_row(
        "Start with your computer",
        "Be ready as soon as you sign in.",
        switch(state.starts_with_computer.get(), p)
            .on_changed(move |value| {
                if let Err(error) = startup::set_starts_with_computer(value) {
                    startup_state.fail(format!("{error:#}"));
                }
                startup_state
                    .starts_with_computer
                    .set(startup::starts_with_computer());
            })
            .into(),
        p,
    );
    let appearance = card([theme, always_on_top, startup], p);

    let installed = state.model_status.get().installed();
    let models = models_card(&state, &icons, p);
    // Setup comes first until it is done, then makes room for everyday settings.
    let mut sections = if installed {
        vec![dictation, vocabulary, appearance, models]
    } else {
        vec![models, dictation, vocabulary, appearance]
    };
    if !state.error.get().is_empty() {
        sections.insert(0, text(state.error.get(), 12.0, p.danger, FontWeight::W500));
    }
    sections.push(
        Column::new([
            text(
                concat!(
                    "Rambler ",
                    env!("CARGO_PKG_VERSION"),
                    " runs entirely on this computer."
                ),
                11.0,
                p.muted,
                FontWeight::W400,
            ),
            text(
                "Qwen3-ASR and S1-mini by Superwhisper",
                11.0,
                p.muted,
                FontWeight::W400,
            ),
        ])
        .spacing(SPACE_XS)
        .into(),
    );
    let content = SingleChildScrollView::new(
        Column::new(sections)
            .spacing(SPACE_SM)
            .cross_axis_alignment(CrossAxisAlignment::Stretch),
    )
    .padding(EdgeInsets {
        left: SPACE_MD,
        right: SPACE_MD,
        top: 0.0,
        bottom: SPACE_MD,
    });

    Container::new()
        .width(SETTINGS.width)
        .height(SETTINGS.height)
        .padding(EdgeInsets::all(WINDOW_INSET))
        .child(
            Container::new()
                .decoration(
                    BoxDecoration::new()
                        .color(p.surface)
                        .border(Border::new(1.0, p.border))
                        .border_radius(BorderRadius::circular(20.0)),
                )
                .clip_behavior(Clip::AntiAlias)
                .child(Column::new([
                    WindowDragRegion::new(header).into(),
                    Widget::from(Expanded::new(content)),
                ])),
        )
        .into()
}

fn models_card(state: &State, icons: &Icons, p: Palette) -> Widget {
    let model = state.model_status.get();
    let installed = model.installed();
    let download = state.download.get();
    let downloading = matches!(download, Download::Running { .. });
    let check_error = state.model_check.get();
    let message = match &download {
        Download::Running { .. } => download.progress(),
        Download::Failed(error) => error.clone(),
        Download::Idle if !check_error.is_empty() => check_error,
        Download::Idle if installed => format!("Installed, {} files.", model.total_files),
        Download::Idle => format!(
            "{} of {} files installed. One {} download.",
            model.installed_files,
            model.total_files,
            model_download::DOWNLOAD_SIZE
        ),
    };
    let recheck_state = state.clone();
    let recheck = action_button(
        state
            .motion
            .confirmed("Recheck")
            .then(|| icons.check.widget(p, ACTION_ICON)),
        "Recheck",
        p,
        false,
        !downloading,
        &state.motion,
        move || {
            match model_download::status() {
                Ok(status) => {
                    recheck_state.model_status.set(status);
                    recheck_state.motion.confirm("Recheck");
                    recheck_state.model_check.set(String::new());
                }
                Err(error) => {
                    recheck_state.model_check.set(format!("{error:#}"));
                }
            };
        },
    );
    let mut body = vec![setting_row("Speech models", message, recheck, p)];
    if downloading {
        body.push(progress_bar(download.fraction().unwrap_or(0.0), p));
    } else if !installed {
        let download_state = state.clone();
        body.push(action_button(
            Some(icons.download.on_accent(p, ACTION_ICON)),
            "Download missing",
            p,
            true,
            true,
            &state.motion,
            move || start_download(&download_state),
        ));
    }
    card(body, p)
}

fn round_button(
    label: &'static str,
    motion: &Motion,
    child: Widget,
    background: Color,
    enabled: bool,
    tap: impl Fn() + 'static,
) -> Widget {
    let visual = Container::new()
        .width(ROUND_BUTTON)
        .height(ROUND_BUTTON)
        .alignment(Alignment::CENTER)
        .decoration(
            BoxDecoration::new()
                .color(background)
                .border_radius(BorderRadius::circular(ROUND_BUTTON / 2.0)),
        )
        .child(if enabled {
            child
        } else {
            Opacity::new(0.45, child).into()
        });
    motion.interactive(label, visual.into(), enabled, tap)
}

fn card(body: impl IntoIterator<Item = Widget>, p: Palette) -> Widget {
    Container::new()
        .padding(EdgeInsets::all(SPACE_MD))
        .decoration(
            BoxDecoration::new()
                .color(p.soft)
                .border_radius(BorderRadius::circular(SPACE_MD)),
        )
        .child(
            Column::new(body.into_iter().collect::<Vec<_>>())
                .spacing(SPACE_MD)
                .cross_axis_alignment(CrossAxisAlignment::Stretch),
        )
        .into()
}

fn switch(on: bool, p: Palette) -> Switch {
    let off = if p.dark {
        rgb(0x5c, 0x5f, 0x5c)
    } else {
        rgb(0x8b, 0x8e, 0x8b)
    };
    Switch::new(on)
        .active_track_color(p.accent)
        .inactive_track_color(off)
        .inactive_thumb_color(Color::WHITE)
}

fn setting_row(
    title: impl Into<String>,
    description: impl Into<String>,
    control: Widget,
    p: Palette,
) -> Widget {
    let description = description.into();
    let mut lines = vec![text(title, 13.0, p.text, FontWeight::W500)];
    if !description.is_empty() {
        lines.push(text(description, 11.5, p.muted, FontWeight::W400));
    }
    Row::new([
        Expanded::new(
            Column::new(lines)
                .spacing(SPACE_XS)
                .cross_axis_alignment(CrossAxisAlignment::Start),
        )
        .into(),
        control,
    ])
    .spacing(SPACE_MD)
    .cross_axis_alignment(CrossAxisAlignment::Center)
    .into()
}

fn theme_button(label: &'static str, theme: ThemePreference, state: &State, p: Palette) -> Widget {
    let selected = state.preferences.get().theme == theme;
    let next_state = state.clone();
    state.motion.interactive(
        label,
        Container::new()
            .height(ACTION_HEIGHT)
            .padding(EdgeInsets::symmetric(SPACE_MD, 0.0))
            .alignment(Alignment::CENTER)
            .decoration(
                BoxDecoration::new()
                    .color(if selected { p.accent_soft } else { p.strong })
                    .border_radius(BorderRadius::circular(SPACE_MD)),
            )
            .child(text(
                label,
                11.0,
                if selected { p.accent } else { p.text },
                FontWeight::W500,
            ))
            .into(),
        true,
        move || {
            let mut next = next_state.preferences.get();
            next.theme = theme;
            persist(&next_state, next);
        },
    )
}

fn persist(state: &State, next: Preferences) {
    state.shortcut.set_enabled(next.shortcut_enabled);
    match next.save() {
        Ok(()) => {
            state.settings_status.set("Saved".into());
            clear_later(state, state.settings_status.clone(), "Saved".into());
        }
        Err(error) => state.fail(format!("Could not save: {error:#}")),
    };
    state.preferences.set(next);
}

fn action_button(
    icon: Option<Widget>,
    label: &'static str,
    p: Palette,
    primary: bool,
    enabled: bool,
    motion: &Motion,
    tap: impl Fn() + 'static,
) -> Widget {
    let confirmed = motion.confirmed(label);
    let visual = Container::new()
        .height(ACTION_HEIGHT)
        .padding(EdgeInsets::symmetric(SPACE_MD, 0.0))
        .decoration(
            BoxDecoration::new()
                .color(if confirmed {
                    p.success_soft
                } else if primary {
                    p.accent
                } else {
                    p.strong
                })
                .border_radius(BorderRadius::circular(SPACE_MD)),
        )
        .alignment(Alignment::CENTER)
        .child(
            Row::new(
                icon.into_iter()
                    .chain([text(
                        label,
                        11.0,
                        if confirmed {
                            p.success
                        } else if primary {
                            if p.dark {
                                Palette::light().text
                            } else {
                                Color::WHITE
                            }
                        } else {
                            p.text
                        },
                        FontWeight::W600,
                    )])
                    .collect::<Vec<_>>(),
            )
            .spacing(SPACE_SM)
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .main_axis_size(MainAxisSize::Min),
        );
    let visual: Widget = visual.into();
    motion.interactive(
        label,
        if enabled {
            visual
        } else {
            Opacity::new(0.45, visual).into()
        },
        enabled,
        tap,
    )
}

fn text(value: impl Into<String>, size: f32, color: Color, weight: FontWeight) -> Widget {
    Text::new(value)
        .style(
            TextStyle::new()
                .font_size(size)
                .font_weight(weight)
                .color(color),
        )
        .into()
}

impl UiWindow {
    fn show(&self, view: View) {
        if self.state.view.get() != view {
            self.state.motion.page_enter();
            self.state.hovered.set(false);
            self.state.view.set(view);
        }
        if view == View::Pill {
            let pill = Pill::of(&self.state);
            self.state.room.follow(pill.size(), &self.state.motion);
        }
        self.fit();
        match view {
            View::Settings => {
                overlay::remember_active_app();
                if let Some(handle) = self.handle.borrow().as_ref() {
                    let _ = handle.request_focus();
                }
            }
            View::Pill => overlay::return_to_active_app(),
        }
    }

    /// Makes the window as large as its content, growing up and to both sides
    /// from the middle of its bottom edge.
    fn fit(&self) {
        let view = self.state.view.get();
        let size = match view {
            View::Pill => self.state.pill_window(),
            View::Settings => SETTINGS,
        };
        keep_passive(&self.state);
        let limits = incular::platform::LogicalSizeLimits::new(Some(size), Some(size))
            .expect("fixed page sizes are valid");
        let handle = self.handle.borrow();
        let Some(handle) = handle.as_ref() else {
            return;
        };
        let position = self.position(handle, size);
        if let Err(error) = handle.set_logical_size_limits(limits) {
            self.state
                .fail(format!("Could not resize Rambler: {error}"));
        }
        // Wayland does not let apps choose their position.
        if let Some(position) = position {
            let _ = handle.set_outer_position(position);
        }
        self.state.placement.fitted.set(Some(size));
    }

    fn position(&self, handle: &WindowHandle, size: Size) -> Option<PhysicalScreenPosition> {
        let placement = &self.state.placement;
        if placement.dragged.replace(false) {
            let observed = handle.observed_state();
            if let (Some(position), Some(outer)) = (observed.outer_position, observed.outer_size) {
                placement.anchor.set(Some(PhysicalScreenPosition::new(
                    position.x + outer.width as i32 / 2,
                    position.y + outer.height as i32,
                )));
            }
        }
        let display = handle
            .current_display()
            .or_else(|| handle.primary_display())?;
        let area = display.physical_work_area.or(display.physical_bounds)?;
        let pixels = |logical: f32| (f64::from(logical) * display.scale_factor).round() as i32;
        let (width, height) = (pixels(size.width), pixels(size.height));
        let (left, top) = (area.origin.x, area.origin.y);
        let (right, bottom) = (left + area.size.width as i32, top + area.size.height as i32);
        let anchor = placement
            .anchor
            .get()
            .unwrap_or(PhysicalScreenPosition::new(
                left + area.size.width as i32 / 2,
                bottom - pixels(SCREEN_MARGIN - WINDOW_INSET),
            ));
        Some(PhysicalScreenPosition::new(
            (anchor.x - width / 2).min(right - width).max(left),
            (anchor.y - height).min(bottom - height).max(top),
        ))
    }

    fn start_drag(&self) {
        if let Some(handle) = self.handle.borrow().as_ref()
            && handle.begin_move_drag().is_ok()
        {
            self.state.placement.dragged.set(true);
        }
    }

    fn sender(&self, command: RecordingCommand) -> impl Fn() + 'static {
        let window = self.clone();
        move || {
            window.state.motion.reset_copy();
            if window.commands.send(command).is_err() {
                window
                    .state
                    .fail("The recording controller stopped unexpectedly.".into());
            }
        }
    }
}

/// Stands in for a voice in screenshots, which record nothing.
fn sample_voice() -> f32 {
    let seconds = std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0.0, |time| (time.as_millis() % 60_000) as f32 / 1_000.0);
    (0.6 + 0.3 * (seconds * 9.0).sin() + 0.15 * (seconds * 23.0).sin()).clamp(0.0, 1.0)
}

/// Visual QA can photograph any state of the indicator without models or a microphone.
fn show_requested_state(state: &State) {
    if std::env::var_os("RAMBLER_CAPTURE").is_none() {
        return;
    }
    // Only this process sees the theme; the saved preference stays as it is.
    if let Ok(theme) = std::env::var("RAMBLER_CAPTURE_THEME") {
        let mut preferences = state.preferences.get();
        preferences.theme = if theme == "light" {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        };
        state.preferences.set(preferences);
    }
    let Ok(requested) = std::env::var("RAMBLER_CAPTURE_STATE") else {
        return;
    };
    let complete = model_download::ModelStatus {
        installed_files: 9,
        total_files: 9,
    };
    let missing = model_download::ModelStatus::default();
    state.model_status.set(match requested.as_str() {
        "setup" | "downloading" => missing,
        _ => complete,
    });
    match requested.as_str() {
        "menu" => {
            state
                .transcript
                .set("Please send the revised project plan to the team before lunch.".into());
            state.hovered.set(true);
        }
        "recording" | "handsfree" => {
            state.hands_free.set(requested == "handsfree");
            state.motion.voice.set(sample_voice);
            state.phase.set(Phase::Recording);
        }
        "processing" => {
            state.phase.set(Phase::Processing);
        }
        "notice" => {
            state
                .notice
                .set(format!("Copied. Press {} to paste it.", output::PASTE_KEYS));
        }
        "error" => {
            state
                .error
                .set("The model worker stopped unexpectedly.".into());
        }
        "downloading" => {
            state.download.set(Download::Running {
                done: 1_020_000_000,
                total: 2_375_000_000,
            });
        }
        _ => {}
    }
}

fn spawn_capture_if_requested(simulation: incular::testing::Simulation, pill: Size) {
    let Ok(path) = std::env::var("RAMBLER_CAPTURE") else {
        return;
    };
    let open_settings = std::env::var_os("RAMBLER_CAPTURE_SETTINGS").is_some();
    let roundtrip = std::env::var_os("RAMBLER_CAPTURE_ROUNDTRIP").is_some();
    let exit = std::env::var_os("RAMBLER_CAPTURE_EXIT").is_some();
    let sequence = std::env::var("RAMBLER_CAPTURE_SEQUENCE").ok();
    let scroll = std::env::var("RAMBLER_CAPTURE_SCROLL")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(0.0);
    std::thread::spawn(move || {
        let result = (|| -> anyhow::Result<()> {
            capture_at_size(&simulation, pill)?;
            if let Some(directory) = &sequence {
                std::fs::create_dir_all(directory)?;
                let until = Instant::now() + Duration::from_millis(3600);
                let mut index = 0;
                while Instant::now() < until {
                    let frame = simulation.capture()?;
                    image::save_buffer(
                        std::path::Path::new(directory).join(format!("{index:03}.png")),
                        frame.pixels(),
                        frame.width(),
                        frame.height(),
                        image::ColorType::Rgba8,
                    )?;
                    index += 1;
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
            let open = || -> anyhow::Result<()> {
                // Setup already offers settings. Otherwise point at the pill.
                if pill == pill::IDLE {
                    simulation.move_mouse_to(Offset::new(pill.width / 2.0, pill.height / 2.0))?;
                    capture_at_size(&simulation, pill::MENU)?;
                }
                simulation.click("Settings")?;
                capture_at_size(&simulation, SETTINGS)?;
                Ok(())
            };
            if roundtrip {
                for _ in 0..5 {
                    open()?;
                    simulation.click("Back")?;
                    capture_at_size(&simulation, pill)?;
                }
            }
            let frame = if open_settings {
                open()?;
                if scroll != 0.0 {
                    simulation
                        .move_mouse_to(Offset::new(SETTINGS.width / 2.0, SETTINGS.height / 2.0))?;
                    simulation.scroll(Offset::new(0.0, scroll))?;
                }
                capture_at_size(&simulation, SETTINGS)?
            } else {
                capture_at_size(&simulation, pill)?
            };
            let overflowing = shows_overflow(frame.pixels());
            image::save_buffer(
                path,
                frame.pixels(),
                frame.width(),
                frame.height(),
                image::ColorType::Rgba8,
            )?;
            anyhow::ensure!(!overflowing, "some content does not fit its container");
            Ok(())
        })();
        if let Err(error) = &result {
            eprintln!("Rambler capture failed: {error:#}");
        }
        if exit {
            std::process::exit(i32::from(result.is_err()));
        }
    });
}

/// Debug builds of Incular mark content that does not fit with yellow stripes,
/// a color Rambler does not use.
fn shows_overflow(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 180 && pixel[1] > 180 && pixel[2] < 80)
        .count()
        > 4
}

fn capture_at_size(
    simulation: &incular::testing::Simulation,
    logical: Size,
) -> anyhow::Result<incular::testing::Screenshot> {
    // Native resize completion is asynchronous. Inspect actual frames instead
    // of relying on a fixed number of redraws or a timing-dependent sleep.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut settled = false;
    loop {
        let frame = simulation.capture()?;
        let scale = simulation.scale_factor()? as f32;
        // Content sizing can round outward on fractional-scale desktops.
        let matches = (frame.width() as f32 - logical.width * scale).abs() <= 3.0
            && (frame.height() as f32 - logical.height * scale).abs() <= 3.0;
        if matches && settled {
            return Ok(frame);
        }
        settled = matches;
        if Instant::now() >= deadline {
            anyhow::bail!(
                "window did not resize to {} × {}; last capture was {} × {}",
                logical.width,
                logical.height,
                frame.width(),
                frame.height(),
            );
        }
    }
}
