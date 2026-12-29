//! The sandbox a Viewer puts itself in before it opens a file, so that a file made to take
//! over the program that reads it gains as little as possible. Each step is a rule Windows
//! enforces on this process from then on; none can be undone, and none costs more than a
//! few microseconds.
//!
//! - Low integrity: the process can still read the user's files, but can't create, change or
//!   delete any of them, nor write the registry, nor send input to other programs' windows.
//!   It keeps one folder to write in, `AppData\LocalLow\qlite` (see [`writable_folder`]).
//! - No extension points: DLLs that other software registers to be loaded into every
//!   program (AppInit DLLs, global hooks, input method add-ins) stay out.
//! - No dynamic code: memory can't be made executable, so data can't be run as code.
//! - Image loading: no DLLs from a network share or written by a low-integrity process, and
//!   System32 comes first.
//! - Strict handle checks: using a bad handle ends the process instead of being ignored.
//! - Job limits: no reading the clipboard, no changing the display or system settings, no
//!   logging off, no other desktops.
//!
//! - No child processes, when a Helper is running: the Viewer's photo decoders are started
//!   by the Helper instead (`decoder_broker`). A Viewer with no Helper starts its own, so it
//!   keeps the right to start processes (a gap that was accepted).
//!
//! If the low-integrity step fails, the Viewer opens no file (`documents::refuse_files`).
//!
//! The Helper starts a sandboxed Viewer at low integrity from the start (`low_spawn`): only
//! then does the window system treat it as low, so that it can't send messages or keystrokes
//! to the user's other windows. A Viewer started some other way lowers itself here.
//!
//! The photo decoder starts at low integrity, applies the same process rules itself, may not
//! start processes of its own, and may neither read nor write the clipboard. The throwaway
//! media player (`media_pipe`, for decoders that write code as they run) has the same rules
//! but the one against making code.
//!
//! `[security] sandbox = false` in the settings file turns all of it off.

use std::{
    fs::{File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use qlite::debug::Event;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, LocalFree, BOOL, ERROR_SUCCESS, HANDLE, HLOCAL},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
                SE_KERNEL_OBJECT,
            },
            CreateWellKnownSid, GetSecurityDescriptorSacl, GetTokenInformation, SetKernelObjectSecurity, SetTokenInformation,
            TokenIntegrityLevel, WinLowLabelSid, ACL, LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_AND_ATTRIBUTES,
            TOKEN_ADJUST_DEFAULT, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        },
        Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL, WRITE_OWNER,
        },
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
                JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
                JOB_OBJECT_UILIMIT, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
            },
            Threading::{
                GetCurrentProcess, OpenProcessToken, ProcessChildProcessPolicy, ProcessDynamicCodePolicy,
                ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy, ProcessStrictHandleCheckPolicy,
                SetProcessMitigationPolicy, PROCESS_MITIGATION_POLICY,
            },
        },
    },
};

/// Set for the photo decoders of a sandboxed Viewer, which read no settings.
pub const DECODER_ENV: &str = "QLITE_SANDBOX";

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether this Viewer is sandboxed, and so must ask the Helper to save settings for it.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

type Step = Result<(), String>;

/// Sandboxes this Viewer. `job` is the job the memory cap put it in, if that worked. Call
/// after the debug log is open and before any file is read. A step that fails is logged and
/// the rest still apply. False when the process isn't at low integrity afterwards: the
/// caller must then open no file at all.
pub fn viewer(job: Option<HANDLE>) -> bool {
    let start = Instant::now();
    let mut steps = String::new();
    let mut step = |name: &str, r: Step| {
        if !steps.is_empty() {
            steps.push(' ');
        }
        steps.push_str(&match r {
            Ok(()) => format!("{name}=ok"),
            Err(e) => format!("{name}=failed({})", e.replace(['\r', '\n'], " ")),
        });
    };
    unsafe {
        // While this process may still write and open things it can't afterwards.
        step("folder", writable_folder());
        super::instance::hold_ready();
        std::env::set_var(DECODER_ENV, "1");

        step("extension_points", policy(ProcessExtensionPointDisablePolicy, 1));
        step("strict_handles", policy(ProcessStrictHandleCheckPolicy, 3));
        step("image_load", policy(ProcessImageLoadPolicy, image_load_flags()));
        step("dynamic_code", policy(ProcessDynamicCodePolicy, 1));
        // Decoders come from the Helper; with none running, this Viewer starts its own.
        if super::decoder_broker::window().is_some() {
            step("no_child", policy(ProcessChildProcessPolicy, 1));
        }
        // The Viewer writes the clipboard for Copy text and Copy path.
        step("ui_limits", ui_limits(job, false));
        let low = low_integrity();
        // An AppContainer is lower still: its token can't be relabelled, and needn't be.
        ACTIVE.store(low.is_ok() || super::container::active(), Ordering::Relaxed);
        step("low_integrity", low);
    }
    let us = start.elapsed().as_micros() as u64;
    super::debug::emit(|| Event::Sandbox { steps: &steps, us });
    active()
}

