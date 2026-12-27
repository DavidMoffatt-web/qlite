//! Embeds assets/qlite.ico in Windows builds (the exe's icon, also used for the tray and the
//! Preview window) and a version resource (product name and version, shown in the file's
//! Properties). For every target, turns the translations in lang/ into the tables `src/lang.rs`
//! includes; a file it can't read stops the build with the file and line.

use std::{env, fs, path::PathBuf, process::Command};

#[path = "src/lang_file.rs"]
#[allow(dead_code)]
mod lang_file;

/// `LANGUAGES`, from every `lang/<code>.toml`, by code. `template.toml` is the list translators
/// start from, not a language.
fn languages() -> String {
    let mut files: Vec<PathBuf> = fs::read_dir("lang").expect("read lang/").flatten().map(|e| e.path()).collect();
    files.retain(|p| p.extension().is_some_and(|e| e == "toml") && p.file_stem().is_some_and(|s| s != "template"));
    files.sort();
    let template = fs::read_to_string("lang/template.toml").expect("read lang/template.toml");
    let mut out = String::from("/// Every translation, by code.\npub static LANGUAGES: &[Language] = &[\n");
    for path in files {
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut file = lang_file::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        // An English side that was changed would never be found: say so rather than drop it.
        for (line, english, _) in &file.phrases {
            if !template.contains(&format!("\n{} = ", lang_file::quote(english))) {
                panic!("{}: line {line}: {english:?} isn't in lang/template.toml: the English must stay as it is there", path.display());
            }
        }
        file.phrases.retain(|(_, _, translation)| !translation.is_empty());
        file.phrases.sort_by(|a, b| a.1.cmp(&b.1));
        let code = path.file_stem().unwrap().to_string_lossy();
        out += &format!("    Language {{ code: {code:?}, name: {:?}, draft: {}, phrases: &[\n", file.name, file.draft);
        for (_, english, translation) in &file.phrases {
            out += &format!("        ({english:?}, {translation:?}),\n");
        }
        out += "    ] },\n";
    }
    out + "];\n"
}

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
    println!("cargo:rerun-if-changed=lang");
    println!("cargo:rerun-if-changed=src/lang_file.rs");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("languages.rs"), languages()).expect("write languages.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var_os("CARGO_FEATURE_OWN_DECODERS").is_some() {
        // Made by tools/video-decoders/build.sh; a type-check needs none of it.
        let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let made = root.join("target/video-decoders");
        println!("cargo:rustc-link-search=native={}", made.display());
        // Named only once it is there: a missing file would run this script every time.
        if made.join("libqlite_video.a").exists() {
            println!("cargo:rerun-if-changed={}", made.join("libqlite_video.a").display());
        }
    }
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
