#![forbid(unsafe_code)]
//! P2-4 timing and cancellation latency harness (real `MonotonicClock`, `MockInput`).
//!
//! Measures the three distinct cancellation stages defined in `docs/ARCHITECTURE.md` §4:
//! 1. Request latency (`stop()` call -> `cancelled_gen` recorded)
//! 2. Acknowledgment latency (trigger -> `EngineEvent::Acknowledged`)
//! 3. Cleanup latency (`Acknowledged` -> `Stopped` and `Phase::Idle`)
//!
//! Also runs a short 10-tick interval jitter sanity check at 20 ms. Never generates real
//! keyboard or mouse input.

use std::time::{Duration, Instant};

use otto::automation::control::Phase;
use otto::automation::engine::{
    EngineEvent, EngineHandle, IntervalAction, IntervalPlan, ShutdownResult,
};
use otto::input::key::{Key, KeyChord, Modifier};
use otto::input::keyboard::KeyboardAction;
use otto::input::mock::MockInput;
use otto::scheduler::clock::MonotonicClock;

#[derive(Debug, Clone, Copy)]
struct Stats {
    min: Duration,
    median: Duration,
    max: Duration,
}

fn summarize(mut samples: Vec<Duration>) -> Stats {
    samples.sort();
    let n = samples.len();
    let median = if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2
    };
    Stats {
        min: samples[0],
        median,
        max: samples[n - 1],
    }
}

fn fmt_us(d: Duration) -> String {
    format!("{:.3} ms ({} µs)", d.as_secs_f64() * 1000.0, d.as_micros())
}

fn wait_for_event<F>(
    engine: &EngineHandle,
    timeout: Duration,
    mut pred: F,
) -> (EngineEvent, Instant)
where
    F: FnMut(&EngineEvent) -> bool,
{
    let start = Instant::now();
    loop {
        let rem = timeout
            .checked_sub(start.elapsed())
            .expect("timed out waiting for expected engine event");
        let ev = engine
            .recv_event_timeout(rem)
            .expect("engine event channel failed before expected event");
        if pred(&ev) {
            return (ev, Instant::now());
        }
    }
}

#[test]
fn cancel_latencies_mid_hold_20_iterations() {
    let iterations = 20;
    let engine = EngineHandle::spawn(Box::new(MockInput::new()), Box::new(MonotonicClock::new()));

    let chord = KeyChord::new(&[Modifier::LeftCtrl, Modifier::LeftShift], Key::S).unwrap();
    let action = KeyboardAction::with_hold(chord, Duration::from_secs(5)).unwrap();
    let plan = IntervalPlan::new(vec![
        IntervalAction::new(0, action, Duration::from_millis(10)).unwrap(),
    ])
    .unwrap();

    let mut req_samples = Vec::with_capacity(iterations);
    let mut ack_samples = Vec::with_capacity(iterations);
    let mut cleanup_samples = Vec::with_capacity(iterations);

    for _ in 0..iterations {
        let run_gen = engine.start(plan.clone()).unwrap();

        // Wait until the chord is actively pressed and held inside wait_until.
        let _ = wait_for_event(
            &engine,
            Duration::from_secs(1),
            |e| matches!(e, EngineEvent::ActionDispatched { run_gen: g, .. } if *g == run_gen),
        );

        let t_trigger = Instant::now();
        engine.stop(run_gen);
        let t_req_done = Instant::now();
        assert!(engine.state().cancelled_gen >= run_gen);

        let _ = wait_for_event(
            &engine,
            Duration::from_secs(1),
            |e| matches!(e, EngineEvent::Acknowledged { run_gen: g } if *g == run_gen),
        );
        let t_ack = Instant::now();

        let _ = wait_for_event(
            &engine,
            Duration::from_secs(1),
            |e| matches!(e, EngineEvent::Stopped { run_gen: g } if *g == run_gen),
        );
        let t_stopped = Instant::now();
        assert_eq!(engine.state().phase, Phase::Idle);

        req_samples.push(t_req_done.duration_since(t_trigger));
        ack_samples.push(t_ack.duration_since(t_trigger));
        cleanup_samples.push(t_stopped.duration_since(t_ack));
    }

    assert_eq!(
        engine.shutdown(Duration::from_secs(1)),
        ShutdownResult::Clean
    );

    let req = summarize(req_samples);
    let ack = summarize(ack_samples);
    let cleanup = summarize(cleanup_samples);

    println!(
        "P2-4 cancellation latencies (MockInput + MonotonicClock, {iterations} iterations, mid-hold Ctrl+Shift+S):"
    );
    println!(
        "  request : min={}  median={}  max={}",
        fmt_us(req.min),
        fmt_us(req.median),
        fmt_us(req.max)
    );
    println!(
        "  ack     : min={}  median={}  max={}",
        fmt_us(ack.min),
        fmt_us(ack.median),
        fmt_us(ack.max)
    );
    println!(
        "  cleanup : min={}  median={}  max={}",
        fmt_us(cleanup.min),
        fmt_us(cleanup.median),
        fmt_us(cleanup.max)
    );

    // Generous non-brittle sanity bounds.
    assert!(req.max < Duration::from_millis(50));
    assert!(ack.max < Duration::from_millis(250));
    assert!(cleanup.max < Duration::from_millis(250));
}

#[test]
fn timing_jitter_10_ticks_20ms() {
    let ticks = 10usize;
    let interval = Duration::from_millis(20);
    let engine = EngineHandle::spawn(Box::new(MockInput::new()), Box::new(MonotonicClock::new()));

    let action = KeyboardAction::press(KeyChord::key(Key::A));
    let plan = IntervalPlan::new(vec![IntervalAction::new(0, action, interval).unwrap()]).unwrap();

    let run_gen = engine.start(plan).unwrap();
    let (_, t_started) = wait_for_event(
        &engine,
        Duration::from_secs(1),
        |e| matches!(e, EngineEvent::Started { run_gen: g } if *g == run_gen),
    );

    let mut overshoots = Vec::with_capacity(ticks);
    for tick in 1..=ticks {
        let (_, t_disp) = wait_for_event(
            &engine,
            Duration::from_secs(1),
            |e| matches!(e, EngineEvent::ActionDispatched { run_gen: g, .. } if *g == run_gen),
        );
        let expected = t_started + interval * (tick as u32);
        let overshoot = t_disp.saturating_duration_since(expected);
        overshoots.push(overshoot);
    }

    engine.stop(run_gen);
    let _ = wait_for_event(
        &engine,
        Duration::from_secs(1),
        |e| matches!(e, EngineEvent::Stopped { run_gen: g } if *g == run_gen),
    );
    assert_eq!(
        engine.shutdown(Duration::from_secs(1)),
        ShutdownResult::Clean
    );

    let stats = summarize(overshoots);
    println!("P2-4 interval jitter (MockInput + MonotonicClock, {ticks} ticks @ 20 ms):");
    println!(
        "  overshoot: min={}  median={}  max={}",
        fmt_us(stats.min),
        fmt_us(stats.median),
        fmt_us(stats.max)
    );

    assert!(stats.max < Duration::from_millis(250));
}
