//! Embeds assets/qlite.ico in Windows builds (the exe's icon, also used for the tray and the
//! Preview window). Nothing to do for other targets, so `cargo test` on Linux is unaffected.

use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/qlite.rc");
    println!("cargo:rerun-if-changed=assets/qlite.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let (res, status) = if msvc {
        let res = out.join("qlite.res");
        let status = Command::new("rc")
            .args(["/nologo", "/fo"])
            .arg(&res)
            .arg("assets/qlite.rc")
            .status();
        (res, status)
    } else {
        // --include-dir: the .rc names qlite.ico relative to its own folder.
        let res = out.join("qlite_res.o");
        let windres = if cfg!(windows) {
            "windres".to_string()
        } else {
            "x86_64-w64-mingw32-windres".to_string()
        };
        let windres = env::var("WINDRES").unwrap_or(windres);
        let status = Command::new(windres)
            .args([
                "--include-dir",
                "assets",
                "-O",
                "coff",
                "-i",
                "assets/qlite.rc",
                "-o",
            ])
            .arg(&res)
            .status();
        (res, status)
    };
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", res.display()),
        other => panic!("compiling assets/qlite.rc failed ({other:?}); install mingw-w64 (windres) or the Windows SDK (rc)"),
    }
}
