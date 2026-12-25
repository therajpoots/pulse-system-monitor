//! Embeds the icon, the application manifest and the version information, so the executable
//! identifies itself. The GNU toolchain does it with `windres`, the Microsoft one with `rc` from the
//! Windows SDK (or `windres`, when that is all there is).

use std::path::{Path, PathBuf};
use std::process::Command;

const SCRIPT: &str = "assets/pulse.rc";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/pulse.rc");
    println!("cargo:rerun-if-changed=assets/pulse.ico");
    println!("cargo:rerun-if-changed=assets/pulse.manifest");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let target = |key: &str| std::env::var(format!("CARGO_CFG_TARGET_{key}")).unwrap_or_default();
    if target("OS") != "windows" {
        return;
    }
    let microsoft = target("ENV") == "msvc";
    // the same room for the main thread with both toolchains (Microsoft's linker gives 1 MiB)
    let stack = if microsoft { "/STACK:8388608" } else { "-Wl,--stack,8388608" };
    println!("cargo:rustc-link-arg-bins={stack}");

    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let made = if microsoft {
        let resources = out.join("pulse.res");
        (rc(&resources) || windres(&resources, "res")).then_some(resources)
    } else {
        let object = out.join("pulse_res.o");
        windres(&object, "coff").then_some(object)
    };
    match made {
        Some(file) => println!("cargo:rustc-link-arg-bins={}", file.display()),
        None => println!("cargo:warning=no resource compiler found (windres or rc): the exe has no icon and no version information"),
    }
}

fn windres(to: &Path, format: &str) -> bool {
    let program = std::env::var("WINDRES").unwrap_or_else(|_| "windres".to_owned());
    runs(Command::new(program).args(["-i", SCRIPT, "-O", format, "-o"]).arg(to))
}

/// The resource compiler of the newest Windows SDK.
fn rc(to: &Path) -> bool {
    let kits = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".to_owned()) + r"\Windows Kits\10\bin";
    let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
        .map(|folder| folder.flatten().map(|version| version.path().join(r"x64\rc.exe")).filter(|rc| rc.exists()).collect())
        .unwrap_or_default();
    found.sort();
    found.insert(0, "rc.exe".into());
    found.iter().rev().any(|program| runs(Command::new(program).args(["/nologo", "/fo"]).arg(to).arg(SCRIPT)))
}

fn runs(command: &mut Command) -> bool {
    command.status().is_ok_and(|status| status.success())
}
