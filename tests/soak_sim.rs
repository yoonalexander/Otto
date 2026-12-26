#![forbid(unsafe_code)]
//! Deterministic 8-hour simulated soak test (`FakeClock` + `MockInput`).
//!
//! Fast-forwards 28,800 one-second interval ticks (8 simulated hours) verifying:
//! - Zero accumulated scheduling drift (deadline grid stays exact).
//! - Every synthetic press is cleanly released (`HeldInputs::is_empty()`).
//! - `ActivityLog` stays strictly bounded at `max_entries`.
//!
//! NOTE: This is a deterministic headless simulation, NOT a substitute for a
//! real 8-hour wall-clock Windows soak test.

use std::time::{Duration, Instant};

use otto::input::held::HeldInputs;
use otto::input::key::{Key, KeyChord};
use otto::input::keyboard::KeyboardAction;
use otto::input::mock::{MockInput, MockOutcome};
use otto::logging::ActivityLog;
use otto::scheduler::interval::{IntervalScheduler, IntervalSpec};

#[test]
fn simulated_8_hour_soak_zero_drift_bounded_log_no_leaks() {
    let start = Instant::now();
    let specs = [
        IntervalSpec::new(0, Duration::from_secs(1)).unwrap(),
        IntervalSpec::new(1, Duration::from_secs(5)).unwrap(),
        IntervalSpec::new(2, Duration::from_secs(60)).unwrap(),
    ];
    let mut scheduler = IntervalScheduler::new(start, &specs).unwrap();
    let mut sink = MockInput::new();
    let mut held = HeldInputs::new();
    let mut log = ActivityLog::new(200);

    let action = KeyboardAction::press(KeyChord::key(Key::Space));
    let chord = action.chord();

    let total_secs: u64 = 8 * 60 * 60; // 28,800 seconds (8 simulated hours)
    let mut count_1s = 0u64;
    let mut count_5s = 0u64;
    let mut count_60s = 0u64;

    for sec in 1..=total_secs {
        // Simulate 15 ms execution jitter/overhead per tick — deadline grid must not drift.
        let now = start + Duration::from_secs(sec) + Duration::from_millis(15);
        for due in scheduler.pop_due(now) {
            assert_eq!(due.skipped_ticks, 0, "unexpected skipped tick at sec={sec}");
            let expected_deadline = start
                + specs[due.action_index].interval.saturating_mul(
                    (match due.action_index {
                        0 => count_1s,
                        1 => count_5s,
                        _ => count_60s,
                    } + 1) as u32,
                );
            assert_eq!(
                due.deadline, expected_deadline,
                "drift detected for action {} at sec={sec}",
                due.action_index
            );

            sink.script(MockOutcome::Accept);
            assert!(held.press_chord(&mut sink, chord).is_ok());
            sink.script(MockOutcome::Accept);
            assert!(held.release_chord(&mut sink, chord).is_ok());
            assert!(held.is_empty());

            match due.action_index {
                0 => count_1s += 1,
                1 => count_5s += 1,
                _ => count_60s += 1,
            }
            if sec % 30 == 0 {
                log.info(format!("tick sec={sec} action={}", due.action_index));
            }
        }
        assert!(
            log.len() <= log.max_entries(),
            "ActivityLog exceeded bound: {} > {}",
            log.len(),
            log.max_entries()
        );
    }

    assert_eq!(count_1s, 28_800);
    assert_eq!(count_5s, 5_760);
    assert_eq!(count_60s, 480);
    assert!(held.is_empty());
    assert_eq!(log.len(), 200);
    assert_eq!(sink.calls(), (28_800 + 5_760 + 480) * 2);
}
