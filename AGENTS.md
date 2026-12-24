# AGENTS.md – Conventions for Otto contributors and AI agents

## Workflow
- Work only on the currently authorized work package (see ROADMAP.md). No silent scope expansion.
- Never mark something complete unless verified; never fabricate test or benchmark results.
- Statuses: planned → implemented → verified → reviewed.
- Each task report: package ID/status, summary, files, decisions, tests, commands + actual results, limitations, open issues, commit SHA, next package.
- Update ROADMAP.md as work progresses. Preserve verified behavior.
- Do not push to a remote unless explicitly authorized.

## Code rules
- Rust stable, MSVC target, Windows 10 22H2 / Windows 11 only. `cargo fmt`, `cargo clippy -- -D warnings` must pass.
- Engine (`automation`, `scheduler`) must not depend on egui or the `windows` crate. Platform access goes through small traits (`InputSink`, `Clock`, `DisplayProvider`). The engine must not depend on any GUI framework.
- All `unsafe` lives in `input/win`, `display/win`, `hotkeys/win`, `tray`; each block has a `// SAFETY:` comment.
- No async runtime, no network crates, no telemetry. New dependencies need a documented justification in docs/ARCHITECTURE.md and `cargo audit` clean. No paid dependencies or services.
- No global keyboard/mouse hooks without separate written approval.
- Keep `panic = "unwind"` in release profiles unless a documented decision changes it.
- Logs must never contain typed text/sensitive data beyond key names configured by the user.
- Input dispatch and held-input tracking are owned exclusively by the engine thread; no other thread dispatches input, including during shutdown.
- Config location rules (`%LOCALAPPDATA%\Otto`, explicit `portable.flag`) must not be altered silently.

## Testing safety
- Any test that generates real keyboard or mouse input must: require the `windows-integration` feature, be `#[ignore]`, require explicit invocation, print a clear warning before running, and use a controlled test environment. Neither `cargo test` nor `cargo test --all-features` may ever generate real input. Mock-based tests must stay safe to run automatically.
