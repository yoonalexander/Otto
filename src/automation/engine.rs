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

use crate::display::{
    FocusLossPolicy, ForegroundProvider, PixelCondition, ScreenColorProvider, TargetWindowRule,
};
use crate::input::event::{InputEvent, press_events, release_events};
use crate::input::held::HeldInputs;
use crate::input::key::KeyChord;
use crate::input::keyboard::KeyboardAction;
use crate::input::mouse::{
    HeldMouseButtons, MAX_DRAG_STEPS, MouseAction, MouseButton, MouseEvent, MousePosition,
    MouseSink, RESTORE_CURSOR_TOLERANCE_PX, interpolate_point, should_restore_cursor,
};
use crate::input::sink::{DispatchError, InputSink, TextSink};
use crate::scheduler::clock::Clock;
use crate::scheduler::interval::{IntervalScheduler, IntervalSpec, ScheduleError};
use crate::scheduler::schedule::{LocalDateTime, SchedulePlan, ScheduleRecurrence, evaluate_tick};
use crate::scheduler::sequence::{SequencePlan, SequenceRunner};

use super::control::{Control, ControlError, DispatchRefused, Phase, WaitOutcome};

/// Default spacing between consecutive clicks in a multi-click action.
pub const DEFAULT_CLICK_SPACING: Duration = Duration::from_millis(50);
/// Maximum allowed click count for a single multi-click action.
pub const MAX_CLICKS: u32 = 10;

/// Either a keyboard, mouse click, mouse move, mouse scroll, or Unicode text typing action.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ActionTarget {
    Keyboard(KeyboardAction),
    KeyDown(KeyChord),
    KeyUp(KeyChord),
    Mouse(MouseAction),
    MouseMulti {
        action: MouseAction,
        clicks: u32,
        click_spacing: Duration,
    },
    MouseMove {
        position: MousePosition,
    },
    MouseDrag {
        button: MouseButton,
        start: MousePosition,
        end: MousePosition,
        duration_ms: u64,
        steps: u32,
        restore_cursor: bool,
    },
    MouseScroll {
        vertical: bool,
        delta: i32,
    },
    TypeText {
        text: String,
    },
}

impl fmt::Debug for ActionTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActionTarget::Keyboard(a) => f.debug_tuple("Keyboard").field(a).finish(),
            ActionTarget::KeyDown(c) => f.debug_tuple("KeyDown").field(c).finish(),
            ActionTarget::KeyUp(c) => f.debug_tuple("KeyUp").field(c).finish(),
            ActionTarget::Mouse(a) => f.debug_tuple("Mouse").field(a).finish(),
            ActionTarget::MouseMulti {
                action,
                clicks,
                click_spacing,
            } => f
                .debug_struct("MouseMulti")
                .field("action", action)
                .field("clicks", clicks)
                .field("click_spacing", click_spacing)
                .finish(),
            ActionTarget::MouseMove { position } => f
                .debug_struct("MouseMove")
                .field("position", position)
                .finish(),
            ActionTarget::MouseDrag {
                button,
                start,
                end,
                duration_ms,
                steps,
                restore_cursor,
            } => f
                .debug_struct("MouseDrag")
                .field("button", button)
                .field("start", start)
                .field("end", end)
                .field("duration_ms", duration_ms)
                .field("steps", steps)
                .field("restore_cursor", restore_cursor)
                .finish(),
            ActionTarget::MouseScroll { vertical, delta } => f
                .debug_struct("MouseScroll")
                .field("vertical", vertical)
                .field("delta", delta)
                .finish(),
            ActionTarget::TypeText { text } => f
                .debug_struct("TypeText")
                .field(
                    "text",
                    &format!("<redacted {} chars>", text.chars().count()),
                )
                .finish(),
        }
    }
}

impl ActionTarget {
    pub const fn hold(&self) -> Duration {
        match self {
            ActionTarget::Keyboard(a) => a.hold(),
            ActionTarget::Mouse(a) | ActionTarget::MouseMulti { action: a, .. } => a.hold(),
            ActionTarget::MouseMove { .. }
            | ActionTarget::MouseDrag { .. }
            | ActionTarget::MouseScroll { .. }
            | ActionTarget::KeyDown(_)
            | ActionTarget::KeyUp(_)
            | ActionTarget::TypeText { .. } => Duration::ZERO,
        }
    }
}

/// Maximum allowed delay for an `AfterElapsed` trigger (24 hours in milliseconds).
pub const MAX_AFTER_ELAPSED_MS: u64 = 86_400_000;

/// Execution trigger for an action inside an [`IntervalPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ActionTrigger {
    /// Fires on its own repeating interval.
    #[default]
    Interval,
    /// Fires immediately before `target_index` (0-based in the plan), after `delay`.
    Before {
        target_index: usize,
        delay: Duration,
    },
    /// Fires immediately after `target_index` (0-based in the plan), after `delay`.
    After {
        target_index: usize,
        delay: Duration,
    },
    /// Fires once when a run starts (after any start countdown).
    OnStart,
    /// Fires once when a run completes normally (never on manual stop/cancel/fault).
    OnCompletion,
    /// Fires once after `elapsed_ms` (`1..=86_400_000`) of active run time.
    AfterElapsed { elapsed_ms: u64 },
    /// Previous target action was deleted; refuses to run until fixed or removed.
    Broken { deleted_target_1based: usize },
}

/// Validates that all `Before`/`After` triggers reference in-bounds targets, have no
/// broken links, no self-reference, and form no cycles, and that `AfterElapsed` delays
/// are strictly within `1..=MAX_AFTER_ELAPSED_MS`.
pub fn validate_triggers(triggers: &[ActionTrigger]) -> Result<(), String> {
    let len = triggers.len();
    for (idx, trigger) in triggers.iter().enumerate() {
        let target = match *trigger {
            ActionTrigger::Interval | ActionTrigger::OnStart | ActionTrigger::OnCompletion => {
                continue;
            }
            ActionTrigger::AfterElapsed { elapsed_ms } => {
                if elapsed_ms == 0 || elapsed_ms > MAX_AFTER_ELAPSED_MS {
                    return Err(format!(
                        "Action {} elapsed delay must be between 1 ms and 24 hours ({MAX_AFTER_ELAPSED_MS} ms).",
                        idx + 1
                    ));
                }
                continue;
            }
            ActionTrigger::Broken {
                deleted_target_1based,
            } => {
                return Err(format!(
                    "Action {} has a broken link (target #{deleted_target_1based} was deleted). Fix or disable it before starting.",
                    idx + 1
                ));
            }
            ActionTrigger::Before { target_index, .. }
            | ActionTrigger::After { target_index, .. } => target_index,
        };
        if target >= len {
            return Err(format!(
                "Action {} references missing Action {}.",
                idx + 1,
                target + 1
            ));
        }
        if target == idx {
            return Err(format!(
                "Action {} cannot run before/after itself.",
                idx + 1
            ));
        }
    }

    // 0 = unvisited, 1 = visiting, 2 = visited
    let mut state = vec![0u8; len];
    for start in 0..len {
        if state[start] != 0 {
            continue;
        }
        let mut cur = start;
        let mut path = Vec::new();
        loop {
            match state[cur] {
                1 => {
                    return Err(format!(
                        "Action chaining contains a cycle involving Action {}.",
                        cur + 1
                    ));
                }
                2 => break,
                _ => {
                    state[cur] = 1;
                    path.push(cur);
                    match triggers[cur] {
                        ActionTrigger::Interval
                        | ActionTrigger::OnStart
                        | ActionTrigger::OnCompletion
                        | ActionTrigger::AfterElapsed { .. }
                        | ActionTrigger::Broken { .. } => break,
                        ActionTrigger::Before { target_index, .. }
                        | ActionTrigger::After { target_index, .. } => {
                            cur = target_index;
                        }
                    }
                }
            }
        }
        for node in path {
            state[node] = 2;
        }
    }
    Ok(())
}

/// A validated keyboard, mouse, or text action paired with its repeating interval and trigger.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IntervalAction {
    pub target: ActionTarget,
    pub interval: Duration,
    pub trigger: ActionTrigger,
}

impl IntervalAction {
    /// Creates a keyboard interval action (backward-compatible helper).
    pub fn new(
        action_index: usize,
        action: KeyboardAction,
        interval: Duration,
    ) -> Result<Self, ScheduleError> {
        Self::keyboard(action_index, action, interval)
    }

    pub fn keyboard(
        action_index: usize,
        action: KeyboardAction,
        interval: Duration,
    ) -> Result<Self, ScheduleError> {
        let _ = IntervalSpec::new(action_index, interval)?;
        Ok(Self {
            target: ActionTarget::Keyboard(action),
            interval,
            trigger: ActionTrigger::Interval,
        })
    }

    pub fn mouse(
        action_index: usize,
        action: MouseAction,
        interval: Duration,
    ) -> Result<Self, ScheduleError> {
        let _ = IntervalSpec::new(action_index, interval)?;
        Ok(Self {
            target: ActionTarget::Mouse(action),
            interval,
            trigger: ActionTrigger::Interval,
        })
    }

    /// Attaches a [`ActionTrigger`] (such as `Before` or `After`).
    pub const fn with_trigger(mut self, trigger: ActionTrigger) -> Self {
        self.trigger = trigger;
        self
    }
}

/// In-memory no-op mouse sink used when callers spawn with keyboard sink only.
struct NoopMouseSink;

impl MouseSink for NoopMouseSink {
    fn dispatch(&mut self, _events: &[MouseEvent]) -> Result<(), DispatchError> {
        Ok(())
    }
}

struct NoopTextSink;

impl TextSink for NoopTextSink {
    fn type_text(&mut self, _text: &str) -> Result<(), DispatchError> {
        Ok(())
    }
}

struct EngineResources<'a> {
    kb_sink: &'a mut dyn InputSink,
    mouse_sink: &'a mut dyn MouseSink,
    text_sink: &'a mut dyn TextSink,
    held_kb: &'a mut HeldInputs,
    held_mouse: &'a mut HeldMouseButtons,
}

impl EngineResources<'_> {
    /// Releases all held keyboard inputs and mouse buttons best-effort.
    /// Returns `Err` if either cleanup failed so callers transition to `Phase::Faulted`.
    fn release_all(&mut self) -> Result<(), String> {
        let kb_res = self.held_kb.release_all(self.kb_sink);
        let mouse_res = self.held_mouse.release_all(self.mouse_sink);
        match (kb_res, mouse_res) {
            (Ok(_), Ok(_)) => Ok(()),
            (Err(kb_err), Ok(_)) => Err(kb_err.to_string()),
            (Ok(_), Err(mouse_err)) => Err(mouse_err.to_string()),
            (Err(kb_err), Err(mouse_err)) => Err(format!("{kb_err}; {mouse_err}")),
        }
    }
}

/// Optional execution limits, focus protection, and start behavior for an automation run.
#[derive(Clone, Default)]
pub struct ExecutionOptions {
    /// Interruptible delay before the first execution begins.
    pub start_countdown: Duration,
    /// Stop cleanly after dispatching this many root executions (`None` = unlimited).
    pub max_executions: Option<u64>,
    /// Stop cleanly once elapsed runtime reaches this limit (`None` = unlimited).
    pub max_duration: Option<Duration>,
    /// When `true`, root interval actions fire immediately after countdown before waiting.
    pub immediate_first: bool,
    /// Optional target-window focus rule checked before dispatching actions.
    pub target_rule: Option<TargetWindowRule>,
    /// Hook-free foreground inspector paired with `target_rule`.
    pub foreground_provider: Option<Arc<dyn ForegroundProvider>>,
    /// Optional pixel color condition checked before dispatching actions.
    pub pixel_condition: Option<PixelCondition>,
    /// Hook-free screen pixel sampler paired with `pixel_condition`.
    pub color_provider: Option<Arc<dyn ScreenColorProvider>>,
}

impl fmt::Debug for ExecutionOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecutionOptions")
            .field("start_countdown", &self.start_countdown)
            .field("max_executions", &self.max_executions)
            .field("max_duration", &self.max_duration)
            .field("immediate_first", &self.immediate_first)
            .field("target_rule", &self.target_rule)
            .field(
                "foreground_provider",
                &self.foreground_provider.as_ref().map(|_| "<provider>"),
            )
            .field("pixel_condition", &self.pixel_condition)
            .field(
                "color_provider",
                &self.color_provider.as_ref().map(|_| "<provider>"),
            )
            .finish()
    }
}

/// A list of repeating keyboard/mouse actions for a run.
#[derive(Debug, Clone)]
pub struct IntervalPlan {
    pub actions: Vec<IntervalAction>,
    pub options: ExecutionOptions,
}

impl IntervalPlan {
    pub fn new(actions: Vec<IntervalAction>) -> Result<Self, ScheduleError> {
        for (idx, item) in actions.iter().enumerate() {
            if matches!(item.trigger, ActionTrigger::Interval) {
                let _ = IntervalSpec::new(idx, item.interval)?;
            }
        }
        Ok(Self {
            actions,
            options: ExecutionOptions::default(),
        })
    }

