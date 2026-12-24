//! Puts TIDE's icon, version and manifest in the program file, with the
//! resource compiler of the Windows SDK. Without one, TIDE still builds.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    for f in ["tide.rc", "tide.ico", "tide.manifest"] {
        println!("cargo:rerun-if-changed=assets/{f}");
    }
    let Some(rc) = compiler() else {
        println!("cargo:warning=no rc.exe found: tide.exe gets no icon");
        return;
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("tide.res");
    let part = |n: &str| std::env::var(format!("CARGO_PKG_VERSION_{n}")).unwrap();
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let done = Command::new(rc)
        .args(["/nologo", "/n"])
        .args([format!("/dTIDE_A={}", part("MAJOR")), format!("/dTIDE_B={}", part("MINOR")), format!("/dTIDE_C={}", part("PATCH")), format!("/dTIDE_VERSION=\"{version}\"")])
        .arg("/fo")
        .arg(&out)
        .arg("assets/tide.rc")
        .status();
    match done {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
        other => println!("cargo:warning=rc.exe: {other:?}"),
    }
}

/// On the PATH in a developer prompt; otherwise the newest SDK's.
fn compiler() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("rc.exe")).find(|f| f.exists()));
    on_path.or_else(|| {
        let mut all: Vec<PathBuf> = std::fs::read_dir(r"C:\Program Files (x86)\Windows Kits\10\bin").ok()?.flatten().map(|d| d.path().join(r"x64\rc.exe")).filter(|f| f.exists()).collect();
        all.sort();
        all.pop()
    })
}
