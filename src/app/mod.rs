#![forbid(unsafe_code)]
//! Thin, GUI-independent application controller and state snapshot.
//!
//! Bridges the UI (`src/ui/`) and the engine thread (`src/automation/`), validating
//! hotkey conflicts before starting any run and recording bounded in-memory logs.

use std::fmt;
use std::time::Duration;

use crate::automation::control::{ControlError, Phase};
use crate::automation::engine::{
    EngineEvent, EngineHandle, IntervalAction, IntervalPlan, ShutdownResult,
};
use crate::hotkeys::conflict::{
    HotkeyBinding, HotkeyConflict, validate_actions_against_hotkeys, validate_hotkey_bindings,
};
use crate::input::key::{Key, KeyChord};
use crate::input::keyboard::KeyboardAction;
use crate::input::sink::InputSink;
use crate::logging::{ActivityLog, LogEntry};
use crate::scheduler::clock::Clock;

/// Read-only snapshot handed to the UI layer for rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSnapshot {
    pub phase: Phase,
    pub active_run_gen: Option<u64>,
    /// Accessible plain-text status with state indicator (never relies on color alone).
    pub status_text: String,
    pub actions: Vec<String>,
    pub log: Vec<LogEntry>,
}

/// Errors returned by [`AppController`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    HotkeyConflict(Vec<HotkeyConflict>),
    Control(ControlError),
    NoActiveRun,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::HotkeyConflict(conflicts) => {
                write!(f, "{} hotkey conflict(s) detected.", conflicts.len())
            }
            AppError::Control(err) => err.fmt(f),
            AppError::NoActiveRun => f.write_str("No automation run is currently active."),
        }
    }
}

impl std::error::Error for AppError {}

/// Plain-language status string including a text/symbol indicator so status never relies
/// on color alone.
pub fn format_status(phase: Phase) -> String {
    match phase {
        Phase::Idle => "Status: [IDLE] Ready".to_string(),
        Phase::Running => "Status: [RUNNING] Active".to_string(),
        Phase::Paused => "Status: [PAUSED] Waiting".to_string(),
        Phase::Stopping => "Status: [STOPPING] Releasing inputs...".to_string(),
        Phase::Faulted => "Status: [FAULT] Check log / recover".to_string(),
    }
}

/// Builds a safe, non-conflicting default action plan for initial display.
pub fn default_plan() -> IntervalPlan {
    let actions = vec![
        IntervalAction {
            action: KeyboardAction::press(KeyChord::key(Key::Space)),
            interval: Duration::from_secs(10),
        },
        IntervalAction {
            action: KeyboardAction::press(KeyChord::key(Key::Enter)),
            interval: Duration::from_secs(30),
        },
    ];
    IntervalPlan::new(actions).expect("default plan intervals are strictly positive")
}

/// Owns the engine handle, action plan, hotkey bindings, and bounded activity log.
pub struct AppController {
    engine: Option<EngineHandle>,
    log: ActivityLog,
    plan: IntervalPlan,
    hotkeys: Vec<HotkeyBinding>,
    active_run_gen: Option<u64>,
}

impl AppController {
    /// Constructs a controller with any `InputSink` and `Clock` (safe for tests with
    /// `MockInput` + `FakeClock`/`MonotonicClock`).
    pub fn new_with_sink(sink: Box<dyn InputSink + Send>, clock: Box<dyn Clock + Send>) -> Self {
        let mut log = ActivityLog::default();
        log.info("Otto initialized (idle).");
        Self {
            engine: Some(EngineHandle::spawn(sink, clock)),
            log,
            plan: default_plan(),
            hotkeys: HotkeyBinding::default_bindings(),
            active_run_gen: None,
        }
    }

    pub fn set_plan(&mut self, plan: IntervalPlan) {
        self.plan = plan;
    }

    pub fn set_hotkeys(&mut self, hotkeys: Vec<HotkeyBinding>) {
        self.hotkeys = hotkeys;
    }

