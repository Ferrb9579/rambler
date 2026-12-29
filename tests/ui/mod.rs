use super::*;
use crate::motion::CopyPhase;
use crate::pill::MessageKind;
use incular::platform::{PhysicalSize, PlatformEvent, WindowMetrics};

mod motion_tests;

fn click(app: &mut Application, label: &'static str) {
    let simulation = app.simulation();
    let worker = std::thread::spawn(move || simulation.click(label));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !worker.is_finished() {
        assert!(Instant::now() < deadline, "simulation click timed out");
        app.process_simulation_requests();
        std::thread::park_timeout(Duration::from_millis(1));
    }
    worker.join().unwrap().unwrap();
}

fn metrics(app: &mut Application, size: Size) {
    app.handle_window_event(WindowEvent::platform(
        app.primary_window(),
        PlatformEvent::Metrics(WindowMetrics::new(
            PhysicalSize::new(size.width as u32, size.height as u32),
            1.0,
        )),
    ));
}

fn frame(app: &mut Application, size: Size) {
    // The desktop host applies queued window options before rendering a frame.
    app.take_native_window_commands();
    metrics(app, size);
    app.run_window_frame_at(
        app.primary_window(),
        Constraints::tight(size),
        Instant::now(),
    )
    .expect("UI frame");
}

/// A state in which the models are installed and the pointer is on the indicator.
fn pointed_at() -> State {
    let state = State::new();
    state.model_status.set(model_download::ModelStatus {
        installed_files: 9,
        total_files: 9,
    });
    state.hovered.set(true);
    state
}

fn asks_for_size(app: &mut Application, size: Size) -> bool {
    app.take_native_window_commands().iter().any(|command| {
        matches!(
            command, NativeWindowCommand::Operate(command)
                if command.operation == WindowOperation::SetLogicalSize(size)
        )
    })
}

#[test]
fn late_native_configure_is_reconciled_with_settings_content() {
    let state = pointed_at();
    state.hovered.set(false);
    let mut app = create_application(state.clone(), Icons::load(), RecordingController::start());
    point_at_indicator(&mut app, &state);
    click(&mut app, "Settings");
    frame(&mut app, pill::MENU);
    app.take_native_window_commands();
    // Native resize acknowledgment can be followed by an older configure
    // before a frame is presented at the new size.
    metrics(&mut app, SETTINGS);
    app.process_runtime_work();
    metrics(&mut app, pill::MENU);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.process_runtime_work();
        frame(&mut app, pill::MENU);
        if asks_for_size(&mut app, SETTINGS) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "late configure was not reconciled"
        );
        std::thread::park_timeout(Duration::from_millis(1));
    }
    assert!(state.view.get() == View::Settings);
}

#[test]
fn settings_roundtrip_keeps_one_window_and_closes_cleanly() {
    let state = pointed_at();
    state.hovered.set(false);
    let mut app = create_application(state.clone(), Icons::load(), RecordingController::start());
    assert_eq!(app.active_window_ids(), [app.primary_window()]);

    for _ in 0..5 {
        point_at_indicator(&mut app, &state);
        click(&mut app, "Settings");
        assert!(state.view.get() == View::Settings);
        frame(&mut app, pill::MENU);
        assert!(asks_for_size(&mut app, SETTINGS));
        frame(&mut app, SETTINGS);
        click(&mut app, "Back");
        assert!(state.view.get() == View::Pill);
        frame(&mut app, SETTINGS);
        assert!(asks_for_size(&mut app, pill::IDLE));
        frame(&mut app, pill::IDLE);
        assert_eq!(app.active_window_ids().len(), 1);
    }

    // Removing the bootstrap window lets the normal last-window policy apply.
    assert!(app.close_window(app.primary_window()));
    assert!(app.active_window_ids().is_empty());
    assert!(app.should_exit());
}

#[test]
fn the_indicator_follows_every_state() {
    let state = pointed_at();
    assert_eq!(Pill::of(&state), Pill::Menu);
    state.hovered.set(false);
    assert_eq!(Pill::of(&state), Pill::Idle);

    // Holding the shortcut needs no buttons. Hands-free recording does.
    for hands_free in [false, true] {
        apply_event(RecordingEvent::Started { hands_free }, &state);
        assert_eq!(Pill::of(&state), Pill::Listening { hands_free });
    }
    apply_event(RecordingEvent::Phase(Phase::Processing), &state);
    assert_eq!(Pill::of(&state), Pill::Working);
    apply_event(RecordingEvent::Transcript("Hello.".into()), &state);
    apply_event(RecordingEvent::Phase(Phase::Ready), &state);
    assert_eq!(state.transcript.get(), "Hello.");
    assert_eq!(Pill::of(&state), Pill::Idle);

    apply_event(RecordingEvent::Error("Too short".into()), &state);
    assert_eq!(
        Pill::of(&state),
        Pill::Message {
            text: "Too short".into(),
            kind: MessageKind::Error
        }
    );
    // A new recording replaces the old error.
    apply_event(RecordingEvent::Started { hands_free: false }, &state);
    apply_event(RecordingEvent::Phase(Phase::Ready), &state);
    assert_eq!(Pill::of(&state), Pill::Idle);
}

#[test]
fn setup_comes_first_until_the_models_are_installed() {
    let state = pointed_at();
    state.model_status.set(Default::default());
    assert_eq!(Pill::of(&state), Pill::Setup);
    state.download.set(Download::Running {
        done: 500,
        total: 1_000,
    });
    assert_eq!(Pill::of(&state), Pill::Downloading(0.5));
    finish_download(&state, Some("No connection".into()));
    assert_eq!(
        Pill::of(&state),
        Pill::Message {
            text: "No connection".into(),
            kind: MessageKind::DownloadFailed
        }
    );
}