    pub fn with_options(mut self, options: ExecutionOptions) -> Self {
        self.options = options;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
}

/// Platform-independent local wall-clock source for [`RunPlan::Scheduled`].
pub trait WallClock: Send + Sync {
    fn local_now(&self) -> LocalDateTime;
}

/// Execution plan passed to [`EngineHandle::start_run`].
#[derive(Clone)]
pub enum RunPlan {
    Interval(IntervalPlan),
    Sequence {
        actions: Vec<ActionTarget>,
        plan: SequencePlan,
    },
    Scheduled {
        schedule: SchedulePlan,
        actions: Vec<ActionTarget>,
        wall_clock: Arc<dyn WallClock>,
        grace_secs: u64,
        poll_interval: Duration,
    },
}

impl fmt::Debug for RunPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunPlan::Interval(p) => f.debug_tuple("Interval").field(p).finish(),
            RunPlan::Sequence { actions, plan } => f
                .debug_struct("Sequence")
                .field("actions", actions)
                .field("plan", plan)
                .finish(),
            RunPlan::Scheduled {
                schedule,
                actions,
                grace_secs,
                poll_interval,
                ..
            } => f
                .debug_struct("Scheduled")
                .field("schedule", schedule)
                .field("actions", actions)
                .field("grace_secs", grace_secs)
                .field("poll_interval", poll_interval)
                .finish(),
        }
    }
}

