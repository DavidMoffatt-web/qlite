//! The sandbox a Viewer puts itself in before it opens a file, so that a file made to take
//! over the program that reads it gains as little as possible. Each step is a rule Windows
//! enforces on this process from then on; none can be undone, and none costs more than a
//! few microseconds.
//!
//! - Low integrity: the process can still read the user's files, but can't create, change or
//!   delete any of them, nor write the registry, nor send input to other programs' windows.
//!   It keeps one folder to write in, the log folder (see [`writable_folder`]).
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
//!   by the Helper instead (`decoder_broker`).
//!
//! The Helper starts a sandboxed Viewer at low integrity from the start (`low_spawn`): only
//! then does the window system treat it as low, so that it can't send messages or keystrokes
//! to the user's other windows. A Viewer started some other way lowers itself here.
//!
//! The photo decoder starts at low integrity, applies the same process rules itself, may not
//! start processes of its own, and may not read the clipboard.
//!
//! `[security] sandbox = false` in the settings file turns all of it off.

use std::{
    os::windows::ffi::OsStrExt,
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
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SetNamedSecurityInfoW,
                SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT, SE_KERNEL_OBJECT,
            },
            CreateWellKnownSid, GetSecurityDescriptorSacl, GetTokenInformation, SetTokenInformation, TokenIntegrityLevel, WinLowLabelSid, ACL,
            LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_AND_ATTRIBUTES, TOKEN_ADJUST_DEFAULT,
            TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        },
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
                JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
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
/// the rest still apply.
pub fn viewer(job: Option<HANDLE>) {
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
        step("ui_limits", ui_limits(job));
        let low = low_integrity();
        ACTIVE.store(low.is_ok(), Ordering::Relaxed);
        step("low_integrity", low);
    }
    let us = start.elapsed().as_micros() as u64;
    super::debug::emit(|| Event::Sandbox { steps: &steps, us });
}

/// The photo decoder's share, if the Viewer that started it is sandboxed. It is already at
/// low integrity (inherited) and outside the Viewer's job.
pub fn decoder() {
    if std::env::var_os(DECODER_ENV).is_none() {
        return;
    }
    unsafe {
        // First, before the memory cap's job: a job a process joins second can't have UI limits.
        let _ = ui_limits(None);
        let _ = policy(ProcessExtensionPointDisablePolicy, 1);
        let _ = policy(ProcessStrictHandleCheckPolicy, 3);
        let _ = policy(ProcessImageLoadPolicy, image_load_flags());
        let _ = policy(ProcessDynamicCodePolicy, 1);
        let _ = policy(ProcessChildProcessPolicy, 1);
    }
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
    let mut buf = [0u8; 96];
    let mut len = 0u32;
    let got = GetTokenInformation(token, TokenIntegrityLevel, Some(buf.as_mut_ptr().cast()), buf.len() as u32, &mut len);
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

/// The Helper's share: labels the log folder Low, as a Viewer otherwise does for itself, so
/// a Viewer started at low integrity finds it writable.
pub fn prepare_folder() {
    unsafe {
        let _ = label_folder();
    }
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

/// The job's window-system limits. Global atoms stay allowed: the mark on a pinned window
/// (a window property) is one, and the Helper has to see it.
unsafe fn ui_limits(job: Option<HANDLE>) -> Step {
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
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
    };
    let size = std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32;
    SetInformationJobObject(job, JobObjectBasicUIRestrictions, std::ptr::from_ref(&ui).cast(), size).map_err(|e| e.to_string())
}

/// Keeps the log folder (`%LOCALAPPDATA%\qlite`) writable after the drop to low integrity, by
/// labelling it Low once, and points this process's temporary folder at `tmp` inside it:
/// that is where an email's attachments are copied to be previewed. The label is on the
/// folder and what is made in it from then on; nothing else of the user's is touched.
unsafe fn writable_folder() -> Step {
    let tmp = label_folder()?;
    // Before any other thread exists. Windows' own decoders use these too.
    std::env::set_var("TMP", &tmp);
    std::env::set_var("TEMP", &tmp);
    Ok(())
}

/// Makes the log folder and its `tmp`, labels them Low (see [`writable_folder`]), and gives
/// the `tmp` folder's path. A process already at low integrity can't label, but finds the
/// folder labelled if the Helper or an earlier Viewer did it.
unsafe fn label_folder() -> Result<std::path::PathBuf, String> {
    let dir = qlite::settings::log_dir().ok_or("no LOCALAPPDATA")?;
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    if !labelled_low(&dir, true) {
        label_low(&dir)?;
    }
    // Files already there (logs from before, or from an older qlite) may carry a label of
    // their own, which wins over the folder's: relabel any that aren't Low. A handful of files,
    // tens of microseconds.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !labelled_low(&path, false) {
                let _ = label_low(&path);
            }
        }
    }
    Ok(tmp)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// Whether the file or folder is labelled Low; with `inherits`, a label its contents inherit.
unsafe fn labelled_low(dir: &Path, inherits: bool) -> bool {
    let path = wide(dir);
    let mut sacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let got = GetNamedSecurityInfoW(
        PCWSTR(path.as_ptr()),
        SE_FILE_OBJECT,
        LABEL_SECURITY_INFORMATION,
        None,
        None,
        None,
        Some(&mut sacl),
        &mut sd,
    );
    if got != ERROR_SUCCESS {
        return false;
    }
    // A label is one ACE: header (type, flags, size), access mask, then the SID
    // S-1-16-<level>, whose one sub-authority is the level.
    const LABEL_ACE: u8 = 0x11;
    const INHERIT_BOTH: u8 = 0x03; // files and folders made inside
    const LOW: u32 = 0x1000;
    let low = !sacl.is_null() && (*sacl).AceCount >= 1 && (*sacl).AclSize as usize >= 8 + 8 + 12 && {
        let ace = sacl.cast::<u8>().add(std::mem::size_of::<ACL>());
        let (kind, flags) = (*ace, *ace.add(1));
        let sid = ace.add(8);
        let sub_authorities = *sid.add(1);
        let level = sid.add(8).cast::<u32>().read_unaligned();
        kind == LABEL_ACE && (!inherits || flags & INHERIT_BOTH == INHERIT_BOTH) && sub_authorities == 1 && level == LOW
    };
    let _ = LocalFree(HLOCAL(sd.0));
    low
}

/// Labels a folder Low, inherited by what is in it, or a file Low: low-integrity processes
/// may write there.
unsafe fn label_low(dir: &Path) -> Step {
    let path = wide(dir);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // Mandatory label, inherited by files (OI) and folders (CI), no-write-up, level Low.
    ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("S:(ML;OICI;NW;;;LW)"), SDDL_REVISION_1, &mut sd, None)
        .map_err(|e| e.to_string())?;
    let (mut present, mut defaulted) = (BOOL(0), BOOL(0));
    let mut sacl: *mut ACL = std::ptr::null_mut();
    let r = GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted).map_err(|e| e.to_string()).and_then(|()| {
        let set = SetNamedSecurityInfoW(
            PCWSTR(path.as_ptr()),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            PSID::default(),
            PSID::default(),
            None,
            Some(sacl.cast_const()),
        );
        if set == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("error {}", set.0))
        }
    });
    let _ = LocalFree(HLOCAL(sd.0));
    r
}