#[test]
fn dragging_the_indicator_moves_the_native_window() {
    let state = pointed_at();
    let mut app = create_application(state.clone(), Icons::load(), RecordingController::start());
    let ready = state.motion.ready.clone();
    run_until(&mut app, pill::MENU, |_| ready.get());
    frame(&mut app, pill::MENU);
    app.take_native_window_commands();
    let simulation = app.simulation();
    let worker = std::thread::spawn(move || {
        let mouse = simulation.mouse();
        mouse.down(Offset::new(20.0, 22.0))?;
        mouse.move_to(Offset::new(60.0, 22.0))?;
        mouse.move_to(Offset::new(90.0, 22.0))?;
        mouse.up(Offset::new(90.0, 22.0))
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !worker.is_finished() {
        assert!(Instant::now() < deadline, "drag click timed out");
        app.process_simulation_requests();
        std::thread::park_timeout(Duration::from_millis(1));
    }
    worker.join().unwrap().unwrap();
    assert!(
        app.take_native_window_commands()
            .iter()
            .any(|command| matches!(
                command, NativeWindowCommand::Operate(command)
                    if command.operation == WindowOperation::BeginMoveDrag
            ))
    );
}

/// Runs one mouse action while the application handles events.
fn mouse(
    app: &mut Application,
    action: impl FnOnce(incular::testing::Simulation) + Send + 'static,
) {
    let simulation = app.simulation();
    let worker = std::thread::spawn(move || action(simulation));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !worker.is_finished() {
        assert!(Instant::now() < deadline, "mouse action timed out");
        app.process_simulation_requests();
        std::thread::park_timeout(Duration::from_millis(1));
    }
    worker.join().unwrap();
}

/// Points at the idle indicator, which opens the menu.
fn point_at_indicator(app: &mut Application, state: &State) {
    frame(app, pill::IDLE);
    mouse(app, |app| {
        app.mouse()
            .move_to(Offset::new(pill::IDLE.width / 2.0, pill::IDLE.height / 2.0))
            .unwrap();
    });
    assert_eq!(Pill::of(state), Pill::Menu);
    run_until(app, pill::MENU, |_| state.room.shows(&Pill::Menu));
    frame(app, pill::MENU);
}

#[test]
fn a_click_survives_the_moving_bars() {
    let state = pointed_at();
    apply_event(RecordingEvent::Started { hands_free: true }, &state);
    let mut app = create_application(state.clone(), Icons::load(), RecordingController::start());
    let size = Pill::of(&state).size();
    frame(&mut app, size);
    // The Cancel button. Clicking a button resets the copy feedback.
    let cancel = Offset::new(18.0, 18.0);
    mouse(&mut app, move |app| app.mouse().move_to(cancel).unwrap());
    frame(&mut app, size);
    state.motion.copy_phase.set(CopyPhase::Success);
    mouse(&mut app, move |app| app.mouse().down(cancel).unwrap());
    for step in 0..5 {
        state.motion.levels.set([step as f32 / 5.0; motion::BARS]);
        frame(&mut app, size);
    }
    mouse(&mut app, move |app| app.mouse().up(cancel).unwrap());
    app.process_runtime_work();
    assert_eq!(state.motion.copy_phase.get(), CopyPhase::Idle);
}

/// Runs frames of one size until `done`.
fn run_until(app: &mut Application, size: Size, mut done: impl FnMut(&mut Application) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(app) {
        assert!(Instant::now() < deadline, "nothing happened");
        app.process_runtime_work();
        metrics(app, size);
        app.run_window_frame_at(
            app.primary_window(),
            Constraints::tight(size),
            Instant::now(),
        )
        .expect("UI frame");
        std::thread::park_timeout(Duration::from_millis(2));
    }
}

#[test]
fn the_window_shrinks_only_after_the_pill() {
    let state = pointed_at();
    let mut app = create_application(state.clone(), Icons::load(), RecordingController::start());
    let ready = state.motion.ready.clone();
    run_until(&mut app, pill::MENU, |_| ready.get());
    app.take_native_window_commands();

    let left = Instant::now();
    state.hovered.set(false);
    run_until(&mut app, pill::MENU, |app| asks_for_size(app, pill::IDLE));
    assert!(left.elapsed() >= Duration::from_millis(220));
}

#[test]
fn a_button_that_fades_out_takes_no_clicks() {
    let state = pointed_at();
    apply_event(RecordingEvent::Started { hands_free: true }, &state);
    let mut app = create_application(state.clone(), Icons::load(), RecordingController::start());
    let size = Pill::of(&state).size();
    let ready = state.motion.ready.clone();
    run_until(&mut app, size, |_| ready.get());
    let cancel = Offset::new(18.0, 18.0);
    mouse(&mut app, move |app| app.mouse().move_to(cancel).unwrap());

    apply_event(RecordingEvent::Phase(Phase::Processing), &state);
    let changed = state.room.clone();
    run_until(&mut app, size, |_| changed.shows(&Pill::Working));
    // Clicking a button resets the copy feedback.
    state.motion.copy_phase.set(CopyPhase::Success);
    mouse(&mut app, move |app| app.click_at(cancel).unwrap());
    app.process_runtime_work();
    assert_eq!(state.motion.copy_phase.get(), CopyPhase::Success);
}