/// Commands sent to the engine thread.
#[derive(Debug, Clone)]
pub enum EngineCommand {
    Start {
        plan: IntervalPlan,
        run_gen: u64,
    },
    StartRun {
        plan: RunPlan,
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
    StoppedWithReason {
        run_gen: u64,
        reason: String,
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
    /// Spawns the engine thread with a keyboard sink and an in-memory no-op mouse sink.
    pub fn spawn(sink: Box<dyn InputSink + Send>, clock: Box<dyn Clock + Send>) -> Self {
        Self::spawn_with_mouse(sink, Box::new(NoopMouseSink), clock)
    }

    /// Spawns the engine thread, transferring exclusive ownership of keyboard and mouse sinks
    /// plus an in-memory no-op text sink.
    pub fn spawn_with_mouse(
        kb_sink: Box<dyn InputSink + Send>,
        mouse_sink: Box<dyn MouseSink + Send>,
        clock: Box<dyn Clock + Send>,
    ) -> Self {
        Self::spawn_with_sinks(kb_sink, mouse_sink, Box::new(NoopTextSink), clock)
    }

    /// Spawns the engine thread with keyboard, mouse, and Unicode text sinks.
    pub fn spawn_with_sinks(
        kb_sink: Box<dyn InputSink + Send>,
        mouse_sink: Box<dyn MouseSink + Send>,
        text_sink: Box<dyn TextSink + Send>,
        clock: Box<dyn Clock + Send>,
    ) -> Self {
        let control = Arc::new(Control::new());
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let thread_control = Arc::clone(&control);
        let join_handle = thread::spawn(move || {
            run_engine_thread(
                thread_control,
                kb_sink,
                mouse_sink,
                text_sink,
                clock,
                cmd_rx,
                event_tx,
                shutdown_tx,
            );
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

    /// Starts a new interval run generation. Succeeds only when `phase == Phase::Idle`.
    pub fn start(&self, plan: IntervalPlan) -> Result<u64, ControlError> {
        self.start_run(RunPlan::Interval(plan))
    }

    /// Starts a new [`RunPlan`] generation (`Interval` or `Sequence`). Succeeds only when
    /// `phase == Phase::Idle`.
    pub fn start_run(&self, plan: RunPlan) -> Result<u64, ControlError> {
        let run_gen = self.control.begin_run()?;
        let _ = self.cmd_tx.send(EngineCommand::StartRun { plan, run_gen });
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

#[allow(clippy::too_many_arguments)]
fn run_engine_thread(
    control: Arc<Control>,
    mut kb_sink: Box<dyn InputSink + Send>,
    mut mouse_sink: Box<dyn MouseSink + Send>,
    mut text_sink: Box<dyn TextSink + Send>,
    clock: Box<dyn Clock + Send>,
    cmd_rx: Receiver<EngineCommand>,
    event_tx: Sender<EngineEvent>,
    shutdown_tx: Sender<ShutdownNotice>,
) {
    let mut held_kb = HeldInputs::new();
    let mut held_mouse = HeldMouseButtons::new();

    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut res = EngineResources {
            kb_sink: &mut *kb_sink,
            mouse_sink: &mut *mouse_sink,
            text_sink: &mut *text_sink,
            held_kb: &mut held_kb,
            held_mouse: &mut held_mouse,
        };
        engine_loop(&control, &mut res, &*clock, &cmd_rx, &event_tx)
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

            let mut res = EngineResources {
                kb_sink: &mut *kb_sink,
                mouse_sink: &mut *mouse_sink,
                text_sink: &mut *text_sink,
                held_kb: &mut held_kb,
                held_mouse: &mut held_mouse,
            };
            // Best-effort cleanup strictly on the engine thread.
            let cleanup_note = match res.release_all() {
                Ok(()) => "held inputs released after panic".to_string(),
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
    res: &mut EngineResources<'_>,
    clock: &dyn Clock,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
) -> ShutdownNotice {
    loop {
        if control.snapshot().shutdown {
            return finish_shutdown(control, res, event_tx);
        }

        let cmd = match cmd_rx.recv() {
            Ok(cmd) => cmd,
            Err(_) => return finish_shutdown(control, res, event_tx),
        };

        match cmd {
            EngineCommand::Start { plan, run_gen } => {
                if let Some(exit) =
                    run_generation(control, res, clock, cmd_rx, event_tx, plan, run_gen)
                {
                    return exit;
                }
            }
            EngineCommand::StartRun { plan, run_gen } => {
                let exit = match plan {
                    RunPlan::Interval(interval_plan) => run_generation(
                        control,
                        res,
                        clock,
                        cmd_rx,
                        event_tx,
                        interval_plan,
                        run_gen,
                    ),
                    RunPlan::Sequence { actions, plan } => run_sequence_generation(
                        control, res, clock, cmd_rx, event_tx, actions, plan, run_gen,
                    ),
                    RunPlan::Scheduled {
                        schedule,
                        actions,
                        wall_clock,
                        grace_secs,
                        poll_interval,
                    } => run_scheduled_generation(
                        control,
                        res,
                        clock,
                        cmd_rx,
                        event_tx,
                        schedule,
                        actions,
                        wall_clock,
                        grace_secs,
                        poll_interval,
                        run_gen,
                    ),
                };
                if let Some(exit) = exit {
                    return exit;
                }
            }
            EngineCommand::Recover => {
                if control.snapshot().phase == Phase::Faulted {
                    match res.release_all() {
                        Ok(()) => {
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
                return finish_shutdown(control, res, event_tx);
            }
            EngineCommand::Pause { .. }
            | EngineCommand::Resume { .. }
            | EngineCommand::Stop { .. } => {
                // No active run; stale/duplicate control command is safely ignored.
            }
        }
    }
}

enum FocusCheckOutcome {
    Allow,
    Skip,
    BreakBatch,
    Ended,
    Shutdown(ShutdownNotice),
}

fn check_pixel_condition(options: &ExecutionOptions) -> bool {
    let Some(cond) = options.pixel_condition.as_ref() else {
        return true;
    };
    let Some(provider) = options.color_provider.as_ref() else {
        return true;
    };
    // Fail safe: if sampling returns `None`, skip dispatch rather than blindly clicking.
    provider
        .pixel_at(cond.x, cond.y)
        .is_some_and(|rgb| cond.matches(rgb))
}

fn check_focus_guard(
    control: &Control,
    options: &ExecutionOptions,
    res: &mut EngineResources<'_>,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
) -> FocusCheckOutcome {
    let Some(rule) = options.target_rule.as_ref() else {
        return FocusCheckOutcome::Allow;
    };
    if rule.is_unrestricted() {
        return FocusCheckOutcome::Allow;
    }
    let Some(provider) = options.foreground_provider.as_ref() else {
        return FocusCheckOutcome::Allow;
    };
    if rule.stop_on_close && provider.is_rule_window_open(rule) == Some(false) {
        return match handle_cancel_with_reason(
            control,
            res,
            event_tx,
            run_gen,
            Some("Stopped: target window closed."),
        ) {
            Some(exit) => FocusCheckOutcome::Shutdown(exit),
            None => FocusCheckOutcome::Ended,
        };
    }
    if let Some(info) = provider.foreground()
        && rule.matches(&info)
    {
        return FocusCheckOutcome::Allow;
    }

    match rule.on_focus_loss {
        FocusLossPolicy::Skip => FocusCheckOutcome::Skip,
        FocusLossPolicy::Pause => {
            let _ = control.request_pause(run_gen);
            match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                PauseOutcome::Shutdown(exit) => FocusCheckOutcome::Shutdown(exit),
                PauseOutcome::Ended => FocusCheckOutcome::Ended,
                PauseOutcome::Resumed => FocusCheckOutcome::BreakBatch,
            }
        }
        FocusLossPolicy::Stop => match handle_cancel(control, res, event_tx, run_gen) {
            Some(exit) => FocusCheckOutcome::Shutdown(exit),
            None => FocusCheckOutcome::Ended,
        },
    }
}

fn run_generation(
    control: &Control,
    res: &mut EngineResources<'_>,
    clock: &dyn Clock,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    plan: IntervalPlan,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    // Check for cancellation or shutdown that arrived before Start was dequeued.
    let snap = control.snapshot();
    if snap.shutdown {
        return Some(finish_shutdown(control, res, event_tx));
    }
    if snap.cancelled_gen >= run_gen || snap.run_gen != run_gen {
        return handle_cancel(control, res, event_tx, run_gen);
    }

    let _ = event_tx.send(EngineEvent::Started { run_gen });

    let options = plan.options.clone();
    if !options.start_countdown.is_zero() {
        let countdown_deadline = clock.now() + options.start_countdown;
        match control.wait_until(clock, countdown_deadline, run_gen) {
            WaitOutcome::Shutdown => return Some(finish_shutdown(control, res, event_tx)),
            WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                return handle_cancel(control, res, event_tx, run_gen);
            }
            WaitOutcome::Paused => match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                PauseOutcome::Shutdown(exit) => return Some(exit),
                PauseOutcome::Ended => return None,
                PauseOutcome::Resumed => {}
            },
            WaitOutcome::Deadline => {}
        }
    }

    let specs: Vec<IntervalSpec> = plan
        .actions
        .iter()
        .enumerate()
        .filter(|(_, a)| matches!(a.trigger, ActionTrigger::Interval))
        .map(|(i, a)| IntervalSpec {
            action_index: i,
            interval: a.interval,
        })
        .collect();
    if specs.is_empty() {
        return handle_cancel(control, res, event_tx, run_gen);
    }

    let run_start = clock.now();
    let end_deadline = options.max_duration.and_then(|d| run_start.checked_add(d));
    let mut executed: u64 = 0;

    let mut scheduler = match IntervalScheduler::new(run_start, &specs) {
        Ok(s) => s,
        Err(err) => {
            transition_phase(control, Phase::Faulted);
            let _ = event_tx.send(EngineEvent::Faulted {
                detail: err.to_string(),
            });
            return None;
        }
    };

    let on_start_indices: Vec<usize> = plan
        .actions
        .iter()
        .enumerate()
        .filter_map(|(idx, a)| matches!(a.trigger, ActionTrigger::OnStart).then_some(idx))
        .collect();
    let mut pending_elapsed: Vec<(usize, std::time::Instant)> = plan
        .actions
        .iter()
        .enumerate()
        .filter_map(|(idx, a)| match a.trigger {
            ActionTrigger::AfterElapsed { elapsed_ms } => {
                Some((idx, run_start + Duration::from_millis(elapsed_ms)))
            }
            _ => None,
        })
        .collect();

    // Run `OnStart` triggers once before repeating ticks begin.
    for idx in on_start_indices {
        match execute_chain(
            control, res, clock, cmd_rx, event_tx, &plan, run_gen, idx, 0,
        ) {
            ChainOutcome::Continue => {}
            ChainOutcome::BreakBatch => break,
            ChainOutcome::Ended => return None,
            ChainOutcome::Shutdown(exit) => return Some(exit),
        }
    }

    if specs.is_empty() && pending_elapsed.is_empty() {
        return finish_run_with_completion(control, res, clock, cmd_rx, event_tx, &plan, run_gen);
    }

    if options.immediate_first {
        for spec in &specs {
            if let Some(end) = end_deadline
                && clock.now() >= end
            {
                return finish_run_with_completion(
                    control, res, clock, cmd_rx, event_tx, &plan, run_gen,
                );
            }
            match check_focus_guard(control, &options, res, cmd_rx, event_tx, run_gen) {
                FocusCheckOutcome::Allow => {}
                FocusCheckOutcome::Skip => continue,
                FocusCheckOutcome::BreakBatch => break,
                FocusCheckOutcome::Ended => return None,
                FocusCheckOutcome::Shutdown(exit) => return Some(exit),
            }
            if !check_pixel_condition(&options) {
                continue;
            }
            match execute_chain(
                control,
                res,
                clock,
                cmd_rx,
                event_tx,
                &plan,
                run_gen,
                spec.action_index,
                0,
            ) {
                ChainOutcome::Continue => {
                    executed = executed.saturating_add(1);
                    if let Some(limit) = options.max_executions
                        && executed >= limit
                    {
                        return finish_run_with_completion(
                            control, res, clock, cmd_rx, event_tx, &plan, run_gen,
                        );
                    }
                }
                ChainOutcome::BreakBatch => break,
                ChainOutcome::Ended => return None,
                ChainOutcome::Shutdown(exit) => return Some(exit),
            }
        }
    }

    loop {
        if let Some(end) = end_deadline
            && clock.now() >= end
        {
            return finish_run_with_completion(
                control, res, clock, cmd_rx, event_tx, &plan, run_gen,
            );
        }
        let next_tick = scheduler.next_deadline();
        let next_elapsed = pending_elapsed.iter().map(|(_, d)| *d).min();
        let Some(base_deadline) = (match (next_tick, next_elapsed) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }) else {
            return finish_run_with_completion(
                control, res, clock, cmd_rx, event_tx, &plan, run_gen,
            );
        };
        let deadline = match end_deadline {
            Some(end) if end < base_deadline => end,
            _ => base_deadline,
        };

        match control.wait_until(clock, deadline, run_gen) {
            WaitOutcome::Shutdown => return Some(finish_shutdown(control, res, event_tx)),
            WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                return handle_cancel(control, res, event_tx, run_gen);
            }
            WaitOutcome::Paused => match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                PauseOutcome::Shutdown(exit) => return Some(exit),
                PauseOutcome::Ended => return None,
                PauseOutcome::Resumed => continue,
            },
            WaitOutcome::Deadline => {}
        }

        let now = clock.now();
        if let Some(end) = end_deadline
            && now >= end
        {
            return finish_run_with_completion(
                control, res, clock, cmd_rx, event_tx, &plan, run_gen,
            );
        }

        // Fire any `AfterElapsed` one-shot triggers whose deadline has arrived.
        let mut due_elapsed = Vec::new();
        let mut remaining_elapsed = Vec::with_capacity(pending_elapsed.len());
        for (idx, due_at) in pending_elapsed.drain(..) {
            if due_at <= now {
                due_elapsed.push(idx);
            } else {
                remaining_elapsed.push((idx, due_at));
            }
        }
        pending_elapsed = remaining_elapsed;
        for idx in due_elapsed {
            match execute_chain(
                control, res, clock, cmd_rx, event_tx, &plan, run_gen, idx, 0,
            ) {
                ChainOutcome::Continue => {}
                ChainOutcome::BreakBatch => break,
                ChainOutcome::Ended => return None,
                ChainOutcome::Shutdown(exit) => return Some(exit),
            }
        }

        let due = scheduler.pop_due(now);
        for event in due {
            match check_focus_guard(control, &options, res, cmd_rx, event_tx, run_gen) {
                FocusCheckOutcome::Allow => {}
                FocusCheckOutcome::Skip => continue,
                FocusCheckOutcome::BreakBatch => break,
                FocusCheckOutcome::Ended => return None,
                FocusCheckOutcome::Shutdown(exit) => return Some(exit),
            }
            if !check_pixel_condition(&options) {
                continue;
            }
            match execute_chain(
                control,
                res,
                clock,
                cmd_rx,
                event_tx,
                &plan,
                run_gen,
                event.action_index,
                0,
            ) {
                ChainOutcome::Continue => {
                    executed = executed.saturating_add(1);
                    if let Some(limit) = options.max_executions
                        && executed >= limit
                    {
                        return finish_run_with_completion(
                            control, res, clock, cmd_rx, event_tx, &plan, run_gen,
                        );
                    }
                }
                ChainOutcome::BreakBatch => break,
                ChainOutcome::Ended => return None,
                ChainOutcome::Shutdown(exit) => return Some(exit),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_run_with_completion(
    control: &Control,
    res: &mut EngineResources<'_>,
    clock: &dyn Clock,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    plan: &IntervalPlan,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    let on_complete_indices: Vec<usize> = plan
        .actions
        .iter()
        .enumerate()
        .filter_map(|(idx, a)| matches!(a.trigger, ActionTrigger::OnCompletion).then_some(idx))
        .collect();
    for idx in on_complete_indices {
        match execute_chain(control, res, clock, cmd_rx, event_tx, plan, run_gen, idx, 0) {
            ChainOutcome::Continue => {}
            ChainOutcome::BreakBatch => break,
            ChainOutcome::Ended => return None,
            ChainOutcome::Shutdown(exit) => return Some(exit),
        }
    }
    finish_run_cleanly(control, res, event_tx, run_gen)
}

fn finish_run_cleanly(
    control: &Control,
    res: &mut EngineResources<'_>,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    if let Err(err) = res.release_all() {
        transition_phase(control, Phase::Faulted);
        let _ = event_tx.send(EngineEvent::Faulted {
            detail: format!("Held-input cleanup failed at end of run: {err}"),
        });
        return None;
    }
    transition_phase(control, Phase::Idle);
    let _ = event_tx.send(EngineEvent::Stopped { run_gen });
    None
}

const MAX_CHAIN_DEPTH: usize = 64;

enum ChainOutcome {
    Continue,
    BreakBatch,
    Ended,
    Shutdown(ShutdownNotice),
}

#[allow(clippy::too_many_arguments)]
fn execute_chain(
    control: &Control,
    res: &mut EngineResources<'_>,
    clock: &dyn Clock,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    plan: &IntervalPlan,
    run_gen: u64,
    action_index: usize,
    depth: usize,
) -> ChainOutcome {
    if depth >= MAX_CHAIN_DEPTH {
        let _ = event_tx.send(EngineEvent::DispatchFailed {
            run_gen,
            action_index,
            detail: "Action chain exceeded maximum depth.".to_string(),
        });
        return ChainOutcome::Continue;
    }

    // 1. Execute Before children in list order.
    for (child_idx, child) in plan.actions.iter().enumerate() {
        if let ActionTrigger::Before {
            target_index,
            delay,
        } = child.trigger
            && target_index == action_index
        {
            if !delay.is_zero() {
                match control.wait_until(clock, clock.now() + delay, run_gen) {
                    WaitOutcome::Shutdown => {
                        return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
                    }
                    WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                        let _ = handle_cancel(control, res, event_tx, run_gen);
                        return ChainOutcome::Ended;
                    }
                    WaitOutcome::Paused => {
                        return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                            PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                            PauseOutcome::Ended => ChainOutcome::Ended,
                            PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                        };
                    }
                    WaitOutcome::Deadline => {}
                }
            }
            match execute_chain(
                control,
                res,
                clock,
                cmd_rx,
                event_tx,
                plan,
                run_gen,
                child_idx,
                depth + 1,
            ) {
                ChainOutcome::Continue => {}
                other => return other,
            }
        }
    }

    // 2. Execute current action (shared with Sequence & Scheduled modes).
    let item = &plan.actions[action_index];
    match dispatch_single_target(
        control,
        res,
        clock,
        cmd_rx,
        event_tx,
        run_gen,
        action_index,
        item.target.clone(),
        item.target.hold(),
    ) {
        ChainOutcome::Continue => {}
        other => return other,
    }

    // 3. Execute After children in list order.
    for (child_idx, child) in plan.actions.iter().enumerate() {
        if let ActionTrigger::After {
            target_index,
            delay,
        } = child.trigger
            && target_index == action_index
        {
            if !delay.is_zero() {
                match control.wait_until(clock, clock.now() + delay, run_gen) {
                    WaitOutcome::Shutdown => {
                        return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
                    }
                    WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                        let _ = handle_cancel(control, res, event_tx, run_gen);
                        return ChainOutcome::Ended;
                    }
                    WaitOutcome::Paused => {
                        return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                            PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                            PauseOutcome::Ended => ChainOutcome::Ended,
                            PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                        };
                    }
                    WaitOutcome::Deadline => {}
                }
            }
            match execute_chain(
                control,
                res,
                clock,
                cmd_rx,
                event_tx,
                plan,
                run_gen,
                child_idx,
                depth + 1,
            ) {
                ChainOutcome::Continue => {}
                other => return other,
            }
        }
    }

    ChainOutcome::Continue
}

/// Restores the cursor to `saved_pos` if and only if both `saved_pos` and the current
/// cursor position are known and the user has not moved the pointer beyond
/// [`RESTORE_CURSOR_TOLERANCE_PX`] from `target_pos`. Never faults if `cursor_pos()` is `None`.
fn restore_cursor_if_unmoved(
    res: &mut EngineResources<'_>,
    saved_pos: Option<(i32, i32)>,
    target_pos: Option<(i32, i32)>,
) {
    let (Some(saved), Some(target)) = (saved_pos, target_pos) else {
        return;
    };
    if !res.held_mouse.is_empty() {
        return;
    }
    let Some(current) = res.mouse_sink.cursor_pos() else {
        return;
    };
    if should_restore_cursor(target, current, RESTORE_CURSOR_TOLERANCE_PX) {
        let _ = res.held_mouse.dispatch(
            res.mouse_sink,
            &[MouseEvent::MoveTo {
                x: saved.0,
                y: saved.1,
            }],
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_single_target(
    control: &Control,
    res: &mut EngineResources<'_>,
    clock: &dyn Clock,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
    action_index: usize,
    target: ActionTarget,
    hold: Duration,
) -> ChainOutcome {
    // Handle mouse drag: move to start -> press -> interruptible linear interpolation -> release.
    if let ActionTarget::MouseDrag {
        button,
        start,
        end,
        duration_ms,
        steps,
        restore_cursor,
    } = target
    {
        let total_steps = steps.clamp(1, MAX_DRAG_STEPS);
        let initial_cursor = res.mouse_sink.cursor_pos();
        let saved_pos = if restore_cursor { initial_cursor } else { None };
        let start_xy = match start {
            MousePosition::Fixed { x, y } => Some((x, y)),
            MousePosition::Relative { dx, dy } => {
                initial_cursor.map(|(cx, cy)| (cx.saturating_add(dx), cy.saturating_add(dy)))
            }
            MousePosition::Current => initial_cursor,
        };
        let end_xy = match end {
            MousePosition::Fixed { x, y } => Some((x, y)),
            MousePosition::Relative { dx, dy } => {
                start_xy.map(|(sx, sy)| (sx.saturating_add(dx), sy.saturating_add(dy)))
            }
            MousePosition::Current => start_xy,
        };

        let press_res = control.try_dispatch_with_gate(run_gen, || {
            let mut events = Vec::with_capacity(2);
            match start {
                MousePosition::Current => {}
                MousePosition::Fixed { x, y } => events.push(MouseEvent::MoveTo { x, y }),
                MousePosition::Relative { dx, dy } => {
                    events.push(MouseEvent::MoveRelative { dx, dy });
                }
            }
            events.push(MouseEvent::ButtonDown(button));
            res.held_mouse
                .dispatch(res.mouse_sink, &events)
                .map_err(|e| e.to_string())
        });
        match press_res {
            Ok(Ok(())) => {
                let _ = event_tx.send(EngineEvent::ActionDispatched {
                    run_gen,
                    action_index,
                });
            }
            Ok(Err(detail)) => {
                let _ = event_tx.send(EngineEvent::DispatchFailed {
                    run_gen,
                    action_index,
                    detail,
                });
                if let Err(cleanup_err) = res.release_all() {
                    transition_phase(control, Phase::Faulted);
                    let _ = event_tx.send(EngineEvent::Faulted {
                        detail: format!(
                            "Held-input cleanup failed after drag press error: {cleanup_err}"
                        ),
                    });
                    return ChainOutcome::Ended;
                }
                return ChainOutcome::Continue;
            }
            Err(DispatchRefused::Shutdown) => {
                return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
            }
            Err(DispatchRefused::Cancelled | DispatchRefused::Superseded) => {
                let _ = handle_cancel(control, res, event_tx, run_gen);
                return ChainOutcome::Ended;
            }
            Err(DispatchRefused::Paused) => {
                return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                    PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                    PauseOutcome::Ended => ChainOutcome::Ended,
                    PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                };
            }
            Err(DispatchRefused::NotRunning { .. }) => {
                let _ = handle_cancel(control, res, event_tx, run_gen);
                return ChainOutcome::Ended;
            }
        }

        let slice = if duration_ms > 0 {
            Duration::from_millis(duration_ms) / total_steps
        } else {
            Duration::ZERO
        };

        let mut last_rel = (0i32, 0i32);
        let mut last_move_target = start_xy;
        for step in 1..=total_steps {
            if !slice.is_zero() {
                match control.wait_until(clock, clock.now() + slice, run_gen) {
                    WaitOutcome::Shutdown => {
                        return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
                    }
                    WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                        let _ = handle_cancel(control, res, event_tx, run_gen);
                        restore_cursor_if_unmoved(res, saved_pos, last_move_target);
                        return ChainOutcome::Ended;
                    }
                    WaitOutcome::Paused => {
                        return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                            PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                            PauseOutcome::Ended => ChainOutcome::Ended,
                            PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                        };
                    }
                    WaitOutcome::Deadline => {}
                }
            }

            let move_ev = match (start_xy, end_xy, end) {
                (Some(s), Some(e), _) => {
                    let (nx, ny) = interpolate_point(s, e, step, total_steps);
                    last_move_target = Some((nx, ny));
                    Some(MouseEvent::MoveTo { x: nx, y: ny })
                }
                (_, _, MousePosition::Relative { dx, dy }) => {
                    let (nx, ny) = interpolate_point((0, 0), (dx, dy), step, total_steps);
                    let step_dx = nx - last_rel.0;
                    let step_dy = ny - last_rel.1;
                    last_rel = (nx, ny);
                    if step_dx == 0 && step_dy == 0 {
                        None
                    } else {
                        Some(MouseEvent::MoveRelative {
                            dx: step_dx,
                            dy: step_dy,
                        })
                    }
                }
                _ => None,
            };

            if let Some(ev) = move_ev
                && let Err(err) = res.held_mouse.dispatch(res.mouse_sink, &[ev])
            {
                let _ = event_tx.send(EngineEvent::DispatchFailed {
                    run_gen,
                    action_index,
                    detail: err.to_string(),
                });
                if let Err(cleanup_err) = res.release_all() {
                    transition_phase(control, Phase::Faulted);
                    let _ = event_tx.send(EngineEvent::Faulted {
                        detail: format!(
                            "Held-input cleanup failed after drag move error: {cleanup_err}"
                        ),
                    });
                    return ChainOutcome::Ended;
                }
                return ChainOutcome::Continue;
            }
        }

        if let Err(err) = res
            .held_mouse
            .dispatch(res.mouse_sink, &[MouseEvent::ButtonUp(button)])
        {
            let _ = event_tx.send(EngineEvent::DispatchFailed {
                run_gen,
                action_index,
                detail: err.to_string(),
            });
            if let Err(cleanup_err) = res.release_all() {
                transition_phase(control, Phase::Faulted);
                let _ = event_tx.send(EngineEvent::Faulted {
                    detail: format!("Held-input cleanup failed during drag release: {cleanup_err}"),
                });
                return ChainOutcome::Ended;
            }
        } else {
            restore_cursor_if_unmoved(res, saved_pos, end_xy.or(last_move_target));
        }
        return ChainOutcome::Continue;
    }

    // Handle multi-click by moving once, then repeating down -> hold -> up -> spacing.
    if let ActionTarget::MouseMulti {
        action,
        clicks,
        click_spacing,
    } = target
    {
        let total_clicks = clicks.clamp(1, MAX_CLICKS);
        let button = action.button();
        let (saved_pos, restore_target) = match action.position() {
            MousePosition::Fixed { x, y } if action.restore_cursor() => {
                (res.mouse_sink.cursor_pos(), Some((x, y)))
            }
            _ => (None, None),
        };
        for c in 0..total_clicks {
            let press_res = control.try_dispatch_with_gate(run_gen, || {
                let mut events = Vec::with_capacity(2);
                if c == 0 {
                    match action.position() {
                        MousePosition::Current => {}
                        MousePosition::Fixed { x, y } => events.push(MouseEvent::MoveTo { x, y }),
                        MousePosition::Relative { dx, dy } => {
                            events.push(MouseEvent::MoveRelative { dx, dy });
                        }
                    }
                }
                events.push(MouseEvent::ButtonDown(button));
                res.held_mouse
                    .dispatch(res.mouse_sink, &events)
                    .map_err(|e| e.to_string())
            });
            match press_res {
                Ok(Ok(())) => {
                    if c == 0 {
                        let _ = event_tx.send(EngineEvent::ActionDispatched {
                            run_gen,
                            action_index,
                        });
                    }
                }
                Ok(Err(detail)) => {
                    let _ = event_tx.send(EngineEvent::DispatchFailed {
                        run_gen,
                        action_index,
                        detail,
                    });
                    if let Err(cleanup_err) = res.release_all() {
                        transition_phase(control, Phase::Faulted);
                        let _ = event_tx.send(EngineEvent::Faulted {
                            detail: format!(
                                "Held-input cleanup failed after dispatch error: {cleanup_err}"
                            ),
                        });
                        return ChainOutcome::Ended;
                    }
                    return ChainOutcome::Continue;
                }
                Err(DispatchRefused::Shutdown) => {
                    return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
                }
                Err(DispatchRefused::Cancelled | DispatchRefused::Superseded) => {
                    let _ = handle_cancel(control, res, event_tx, run_gen);
                    return ChainOutcome::Ended;
                }
                Err(DispatchRefused::Paused) => {
                    return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                        PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                        PauseOutcome::Ended => ChainOutcome::Ended,
                        PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                    };
                }
                Err(DispatchRefused::NotRunning { .. }) => {
                    let _ = handle_cancel(control, res, event_tx, run_gen);
                    return ChainOutcome::Ended;
                }
            }
            if !hold.is_zero() {
                match control.wait_until(clock, clock.now() + hold, run_gen) {
                    WaitOutcome::Shutdown => {
                        return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
                    }
                    WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                        let _ = handle_cancel(control, res, event_tx, run_gen);
                        return ChainOutcome::Ended;
                    }
                    WaitOutcome::Paused => {
                        return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                            PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                            PauseOutcome::Ended => ChainOutcome::Ended,
                            PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                        };
                    }
                    WaitOutcome::Deadline => {}
                }
            }
            if let Err(err) = res
                .held_mouse
                .dispatch(res.mouse_sink, &[MouseEvent::ButtonUp(button)])
            {
                let _ = event_tx.send(EngineEvent::DispatchFailed {
                    run_gen,
                    action_index,
                    detail: err.to_string(),
                });
                if let Err(cleanup_err) = res.release_all() {
                    transition_phase(control, Phase::Faulted);
                    let _ = event_tx.send(EngineEvent::Faulted {
                        detail: format!("Held-input cleanup failed during release: {cleanup_err}"),
                    });
                    return ChainOutcome::Ended;
                }
                return ChainOutcome::Continue;
            }
            if c + 1 < total_clicks && !click_spacing.is_zero() {
                match control.wait_until(clock, clock.now() + click_spacing, run_gen) {
                    WaitOutcome::Shutdown => {
                        return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
                    }
                    WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                        let _ = handle_cancel(control, res, event_tx, run_gen);
                        restore_cursor_if_unmoved(res, saved_pos, restore_target);
                        return ChainOutcome::Ended;
                    }
                    WaitOutcome::Paused => {
                        return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                            PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                            PauseOutcome::Ended => ChainOutcome::Ended,
                            PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                        };
                    }
                    WaitOutcome::Deadline => {}
                }
            }
        }
        restore_cursor_if_unmoved(res, saved_pos, restore_target);
        return ChainOutcome::Continue;
    }

    let (saved_pos, restore_target) = match target {
        ActionTarget::Mouse(mouse) if mouse.restore_cursor() => match mouse.position() {
            MousePosition::Fixed { x, y } => (res.mouse_sink.cursor_pos(), Some((x, y))),
            _ => (None, None),
        },
        _ => (None, None),
    };

    let press_res = control.try_dispatch_with_gate(run_gen, || match target {
        ActionTarget::Keyboard(kb) => res
            .held_kb
            .press_chord(res.kb_sink, kb.chord())
            .map_err(|e| e.to_string()),
        ActionTarget::KeyDown(chord) => {
            let to_press: Vec<InputEvent> = press_events(chord)
                .into_iter()
                .filter(|ev| match *ev {
                    InputEvent::KeyDown(inp) => !res.held_kb.is_held(inp),
                    InputEvent::KeyUp(_) => false,
                })
                .collect();
            if to_press.is_empty() {
                Ok(())
            } else {
                res.held_kb
                    .dispatch(res.kb_sink, &to_press)
                    .map_err(|e| e.to_string())
            }
        }
        ActionTarget::KeyUp(chord) => {
            let to_release: Vec<InputEvent> = release_events(chord)
                .into_iter()
                .filter(|ev| match *ev {
                    InputEvent::KeyUp(inp) => res.held_kb.is_held(inp),
                    InputEvent::KeyDown(_) => false,
                })
                .collect();
            if to_release.is_empty() {
                Ok(())
            } else {
                res.held_kb
                    .dispatch(res.kb_sink, &to_release)
                    .map_err(|e| e.to_string())
            }
        }
        ActionTarget::Mouse(mouse) => {
            let button = mouse.button();
            let events: Vec<MouseEvent> = match mouse.position() {
                MousePosition::Current => vec![MouseEvent::ButtonDown(button)],
                MousePosition::Fixed { x, y } => {
                    vec![MouseEvent::MoveTo { x, y }, MouseEvent::ButtonDown(button)]
                }
                MousePosition::Relative { dx, dy } => {
                    vec![
                        MouseEvent::MoveRelative { dx, dy },
                        MouseEvent::ButtonDown(button),
                    ]
                }
            };
            res.held_mouse
                .dispatch(res.mouse_sink, &events)
                .map_err(|e| e.to_string())
        }
        ActionTarget::MouseMove { position } => {
            let events = match position {
                MousePosition::Current => return Ok(()),
                MousePosition::Fixed { x, y } => [MouseEvent::MoveTo { x, y }],
                MousePosition::Relative { dx, dy } => [MouseEvent::MoveRelative { dx, dy }],
            };
            res.held_mouse
                .dispatch(res.mouse_sink, &events)
                .map_err(|e| e.to_string())
        }
        ActionTarget::MouseDrag { .. } => Ok(()),
        ActionTarget::MouseScroll { vertical, delta } => {
            let ev = if vertical {
                MouseEvent::ScrollVertical { delta }
            } else {
                MouseEvent::ScrollHorizontal { delta }
            };
            res.held_mouse
                .dispatch(res.mouse_sink, &[ev])
                .map_err(|e| e.to_string())
        }
        ActionTarget::TypeText { ref text } => {
            res.text_sink.type_text(text).map_err(|e| e.to_string())
        }
        ActionTarget::MouseMulti { .. } => unreachable!("handled above"),
    });

    match press_res {
        Ok(Ok(())) => {
            let _ = event_tx.send(EngineEvent::ActionDispatched {
                run_gen,
                action_index,
            });
        }
        Ok(Err(detail)) => {
            let _ = event_tx.send(EngineEvent::DispatchFailed {
                run_gen,
                action_index,
                detail,
            });
            if let Err(cleanup_err) = res.release_all() {
                transition_phase(control, Phase::Faulted);
                let _ = event_tx.send(EngineEvent::Faulted {
                    detail: format!(
                        "Held-input cleanup failed after dispatch error: {cleanup_err}"
                    ),
                });
                return ChainOutcome::Ended;
            }
            return ChainOutcome::Continue;
        }
        Err(DispatchRefused::Shutdown) => {
            return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
        }
        Err(DispatchRefused::Cancelled | DispatchRefused::Superseded) => {
            let _ = handle_cancel(control, res, event_tx, run_gen);
            return ChainOutcome::Ended;
        }
        Err(DispatchRefused::Paused) => {
            return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                PauseOutcome::Ended => ChainOutcome::Ended,
                PauseOutcome::Resumed => ChainOutcome::BreakBatch,
            };
        }
        Err(DispatchRefused::NotRunning { .. }) => {
            let _ = handle_cancel(control, res, event_tx, run_gen);
            return ChainOutcome::Ended;
        }
    }

    if !hold.is_zero() {
        let hold_deadline = clock.now() + hold;
        match control.wait_until(clock, hold_deadline, run_gen) {
            WaitOutcome::Shutdown => {
                return ChainOutcome::Shutdown(finish_shutdown(control, res, event_tx));
            }
            WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                let _ = handle_cancel(control, res, event_tx, run_gen);
                restore_cursor_if_unmoved(res, saved_pos, restore_target);
                return ChainOutcome::Ended;
            }
            WaitOutcome::Paused => {
                return match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                    PauseOutcome::Shutdown(exit) => ChainOutcome::Shutdown(exit),
                    PauseOutcome::Ended => ChainOutcome::Ended,
                    PauseOutcome::Resumed => ChainOutcome::BreakBatch,
                };
            }
            WaitOutcome::Deadline => {}
        }
    }

    let release_res = match target {
        ActionTarget::Keyboard(kb) => res
            .held_kb
            .release_chord(res.kb_sink, kb.chord())
            .map_err(|e| e.to_string()),
        ActionTarget::Mouse(mouse) => res
            .held_mouse
            .dispatch(res.mouse_sink, &[MouseEvent::ButtonUp(mouse.button())])
            .map_err(|e| e.to_string()),
        ActionTarget::MouseScroll { .. }
        | ActionTarget::MouseMove { .. }
        | ActionTarget::MouseDrag { .. }
        | ActionTarget::MouseMulti { .. }
        | ActionTarget::KeyDown(_)
        | ActionTarget::KeyUp(_)
        | ActionTarget::TypeText { .. } => Ok(()),
    };
    if let Err(detail) = release_res {
        let _ = event_tx.send(EngineEvent::DispatchFailed {
            run_gen,
            action_index,
            detail,
        });
        if let Err(cleanup_err) = res.release_all() {
            transition_phase(control, Phase::Faulted);
            let _ = event_tx.send(EngineEvent::Faulted {
                detail: format!("Held-input cleanup failed during release: {cleanup_err}"),
            });
            return ChainOutcome::Ended;
        }
    } else {
        restore_cursor_if_unmoved(res, saved_pos, restore_target);
    }
    ChainOutcome::Continue
}

