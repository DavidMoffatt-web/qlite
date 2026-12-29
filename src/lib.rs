// SPDX-License-Identifier: GPL-3.0-or-later
// qlite - minimal-RAM file previewer for Windows. Copyright (C) 2026 qlite contributors. See LICENSE.

//! Platform-free core of qlite: the command line, the document layer and the Helper's decisions.
//! The Windows window and Helper live in the binary (`src/win`) and only paint what
//! [`documents::Document::view`] returns.

pub mod bench;
pub mod cli;
pub mod copy_out;
pub mod cut;
pub mod debug;
pub mod distinct;
pub mod documents;
pub mod file_managers;
pub mod file_dialog;
pub mod handover;
pub mod helper;
pub mod host_frame;
pub mod hotkey;
pub mod lang;
pub mod launch;
pub mod open_file;
pub mod media_pipe;
pub mod photo_pipe;
pub mod placement;
pub mod preview;
pub mod preview_request;
mod preview_buttons;
pub mod quicklook_pipe;
pub mod scrollbar;
pub mod settings;
pub mod shown;
pub mod test_copy;
pub mod threads;
pub mod ui_cell;
pub mod update;
pub mod update_cleanup;
pub mod wheel;
