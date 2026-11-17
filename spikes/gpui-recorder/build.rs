use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=native/TimePicker.swift");
    println!("cargo:rerun-if-changed=native/ActivityCapture.swift");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        panic!("Worklog currently requires macOS");
    }
    println!("cargo:rerun-if-changed=native/Permissions.m");
    println!("cargo:rerun-if-changed=native/Info.plist");
    let directory = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default());
    let object = directory.join("permissions.o");
    let status = Command::new("xcrun")
        .args([
            "clang",
            "-fobjc-arc",
            "-fblocks",
            "-mmacosx-version-min=14.0",
            "-c",
            "native/Permissions.m",
            "-o",
        ])
        .arg(&object)
        .status()
        .unwrap_or_else(|e| panic!("Could not compile permission bridge: {e}"));
    assert!(status.success(), "Permission bridge compilation failed");
    let archive = directory.join("libworklog_permissions.a");
    let status = Command::new("xcrun")
        .args(["ar", "rcs"])
        .arg(&archive)
        .arg(&object)
        .status()
        .unwrap_or_else(|e| panic!("Could not archive permission bridge: {e}"));
    assert!(status.success(), "Permission bridge archive failed");
    println!("cargo:rustc-link-search=native={}", directory.display());
    println!("cargo:rustc-link-lib=static=worklog_permissions");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=ServiceManagement");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=CoreAudio");
    println!("cargo:rustc-link-lib=framework=Collaboration");
    // Link inputs must survive reuse of this target directory from another
    // checkout (including isolated mutation-test snapshots).
    let plist = directory.join("Info.plist");
    std::fs::copy("native/Info.plist", &plist)
        .unwrap_or_else(|e| panic!("Could not stage application metadata: {e}"));
    println!(
        "cargo:rustc-link-arg-bin=team-up-gpui-spike=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );
    let out = directory.join("worklog-time-picker");
    let arch = if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    let status = Command::new("xcrun")
        .args(["swiftc", "-O", "-target"])
        .arg(format!("{arch}-apple-macos14.0"))
        .arg("-module-cache-path")
        .arg(out.parent().unwrap_or(std::path::Path::new(".")))
        .args(["native/TimePicker.swift", "-o"])
        .arg(out)
        .status()
        .unwrap_or_else(|e| panic!("Could not compile native time picker: {e}"));
    assert!(status.success(), "Native time picker compilation failed");
    let activity =
        PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default()).join("worklog-activity");
    let status = Command::new("xcrun")
        .args(["swiftc", "-O", "-target"])
        .arg(format!("{arch}-apple-macos14.0"))
        .arg("-module-cache-path")
        .arg(activity.parent().unwrap_or(std::path::Path::new(".")))
        .args(["native/ActivityCapture.swift", "-o"])
        .arg(activity)
        .status()
        .unwrap_or_else(|error| panic!("Could not compile activity helper: {error}"));
    assert!(
        status.success(),
        "Native activity helper compilation failed"
    );
}
