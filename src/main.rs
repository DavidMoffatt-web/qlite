// SPDX-License-Identifier: GPL-3.0-or-later
// qlite - minimal-RAM file previewer for Windows.
// Copyright (C) 2026 qlite contributors
//
// This program is free software: you can redistribute it and/or modify it under the
// terms of the GNU General Public License as published by the Free Software Foundation,
// either version 3 of the License, or (at your option) any later version. It is distributed
// WITHOUT ANY WARRANTY; see the GNU General Public License (LICENSE) for details.

//! qlite.exe: started without a file (or with `--helper`) it is the resident Helper;
//! started with a path it is a Viewer for that file. See `qlite::cli`.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod win;

fn main() {
    let role = qlite::cli::parse(std::env::args().skip(1).collect());
    #[cfg(windows)]
    win::run(role);
    #[cfg(not(windows))]
    {
        let _ = role;
        eprintln!("qlite is a Windows program; on this platform only `cargo test` is supported.");
        std::process::exit(2);
    }
}