/// The photo decoder's share, if the Viewer that started it is sandboxed. It is already at
/// low integrity (inherited) and outside the Viewer's job.
pub fn decoder() {
    if std::env::var_os(DECODER_ENV).is_none() {
        return;
    }
    unsafe {
        // First, before the memory cap's job: a job a process joins second can't have UI limits.
        let _ = ui_limits(None, true);
        let _ = policy(ProcessExtensionPointDisablePolicy, 1);
        let _ = policy(ProcessStrictHandleCheckPolicy, 3);
        let _ = policy(ProcessImageLoadPolicy, image_load_flags());
        let _ = policy(ProcessDynamicCodePolicy, 1);
        let _ = policy(ProcessChildProcessPolicy, 1);
    }
}

/// The throwaway media player's share (`media_pipe`), if the Viewer that asked for it is
/// sandboxed: the photo decoder's rules, except that it may make code, which Windows' Windows
/// Media decoders do as they run. It opens no file (the Viewer reads the one it plays for it)
/// and may start nothing, so a file that takes its decoder over gets a process that can't
/// write a file, reach another window or start a program.
pub fn player() {
    if std::env::var_os(DECODER_ENV).is_none() {
        return;
    }
    unsafe {
        let _ = ui_limits(None, true);
        let _ = policy(ProcessExtensionPointDisablePolicy, 1);
        let _ = policy(ProcessStrictHandleCheckPolicy, 3);
        let _ = policy(ProcessImageLoadPolicy, image_load_flags());
        let _ = policy(ProcessChildProcessPolicy, 1);
    }
}

/// Whether this Viewer may not make code at run time (sandboxed): then a file whose decoder
/// does plays in a throwaway player instead (`media_pipe`).
pub fn no_run_time_code() -> bool {
    active()
}

/// Whether this process started at low integrity (a Viewer the Helper started sandboxed).
pub fn already_low() -> bool {
    unsafe { integrity(GetCurrentProcess()).is_some_and(|level| level <= LOW_LEVEL) }
}

/// The low integrity level (`S-1-16-4096`): a sandboxed Viewer's or decoder's.
pub const LOW_LEVEL: u32 = 0x1000;

/// The integrity level of `process` (opened with at least query-limited rights), or None if
/// it can't be read.
pub unsafe fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = HANDLE::default();
    OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
    // Of u64, so it is aligned for the pointer the label starts with.
    let mut buf = [0u64; 12];
    let mut len = 0u32;
    let got = GetTokenInformation(token, TokenIntegrityLevel, Some(buf.as_mut_ptr().cast()), std::mem::size_of_val(&buf) as u32, &mut len);
    let _ = CloseHandle(token);
    got.ok()?;
    let label = &*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
    let sid = label.Label.Sid.0.cast::<u8>();
    let subs = *sid.add(1) as usize;
    if subs == 0 {
        return None;
    }
    Some(sid.add(8 + 4 * (subs - 1)).cast::<u32>().read_unaligned())
}

/// Labels a kernel object made by this process Low, so a sandboxed Viewer may change it (the
/// Helper's Viewer-ready event).
pub fn label_low_object(handle: HANDLE) {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("S:(ML;;NW;;;LW)"), SDDL_REVISION_1, &mut sd, None).is_err() {
            return;
        }
        let (mut present, mut defaulted) = (BOOL(0), BOOL(0));
        let mut sacl: *mut ACL = std::ptr::null_mut();
        if GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted).is_ok() {
            let _ = SetSecurityInfo(handle, SE_KERNEL_OBJECT, LABEL_SECURITY_INFORMATION, PSID::default(), PSID::default(), None, Some(sacl.cast_const()));
        }
        let _ = LocalFree(HLOCAL(sd.0));
    }
}