#[allow(clippy::too_many_arguments)]
fn run_sequence_generation(
    control: &Control,
    res: &mut EngineResources<'_>,
    clock: &dyn Clock,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    actions: Vec<ActionTarget>,
    plan: SequencePlan,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    let snap = control.snapshot();
    if snap.shutdown {
        return Some(finish_shutdown(control, res, event_tx));
    }
    if snap.cancelled_gen >= run_gen || snap.run_gen != run_gen {
        return handle_cancel(control, res, event_tx, run_gen);
    }

    let _ = event_tx.send(EngineEvent::Started { run_gen });
    let mut runner = SequenceRunner::new(plan);

    while let Some(step) = runner.next_step() {
        if !step.delay_before.is_zero() {
            match control.wait_until(clock, clock.now() + step.delay_before, run_gen) {
                WaitOutcome::Shutdown => return Some(finish_shutdown(control, res, event_tx)),
                WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                    return handle_cancel(control, res, event_tx, run_gen);
                }
                WaitOutcome::Paused => {
                    match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                        PauseOutcome::Shutdown(exit) => return Some(exit),
                        PauseOutcome::Ended => return None,
                        PauseOutcome::Resumed => {}
                    }
                }
                WaitOutcome::Deadline => {}
            }
        }

        let Some(target) = actions.get(step.action_index).cloned() else {
            let _ = event_tx.send(EngineEvent::DispatchFailed {
                run_gen,
                action_index: step.action_index,
                detail: format!(
                    "Sequence step references missing action {}",
                    step.action_index + 1
                ),
            });
            continue;
        };

        match dispatch_single_target(
            control,
            res,
            clock,
            cmd_rx,
            event_tx,
            run_gen,
            step.action_index,
            target,
            step.hold,
        ) {
            ChainOutcome::Continue | ChainOutcome::BreakBatch => {}
            ChainOutcome::Ended => return None,
            ChainOutcome::Shutdown(exit) => return Some(exit),
        }
    }

    // Completed finite sequence cleanly; release anything still held and return to Idle.
    if let Err(err) = res.release_all() {
        transition_phase(control, Phase::Faulted);
        let _ = event_tx.send(EngineEvent::Faulted {
            detail: format!("Held-input cleanup failed at end of sequence: {err}"),
        });
        return None;
    }
    transition_phase(control, Phase::Idle);
    let _ = event_tx.send(EngineEvent::Stopped { run_gen });
    None
}

