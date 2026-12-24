#![forbid(unsafe_code)]
//! Engine lifecycle state machine, pause/resume, bounded shutdown, and panic guard.
//!
//! Ownership contract (`docs/ARCHITECTURE.md` §4 & §5):
//! - The spawned engine thread exclusively owns `HeldInputs` and the `InputSink`.
//! - No other thread ever dispatches input, including during shutdown or timeout.
//! - On a recoverable Rust panic, a catch-unwind guard on the engine thread attempts
//!   best-effort `release_all`, sets `Phase::Faulted`, and signals `ShutdownComplete`.
//! - If `shutdown(timeout)` times out waiting for `ShutdownComplete`, the caller returns
//!   [`ShutdownResult::ForcedExitTimeout`] without calling an unbounded `join()`.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::input::held::HeldInputs;
use crate::input::keyboard::KeyboardAction;
use crate::input::sink::InputSink;
use crate::scheduler::clock::Clock;
use crate::scheduler::interval::{IntervalScheduler, IntervalSpec, ScheduleError};

use super::control::{Control, ControlError, DispatchRefused, Phase, WaitOutcome};

/// A validated keyboard action paired with its repeating interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IntervalAction {
    pub action: KeyboardAction,
    pub interval: Duration,
}

impl IntervalAction {
    pub fn new(
        action_index: usize,
        action: KeyboardAction,
        interval: Duration,
    ) -> Result<Self, ScheduleError> {
        let _ = IntervalSpec::new(action_index, interval)?;
        Ok(Self { action, interval })
    }
}

/// A list of repeating keyboard actions for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntervalPlan {
    pub actions: Vec<IntervalAction>,
}

impl IntervalPlan {
    pub fn new(actions: Vec<IntervalAction>) -> Result<Self, ScheduleError> {
        for (idx, item) in actions.iter().enumerate() {
            let _ = IntervalSpec::new(idx, item.interval)?;
        }
        Ok(Self { actions })
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
}

/// Commands sent to the engine thread.
#[derive(Debug, Clone)]
pub enum EngineCommand {
    Start {
        plan: IntervalPlan,
        run_gen: u64,
    },
    Pause {
        run_gen: u64,
    },
    Resume {
        run_gen: u64,
    },
    Stop {
        run_gen: u64,
    },
    Shutdown,
    /// Attempts releasing unresolved held inputs to transition `Faulted` -> `Idle`.
    Recover,
}

/// Events emitted by the engine thread for UI/observers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    Started {
        run_gen: u64,
    },
    Paused {
        run_gen: u64,
    },
    Resumed {
        run_gen: u64,
    },
    Acknowledged {
        run_gen: u64,
    },
    Stopped {
        run_gen: u64,
    },
    Faulted {
        detail: String,
    },
    ShutdownComplete {
        clean: bool,
        detail: Option<String>,
    },
    ActionDispatched {
        run_gen: u64,
        action_index: usize,
    },
    DispatchFailed {
        run_gen: u64,
        action_index: usize,
        detail: String,
    },
}

/// Result of [`EngineHandle::shutdown`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShutdownResult {
    /// Engine released held inputs, sent `ShutdownComplete { clean: true }`, and joined.
    Clean,
    /// Engine sent `ShutdownComplete { clean: false }` (e.g. cleanup failed or panicked)
    /// and joined.
    CleanWithFault { detail: Option<String> },
    /// Timed out waiting for `ShutdownComplete`. Caller did NOT join and did NOT dispatch
    /// any cleanup input.
    ForcedExitTimeout,
}

#[derive(Debug, Clone)]
struct ShutdownNotice {
    clean: bool,
    detail: Option<String>,
}

/// Handle owned by the UI/controller thread to communicate with the engine thread.
pub struct EngineHandle {
    control: Arc<Control>,
    cmd_tx: Sender<EngineCommand>,
    event_rx: Receiver<EngineEvent>,
    shutdown_rx: Receiver<ShutdownNotice>,
    join_handle: Option<JoinHandle<()>>,
}