/// Every mitigation policy used here is a 4-byte set of flags.
unsafe fn policy(p: PROCESS_MITIGATION_POLICY, flags: u32) -> Step {
    SetProcessMitigationPolicy(p, std::ptr::from_ref(&flags).cast(), 4).map_err(|e| e.to_string())
}

/// No images written by a low-integrity process (2), System32 first (4), and none from a
/// network share (1) unless qlite itself runs from one: pdfium.dll sits beside the exe.
fn image_load_flags() -> u32 {
    let exe = std::env::current_exe().unwrap_or_default();
    if exe.as_os_str().is_empty() || super::on_network(exe.as_os_str()) {
        2 | 4
    } else {
        1 | 2 | 4
    }
}

unsafe fn low_integrity() -> Step {
    let mut token = HANDLE::default();
    OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_DEFAULT | TOKEN_QUERY, &mut token).map_err(|e| e.to_string())?;
    let mut sid = [0u8; 68];
    let mut len = sid.len() as u32;
    let psid = PSID(sid.as_mut_ptr().cast());
    let r = CreateWellKnownSid(WinLowLabelSid, None, psid, &mut len).and_then(|()| {
        const SE_GROUP_INTEGRITY: u32 = 0x20;
        let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: psid, Attributes: SE_GROUP_INTEGRITY } };
        let size = std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 + len;
        SetTokenInformation(token, TokenIntegrityLevel, std::ptr::from_ref(&label).cast(), size)
    });
    let _ = CloseHandle(token);
    r.map_err(|e| e.to_string())
}

/// The job's window-system limits. For the photo decoder (`decoder`) there is also no
/// clipboard writing, no use of other processes' window handles, and no global atoms. A Viewer
/// gets none of those three: it owns windows and writes the clipboard, and global atoms stay
/// allowed for it because the mark on a pinned window (a window property) is one, which the
/// Helper has to see.
///
/// The decoder uses no window of its own except the hidden one that apartment-threaded COM
/// (WIC, Media Foundation) makes. That window belongs to the decoder process, which is inside
/// its own job, so the handle limit does not touch it: the limit only blocks handles to
/// windows of processes outside the job.
unsafe fn ui_limits(job: Option<HANDLE>, decoder: bool) -> Step {
    let job = match job {
        Some(job) => job,
        // No memory-cap job: one for these limits alone, which processes started from here
        // (the photo decoder) are left out of, as they are from the cap's.
        None => {
            let job = CreateJobObjectW(None, PCWSTR::null()).map_err(|e| e.to_string())?;
            let mut ext = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            ext.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
            let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, std::ptr::from_ref(&ext).cast(), size)
                .and_then(|()| AssignProcessToJobObject(job, GetCurrentProcess()))
                .map_err(|e| e.to_string())?;
            job
        }
    };
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_EXITWINDOWS
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | if decoder { JOB_OBJECT_UILIMIT_WRITECLIPBOARD | JOB_OBJECT_UILIMIT_HANDLES | JOB_OBJECT_UILIMIT_GLOBALATOMS } else { JOB_OBJECT_UILIMIT(0) },
    };
    let size = std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32;
    SetInformationJobObject(job, JobObjectBasicUIRestrictions, std::ptr::from_ref(&ui).cast(), size).map_err(|e| e.to_string())
}

/// Points this process's temporary folder at `tmp` in `AppData\LocalLow\qlite` (made if need
/// be: LocalLow is Low already, so this works at low integrity too). That is where an email's
/// attachments are copied to be previewed. Nothing is labelled.
unsafe fn writable_folder() -> Step {
    // In an AppContainer: the container's own temporary folder, which the Helper set.
    if super::container::active() {
        return std::fs::create_dir_all(std::env::temp_dir()).map_err(|e| e.to_string());
    }
    let tmp = super::low_dir().ok_or("no LocalLow folder")?.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    // Before any other thread exists. Windows' own decoders use these too.
    std::env::set_var("TMP", &tmp);
    std::env::set_var("TEMP", &tmp);
    Ok(())
}

