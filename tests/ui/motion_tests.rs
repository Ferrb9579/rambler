use super::*;
use crate::motion::CopyPhase;

fn until(app: &mut Application, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "motion did not reach its expected state"
        );
        app.process_runtime_work();
        frame(app, pill::MENU);
        std::thread::park_timeout(Duration::from_millis(2));
    }
}

fn ready() -> (State, Application) {
    let state = pointed_at();
    let mut app = create_application(state.clone(), Icons::load(), RecordingController::start());
    until(&mut app, || state.motion.ready.get());
    (state, app)
}

#[test]
fn copy_blurs_swaps_to_success_and_returns_without_changing_window_size() {
    let (state, mut app) = ready();
    state.motion.copied();
    assert_eq!(state.motion.copy_phase.get(), CopyPhase::Leaving);
    until(&mut app, || {
        state.motion.copy_phase.get() == CopyPhase::Success
    });
    assert!(state.motion.copy_phase.get().shows_check());
    until(&mut app, || {
        state.motion.copy_phase.get() == CopyPhase::Idle
    });
    assert_eq!(app.active_window_ids().len(), 1);
    assert!(app.take_native_window_commands().iter().all(|command| !matches!(
        command, NativeWindowCommand::Operate(command)
            if matches!(command.operation, WindowOperation::SetLogicalSize(size) if size != pill::MENU)
    )));
}

#[test]
fn new_transcript_cancels_pending_copy_feedback() {
    let (state, mut app) = ready();
    state.motion.copied();
    // A second copy cancels the previous exit/success timers.
    state.motion.copied();
    apply_event(
        RecordingEvent::Transcript("A newer transcript".into()),
        &state,
    );
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        app.process_runtime_work();
        frame(&mut app, pill::MENU);
        std::thread::park_timeout(Duration::from_millis(2));
    }
    assert_eq!(state.motion.copy_phase.get(), CopyPhase::Idle);
}

#[test]
fn reduced_motion_keeps_success_feedback_but_disables_scale() {
    let (state, mut app) = ready();
    app.set_window_environment(
        app.primary_window(),
        RuntimeEnvironment {
            viewport: pill::MENU,
            reduced_motion: true,
            ..RuntimeEnvironment::default()
        },
    );
    state.phase.set(Phase::Recording);
    app.run_window_frame_at(
        app.primary_window(),
        Constraints::tight(pill::MENU),
        Instant::now(),
    )
    .unwrap();
    state.motion.copied();
    // Do not replace the environment with simulated native metrics in this test.
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.motion.copy_phase.get() != CopyPhase::Success {
        assert!(Instant::now() < deadline);
        app.process_runtime_work();
        std::thread::park_timeout(Duration::from_millis(2));
    }
    assert_eq!(state.motion.copy_icon.scale.scale(), 1.0);
    app.close_window(app.primary_window());
    assert!(app.should_exit());
}

#[test]
fn settings_confirmations_expire() {
    let (state, mut app) = ready();
    state.motion.confirm("Save");
    assert!(state.motion.confirmed("Save"));
    until(&mut app, || !state.motion.confirmed("Save"));
}

#[test]
fn bars_move_while_transcribing_and_stop_when_ready() {
    let (state, mut app) = ready();
    apply_event(RecordingEvent::Phase(Phase::Processing), &state);
    frame(&mut app, pill::MENU);
    let first = state.motion.levels.get();
    until(&mut app, || state.motion.levels.get() != first);

    apply_event(RecordingEvent::Phase(Phase::Ready), &state);
    frame(&mut app, pill::MENU);
    let last = state.motion.levels.get();
    let deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < deadline {
        app.process_runtime_work();
        frame(&mut app, pill::MENU);
        std::thread::park_timeout(Duration::from_millis(2));
    }
    assert_eq!(state.motion.levels.get(), last);
}
