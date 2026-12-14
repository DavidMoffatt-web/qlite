//! Embeds assets/qlite.ico in Windows builds (the exe's icon, also used for the tray and the
//! Preview window) and a version resource (product name and version, shown in the file's
//! Properties). Nothing to do for other targets, so `cargo test` on Linux is unaffected.

use std::{env, fs, path::PathBuf, process::Command};

/// assets/qlite.rc plus a VERSIONINFO block built from the crate's version. The result is
/// written to OUT_DIR, so the icon is still found through the `assets` include dir.
fn resource_script() -> String {
    let base = fs::read_to_string("assets/qlite.rc").expect("read assets/qlite.rc");
    let ver = env::var("CARGO_PKG_VERSION").unwrap();
    let mut nums: Vec<u16> = ver
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        // 0.2.1 is 0.2.1.0; a pre-release 0.2.1-test.7 is 0.2.1.7.
        .take(4)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    nums.resize(4, 0);
    let commas = nums.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    format!(
        r#"{base}
1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "qlite"
      VALUE "FileDescription", "qlite file previewer"
      VALUE "FileVersion", "{ver}"
      VALUE "InternalName", "qlite"
      VALUE "LegalCopyright", "GPL-3.0-or-later"
      VALUE "OriginalFilename", "qlite.exe"
      VALUE "ProductName", "qlite"
      VALUE "ProductVersion", "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}

fn main() {
    println!("cargo:rerun-if-changed=assets/qlite.rc");
    println!("cargo:rerun-if-changed=assets/qlite.ico");
    println!("cargo:rerun-if-changed=assets/settings.manifest");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc = out.join("qlite.rc");
    fs::write(&rc, resource_script()).expect("write qlite.rc");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let (res, status) = if msvc {
        let res = out.join("qlite.res");
        let status = Command::new("rc")
            .args(["/nologo", "/i", "assets", "/fo"])
            .arg(&res)
            .arg(&rc)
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
            ])
            .arg(&rc)
            .arg("-o")
            .arg(&res)
            .status();
        (res, status)
    };
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", res.display()),
        other => panic!("compiling assets/qlite.rc failed ({other:?}); install mingw-w64 (windres) or the Windows SDK (rc)"),
    }
}