#[allow(clippy::too_many_arguments)]
fn run_scheduled_generation(
    control: &Control,
    res: &mut EngineResources<'_>,
    clock: &dyn Clock,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    schedule: SchedulePlan,
    actions: Vec<ActionTarget>,
    wall_clock: Arc<dyn WallClock>,
    grace_secs: u64,
    poll_interval: Duration,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    let snap = control.snapshot();
    if snap.shutdown {
        return Some(finish_shutdown(control, res, event_tx));
    }
    if snap.cancelled_gen >= run_gen || snap.run_gen != run_gen {
        return handle_cancel(control, res, event_tx, run_gen);
    }

    let _ = event_tx.send(EngineEvent::Started { run_gen });
    let wait_step = if poll_interval.is_zero() {
        Duration::from_millis(250)
    } else {
        poll_interval
    };
    let mut last_check = Some(wall_clock.local_now());

    loop {
        match control.wait_until(clock, clock.now() + wait_step, run_gen) {
            WaitOutcome::Shutdown => return Some(finish_shutdown(control, res, event_tx)),
            WaitOutcome::Cancelled | WaitOutcome::Superseded => {
                return handle_cancel(control, res, event_tx, run_gen);
            }
            WaitOutcome::Paused => match handle_pause(control, res, cmd_rx, event_tx, run_gen) {
                PauseOutcome::Shutdown(exit) => return Some(exit),
                PauseOutcome::Ended => return None,
                PauseOutcome::Resumed => {
                    // Refresh anchor on resume so we do not replay missed runs.
                    last_check = Some(wall_clock.local_now());
                    continue;
                }
            },
            WaitOutcome::Deadline => {}
        }

        let now = wall_clock.local_now();
        let eval = evaluate_tick(&schedule, last_check.as_ref(), &now, grace_secs);
        last_check = Some(now);

        if eval.due_now {
            for (action_index, target) in actions.iter().cloned().enumerate() {
                let hold = target.hold();
                match dispatch_single_target(
                    control,
                    res,
                    clock,
                    cmd_rx,
                    event_tx,
                    run_gen,
                    action_index,
                    target,
                    hold,
                ) {
                    ChainOutcome::Continue | ChainOutcome::BreakBatch => {}
                    ChainOutcome::Ended => return None,
                    ChainOutcome::Shutdown(exit) => return Some(exit),
                }
            }
        }

        let once_done = matches!(schedule.recurrence, ScheduleRecurrence::Once { .. })
            && (eval.due_now || eval.next_run.is_none());
        if once_done || eval.next_run.is_none() {
            if let Err(err) = res.release_all() {
                transition_phase(control, Phase::Faulted);
                let _ = event_tx.send(EngineEvent::Faulted {
                    detail: format!("Held-input cleanup failed at end of schedule: {err}"),
                });
                return None;
            }
            transition_phase(control, Phase::Idle);
            let _ = event_tx.send(EngineEvent::Stopped { run_gen });
            return None;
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
    res: &mut EngineResources<'_>,
    cmd_rx: &Receiver<EngineCommand>,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
) -> PauseOutcome {
    if let Err(err) = res.release_all() {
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
            return PauseOutcome::Shutdown(finish_shutdown(control, res, event_tx));
        }
        if snap.cancelled_gen >= run_gen || snap.run_gen != run_gen {
            let _ = handle_cancel(control, res, event_tx, run_gen);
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
                let _ = handle_cancel(control, res, event_tx, run_gen);
                return PauseOutcome::Ended;
            }
            Ok(EngineCommand::Shutdown) | Err(_) => {
                return PauseOutcome::Shutdown(finish_shutdown(control, res, event_tx));
            }
            Ok(
                EngineCommand::Pause { .. }
                | EngineCommand::Start { .. }
                | EngineCommand::StartRun { .. }
                | EngineCommand::Recover,
            ) => {}
        }
    }
}

fn handle_cancel(
    control: &Control,
    res: &mut EngineResources<'_>,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
) -> Option<ShutdownNotice> {
    handle_cancel_with_reason(control, res, event_tx, run_gen, None)
}

