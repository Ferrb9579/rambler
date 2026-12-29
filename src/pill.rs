//! The small indicator that floats at the bottom of the screen. It is a sliver
//! while idle and grows only for as long as there is something to show.

use super::*;
use crate::motion::BARS;
use incular::animation::Curve;
use incular::widgets::{
    AnimatedContainer, AnimatedSwitcher, ClipRRect, IgnorePointer, KeyedSubtree, OverflowBox, Stack,
};

/// Window sizes include `WINDOW_INSET` around the visible pill.
pub(crate) const IDLE: Size = window_size(44.0, 10.0);
pub(crate) const MENU: Size = window_size(108.0, 36.0);
const HOLD: Size = window_size(76.0, 28.0);
const HANDS_FREE: Size = window_size(112.0, 28.0);
const SETUP: Size = window_size(212.0, 36.0);
const DOWNLOAD: Size = window_size(212.0, 36.0);
const MESSAGE: Size = window_size(280.0, 44.0);

/// Large enough for every pill.
pub(crate) const LARGEST: Size = MESSAGE;

const MENU_BUTTON: f32 = 28.0;
const MENU_ICON: f32 = 18.0;
const CONTROL: f32 = 20.0;
const CONTROL_ICON: f32 = 14.0;
/// Softly rounded corners. A control follows the corner it sits in.
const RADIUS: f32 = 10.0;
const IDLE_RADIUS: f32 = 4.0;
const CONTROL_RADIUS: f32 = 6.0;
const BAR_WIDTH: f32 = 2.5;
const BAR_HEIGHT: f32 = 16.0;

/// How long the pill takes to change its shape, and its content to fade.
const RESHAPE: Duration = Duration::from_millis(220);
const FADE: Duration = Duration::from_millis(140);

const fn window_size(width: f32, height: f32) -> Size {
    Size {
        width: width + WINDOW_INSET * 2.0,
        height: height + WINDOW_INSET * 2.0,
    }
}

/// Gives the pill room to change its shape. The window grows before the pill
/// does, and shrinks only once the pill has.
#[derive(Clone)]
pub(crate) struct Room {
    shown: Rc<RefCell<Option<Pill>>>,
    /// Whether the last pill was just drawn once more.
    refreshed: Signal<bool>,
    refreshing: Rc<Cell<bool>>,
    target: Rc<Cell<Option<Size>>>,
    size: Rc<Cell<Size>>,
    changes: Rc<Cell<u64>>,
    /// The last change whose animation has ended.
    settled: Signal<u64>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            shown: Default::default(),
            refreshed: Signal::new(false),
            refreshing: Default::default(),
            target: Default::default(),
            size: Rc::new(Cell::new(IDLE)),
            changes: Default::default(),
            settled: Signal::new(0),
        }
    }
}

impl Room {
    /// The pill to draw now. Animations count from the last drawn frame, which
    /// may be long ago. So the last pill is drawn once more before it changes.
    pub(crate) fn present(&self, pill: Pill, motion: &Motion) -> Pill {
        let refreshed = self.refreshed.get();
        let changes = self
            .shown
            .borrow()
            .as_ref()
            .filter(|shown| shown.name() != pill.name())
            .cloned();
        if let Some(shown) = changes
            && !refreshed
            && !motion.is_reduced()
        {
            if self.refreshing.get() {
                return shown;
            }
            let room = self.clone();
            let scheduled = motion.after(Duration::ZERO, move || {
                room.refreshing.set(false);
                room.refreshed.set(true);
            });
            if scheduled.is_some() {
                self.refreshing.set(true);
                return shown;
            }
        }
        if refreshed {
            let refreshed = self.refreshed.clone();
            motion.after(Duration::ZERO, move || {
                refreshed.set(false);
            });
        }
        self.shown.replace(Some(pill.clone()));
        pill
    }

    /// The window size for a pill of the size `target`.
    pub(crate) fn follow(&self, target: Size, motion: &Motion) -> Size {
        // Builds again once the animation has ended.
        self.settled.get();
        let previous = self.target.replace(Some(target));
        if previous == Some(target) {
            return self.size.get();
        }
        let change = self.changes.get().wrapping_add(1);
        self.changes.set(change);
        let room = self.clone();
        let scheduled = previous.is_some()
            && !motion.is_reduced()
            && motion
                .after(RESHAPE + Duration::from_millis(40), move || {
                    if room.changes.get() == change {
                        room.size.set(target);
                        room.settled.set(change);
                    }
                })
                .is_some();
        self.size.set(if scheduled {
            let size = self.size.get();
            Size {
                width: size.width.max(target.width),
                height: size.height.max(target.height),
            }
        } else {
            target
        });
        self.size.get()
    }

