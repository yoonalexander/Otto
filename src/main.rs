//! Otto executable entry point (currently launches the P3-0 native Win32 spike).

// The binary is named Otto (Otto.exe), which is not a snake_case crate name.
#![allow(non_snake_case)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = otto::ui::win::run_spike() {
        eprintln!("Otto failed to start: {err}");
        std::process::exit(1);
    }
}