/// For the Helper at start: puts `%LOCALAPPDATA%\qlite`, which qlite up to 0.2.0 labelled Low
/// so that sandboxed Viewers could write in it, back to the user's normal level, so a Viewer
/// can no longer change what the Helper and an elevated update write there. Once it is done
/// the folder has no Low label, and later starts stop after one check.
///
/// Everything is done through handles opened without following links: the folder is held
/// open so it can't be renamed or swapped meanwhile, and each item directly inside is
/// relabelled by its own handle. A link, junction or hard link (which a Viewer could have
/// made) is skipped and counted, never followed, and nothing is deleted. Items deeper down
/// (old attachment copies in `tmp`) keep their labels, which harms nothing: no process above
/// low integrity uses them any more.
pub fn restore_folder() {
    let Some(dir) = qlite::settings::log_dir() else { return };
    let start = Instant::now();
    let (mut restored, mut skipped) = (0u32, 0u32);
    // Without delete sharing: nobody can rename or replace it while it is held.
    let Some(folder) = open_object(&dir, FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0) else { return };
    match facts(&folder) {
        Some((false, _, true)) => {}
        // Already restored, or never labelled: the usual case.
        Some((false, _, false)) => return,
        _ => {
            skipped += 1;
            let us = start.elapsed().as_micros() as u64;
            super::debug::emit(|| Event::FolderRestored { restored, skipped, us });
            return;
        }
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let Some(item) = open_object(&entry.path(), FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0) else {
                skipped += 1;
                continue;
            };
            match facts(&item) {
                Some((false, links, low)) if links <= 1 => {
                    if low && set_medium(&item).is_ok() {
                        restored += 1;
                    }
                }
                _ => skipped += 1,
            }
        }
    }
    // The folder last: until now a Viewer could only add what the loop above then looked at.
    if set_medium(&folder).is_ok() {
        restored += 1;
    }
    let us = start.elapsed().as_micros() as u64;
    super::debug::emit(|| Event::FolderRestored { restored, skipped, us });
}

/// Opens a file or folder to read and change its label, never following a link at the last
/// step.
fn open_object(path: &Path, share: u32) -> Option<File> {
    OpenOptions::new()
        .access_mode(READ_CONTROL.0 | WRITE_OWNER.0)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .ok()
}

/// Of an open item: whether it is a link or junction, how many names it has, and whether it
/// is labelled Low.
fn facts(file: &File) -> Option<(bool, u32, bool)> {
    let handle = HANDLE(file.as_raw_handle());
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.ok()?;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    Some((info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0, info.nNumberOfLinks, unsafe { labelled_low(handle) }))
}

/// Whether the open item carries a Low label.
unsafe fn labelled_low(handle: HANDLE) -> bool {
    label(handle) == Some(LOW_LEVEL)
}

/// Whether the open item (opened with READ_CONTROL) is labelled Low or Untrusted, so that a
/// sandboxed process may change it and what is in it.
pub fn labelled_low_or_below(handle: HANDLE) -> bool {
    unsafe { label(handle).is_some_and(|level| level <= LOW_LEVEL) }
}

/// The open item's integrity label, if it carries one (none means Medium).
unsafe fn label(handle: HANDLE) -> Option<u32> {
    let mut sacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let got = GetSecurityInfo(handle, SE_FILE_OBJECT, LABEL_SECURITY_INFORMATION, None, None, None, Some(&mut sacl), Some(&mut sd));
    if got != ERROR_SUCCESS {
        return None;
    }
    // A label is one ACE: header (type, flags, size), access mask, then the SID
    // S-1-16-<level>, whose one sub-authority is the level.
    const LABEL_ACE: u8 = 0x11;
    let level = (!sacl.is_null() && (*sacl).AceCount >= 1 && (*sacl).AclSize as usize >= 8 + 8 + 12)
        .then(|| {
            let ace = sacl.cast::<u8>().add(std::mem::size_of::<ACL>());
            let sid = ace.add(8);
            (*ace == LABEL_ACE && *sid.add(1) == 1).then(|| sid.add(8).cast::<u32>().read_unaligned())
        })
        .flatten();
    let _ = LocalFree(HLOCAL(sd.0));
    level
}

/// Labels the open item Medium, the level everything of the user's has when it carries no
/// label. Set on the handle with the kernel call, which changes that one item only: the
/// higher-level calls also walk into a folder's contents, following any junction there.
fn set_medium(file: &File) -> Step {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("S:(ML;;NW;;;ME)"), SDDL_REVISION_1, &mut sd, None).map_err(|e| e.to_string())?;
        let r = SetKernelObjectSecurity(HANDLE(file.as_raw_handle()), LABEL_SECURITY_INFORMATION, sd).map_err(|e| e.to_string());
        let _ = LocalFree(HLOCAL(sd.0));
        r
    }
}
