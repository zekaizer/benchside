//! Names the build for diagnostics (`BENCHSIDE_BUILD`): `BENCHSIDE_BUILD_ID` when set,
//! for trees synced without `.git`; else `git describe --always --dirty`;
//! else `unknown`. Gives the Windows executable its file icon and manifest.

use std::process::Command;

fn main() {
    // Read when the script runs, not when it is compiled: a compiled script
    // is reused by checkouts at other paths sharing the target directory.
    let root = format!(
        "{}/../..",
        std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo")
    );
    println!("cargo:rerun-if-env-changed=BENCHSIDE_BUILD_ID");
    // Commits and checkouts append to logs/HEAD; staging rewrites the index.
    println!("cargo:rerun-if-changed={root}/.git/logs/HEAD");
    println!("cargo:rerun-if-changed={root}/.git/index");
    let id = std::env::var("BENCHSIDE_BUILD_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let out = Command::new("git")
                .args(["-C", &root, "describe", "--always", "--dirty"])
                .output()
                .ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        })
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=BENCHSIDE_BUILD={id}");

    // windres comes with the mingw-w64 linker; MSVC builds get neither.
    let target = |key: &str| std::env::var(format!("CARGO_CFG_TARGET_{key}")).unwrap_or_default();
    if target("OS") == "windows" && target("ENV") == "gnu" {
        windows_resources();
    }
}

fn windows_resources() {
    println!("cargo:rerun-if-changed=windows.manifest");
    println!("cargo:rerun-if-changed=../../assets/icon/benchside.ico");
    let out = std::env::var("OUT_DIR").expect("set by cargo");
    let (rc, object) = (format!("{out}/benchside.rc"), format!("{out}/benchside.o"));
    // The paths are relative to the package, where cargo runs build scripts.
    const MANIFEST: &str = "1 24 \"windows.manifest\"\n";
    const ICON: &str = "1 ICON \"../../assets/icon/benchside.ico\"\n";
    std::fs::write(&rc, [ICON, MANIFEST].concat()).expect("write the resource script");
    let windres = "x86_64-w64-mingw32-windres";
    let status = Command::new(windres)
        .args(["--input", &rc, "--output-format=coff", "--output", &object])
        .status()
        .unwrap_or_else(|e| panic!("{windres}: {e}"));
    assert!(status.success(), "{windres}: {status}");
    // Also for the tests, which load the icon.
    println!("cargo:rustc-link-arg={object}");
}
