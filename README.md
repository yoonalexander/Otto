# Otto

Lightweight, offline Windows utility for automating keyboard and mouse input: auto-clicker, auto-key presser, macro sequences and a simple scheduler in one portable `Otto.exe`.

**Status: Phase 0 (foundation) – Implemented, awaiting final review. Documentation only; no application code exists.** See [ROADMAP.md](ROADMAP.md).

## Principles
Simplicity, reliability, precise execution, minimal resources, fully offline, no telemetry, no account, no administrator rights, no paid dependencies or services. Licensed under [MIT](LICENSE).

## Supported systems
Windows 10 22H2 and Windows 11 (x64).

## Configuration storage
- Default: `%LOCALAPPDATA%\Otto`.
- Portable mode: only when a file named `portable.flag` sits next to `Otto.exe`; then configuration lives next to the exe.
- Otto never switches location automatically. If the chosen directory is not writable, Otto tells the user, keeps running with in-memory settings, and does not fall back to another location. Details: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Documents
- [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md) – decisions, requirements, targets
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) – components, cancellation, hotkey safety, risks
- [docs/TESTING.md](docs/TESTING.md) – test strategy and safety rules
- [ROADMAP.md](ROADMAP.md) – work packages
- [AGENTS.md](AGENTS.md) – contributor/agent conventions

## Build
Not available yet (no code). Planned: `cargo build --release --locked` → `target\release\otto.exe`, renamed/packaged as `Otto.exe`.

## Known limitations (design-level)
- Windows blocks synthetic input into elevated windows (unless Otto is also elevated), the lock screen/UAC secure desktop, and apps that reject injected input. Otto does not try to bypass these.
- A successful `SendInput` call means Windows accepted the events, not that the target application processed them.
- The executable will be unsigned; SmartScreen may warn. Verify the download source and published checksum; do not disable protections.
- If Otto is terminated abruptly, held keys cannot be released by Otto (see cleanup table in ARCHITECTURE.md).