    pub fn log_text(&self) -> String {
        self.log.format_lines()
    }

    /// Validates hotkey bindings and cross-action conflicts before starting the engine.
    pub fn start(&mut self) -> Result<u64, AppError> {
        let mut conflicts = validate_hotkey_bindings(&self.hotkeys);
        let kb_actions: Vec<KeyboardAction> = self.plan.actions.iter().map(|a| a.action).collect();
        conflicts.extend(validate_actions_against_hotkeys(&kb_actions, &self.hotkeys));
        if !conflicts.is_empty() {
            for c in &conflicts {
                self.log.error(c.to_string());
            }
            return Err(AppError::HotkeyConflict(conflicts));
        }

        let Some(engine) = self.engine.as_ref() else {
            return Err(AppError::NoActiveRun);
        };
        match engine.start(self.plan.clone()) {
            Ok(run_gen) => {
                self.active_run_gen = Some(run_gen);
                self.log.info(format!("Start requested (run #{run_gen})."));
                Ok(run_gen)
            }
            Err(err) => {
                self.log.error(err.to_string());
                Err(AppError::Control(err))
            }
        }
    }

    pub fn pause(&mut self) -> Result<(), AppError> {
        let Some(run_gen) = self.active_run_gen else {
            return Err(AppError::NoActiveRun);
        };
        let Some(engine) = self.engine.as_ref() else {
            return Err(AppError::NoActiveRun);
        };
        match engine.pause(run_gen) {
            Ok(()) => {
                self.log.info(format!("Pause requested (run #{run_gen})."));
                Ok(())
            }
            Err(err) => {
                self.log.warn(err.to_string());
                Err(AppError::Control(err))
            }
        }
    }

    pub fn resume(&mut self) -> Result<(), AppError> {
        let Some(run_gen) = self.active_run_gen else {
            return Err(AppError::NoActiveRun);
        };
        let Some(engine) = self.engine.as_ref() else {
            return Err(AppError::NoActiveRun);
        };
        match engine.resume(run_gen) {
            Ok(()) => {
                self.log.info(format!("Resume requested (run #{run_gen})."));
                Ok(())
            }
            Err(err) => {
                self.log.warn(err.to_string());
                Err(AppError::Control(err))
            }
        }
    }

    pub fn stop(&mut self) {
        if let (Some(run_gen), Some(engine)) = (self.active_run_gen, self.engine.as_ref()) {
            engine.stop(run_gen);
            self.log.info(format!("Stop requested (run #{run_gen})."));
        } else {
            self.log.info("Stop requested while idle.");
        }
    }

    pub fn recover(&mut self) {
        if let Some(engine) = self.engine.as_ref() {
            engine.recover();
            self.log.info("Recovery requested.");
        }
    }

    /// Non-blocking drain of pending [`EngineEvent`]s into the activity log.
    pub fn drain_events(&mut self) -> usize {
        let Some(engine) = self.engine.as_ref() else {
            return 0;
        };
        let mut count = 0;
        while let Some(event) = engine.try_recv_event() {
            count += 1;
            match event {
                EngineEvent::Started { run_gen } => {
                    self.active_run_gen = Some(run_gen);
                    self.log.info(format!("Run #{run_gen} started."));
                }
                EngineEvent::Paused { run_gen } => {
                    self.log
                        .info(format!("Run #{run_gen} paused (held inputs released)."));
                }
                EngineEvent::Resumed { run_gen } => {
                    self.log.info(format!("Run #{run_gen} resumed."));
                }
                EngineEvent::Acknowledged { run_gen } => {
                    self.log
                        .info(format!("Stop acknowledged for run #{run_gen}."));
                }
                EngineEvent::Stopped { run_gen } => {
                    if self.active_run_gen == Some(run_gen) {
                        self.active_run_gen = None;
                    }
                    self.log.info(format!("Run #{run_gen} stopped cleanly."));
                }
                EngineEvent::Faulted { detail } => {
                    self.log.error(format!("Engine fault: {detail}"));
                }
                EngineEvent::ShutdownComplete { clean, detail } => {
                    if clean {
                        self.log.info("Engine shut down cleanly.");
                    } else {
                        self.log.error(format!(
                            "Engine shut down with fault: {}",
                            detail.unwrap_or_default()
                        ));
                    }
                }
                EngineEvent::ActionDispatched {
                    run_gen,
                    action_index,
                } => {
                    self.log.info(format!(
                        "Run #{run_gen}: dispatched action {}.",
                        action_index + 1
                    ));
                }
                EngineEvent::DispatchFailed {
                    run_gen,
                    action_index,
                    detail,
                } => {
                    self.log.warn(format!(
                        "Run #{run_gen}: action {} failed: {detail}",
                        action_index + 1
                    ));
                }
            }
        }
        count
    }