impl fmt::Debug for EngineHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineHandle")
            .field("state", &self.control.snapshot())
            .finish_non_exhaustive()
    }
}

impl EngineHandle {
    /// Spawns the engine thread, transferring exclusive ownership of `sink` and `clock`.
    pub fn spawn(sink: Box<dyn InputSink + Send>, clock: Box<dyn Clock + Send>) -> Self {
        let control = Arc::new(Control::new());
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let thread_control = Arc::clone(&control);
        let join_handle = thread::spawn(move || {
            run_engine_thread(thread_control, sink, clock, cmd_rx, event_tx, shutdown_tx);
        });

        Self {
            control,
            cmd_tx,
            event_rx,
            shutdown_rx,
            join_handle: Some(join_handle),
        }
    }

    /// Returns a snapshot of the authoritative [`Control`] state.
    pub fn state(&self) -> super::control::ControlState {
        self.control.snapshot()
    }

    /// Shared reference to the underlying [`Control`] object.
    pub fn control(&self) -> &Arc<Control> {
        &self.control
    }

    /// Non-blocking drain of the next available [`EngineEvent`].
    pub fn try_recv_event(&self) -> Option<EngineEvent> {
        self.event_rx.try_recv().ok()
    }

    /// Waits up to `timeout` for the next [`EngineEvent`].
    pub fn recv_event_timeout(&self, timeout: Duration) -> Result<EngineEvent, RecvTimeoutError> {
        self.event_rx.recv_timeout(timeout)
    }

    /// Starts a new run generation. Succeeds only when `phase == Phase::Idle`.
    pub fn start(&self, plan: IntervalPlan) -> Result<u64, ControlError> {
        let run_gen = self.control.begin_run()?;
        let _ = self.cmd_tx.send(EngineCommand::Start { plan, run_gen });
        Ok(run_gen)
    }

    /// Requests pausing `run_gen`.
    pub fn pause(&self, run_gen: u64) -> Result<(), ControlError> {
        self.control.request_pause(run_gen)?;
        let _ = self.cmd_tx.send(EngineCommand::Pause { run_gen });
        Ok(())
    }

    /// Requests resuming `run_gen`.
    pub fn resume(&self, run_gen: u64) -> Result<(), ControlError> {
        self.control.request_resume(run_gen)?;
        let _ = self.cmd_tx.send(EngineCommand::Resume { run_gen });
        Ok(())
    }

    /// Non-blocking, idempotent stop request for `run_gen`.
    pub fn stop(&self, run_gen: u64) {
        self.control.request_cancel(run_gen);
        let _ = self.cmd_tx.send(EngineCommand::Stop { run_gen });
    }

    /// Asks the engine thread to retry releasing any unresolved held inputs so a
    /// `Faulted` engine can return to `Idle`.
    pub fn recover(&self) {
        let _ = self.cmd_tx.send(EngineCommand::Recover);
    }

