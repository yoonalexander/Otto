use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/otto.rc");
    println!("cargo:rerun-if-changed=assets/otto-app-icon-compact.ico");
    println!("cargo:rerun-if-changed=assets/otto.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = manifest_dir.join("assets").join("otto.rc");
    let res_path = out_dir.join("otto.res");

    let rc = env::var("RC").unwrap_or_else(|_| "rc.exe".to_string());
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .unwrap_or_else(|err| {
            panic!("failed to run {rc} to embed assets/otto-app-icon-compact.ico: {err}")
        });

    assert!(status.success(), "{rc} failed with status {status}");
    println!("cargo:rustc-link-arg-bin=Otto={}", res_path.display());
}