    pub fn snapshot(&mut self) -> AppSnapshot {
        self.drain_events();
        let phase = self
            .engine
            .as_ref()
            .map_or(Phase::Idle, |e| e.state().phase);
        let actions = self
            .plan
            .actions
            .iter()
            .enumerate()
            .map(|(i, item)| format!("{}. {} (every {:?})", i + 1, item.action, item.interval))
            .collect();
        AppSnapshot {
            phase,
            active_run_gen: self.active_run_gen,
            status_text: format_status(phase),
            actions,
            log: self.log.entries(),
        }
    }

    /// Bounded shutdown of the engine thread. Safe to call multiple times.
    pub fn shutdown(&mut self, timeout: Duration) -> ShutdownResult {
        self.drain_events();
        let Some(engine) = self.engine.take() else {
            return ShutdownResult::Clean;
        };
        let res = engine.shutdown(timeout);
        match &res {
            ShutdownResult::Clean => self.log.info("Shutdown complete (clean)."),
            ShutdownResult::CleanWithFault { detail } => self.log.error(format!(
                "Shutdown complete with fault: {}",
                detail.clone().unwrap_or_default()
            )),
            ShutdownResult::ForcedExitTimeout => {
                self.log
                    .error("Shutdown timed out (forced exit; cleanup not guaranteed).");
            }
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::mock::MockInput;
    use crate::scheduler::clock::MonotonicClock;
    use std::thread;
    use std::time::Instant;

    fn wait_phase(ctrl: &mut AppController, target: Phase) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) {
            if ctrl.snapshot().phase == target {
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(ctrl.snapshot().phase, target);
    }

    #[test]
    fn start_pause_resume_stop_lifecycle_with_mock_input() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);
        assert!(ctrl.snapshot().status_text.contains("[IDLE]"));

        let g = ctrl.start().unwrap();
        assert_eq!(g, 1);
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        ctrl.pause().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Paused);

        ctrl.resume().unwrap();
        assert_eq!(ctrl.snapshot().phase, Phase::Running);

        ctrl.stop();
        wait_phase(&mut ctrl, Phase::Idle);
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }

    #[test]
    fn hotkey_conflict_blocks_start_and_logs_error() {
        let mut ctrl =
            AppController::new_with_sink(Box::new(MockInput::new()), Box::new(MonotonicClock));
        let conflict_plan = IntervalPlan::new(vec![IntervalAction {
            action: KeyboardAction::press(KeyChord::key(Key::F9)),
            interval: Duration::from_secs(5),
        }])
        .unwrap();
        ctrl.set_plan(conflict_plan);

        let err = ctrl.start().unwrap_err();
        assert!(matches!(err, AppError::HotkeyConflict(_)));
        assert_eq!(ctrl.snapshot().phase, Phase::Idle);
        assert!(ctrl.log_text().contains("Emergency Stop"));
        assert_eq!(ctrl.shutdown(Duration::from_secs(1)), ShutdownResult::Clean);
    }
}
