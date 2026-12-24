//! Otto executable entry point (native Win32 application).

// The binary is named Otto (Otto.exe), which is not a snake_case crate name.
#![allow(non_snake_case)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = otto::ui::win::run_app() {
        eprintln!("Otto failed to start: {err}");
        std::process::exit(1);
    }
}