fn handle_cancel_with_reason(
    control: &Control,
    res: &mut EngineResources<'_>,
    event_tx: &Sender<EngineEvent>,
    run_gen: u64,
    reason: Option<&str>,
) -> Option<ShutdownNotice> {
    transition_phase(control, Phase::Stopping);
    control.acknowledge_cancel(run_gen);
    let _ = event_tx.send(EngineEvent::Acknowledged { run_gen });

    match res.release_all() {
        Ok(()) => {
            transition_phase(control, Phase::Idle);
            if let Some(reason) = reason {
                let _ = event_tx.send(EngineEvent::StoppedWithReason {
                    run_gen,
                    reason: reason.to_string(),
                });
            } else {
                let _ = event_tx.send(EngineEvent::Stopped { run_gen });
            }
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
    res: &mut EngineResources<'_>,
    event_tx: &Sender<EngineEvent>,
) -> ShutdownNotice {
    transition_phase(control, Phase::Stopping);
    let snap = control.snapshot();
    if snap.run_gen > 0 {
        control.acknowledge_cancel(snap.run_gen);
    }

    match res.release_all() {
        Ok(()) => {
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

    #[test]
    fn mouse_fixed_click_dispatches_and_cleans_up_held_button_on_stop() {
        let log: Arc<Mutex<Vec<MouseEvent>>> = Arc::new(Mutex::new(Vec::new()));
        struct LogMouseSink(Arc<Mutex<Vec<MouseEvent>>>);
        impl MouseSink for LogMouseSink {
            fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(LogMouseSink(Arc::clone(&log))),
            Box::new(MonotonicClock::new()),
        );
        let action = MouseAction::with_hold(
            crate::input::mouse::MouseButton::Left,
            MousePosition::Fixed { x: -500, y: 300 },
            Duration::from_secs(5),
            false,
        )
        .unwrap();
        let plan = IntervalPlan::new(vec![
            IntervalAction::mouse(0, action, Duration::from_millis(10)).unwrap(),
        ])
        .unwrap();

        let run_gen = engine.start(plan).unwrap();
        assert!(
            wait_for_event(&engine, Duration::from_secs(1), |e| {
                matches!(e, EngineEvent::ActionDispatched { run_gen: g, .. } if *g == run_gen)
            })
            .is_some()
        );

        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let events = log.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                MouseEvent::MoveTo { x: -500, y: 300 },
                MouseEvent::ButtonDown(crate::input::mouse::MouseButton::Left),
                MouseEvent::ButtonUp(crate::input::mouse::MouseButton::Left),
            ]
        );
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn mouse_relative_click_dispatches_move_relative_and_cleans_up() {
        let log: Arc<Mutex<Vec<MouseEvent>>> = Arc::new(Mutex::new(Vec::new()));
        struct LogMouseSink(Arc<Mutex<Vec<MouseEvent>>>);
        impl MouseSink for LogMouseSink {
            fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(LogMouseSink(Arc::clone(&log))),
            Box::new(MonotonicClock::new()),
        );
        let action = MouseAction::with_hold(
            crate::input::mouse::MouseButton::Right,
            MousePosition::Relative { dx: 0, dy: 40 },
            Duration::from_secs(5),
            false,
        )
        .unwrap();
        let plan = IntervalPlan::new(vec![
            IntervalAction::mouse(0, action, Duration::from_millis(10)).unwrap(),
        ])
        .unwrap();

        let run_gen = engine.start(plan).unwrap();
        assert!(
            wait_for_event(&engine, Duration::from_secs(1), |e| {
                matches!(e, EngineEvent::ActionDispatched { run_gen: g, .. } if *g == run_gen)
            })
            .is_some()
        );

        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let events = log.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                MouseEvent::MoveRelative { dx: 0, dy: 40 },
                MouseEvent::ButtonDown(crate::input::mouse::MouseButton::Right),
                MouseEvent::ButtonUp(crate::input::mouse::MouseButton::Right),
            ]
        );
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn before_and_after_chain_executes_in_exact_order() {
        let log: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(NoopMouseSink),
            Box::new(MonotonicClock::new()),
        );

        let root = IntervalAction::keyboard(
            0,
            KeyboardAction::press(KeyChord::key(Key::A)),
            Duration::from_millis(20),
        )
        .unwrap();
        let before = IntervalAction {
            target: ActionTarget::Keyboard(KeyboardAction::press(KeyChord::key(Key::B))),
            interval: Duration::ZERO,
            trigger: ActionTrigger::Before {
                target_index: 0,
                delay: Duration::ZERO,
            },
        };
        let after = IntervalAction {
            target: ActionTarget::Keyboard(KeyboardAction::press(KeyChord::key(Key::C))),
            interval: Duration::ZERO,
            trigger: ActionTrigger::After {
                target_index: 0,
                delay: Duration::ZERO,
            },
        };
        let nested_after = IntervalAction {
            target: ActionTarget::Keyboard(KeyboardAction::press(KeyChord::key(Key::D))),
            interval: Duration::ZERO,
            trigger: ActionTrigger::After {
                target_index: 2,
                delay: Duration::ZERO,
            },
        };
        let plan = IntervalPlan::new(vec![root, before, after, nested_after]).unwrap();
        let run_gen = engine.start(plan).unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while log.lock().unwrap().len() < 4 && std::time::Instant::now() < deadline {
            if let Some(EngineEvent::ActionDispatched {
                run_gen: g,
                action_index,
            }) = engine.try_recv_event()
                && g == run_gen
            {
                log.lock().unwrap().push(action_index);
            } else {
                thread::sleep(Duration::from_millis(2));
            }
        }
        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let order = log.lock().unwrap().clone();
        assert_eq!(order, vec![1, 0, 2, 3]);
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn sequence_once_and_count_two_dispatch_ordered_steps_and_return_idle() {
        use crate::scheduler::sequence::{SequenceRepeat, SequenceStep};

        let log: Arc<Mutex<Vec<MouseEvent>>> = Arc::new(Mutex::new(Vec::new()));
        struct LogMouseSink(Arc<Mutex<Vec<MouseEvent>>>);
        impl MouseSink for LogMouseSink {
            fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(LogMouseSink(Arc::clone(&log))),
            Box::new(MonotonicClock::new()),
        );
        let actions = vec![
            ActionTarget::Keyboard(KeyboardAction::press(KeyChord::key(Key::A))),
            ActionTarget::Mouse(MouseAction::click(
                crate::input::mouse::MouseButton::Left,
                MousePosition::Current,
                false,
            )),
        ];
        let steps = vec![
            SequenceStep {
                action_index: 0,
                delay_before: Duration::ZERO,
                hold: Duration::ZERO,
            },
            SequenceStep {
                action_index: 1,
                delay_before: Duration::ZERO,
                hold: Duration::ZERO,
            },
        ];

        // Once
        let plan_once = SequencePlan::new(steps.clone(), SequenceRepeat::Once).unwrap();
        let g1 = engine
            .start_run(RunPlan::Sequence {
                actions: actions.clone(),
                plan: plan_once,
            })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        let mut dispatched = Vec::new();
        while let Some(ev) = engine.try_recv_event() {
            if let EngineEvent::ActionDispatched {
                run_gen,
                action_index,
            } = ev
                && run_gen == g1
            {
                dispatched.push(action_index);
            }
        }
        assert_eq!(dispatched, vec![0, 1]);
        assert_eq!(log.lock().unwrap().len(), 2); // down + up

        // Count(2)
        let plan_two = SequencePlan::new(steps, SequenceRepeat::Count(2)).unwrap();
        let g2 = engine
            .start_run(RunPlan::Sequence {
                actions,
                plan: plan_two,
            })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        let mut dispatched_two = Vec::new();
        while let Some(ev) = engine.try_recv_event() {
            if let EngineEvent::ActionDispatched {
                run_gen,
                action_index,
            } = ev
                && run_gen == g2
            {
                dispatched_two.push(action_index);
            }
        }
        assert_eq!(dispatched_two, vec![0, 1, 0, 1]);
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn sequence_cancel_mid_delay_stops_cleanly_with_no_stale_dispatch() {
        use crate::scheduler::sequence::{SequenceRepeat, SequenceStep};

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(NoopMouseSink),
            Box::new(MonotonicClock::new()),
        );
        let actions = vec![ActionTarget::Keyboard(KeyboardAction::press(
            KeyChord::key(Key::Space),
        ))];
        let plan = SequencePlan::new(
            vec![SequenceStep {
                action_index: 0,
                delay_before: Duration::from_secs(5),
                hold: Duration::ZERO,
            }],
            SequenceRepeat::Once,
        )
        .unwrap();

        let run_gen = engine
            .start_run(RunPlan::Sequence { actions, plan })
            .unwrap();
        thread::sleep(Duration::from_millis(10));
        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let mut saw_dispatch = false;
        while let Some(ev) = engine.try_recv_event() {
            if matches!(ev, EngineEvent::ActionDispatched { .. }) {
                saw_dispatch = true;
            }
        }
        assert!(!saw_dispatch);
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn scheduled_once_fires_within_grace_and_returns_idle() {
        struct FakeWallClock(Mutex<LocalDateTime>);
        impl WallClock for FakeWallClock {
            fn local_now(&self) -> LocalDateTime {
                *self.0.lock().unwrap()
            }
        }

        let start_dt = LocalDateTime::new(2026, 12, 25, 8, 59, 55).unwrap();
        let target_dt = LocalDateTime::new(2026, 12, 25, 9, 0, 0).unwrap();
        let wc = Arc::new(FakeWallClock(Mutex::new(start_dt)));

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(NoopMouseSink),
            Box::new(MonotonicClock::new()),
        );
        let schedule = SchedulePlan {
            recurrence: ScheduleRecurrence::Once { at: target_dt },
            enabled: true,
            extra_times: Vec::new(),
        };
        let actions = vec![ActionTarget::Keyboard(KeyboardAction::press(
            KeyChord::key(Key::Space),
        ))];

        let run_gen = engine
            .start_run(RunPlan::Scheduled {
                schedule,
                actions,
                wall_clock: Arc::clone(&wc) as Arc<dyn WallClock>,
                grace_secs: 30,
                poll_interval: Duration::from_millis(5),
            })
            .unwrap();

        // Advance wall clock inside grace window past target.
        thread::sleep(Duration::from_millis(10));
        *wc.0.lock().unwrap() = LocalDateTime::new(2026, 12, 25, 9, 0, 5).unwrap();

        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        let mut dispatched = 0usize;
        while let Some(ev) = engine.try_recv_event() {
            if matches!(ev, EngineEvent::ActionDispatched { run_gen: g, .. } if g == run_gen) {
                dispatched += 1;
            }
        }
        assert_eq!(dispatched, 1);
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn scheduled_daily_skips_missed_runs_after_large_forward_jump() {
        struct FakeWallClock(Mutex<LocalDateTime>);
        impl WallClock for FakeWallClock {
            fn local_now(&self) -> LocalDateTime {
                *self.0.lock().unwrap()
            }
        }

        let start_dt = LocalDateTime::new(2026, 12, 25, 8, 59, 0).unwrap();
        let wc = Arc::new(FakeWallClock(Mutex::new(start_dt)));

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(NoopMouseSink),
            Box::new(MonotonicClock::new()),
        );
        let schedule = SchedulePlan {
            recurrence: ScheduleRecurrence::Daily {
                hour: 9,
                minute: 0,
                second: 0,
            },
            enabled: true,
            extra_times: Vec::new(),
        };
        let actions = vec![ActionTarget::Keyboard(KeyboardAction::press(
            KeyChord::key(Key::Space),
        ))];

        let run_gen = engine
            .start_run(RunPlan::Scheduled {
                schedule,
                actions,
                wall_clock: Arc::clone(&wc) as Arc<dyn WallClock>,
                grace_secs: 60,
                poll_interval: Duration::from_millis(5),
            })
            .unwrap();

        // Jump forward 3 days outside grace window -> must NOT fire a backlog burst.
        thread::sleep(Duration::from_millis(10));
        *wc.0.lock().unwrap() = LocalDateTime::new(2026, 12, 28, 12, 0, 0).unwrap();
        thread::sleep(Duration::from_millis(25));

        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let mut dispatched = 0usize;
        while let Some(ev) = engine.try_recv_event() {
            if matches!(ev, EngineEvent::ActionDispatched { .. }) {
                dispatched += 1;
            }
        }
        assert_eq!(dispatched, 0);
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn execution_options_max_executions_max_duration_countdown_and_immediate_first() {
        // 1. max_executions = Some(3) stops cleanly at Idle after exactly 3 dispatches.
        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(NoopMouseSink),
            Box::new(MonotonicClock::new()),
        );
        let plan = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_millis(5),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            start_countdown: Duration::ZERO,
            max_executions: Some(3),
            max_duration: None,
            immediate_first: false,
            ..ExecutionOptions::default()
        });
        let g1 = engine.start(plan).unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        let mut count = 0usize;
        while let Some(ev) = engine.try_recv_event() {
            if matches!(ev, EngineEvent::ActionDispatched { run_gen, .. } if run_gen == g1) {
                count += 1;
            }
        }
        assert_eq!(count, 3);

        // 2. max_duration stops cleanly at Idle.
        let plan_dur = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_millis(10),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            start_countdown: Duration::ZERO,
            max_executions: None,
            max_duration: Some(Duration::from_millis(30)),
            immediate_first: false,
            ..ExecutionOptions::default()
        });
        let _ = engine.start(plan_dur).unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        while engine.try_recv_event().is_some() {}

        // 3. Cancel during start_countdown dispatches 0 actions.
        let plan_cd = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_millis(5),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            start_countdown: Duration::from_secs(5),
            max_executions: None,
            max_duration: None,
            immediate_first: true,
            ..ExecutionOptions::default()
        });
        let g3 = engine.start(plan_cd).unwrap();
        thread::sleep(Duration::from_millis(10));
        engine.stop(g3);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        let mut cd_count = 0usize;
        while let Some(ev) = engine.try_recv_event() {
            if matches!(ev, EngineEvent::ActionDispatched { .. }) {
                cd_count += 1;
            }
        }
        assert_eq!(cd_count, 0);

        // 4. immediate_first fires at t=0 before waiting a long interval.
        let plan_imm = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_secs(10),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            start_countdown: Duration::ZERO,
            max_executions: Some(1),
            max_duration: None,
            immediate_first: true,
            ..ExecutionOptions::default()
        });
        let g4 = engine.start(plan_imm).unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        let mut imm_count = 0usize;
        while let Some(ev) = engine.try_recv_event() {
            if matches!(ev, EngineEvent::ActionDispatched { run_gen, .. } if run_gen == g4) {
                imm_count += 1;
            }
        }
        assert_eq!(imm_count, 1);

        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn mouse_scroll_dispatches_vertical_and_horizontal_events() {
        let log: Arc<Mutex<Vec<MouseEvent>>> = Arc::new(Mutex::new(Vec::new()));
        struct LogMouseSink(Arc<Mutex<Vec<MouseEvent>>>);
        impl MouseSink for LogMouseSink {
            fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(LogMouseSink(Arc::clone(&log))),
            Box::new(MonotonicClock::new()),
        );
        let actions = vec![
            ActionTarget::MouseScroll {
                vertical: true,
                delta: -120,
            },
            ActionTarget::MouseScroll {
                vertical: false,
                delta: 240,
            },
        ];
        let plan = SequencePlan::new(
            vec![
                crate::scheduler::sequence::SequenceStep {
                    action_index: 0,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
                crate::scheduler::sequence::SequenceStep {
                    action_index: 1,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
            ],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let _ = engine
            .start_run(RunPlan::Sequence { actions, plan })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let events = log.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                MouseEvent::ScrollVertical { delta: -120 },
                MouseEvent::ScrollHorizontal { delta: 240 },
            ]
        );
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn mouse_multi_click_and_mouse_move_dispatch_correctly() {
        let log: Arc<Mutex<Vec<MouseEvent>>> = Arc::new(Mutex::new(Vec::new()));
        struct LogMouseSink(Arc<Mutex<Vec<MouseEvent>>>);
        impl MouseSink for LogMouseSink {
            fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(LogMouseSink(Arc::clone(&log))),
            Box::new(MonotonicClock::new()),
        );
        let actions = vec![
            ActionTarget::MouseMulti {
                action: MouseAction::click(
                    crate::input::mouse::MouseButton::Left,
                    MousePosition::Fixed { x: 100, y: 200 },
                    false,
                ),
                clicks: 2,
                click_spacing: Duration::from_millis(5),
            },
            ActionTarget::MouseMove {
                position: MousePosition::Fixed { x: 300, y: 400 },
            },
        ];
        let plan = SequencePlan::new(
            vec![
                crate::scheduler::sequence::SequenceStep {
                    action_index: 0,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
                crate::scheduler::sequence::SequenceStep {
                    action_index: 1,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
            ],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let _ = engine
            .start_run(RunPlan::Sequence { actions, plan })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let events = log.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                MouseEvent::MoveTo { x: 100, y: 200 },
                MouseEvent::ButtonDown(crate::input::mouse::MouseButton::Left),
                MouseEvent::ButtonUp(crate::input::mouse::MouseButton::Left),
                MouseEvent::ButtonDown(crate::input::mouse::MouseButton::Left),
                MouseEvent::ButtonUp(crate::input::mouse::MouseButton::Left),
                MouseEvent::MoveTo { x: 300, y: 400 },
            ]
        );
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn type_text_dispatches_to_text_sink_and_debug_redacts_text() {
        let secret = "super-secret-password";
        let target = ActionTarget::TypeText {
            text: secret.to_string(),
        };
        let dbg = format!("{target:?}");
        assert!(!dbg.contains(secret));
        assert!(dbg.contains("<redacted 21 chars>"));

        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        struct LogTextSink(Arc<Mutex<Vec<String>>>);
        impl TextSink for LogTextSink {
            fn type_text(&mut self, text: &str) -> Result<(), DispatchError> {
                self.0.lock().unwrap().push(text.to_string());
                Ok(())
            }
        }

        let engine = EngineHandle::spawn_with_sinks(
            Box::new(MockInput::new()),
            Box::new(NoopMouseSink),
            Box::new(LogTextSink(Arc::clone(&captured))),
            Box::new(MonotonicClock::new()),
        );
        let plan = SequencePlan::new(
            vec![crate::scheduler::sequence::SequenceStep {
                action_index: 0,
                delay_before: Duration::ZERO,
                hold: Duration::ZERO,
            }],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let _ = engine
            .start_run(RunPlan::Sequence {
                actions: vec![target],
                plan,
            })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        assert_eq!(captured.lock().unwrap().as_slice(), &[secret]);
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn focus_loss_skip_stop_and_pause_policies_behave_accurately() {
        use crate::display::{ForegroundWindowInfo, MockForegroundProvider, MonitorRect};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let sample_win = |title: &str, proc_name: &str| ForegroundWindowInfo {
            title: title.to_string(),
            process_name: Some(proc_name.to_string()),
            rect: MonitorRect {
                left: 0,
                top: 0,
                width: 800,
                height: 600,
            },
        };

        struct CountKb(Arc<AtomicUsize>);
        impl InputSink for CountKb {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                if !events.is_empty() {
                    self.0.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            }
        }

        // 1. Skip: 0 dispatches while unfocused; resumes once focused.
        let count_skip = Arc::new(AtomicUsize::new(0));
        let fg_skip = Arc::new(MockForegroundProvider::new(Some(sample_win(
            "Browser",
            "chrome.exe",
        ))));
        let engine_skip = EngineHandle::spawn(
            Box::new(CountKb(Arc::clone(&count_skip))),
            Box::new(MonotonicClock::new()),
        );
        let plan_skip = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_millis(15),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            target_rule: Some(TargetWindowRule {
                title_contains: None,
                process_name: Some("notepad.exe".to_string()),
                on_focus_loss: FocusLossPolicy::Skip,
                stop_on_close: false,
            }),
            foreground_provider: Some(fg_skip.clone()),
            immediate_first: true,
            ..ExecutionOptions::default()
        });
        let _ = engine_skip.start(plan_skip).unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(count_skip.load(Ordering::SeqCst), 0);

        fg_skip.set(Some(sample_win("Untitled - Notepad", "notepad.exe")));
        let wait_start = Instant::now();
        while count_skip.load(Ordering::SeqCst) == 0
            && wait_start.elapsed() < Duration::from_secs(1)
        {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(count_skip.load(Ordering::SeqCst) >= 1);
        engine_skip.stop(engine_skip.state().run_gen);
        assert!(wait_for_phase(
            &engine_skip,
            Phase::Idle,
            Duration::from_secs(1)
        ));
        assert_eq!(
            engine_skip.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );

        // 2. Stop: unfocused cancels cleanly to Idle with 0 dispatches.
        let count_stop = Arc::new(AtomicUsize::new(0));
        let fg_stop = Arc::new(MockForegroundProvider::new(Some(sample_win(
            "Other",
            "other.exe",
        ))));
        let engine_stop = EngineHandle::spawn(
            Box::new(CountKb(Arc::clone(&count_stop))),
            Box::new(MonotonicClock::new()),
        );
        let plan_stop = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_millis(15),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            target_rule: Some(TargetWindowRule {
                title_contains: None,
                process_name: Some("notepad.exe".to_string()),
                on_focus_loss: FocusLossPolicy::Stop,
                stop_on_close: false,
            }),
            foreground_provider: Some(fg_stop),
            immediate_first: true,
            ..ExecutionOptions::default()
        });
        let _ = engine_stop.start(plan_stop).unwrap();
        assert!(wait_for_phase(
            &engine_stop,
            Phase::Idle,
            Duration::from_secs(1)
        ));
        assert_eq!(count_stop.load(Ordering::SeqCst), 0);
        assert_eq!(
            engine_stop.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );

        // 3. Pause: unfocused pauses cleanly with 0 dispatches.
        let count_pause = Arc::new(AtomicUsize::new(0));
        let fg_pause = Arc::new(MockForegroundProvider::new(Some(sample_win(
            "Other",
            "other.exe",
        ))));
        let engine_pause = EngineHandle::spawn(
            Box::new(CountKb(Arc::clone(&count_pause))),
            Box::new(MonotonicClock::new()),
        );
        let plan_pause = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_millis(15),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            target_rule: Some(TargetWindowRule {
                title_contains: None,
                process_name: Some("notepad.exe".to_string()),
                on_focus_loss: FocusLossPolicy::Pause,
                stop_on_close: false,
            }),
            foreground_provider: Some(fg_pause),
            immediate_first: true,
            ..ExecutionOptions::default()
        });
        let run_gen = engine_pause.start(plan_pause).unwrap();
        assert!(wait_for_phase(
            &engine_pause,
            Phase::Paused,
            Duration::from_secs(1)
        ));
        assert_eq!(count_pause.load(Ordering::SeqCst), 0);
        engine_pause.stop(run_gen);
        assert!(wait_for_phase(
            &engine_pause,
            Phase::Idle,
            Duration::from_secs(1)
        ));
        assert_eq!(
            engine_pause.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn pixel_condition_skips_when_unmatched_or_none_and_dispatches_on_match() {
        use crate::display::{ColorMatchMode, MockScreenColorProvider, RgbColor};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountKb(Arc<AtomicUsize>);
        impl InputSink for CountKb {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                if !events.is_empty() {
                    self.0.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            }
        }

        let target_rgb = RgbColor::new(0x00, 0xFF, 0x00);
        let color_provider = Arc::new(MockScreenColorProvider::new(None));
        let count = Arc::new(AtomicUsize::new(0));
        let engine = EngineHandle::spawn(
            Box::new(CountKb(Arc::clone(&count))),
            Box::new(MonotonicClock::new()),
        );
        let plan = IntervalPlan::new(vec![
            IntervalAction::keyboard(
                0,
                KeyboardAction::press(KeyChord::key(Key::Space)),
                Duration::from_millis(15),
            )
            .unwrap(),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            pixel_condition: Some(PixelCondition {
                x: 10,
                y: 20,
                color: target_rgb,
                tolerance: 5,
                mode: ColorMatchMode::Equals,
            }),
            color_provider: Some(color_provider.clone()),
            immediate_first: true,
            ..ExecutionOptions::default()
        });

        let run_gen = engine.start(plan).unwrap();
        // Unreadable (`None`) fails safe: 0 dispatches.
        thread::sleep(Duration::from_millis(40));
        assert_eq!(count.load(Ordering::SeqCst), 0);

        // Wrong color: still 0 dispatches.
        color_provider.set(Some(RgbColor::new(0xFF, 0x00, 0x00)));
        thread::sleep(Duration::from_millis(40));
        assert_eq!(count.load(Ordering::SeqCst), 0);

        // Matching color (within tolerance): dispatches promptly.
        color_provider.set(Some(RgbColor::new(0x02, 0xFD, 0x03)));
        let wait_start = Instant::now();
        while count.load(Ordering::SeqCst) == 0 && wait_start.elapsed() < Duration::from_secs(1) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(count.load(Ordering::SeqCst) >= 1);

        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn restore_cursor_respects_flag_user_movement_cancel_and_missing_pos() {
        use crate::input::mouse::MouseButton;

        #[derive(Clone)]
        struct TrackingMouseSink {
            events: Arc<Mutex<Vec<MouseEvent>>>,
            cursor: Arc<Mutex<Option<(i32, i32)>>>,
            simulate_user_drift: Option<(i32, i32)>,
        }

        impl MouseSink for TrackingMouseSink {
            fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
                self.events.lock().unwrap().extend_from_slice(events);
                for ev in events {
                    if let MouseEvent::MoveTo { x, y } = *ev {
                        let next = self.simulate_user_drift.unwrap_or((x, y));
                        *self.cursor.lock().unwrap() = Some(next);
                    }
                }
                Ok(())
            }

            fn cursor_pos(&self) -> Option<(i32, i32)> {
                *self.cursor.lock().unwrap()
            }
        }

        let run_once = |initial: Option<(i32, i32)>,
                        drift: Option<(i32, i32)>,
                        restore: bool,
                        hold: Duration,
                        cancel_mid_hold: bool|
         -> Vec<MouseEvent> {
            let events = Arc::new(Mutex::new(Vec::new()));
            let cursor = Arc::new(Mutex::new(initial));
            let sink = TrackingMouseSink {
                events: Arc::clone(&events),
                cursor,
                simulate_user_drift: drift,
            };
            let engine = EngineHandle::spawn_with_mouse(
                Box::new(MockInput::new()),
                Box::new(sink),
                Box::new(MonotonicClock::new()),
            );
            let plan = SequencePlan::new(
                vec![crate::scheduler::sequence::SequenceStep {
                    action_index: 0,
                    delay_before: Duration::ZERO,
                    hold,
                }],
                crate::scheduler::sequence::SequenceRepeat::Once,
            )
            .unwrap();
            let action = MouseAction::with_hold(
                MouseButton::Left,
                MousePosition::Fixed { x: 500, y: 300 },
                hold,
                restore,
            )
            .unwrap();
            let run_gen = engine
                .start_run(RunPlan::Sequence {
                    actions: vec![ActionTarget::Mouse(action)],
                    plan,
                })
                .unwrap();
            if cancel_mid_hold {
                thread::sleep(Duration::from_millis(20));
                engine.stop(run_gen);
            }
            assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
            assert_eq!(
                engine.shutdown(Duration::from_secs(1)),
                ShutdownResult::Clean
            );
            events.lock().unwrap().clone()
        };

        // 1. restore_cursor = true + still at target -> restores (100, 200).
        let ev1 = run_once(Some((100, 200)), None, true, Duration::ZERO, false);
        assert_eq!(
            ev1,
            vec![
                MouseEvent::MoveTo { x: 500, y: 300 },
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::ButtonUp(MouseButton::Left),
                MouseEvent::MoveTo { x: 100, y: 200 },
            ]
        );

        // 2. restore_cursor = true + user moved > 2px away -> does NOT restore.
        let ev2 = run_once(
            Some((100, 200)),
            Some((503, 300)),
            true,
            Duration::ZERO,
            false,
        );
        assert_eq!(
            ev2,
            vec![
                MouseEvent::MoveTo { x: 500, y: 300 },
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::ButtonUp(MouseButton::Left),
            ]
        );

        // 3. restore_cursor = false -> does NOT emit restore MoveTo.
        let ev3 = run_once(Some((100, 200)), None, false, Duration::ZERO, false);
        assert_eq!(
            ev3,
            vec![
                MouseEvent::MoveTo { x: 500, y: 300 },
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::ButtonUp(MouseButton::Left),
            ]
        );

        // 4. restore_cursor = true + cancel during hold -> releases button first, then restores.
        let ev4 = run_once(
            Some((100, 200)),
            None,
            true,
            Duration::from_millis(500),
            true,
        );
        assert_eq!(
            ev4,
            vec![
                MouseEvent::MoveTo { x: 500, y: 300 },
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::ButtonUp(MouseButton::Left),
                MouseEvent::MoveTo { x: 100, y: 200 },
            ]
        );

        // 5. restore_cursor = true + cursor_pos() == None -> no error, no restore move.
        let ev5 = run_once(None, None, true, Duration::ZERO, false);
        assert_eq!(
            ev5,
            vec![
                MouseEvent::MoveTo { x: 500, y: 300 },
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::ButtonUp(MouseButton::Left),
            ]
        );
    }

    #[test]
    fn mouse_drag_interpolates_smoothly_and_releases_on_mid_drag_cancel() {
        use crate::input::mouse::MouseButton;

        struct DragRecordingSink {
            events: Arc<Mutex<Vec<MouseEvent>>>,
            cursor: Arc<Mutex<Option<(i32, i32)>>>,
        }

        impl MouseSink for DragRecordingSink {
            fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
                self.events.lock().unwrap().extend_from_slice(events);
                for ev in events {
                    if let MouseEvent::MoveTo { x, y } = *ev {
                        *self.cursor.lock().unwrap() = Some((x, y));
                    }
                }
                Ok(())
            }

            fn cursor_pos(&self) -> Option<(i32, i32)> {
                *self.cursor.lock().unwrap()
            }
        }

        // 1. Normal drag (100, 200) -> (400, 200) in 4 steps.
        let events = Arc::new(Mutex::new(Vec::new()));
        let cursor = Arc::new(Mutex::new(Some((50, 50))));
        let engine = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(DragRecordingSink {
                events: Arc::clone(&events),
                cursor,
            }),
            Box::new(MonotonicClock::new()),
        );
        let plan = SequencePlan::new(
            vec![crate::scheduler::sequence::SequenceStep {
                action_index: 0,
                delay_before: Duration::ZERO,
                hold: Duration::ZERO,
            }],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let _ = engine
            .start_run(RunPlan::Sequence {
                actions: vec![ActionTarget::MouseDrag {
                    button: MouseButton::Left,
                    start: MousePosition::Fixed { x: 100, y: 200 },
                    end: MousePosition::Fixed { x: 400, y: 200 },
                    duration_ms: 0,
                    steps: 4,
                    restore_cursor: false,
                }],
                plan,
            })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
        assert_eq!(
            events.lock().unwrap().as_slice(),
            &[
                MouseEvent::MoveTo { x: 100, y: 200 },
                MouseEvent::ButtonDown(MouseButton::Left),
                MouseEvent::MoveTo { x: 175, y: 200 },
                MouseEvent::MoveTo { x: 250, y: 200 },
                MouseEvent::MoveTo { x: 325, y: 200 },
                MouseEvent::MoveTo { x: 400, y: 200 },
                MouseEvent::ButtonUp(MouseButton::Left),
            ]
        );

        // 2. Mid-drag cancel interrupts wait, releases button, and emits no further moves.
        let events2 = Arc::new(Mutex::new(Vec::new()));
        let cursor2 = Arc::new(Mutex::new(Some((100, 200))));
        let engine2 = EngineHandle::spawn_with_mouse(
            Box::new(MockInput::new()),
            Box::new(DragRecordingSink {
                events: Arc::clone(&events2),
                cursor: cursor2,
            }),
            Box::new(MonotonicClock::new()),
        );
        let plan2 = SequencePlan::new(
            vec![crate::scheduler::sequence::SequenceStep {
                action_index: 0,
                delay_before: Duration::ZERO,
                hold: Duration::ZERO,
            }],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let run_gen = engine2
            .start_run(RunPlan::Sequence {
                actions: vec![ActionTarget::MouseDrag {
                    button: MouseButton::Left,
                    start: MousePosition::Fixed { x: 100, y: 200 },
                    end: MousePosition::Fixed { x: 500, y: 200 },
                    duration_ms: 2_000,
                    steps: 4,
                    restore_cursor: false,
                }],
                plan: plan2,
            })
            .unwrap();
        thread::sleep(Duration::from_millis(25));
        engine2.stop(run_gen);
        assert!(wait_for_phase(
            &engine2,
            Phase::Idle,
            Duration::from_secs(1)
        ));
        assert_eq!(
            engine2.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
        let captured = events2.lock().unwrap();
        assert_eq!(
            captured.last(),
            Some(&MouseEvent::ButtonUp(MouseButton::Left))
        );
        assert!(
            captured.len() < 7,
            "expected cancel to abort before all steps completed: {captured:?}"
        );
    }

    #[test]
    fn explicit_key_down_and_key_up_manage_ownership_and_cleanup() {
        use crate::input::event::KeyboardInput;
        use crate::input::key::Key;

        #[derive(Clone)]
        struct RecordingKb(Arc<Mutex<Vec<InputEvent>>>);
        impl InputSink for RecordingKb {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let log = Arc::new(Mutex::new(Vec::new()));
        let engine = EngineHandle::spawn(
            Box::new(RecordingKb(Arc::clone(&log))),
            Box::new(MonotonicClock::new()),
        );

        // 1. KeyDown -> duplicate KeyDown (no-op) -> KeyUp.
        let space = KeyChord::key(Key::Space);
        let plan = SequencePlan::new(
            vec![
                crate::scheduler::sequence::SequenceStep {
                    action_index: 0,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
                crate::scheduler::sequence::SequenceStep {
                    action_index: 1,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
                crate::scheduler::sequence::SequenceStep {
                    action_index: 2,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
            ],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let _ = engine
            .start_run(RunPlan::Sequence {
                actions: vec![
                    ActionTarget::KeyDown(space),
                    ActionTarget::KeyDown(space), // duplicate: conservatively skipped
                    ActionTarget::KeyUp(space),
                ],
                plan,
            })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert_eq!(
            log.lock().unwrap().as_slice(),
            &[
                InputEvent::KeyDown(KeyboardInput::Key(Key::Space)),
                InputEvent::KeyUp(KeyboardInput::Key(Key::Space)),
            ]
        );

        // 2. Unmatched KeyUp when not held is a clean no-op (never faults).
        log.lock().unwrap().clear();
        let plan_up = SequencePlan::new(
            vec![crate::scheduler::sequence::SequenceStep {
                action_index: 0,
                delay_before: Duration::ZERO,
                hold: Duration::ZERO,
            }],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let _ = engine
            .start_run(RunPlan::Sequence {
                actions: vec![ActionTarget::KeyUp(space)],
                plan: plan_up,
            })
            .unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert!(log.lock().unwrap().is_empty());

        // 3. KeyDown left held and stopped -> cleanup releases held key automatically.
        log.lock().unwrap().clear();
        let plan_hold = SequencePlan::new(
            vec![
                crate::scheduler::sequence::SequenceStep {
                    action_index: 0,
                    delay_before: Duration::ZERO,
                    hold: Duration::ZERO,
                },
                crate::scheduler::sequence::SequenceStep {
                    action_index: 1,
                    delay_before: Duration::from_secs(5),
                    hold: Duration::ZERO,
                },
            ],
            crate::scheduler::sequence::SequenceRepeat::Once,
        )
        .unwrap();
        let run_gen = engine
            .start_run(RunPlan::Sequence {
                actions: vec![ActionTarget::KeyDown(space), ActionTarget::KeyUp(space)],
                plan: plan_hold,
            })
            .unwrap();
        thread::sleep(Duration::from_millis(25));
        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        assert_eq!(
            log.lock().unwrap().as_slice(),
            &[
                InputEvent::KeyDown(KeyboardInput::Key(Key::Space)),
                InputEvent::KeyUp(KeyboardInput::Key(Key::Space)),
            ]
        );

        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn on_start_after_elapsed_and_on_completion_triggers_respect_lifecycle() {
        use crate::input::event::KeyboardInput;
        use crate::input::key::Key;

        #[derive(Clone)]
        struct RecordingKb(Arc<Mutex<Vec<InputEvent>>>);
        impl InputSink for RecordingKb {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        let log = Arc::new(Mutex::new(Vec::new()));
        let engine = EngineHandle::spawn(
            Box::new(RecordingKb(Arc::clone(&log))),
            Box::new(MonotonicClock::new()),
        );

        let mk = |key: Key, trigger: ActionTrigger, interval: Duration| IntervalAction {
            target: ActionTarget::Keyboard(KeyboardAction::press(KeyChord::key(key))),
            interval,
            trigger,
        };

        // 1. Natural completion via max_executions=1 fires OnStart (A), AfterElapsed (B),
        //    Interval (C), and OnCompletion (D) each strictly ONCE.
        let plan = IntervalPlan::new(vec![
            mk(Key::A, ActionTrigger::OnStart, Duration::from_secs(1)),
            mk(
                Key::B,
                ActionTrigger::AfterElapsed { elapsed_ms: 20 },
                Duration::from_secs(1),
            ),
            mk(Key::C, ActionTrigger::Interval, Duration::from_millis(45)),
            mk(Key::D, ActionTrigger::OnCompletion, Duration::from_secs(1)),
        ])
        .unwrap()
        .with_options(ExecutionOptions {
            max_executions: Some(1),
            ..ExecutionOptions::default()
        });
        let _ = engine.start(plan).unwrap();
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));

        let downs: Vec<Key> = log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match *e {
                InputEvent::KeyDown(KeyboardInput::Key(k)) => Some(k),
                _ => None,
            })
            .collect();
        assert_eq!(downs, vec![Key::A, Key::B, Key::C, Key::D]);

        // 2. Manual Stop does NOT fire OnCompletion.
        log.lock().unwrap().clear();
        let plan_cancel = IntervalPlan::new(vec![
            mk(Key::A, ActionTrigger::OnStart, Duration::from_secs(1)),
            mk(Key::C, ActionTrigger::Interval, Duration::from_secs(5)),
            mk(Key::D, ActionTrigger::OnCompletion, Duration::from_secs(1)),
        ])
        .unwrap();
        let run_gen = engine.start(plan_cancel).unwrap();
        thread::sleep(Duration::from_millis(25));
        engine.stop(run_gen);
        assert!(wait_for_phase(&engine, Phase::Idle, Duration::from_secs(1)));
        let downs2: Vec<Key> = log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match *e {
                InputEvent::KeyDown(KeyboardInput::Key(k)) => Some(k),
                _ => None,
            })
            .collect();
        assert_eq!(downs2, vec![Key::A]);

        assert_eq!(
            engine.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }

    #[test]
    fn target_window_stop_on_close_guard_behaviors() {
        use crate::display::{ForegroundWindowInfo, MockForegroundProvider, MonitorRect};

        let sample_win = |title: &str, proc_name: &str| ForegroundWindowInfo {
            title: title.to_string(),
            process_name: Some(proc_name.to_string()),
            rect: MonitorRect {
                left: 0,
                top: 0,
                width: 800,
                height: 600,
            },
        };

        let make_plan = |stop_on_close: bool,
                         on_focus_loss: FocusLossPolicy,
                         fg: Arc<MockForegroundProvider>| {
            IntervalPlan::new(vec![
                IntervalAction::keyboard(
                    0,
                    KeyboardAction::press(KeyChord::key(Key::A)),
                    Duration::from_millis(15),
                )
                .unwrap()
                .with_trigger(ActionTrigger::Interval),
                IntervalAction::keyboard(
                    1,
                    KeyboardAction::press(KeyChord::key(Key::Z)),
                    Duration::from_secs(1),
                )
                .unwrap()
                .with_trigger(ActionTrigger::OnCompletion),
            ])
            .unwrap()
            .with_options(ExecutionOptions {
                target_rule: Some(TargetWindowRule {
                    title_contains: None,
                    process_name: Some("notepad.exe".to_string()),
                    on_focus_loss,
                    stop_on_close,
                }),
                foreground_provider: Some(fg),
                immediate_first: true,
                ..ExecutionOptions::default()
            })
        };

        struct LogKb(Arc<Mutex<Vec<InputEvent>>>);
        impl InputSink for LogKb {
            fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
                self.0.lock().unwrap().extend_from_slice(events);
                Ok(())
            }
        }

        // 1. stop_on_close = true + window closed (Some(false)):
        //    aborts run, releases held inputs, skips OnCompletion, emits StoppedWithReason.
        let log1 = Arc::new(Mutex::new(Vec::<InputEvent>::new()));
        let fg1 = Arc::new(MockForegroundProvider::new(Some(sample_win(
            "Browser",
            "chrome.exe",
        ))));
        fg1.set_window_open(Some(false));
        let engine1 = EngineHandle::spawn(
            Box::new(LogKb(Arc::clone(&log1))),
            Box::new(MonotonicClock::new()),
        );
        let run1 = engine1
            .start(make_plan(true, FocusLossPolicy::Skip, fg1))
            .unwrap();
        assert!(wait_for_phase(
            &engine1,
            Phase::Idle,
            Duration::from_secs(1)
        ));
        let mut events1 = Vec::new();
        while let Some(ev) = engine1.try_recv_event() {
            events1.push(ev);
        }
        assert!(
            events1.iter().any(|e| matches!(
                e,
                EngineEvent::StoppedWithReason { run_gen, reason }
                if *run_gen == run1 && reason == "Stopped: target window closed."
            )),
            "expected StoppedWithReason, got: {events1:?}"
        );
        assert!(
            log1.lock().unwrap().is_empty(),
            "neither Interval action nor OnCompletion should fire when target window is closed"
        );
        assert_eq!(
            engine1.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );

        // 2. stop_on_close = true + window still open (Some(true), merely unfocused):
        //    uses existing FocusLossPolicy::Pause instead of falsely stopping as closed.
        let log2 = Arc::new(Mutex::new(Vec::<InputEvent>::new()));
        let fg2 = Arc::new(MockForegroundProvider::new(Some(sample_win(
            "Browser",
            "chrome.exe",
        ))));
        fg2.set_window_open(Some(true));
        let engine2 = EngineHandle::spawn(
            Box::new(LogKb(Arc::clone(&log2))),
            Box::new(MonotonicClock::new()),
        );
        let run2 = engine2
            .start(make_plan(true, FocusLossPolicy::Pause, fg2))
            .unwrap();
        assert!(wait_for_phase(
            &engine2,
            Phase::Paused,
            Duration::from_secs(1)
        ));
        engine2.stop(run2);
        assert!(wait_for_phase(
            &engine2,
            Phase::Idle,
            Duration::from_secs(1)
        ));
        assert_eq!(
            engine2.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );

        // 3. stop_on_close = false + window closed (Some(false)):
        //    does NOT trigger close-stop; obeys FocusLossPolicy::Skip and stays Running.
        let log3 = Arc::new(Mutex::new(Vec::<InputEvent>::new()));
        let fg3 = Arc::new(MockForegroundProvider::new(Some(sample_win(
            "Browser",
            "chrome.exe",
        ))));
        fg3.set_window_open(Some(false));
        let engine3 = EngineHandle::spawn(
            Box::new(LogKb(Arc::clone(&log3))),
            Box::new(MonotonicClock::new()),
        );
        let run3 = engine3
            .start(make_plan(false, FocusLossPolicy::Skip, fg3))
            .unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(engine3.state().phase, Phase::Running);
        assert!(log3.lock().unwrap().is_empty());
        engine3.stop(run3);
        assert!(wait_for_phase(
            &engine3,
            Phase::Idle,
            Duration::from_secs(1)
        ));
        assert_eq!(
            engine3.shutdown(Duration::from_secs(1)),
            ShutdownResult::Clean
        );
    }
}