    /// The next pill appears at once, without growing out of the last one.
    pub(crate) fn leave(&self) {
        self.shown.replace(None);
        self.target.set(None);
        self.changes.set(self.changes.get().wrapping_add(1));
    }

    #[cfg(test)]
    pub(crate) fn shows(&self, pill: &Pill) -> bool {
        self.shown.borrow().as_ref() == Some(pill)
    }

    pub(crate) fn size(&self) -> Size {
        self.size.get()
    }
}

/// What the indicator shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Pill {
    Idle,
    /// The pointer is over the idle indicator.
    Menu,
    Listening {
        hands_free: bool,
    },
    Working,
    Setup,
    Downloading(f32),
    Message {
        text: String,
        kind: MessageKind,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MessageKind {
    Notice,
    Error,
    DownloadFailed,
}

impl Pill {
    pub(crate) fn of(state: &State) -> Self {
        match state.phase.get() {
            Phase::Recording => {
                return Self::Listening {
                    hands_free: state.hands_free.get(),
                };
            }
            Phase::Processing => return Self::Working,
            Phase::Ready => {}
        }
        match state.download.get() {
            download @ Download::Running { .. } => {
                return Self::Downloading(download.fraction().unwrap_or(0.0));
            }
            Download::Failed(text) => {
                return Self::Message {
                    text,
                    kind: MessageKind::DownloadFailed,
                };
            }
            Download::Idle => {}
        }
        for (text, kind) in [
            (state.error.get(), MessageKind::Error),
            (state.notice.get(), MessageKind::Notice),
        ] {
            if !text.is_empty() {
                return Self::Message { text, kind };
            }
        }
        if !state.model_status.get().installed() {
            Self::Setup
        } else if state.hovered.get() {
            Self::Menu
        } else {
            Self::Idle
        }
    }

    pub(crate) fn size(&self) -> Size {
        match self {
            Self::Idle => IDLE,
            Self::Menu => MENU,
            Self::Listening { hands_free: true } => HANDS_FREE,
            Self::Listening { hands_free: false } | Self::Working => HOLD,
            Self::Setup => SETUP,
            Self::Downloading(_) => DOWNLOAD,
            Self::Message { .. } => MESSAGE,
        }
    }

    /// Content with another name fades in. Content with the same name updates.
    fn name(&self) -> &str {
        match self {
            Self::Idle => "idle",
            Self::Menu => "menu",
            Self::Listening { hands_free: true } => "hands-free",
            Self::Listening { hands_free: false } | Self::Working => "bars",
            Self::Setup => "setup",
            Self::Downloading(_) => "download",
            Self::Message { text, .. } => text,
        }
    }

    /// What a screen reader says when the indicator changes.
    fn announcement(&self) -> String {
        match self {
            Self::Idle | Self::Menu => "Rambler is ready".into(),
            Self::Listening { .. } => "Listening".into(),
            Self::Working => "Transcribing".into(),
            Self::Setup => "Rambler needs its speech models".into(),
            Self::Downloading(_) => "Downloading speech models".into(),
            Self::Message { text, .. } => text.clone(),
        }
    }
}

pub(crate) fn view(window: UiWindow, pill: Pill) -> Widget {
    // Always dark, so it stands out the same way over every app.
    let p = Palette::dark();
    let state = window.state.clone();
    let size = pill.size();
    let room = state.room.size();
    let inner = Size {
        width: size.width - WINDOW_INSET * 2.0,
        height: size.height - WINDOW_INSET * 2.0,
    };
    let announcement = pill.announcement();
    let (border, radius) = if pill == Pill::Idle {
        (Color::rgba(255, 255, 255, 110), IDLE_RADIUS)
    } else {
        (Color::rgba(255, 255, 255, 40), RADIUS)
    };
    let (reshape, fade) = if state.motion.is_reduced() {
        (Duration::ZERO, Duration::ZERO)
    } else {
        (RESHAPE, FADE)
    };
    let name = ValueKey::new(pill.name().to_owned());
    let content = KeyedSubtree::new(
        name,
        Container::new()
            .width(inner.width)
            .height(inner.height)
            .alignment(Alignment::CENTER)
            .child(content(&window, pill, p)),
    );
    let content = AnimatedSwitcher::new(fade, Some(content.into()))
        .switch_in_curve(Curve::EaseOut)
        .layout_builder(|current, previous| {
            // Buttons that are fading out must not take another click.
            let layer = |child: Widget, ignoring| -> Widget {
                let key = child.key().cloned();
                let layer = IgnorePointer::new(child).ignoring(ignoring).into();
                match key {
                    Some(key) => KeyedSubtree::new(key, layer).into(),
                    None => layer,
                }
            };
            Stack::new(
                previous
                    .into_iter()
                    .map(|child| layer(child, true))
                    .chain(current.map(|child| layer(child, false)))
                    .collect::<Vec<_>>(),
            )
            .alignment(Alignment::CENTER)
            .into()
        });
    // Content keeps its final layout while the pill opens around it.
    let content = ClipRRect::new(
        BorderRadius::circular(radius),
        OverflowBox::new(content)
            .max_width(MESSAGE.width)
            .max_height(MESSAGE.height)
            .alignment(Alignment::CENTER),
    );
    let bar = AnimatedContainer::new(reshape)
        .curve(Curve::EaseOutCubic)
        .width(inner.width)
        .height(inner.height)
        .decoration(
            BoxDecoration::new()
                .color(Color::rgba(0x16, 0x17, 0x16, 245))
                .border(Border::new(BORDER, border))
                .border_radius(BorderRadius::circular(radius)),
        )
        .child(content);

    let enter = state.clone();
    let drag = window.clone();
    MouseRegion::new(
        GestureDetector::new(
            Container::new()
                .width(room.width)
                .height(room.height)
                .padding(EdgeInsets::all(WINDOW_INSET))
                // The window stands on the middle of its bottom edge.
                .alignment(Alignment::BOTTOM_CENTER)
                .child(Semantics::new(bar).label(announcement).live_region(true)),
        )
        .behavior(HitTestBehavior::Opaque)
        .on_pan_start(move |_| drag.start_drag()),
    )
    .on_enter(move |_| set_hovered(&enter, true))
    .on_exit(move |_| set_hovered(&state, false))
    .into()
}

/// The menu closes a moment after the pointer leaves, so that a small slip or
/// the resize itself does not close it.
fn set_hovered(state: &State, hovered: bool) {
    let change = state.hover_change.get().wrapping_add(1);
    state.hover_change.set(change);
    if hovered {
        state.hovered.set(true);
        return;
    }
    let next = state.clone();
    state.motion.after(Duration::from_millis(350), move || {
        if next.hover_change.get() == change {
            next.hovered.set(false);
        }
    });
}

fn content(window: &UiWindow, pill: Pill, p: Palette) -> Widget {
    let state = &window.state;
    let icons = &window.icons;
    match pill {
        // A small blue line marks the indicator as Rambler's.
        Pill::Idle => Container::new()
            .width(14.0)
            .height(2.0)
            .decoration(
                BoxDecoration::new()
                    .color(p.accent)
                    .border_radius(BorderRadius::circular(1.0)),
            )
            .into(),
        Pill::Menu => menu(window, p),
        Pill::Listening { hands_free: false } | Pill::Working => bars(state, p),
        Pill::Listening { hands_free: true } => row([
            control(
                "Cancel",
                state,
                icons.close.widget(p, CONTROL_ICON),
                Color::rgba(255, 255, 255, 60),
                window.sender(RecordingCommand::Cancel),
            ),
            bars(state, p),
            control(
                "Finish",
                state,
                icons.done.on_accent(p, CONTROL_ICON),
                p.accent,
                window.sender(RecordingCommand::Toggle),
            ),
        ]),
        Pill::Setup => {
            let start = state.clone();
            row([
                state.motion.interactive(
                    "Download models",
                    row([
                        icons.download.widget(p, MENU_ICON),
                        label(
                            format!("Set up Rambler ({})", model_download::DOWNLOAD_SIZE),
                            12.0,
                            p.text,
                            FontWeight::W600,
                            1,
                        ),
                    ]),
                    true,
                    move || start_download(&start),
                ),
                settings_button(window, p),
            ])
        }
        Pill::Downloading(fraction) => row([
            Column::new([
                label(
                    format!("Downloading  {:.0}%", fraction * 100.0),
                    11.0,
                    p.text,
                    FontWeight::W600,
                    1,
                ),
                Container::new()
                    .width(150.0)
                    .child(progress_bar(fraction, p))
                    .into(),
            ])
            .spacing(SPACE_XS)
            .main_axis_size(MainAxisSize::Min)
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .into(),
            settings_button(window, p),
        ]),
        Pill::Message { text, kind } => {
            let color = if kind == MessageKind::Notice {
                p.text
            } else {
                p.danger
            };
            let window = window.clone();
            // Settings shows the full text of an error.
            state.motion.interactive(
                if kind == MessageKind::DownloadFailed {
                    "Try again"
                } else {
                    "Details"
                },
                Container::new()
                    .width(MESSAGE.width - WINDOW_INSET * 2.0 - SPACE_LG * 2.0)
                    .child(label(text, 11.5, color, FontWeight::W500, 2))
                    .into(),
                true,
                move || match kind {
                    MessageKind::Notice => {
                        window.state.notice.set(String::new());
                    }
                    MessageKind::Error => window.show(View::Settings),
                    MessageKind::DownloadFailed => start_download(&window.state),
                },
            )
        }
    }
}

fn menu(window: &UiWindow, p: Palette) -> Widget {
    let state = &window.state;
    let icons = &window.icons;
    let copied = state.motion.copy_phase.get().shows_check();
    let copy_state = state.clone();
    row([
        menu_button(
            "Record",
            state,
            icons.mic.widget(p, MENU_ICON),
            true,
            window.sender(RecordingCommand::Toggle),
        ),
        menu_button(
            "Copy transcript",
            state,
            state.motion.copy_icon.widget(if copied {
                icons.check.widget(p, MENU_ICON)
            } else {
                icons.copy.widget(p, MENU_ICON)
            }),
            !state.transcript.get().is_empty(),
            move || match output::copy(&copy_state.transcript.get()) {
                Ok(()) => copy_state.motion.copied(),
                Err(error) => {
                    copy_state.motion.reset_copy();
                    copy_state.fail(error);
                }
            },
        ),
        settings_button(window, p),
    ])
}

fn settings_button(window: &UiWindow, p: Palette) -> Widget {
    let target = window.clone();
    menu_button(
        "Settings",
        &window.state,
        window.icons.settings.widget(p, MENU_ICON),
        true,
        move || target.show(View::Settings),
    )
}

fn row(children: impl IntoIterator<Item = Widget>) -> Widget {
    Row::new(children)
        .spacing(SPACE_XS)
        .main_axis_size(MainAxisSize::Min)
        .cross_axis_alignment(CrossAxisAlignment::Center)
        .into()
}

fn menu_button(
    label: &'static str,
    state: &State,
    icon: Widget,
    enabled: bool,
    tap: impl Fn() + 'static,
) -> Widget {
    let icon = Container::new()
        .width(MENU_BUTTON)
        .height(MENU_BUTTON)
        .alignment(Alignment::CENTER)
        .child(if enabled {
            icon
        } else {
            Opacity::new(0.35, icon).into()
        });
    state.motion.interactive(label, icon.into(), enabled, tap)
}

fn control(
    label: &'static str,
    state: &State,
    icon: Widget,
    background: Color,
    tap: impl Fn() + 'static,
) -> Widget {
    let button = Container::new()
        .width(CONTROL)
        .height(CONTROL)
        .alignment(Alignment::CENTER)
        .decoration(
            BoxDecoration::new()
                .color(background)
                .border_radius(BorderRadius::circular(CONTROL_RADIUS)),
        )
        .child(icon);
    state.motion.interactive(label, button.into(), true, tap)
}

/// Blue bars that follow the voice, or a gentle wave while transcribing.
fn bars(state: &State, p: Palette) -> Widget {
    let levels: [f32; BARS] = state.motion.levels.get();
    let bars = levels.map(|level| -> Widget {
        Container::new()
            .width(BAR_WIDTH)
            .height(BAR_WIDTH + (BAR_HEIGHT - BAR_WIDTH) * level.clamp(0.0, 1.0))
            .decoration(
                BoxDecoration::new()
                    .color(p.accent)
                    .border_radius(BorderRadius::circular(BAR_WIDTH / 2.0)),
            )
            .into()
    });
    Container::new()
        .width(60.0)
        .alignment(Alignment::CENTER)
        .child(
            Row::new(bars)
                .spacing(BAR_WIDTH)
                .main_axis_size(MainAxisSize::Min)
                .cross_axis_alignment(CrossAxisAlignment::Center),
        )
        .into()
}