    /// Bounded shutdown: signals shutdown, waits up to `timeout` for `ShutdownComplete`,
    /// and joins ONLY if the completion message arrives.
    pub fn shutdown(mut self, timeout: Duration) -> ShutdownResult {
        self.control.request_shutdown();
        let _ = self.cmd_tx.send(EngineCommand::Shutdown);
        match self.shutdown_rx.recv_timeout(timeout) {
            Ok(notice) => {
                if let Some(handle) = self.join_handle.take() {
                    let _ = handle.join();
                }
                if notice.clean {
                    ShutdownResult::Clean
                } else {
                    ShutdownResult::CleanWithFault {
                        detail: notice.detail,
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => ShutdownResult::ForcedExitTimeout,
            Err(RecvTimeoutError::Disconnected) => ShutdownResult::CleanWithFault {
                detail: Some(
                    "Engine thread exited unexpectedly without sending ShutdownComplete"
                        .to_string(),
                ),
            },
        }
    }
}

fn transition_phase(control: &Control, to: Phase) {
    control.set_phase(to);
}

fn run_engine_thread(
    control: Arc<Control>,
    mut sink: Box<dyn InputSink + Send>,
    clock: Box<dyn Clock + Send>,
    cmd_rx: Receiver<EngineCommand>,
    event_tx: Sender<EngineEvent>,
    shutdown_tx: Sender<ShutdownNotice>,
) {
    let mut held = HeldInputs::new();

    let result = catch_unwind(AssertUnwindSafe(|| {
        engine_loop(&control, &mut *sink, &*clock, &mut held, &cmd_rx, &event_tx)
    }));

    match result {
        Ok(exit) => {
            let _ = event_tx.send(EngineEvent::ShutdownComplete {
                clean: exit.clean,
                detail: exit.detail.clone(),
            });
            let _ = shutdown_tx.send(exit);
        }
        Err(payload) => {
            let panic_msg = payload
                .downcast_ref::<&str>()
                .copied()
                .map(str::to_string)
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());

            // Best-effort cleanup strictly on the engine thread.
            let cleanup_note = match held.release_all(&mut *sink) {
                Ok(_) => "held inputs released after panic".to_string(),
                Err(err) => format!("failed to release held inputs after panic: {err}"),
            };
            let detail = format!("Engine panicked ({panic_msg}); {cleanup_note}");
            transition_phase(&control, Phase::Faulted);
            let _ = event_tx.send(EngineEvent::Faulted {
                detail: detail.clone(),
            });
            let _ = event_tx.send(EngineEvent::ShutdownComplete {
                clean: false,
                detail: Some(detail.clone()),
            });
            let _ = shutdown_tx.send(ShutdownNotice {
                clean: false,
                detail: Some(detail),
            });
        }
    }
}

fn engine_loop(
    control: &Control,
    sink: &mut dyn InputSink,
    clock: &dyn Clock,
    held: &mut HeldInputs,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
) -> ShutdownNotice {
    loop {
        if control.snapshot().shutdown {
            return finish_shutdown(control, sink, held, event_tx);
        }

        let cmd = match cmd_rx.recv() {
            Ok(cmd) => cmd,
            Err(_) => return finish_shutdown(control, sink, held, event_tx),
        };

        match cmd {
            EngineCommand::Start { plan, run_gen } => {
                if let Some(exit) =
                    run_generation(control, sink, clock, held, cmd_rx, event_tx, plan, run_gen)
                {
                    return exit;
                }
            }
            EngineCommand::Recover => {
                if control.snapshot().phase == Phase::Faulted {
                    match held.release_all(sink) {
                        Ok(_) => {
                            transition_phase(control, Phase::Idle);
                        }
                        Err(err) => {
                            let _ = event_tx.send(EngineEvent::Faulted {
                                detail: format!("Recovery cleanup failed: {err}"),
                            });
                        }
                    }
                }
            }
            EngineCommand::Shutdown => {
                return finish_shutdown(control, sink, held, event_tx);
            }
            EngineCommand::Pause { .. }
            | EngineCommand::Resume { .. }
            | EngineCommand::Stop { .. } => {
                // No active run; stale/duplicate control command is safely ignored.
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_generation(
    control: &Control,
    sink: &mut dyn InputSink,
    clock: &dyn Clock,
    held: &mut HeldInputs,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    plan: IntervalPlan,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    // Check for cancellation or shutdown that arrived before Start was dequeued.
    let snap = control.snapshot();
    if snap.shutdown {
        return Some(finish_shutdown(control, sink, held, event_tx));
    }
    if snap.cancelled_gen >= run_gen || snap.run_gen != run_gen {
        return handle_cancel(control, sink, held, event_tx, run_gen);
    }

    let _ = event_tx.send(EngineEvent::Started { run_gen });

    let specs: Vec<IntervalSpec> = plan
        .actions
        .iter()
        .enumerate()
        .map(|(i, a)| IntervalSpec {
            action_index: i,
            interval: a.interval,
        })
        .collect();
    let mut scheduler = match IntervalScheduler::new(clock.now(), &specs) {
        Ok(s) => s,
        Err(err) => {
            transition_phase(control, Phase::Faulted);
            let _ = event_tx.send(EngineEvent::Faulted {
                detail: err.to_string(),
            });
            return None;
        }
    };

    loop {
        let Some(deadline) = scheduler.next_deadline() else {
            // Empty or exhausted plan: stop cleanly.
            return handle_cancel(control, sink, held, event_tx, run_gen);
        };

        match control.wait_until(clock, deadline, run_gen) {
            WaitOutcome::Shutdown => return Some(finish_shutdown(control, sink, held, event_tx)),
            WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                return handle_cancel(control, sink, held, event_tx, run_gen);
            }
            WaitOutcome::Paused => {
                match handle_pause(control, sink, held, cmd_rx, event_tx, run_gen) {
                    PauseOutcome::Shutdown(exit) => return Some(exit),
                    PauseOutcome::Ended => return None,
                    PauseOutcome::Resumed => continue,
                }
            }
            WaitOutcome::Deadline => {}
        }

        let due = scheduler.pop_due(clock.now());
        for event in due {
            let item = &plan.actions[event.action_index];
            let press_res = control
                .try_dispatch_with_gate(run_gen, || held.press_chord(sink, item.action.chord()));

            match press_res {
                Ok(Ok(())) => {
                    let _ = event_tx.send(EngineEvent::ActionDispatched {
                        run_gen,
                        action_index: event.action_index,
                    });
                }
                Ok(Err(err)) => {
                    let _ = event_tx.send(EngineEvent::DispatchFailed {
                        run_gen,
                        action_index: event.action_index,
                        detail: err.to_string(),
                    });
                    if let Err(cleanup_err) = held.release_all(sink) {
                        transition_phase(control, Phase::Faulted);
                        let _ = event_tx.send(EngineEvent::Faulted {
                            detail: format!(
                                "Held-input cleanup failed after dispatch error: {cleanup_err}"
                            ),
                        });
                        return None;
                    }
                    continue;
                }
                Err(DispatchRefused::Shutdown) => {
                    return Some(finish_shutdown(control, sink, held, event_tx));
                }
                Err(DispatchRefused::Cancelled | DispatchRefused::Superseded) => {
                    return handle_cancel(control, sink, held, event_tx, run_gen);
                }
                Err(DispatchRefused::Paused) => {
                    match handle_pause(control, sink, held, cmd_rx, event_tx, run_gen) {
                        PauseOutcome::Shutdown(exit) => return Some(exit),
                        PauseOutcome::Ended => return None,
                        PauseOutcome::Resumed => break,
                    }
                }
                Err(DispatchRefused::NotRunning { .. }) => {
                    return handle_cancel(control, sink, held, event_tx, run_gen);
                }
            }

            let hold = item.action.hold();
            if !hold.is_zero() {
                let hold_deadline = clock.now() + hold;
                match control.wait_until(clock, hold_deadline, run_gen) {
                    WaitOutcome::Shutdown => {
                        return Some(finish_shutdown(control, sink, held, event_tx));
                    }
                    WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                        return handle_cancel(control, sink, held, event_tx, run_gen);
                    }
                    WaitOutcome::Paused => {
                        match handle_pause(control, sink, held, cmd_rx, event_tx, run_gen) {
                            PauseOutcome::Shutdown(exit) => return Some(exit),
                            PauseOutcome::Ended => return None,
                            PauseOutcome::Resumed => break,
                        }
                    }
                    WaitOutcome::Deadline => {}
                }
            }

            if let Err(err) = held.release_chord(sink, item.action.chord()) {
                let _ = event_tx.send(EngineEvent::DispatchFailed {
                    run_gen,
                    action_index: event.action_index,
                    detail: err.to_string(),
                });
                if let Err(cleanup_err) = held.release_all(sink) {
                    transition_phase(control, Phase::Faulted);
                    let _ = event_tx.send(EngineEvent::Faulted {
                        detail: format!("Held-input cleanup failed during release: {cleanup_err}"),
                    });
                    return None;
                }
            }
        }
    }
}

enum PauseOutcome {
    Resumed,
    Ended,
    Shutdown(ShutdownNotice),
}

fn handle_pause(
    control: &Control,
    sink: &mut dyn InputSink,
    held: &mut HeldInputs,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
) -> PauseOutcome {
    if let Err(err) = held.release_all(sink) {
        transition_phase(control, Phase::Faulted);
        let _ = event_tx.send(EngineEvent::Faulted {
            detail: format!("Failed to release held inputs on pause: {err}"),
        });
        return PauseOutcome::Ended;
    }

    let _ = event_tx.send(EngineEvent::Paused { run_gen });

    loop {
        let snap = control.snapshot();
        if snap.shutdown {
            return PauseOutcome::Shutdown(finish_shutdown(control, sink, held, event_tx));
        }
        if snap.cancelled_gen >= run_gen || snap.run_gen != run_gen {
            let _ = handle_cancel(control, sink, held, event_tx, run_gen);
            return PauseOutcome::Ended;
        }
        if !snap.paused && snap.phase == Phase::Running {
            let _ = event_tx.send(EngineEvent::Resumed { run_gen });
            return PauseOutcome::Resumed;
        }

        match cmd_rx.recv() {
            Ok(EngineCommand::Resume { .. }) => {
                // Loop re-checks authoritative Control state.
            }
            Ok(EngineCommand::Stop { .. }) => {
                let _ = handle_cancel(control, sink, held, event_tx, run_gen);
                return PauseOutcome::Ended;
            }
            Ok(EngineCommand::Shutdown) | Err(_) => {
                return PauseOutcome::Shutdown(finish_shutdown(control, sink, held, event_tx));
            }
            Ok(
                EngineCommand::Pause { .. } | EngineCommand::Start { .. } | EngineCommand::Recover,
            ) => {}
        }
    }
}

fn handle_cancel(
    control: &Control,
    sink: &mut dyn InputSink,
    held: &mut HeldInputs,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    transition_phase(control, Phase::Stopping);
    control.acknowledge_cancel(run_gen);
    let _ = event_tx.send(EngineEvent::Acknowledged { run_gen });

    match held.release_all(sink) {
        Ok(_) => {
            transition_phase(control, Phase::Idle);
            let _ = event_tx.send(EngineEvent::Stopped { run_gen });
        }
        Err(err) => {
            transition_phase(control, Phase::Faulted);
            let _ = event_tx.send(EngineEvent::Faulted {
                detail: format!("Failed to release held inputs on stop: {err}"),
            });
        }
    }
    None
}

fn finish_shutdown(
    control: &Control,
    sink: &mut dyn InputSink,
    held: &mut HeldInputs,
    event_tx: &Sender<EngineEvent>,
) -> ShutdownNotice {
    transition_phase(control, Phase::Stopping);
    let snap = control.snapshot();
    if snap.run_gen > 0 {
        control.acknowledge_cancel(snap.run_gen);
    }

    match held.release_all(sink) {
        Ok(_) => {
            transition_phase(control, Phase::Idle);
            ShutdownNotice {
                clean: true,
                detail: None,
            }
        }
        Err(err) => {
            let detail = format!("Failed to release held inputs on shutdown: {err}");
            transition_phase(control, Phase::Faulted);
            let _ = event_tx.send(EngineEvent::Faulted {
                detail: detail.clone(),
            });
            ShutdownNotice {
                clean: false,
                detail: Some(detail),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::InputEvent;
    use crate::input::key::{Key, KeyChord};
    use crate::input::mock::MockInput;
    use crate::input::sink::DispatchError;
    use crate::scheduler::clock::MonotonicClock;
    use std::sync::Mutex;
    use std::time::Instant;

    fn wait_for_phase(engine: &EngineHandle, target: Phase, timeout: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if engine.state().phase == target {
                return true;
            }
            thread::sleep(Duration::from_millis(2));
        }
        engine.state().phase == target
    }

    fn wait_for_event<F>(
        engine: &EngineHandle,
        timeout: Duration,
        mut pred: F,
    ) -> Option<EngineEvent>
    where
        F: FnMut(&EngineEvent) -> bool,
    {
        let start = Instant::now();
        while let Some(rem) = timeout.checked_sub(start.elapsed()) {
            match engine.recv_event_timeout(rem) {
                Ok(ev) => {
                    if pred(&ev) {
                        return Some(ev);
                    }
                }
                Err(_) => return None,
            }
        }
        None
    }

    fn plan_with(key: Key, interval: Duration, hold: Duration) -> IntervalPlan {
        let action = KeyboardAction::with_hold(KeyChord::key(key), hold).unwrap();
        let item = IntervalAction::new(0, action, interval).unwrap();
        IntervalPlan::new(vec![item]).unwrap()
    }

    #[test]
    fn normal_start_dispatch_stop_and_clean_shutdown() {
        let engine =
            EngineHandle::spawn(Box::new(MockInput::new()), Box::new(MonotonicClock::new()));
        let run_gen = engine
            .start(plan_with(Key::A, Duration::from_millis(10), Duration::ZERO))
            .unwrap();

        let dispatched = wait_for_event(
            &engine,
            Duration::from_secs(1),
            |e| matches!(e, EngineEvent::ActionDispatched { run_gen: g, .. } if *g == run_gen),
        );
        assert!(dispatched.is_some());

        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn rapid_start_stop_storm_returns_to_idle() {
        let engine =
            EngineHandle::spawn(Box::new(MockInput::new()), Box::new(MonotonicClock::new()));
        for _ in 0..20 {
            let run_gen = engine
                .start(plan_with(Key::B, Duration::from_millis(5), Duration::ZERO))
                .unwrap();
            engine.stop(run_gen);
            assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        }
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn pause_releases_held_key_resume_continues_and_stop_from_paused_cleans_up() {
        let events_log: Arc<Mutex<Vec<InputEvent>>> = Arc::new(Mutex::new(Vec::new()));
        struct LogSink(Arc<Mutex<Vec<InputEvent>>>);
        impl InputSink for LogSink {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let engine = EngineHandle::spawn(
            Box::new(LogSink(Arc::clone(&events_log))),
            Box::new(MonotonicClock::new()),
        );
        let run_gen = engine
            .start(plan_with(
                Key::W,
                Duration::from_millis(10),
                Duration::from_secs(5),
            ))
            .unwrap();

        // Wait until the key is pressed and held.
        let dispatched = wait_for_event(&engine, Duration::from_secs(1), |e| {
            matches!(e, EngineEvent::ActionDispatched { .. })
        });
        assert!(dispatched.is_some());

        engine.pause(run_gen).unwrap();
        let paused = wait_for_event(
            &engine,
            Duration::from_secs(1),
            |e| matches!(e, EngineEvent::Paused { run_gen: g } if *g == run_gen),
        );
        assert!(paused.is_some());

        // Key must have been released on pause.
        let log = events_log.lock().unwrap().clone();
        assert!(log.last().is_some_and(|e| !e.is_down()));

        engine.resume(run_gen).unwrap();
        let resumed = wait_for_event(
            &engine,
            Duration::from_secs(1),
            |e| matches!(e, EngineEvent::Resumed { run_gen: g } if *g == run_gen),
        );
        assert!(resumed.is_some());

        // Pause again and stop from Paused.
        engine.pause(run_gen).unwrap();
        assert!(wait_for_phase(
            &engine,
            Phase::Paused,
            Duration::from_secs(1)
        ));
        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn failed_cleanup_faults_blocks_start_and_recovers() {
        let fail_releases = Arc::new(Mutex::new(true));
        struct ToggleReleaseSink {
            fail_releases: Arc<Mutex<bool>>,
        }
        impl InputSink for ToggleReleaseSink {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                if events.iter().any(|e| !e.is_down()) && *self.fail_releases.lock().unwrap() {
                    return Err(DispatchError::Failed {
                        detail: "simulated release failure".to_string(),
                    });
                }
                Ok(())
            }
        }

        let engine = EngineHandle::spawn(
            Box::new(ToggleReleaseSink {
                fail_releases: Arc::clone(&fail_releases),
            }),
            Box::new(MonotonicClock::new()),
        );
        let run_gen = engine
            .start(plan_with(
                Key::Space,
                Duration::from_millis(10),
                Duration::from_secs(5),
            ))
            .unwrap();

        assert!(
            wait_for_event(&engine, Duration::from_secs(1), |e| {
                matches!(e, EngineEvent::ActionDispatched { .. })
            })
            .is_some()
        );

        engine.stop(run_gen);
        assert!(wait_for_phase(
            &engine,
            Phase::Faulted,
            Duration::from_secs(1)
        ));
        assert_eq!(
            engine.start(plan_with(Key::A, Duration::from_millis(10), Duration::ZERO)),
            Err(ControlError::NotIdle {
                phase: Phase::Faulted
            })
        );

        // Allow releases to succeed and recover back to Idle.
        *fail_releases.lock().unwrap() = false;
        engine.recover();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn unresponsive_engine_times_out_without_hanging_or_caller_cleanup() {
        let caller_calls = Arc::new(Mutex::new(0usize));
        struct BlockingSink {
            calls: Arc<Mutex<usize>>,
        }
        impl InputSink for BlockingSink {
            fn dispatch(&mut self, _events: &[InputEvent]) -> Result<(), DispatchError> {
                *self.calls.lock().unwrap() += 1;
                thread::sleep(Duration::from_millis(400));
                Ok(())
            }
        }

        let engine = EngineHandle::spawn(
            Box::new(BlockingSink {
                calls: Arc::clone(&caller_calls),
            }),
            Box::new(MonotonicClock::new()),
        );
        let _ = engine
            .start(plan_with(Key::C, Duration::from_millis(5), Duration::ZERO))
            .unwrap();

        // Wait until the engine enters the blocking sink.
        assert!(
            wait_for_event(&engine, Duration::from_secs(1), |e| {
                matches!(e, EngineEvent::Started { .. })
            })
            .is_some()
        );
        thread::sleep(Duration::from_millis(25));

        let start = Instant::now();
        let res = engine.shutdown(Duration::from_millis(50));
        assert_eq!(res, ShutdownResult::ForcedExitTimeout);
        assert!(start.elapsed() < Duration::from_millis(250));
    }

    #[test]
    fn panic_in_sink_triggers_guard_fault_and_unblocks_shutdown() {
        struct PanicSink;
        impl InputSink for PanicSink {
            fn dispatch(&mut self, _events: &[InputEvent]) -> Result<(), DispatchError> {
                panic!("boom in sink");
            }
        }

        let engine = EngineHandle::spawn(Box::new(PanicSink), Box::new(MonotonicClock::new()));
        let _ = engine
            .start(plan_with(Key::X, Duration::from_millis(10), Duration::ZERO))
            .unwrap();

        assert!(wait_for_phase(
            &engine,
            Phase::Faulted,
            Duration::from_secs(1)
        ));
        match engine.shutdown(Duration::from_secs(1)) {
            ShutdownResult::CleanWithFault { detail } => {
                assert!(detail.unwrap_or_default().contains("boom in sink"));
            }
            other => panic!("expected CleanWithFault, got {other:?}"),
        }
    }
}
