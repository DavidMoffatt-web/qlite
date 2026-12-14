//! Starting a process at low integrity from the start, for the Helper: a Viewer (when the
//! sandbox is on) and the photo decoders sandboxed Viewers ask for (`decoder_broker`).
//!
//! A process that lowers itself after it has started stays at its old level as far as the
//! window system is concerned (Windows records it when the process first touches it, which
//! for qlite.exe is before `main`), so a self-lowered Viewer could still send messages and
//! keystrokes to the user's other windows. One started with a low token can't.

use std::{
    ffi::{c_void, OsStr},
    os::windows::ffi::OsStrExt,
    path::Path,
};

use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{
            CreateWellKnownSid, SECURITY_CAPABILITIES, DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TokenIntegrityLevel, TokenPrimary,
            WinLowLabelSid, PSID, SID_AND_ATTRIBUTES, TOKEN_ACCESS_MASK, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
            TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        },
        System::Threading::{
            CreateProcessAsUserW, CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, InitializeProcThreadAttributeList, OpenProcessToken,
            UpdateProcThreadAttribute, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT,
            LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        },
    },
};

/// A process started here: its id and a handle to it (the caller closes it).
pub struct Started {
    pub pid: u32,
    pub process: HANDLE,
}

/// A copy of this process's token at low integrity, made once and kept: a Viewer start
/// shouldn't pay for it each time.
fn low_token() -> Result<HANDLE, String> {
    static TOKEN: std::sync::OnceLock<Result<isize, String>> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| make_low_token().map(|h| h.0 as isize)).clone().map(|h| HANDLE(h as *mut c_void))
}

fn make_low_token() -> Result<HANDLE, String> {
    unsafe {
        let mut own = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut own).map_err(|e| e.to_string())?;
        let mut token = HANDLE::default();
        let access = TOKEN_ACCESS_MASK(TOKEN_QUERY.0 | TOKEN_DUPLICATE.0 | TOKEN_ASSIGN_PRIMARY.0 | TOKEN_ADJUST_DEFAULT.0);
        let dup = DuplicateTokenEx(own, access, None, SecurityImpersonation, TokenPrimary, &mut token);
        let _ = CloseHandle(own);
        dup.map_err(|e| e.to_string())?;
        let mut sid = [0u8; 68];
        let mut len = sid.len() as u32;
        let psid = PSID(sid.as_mut_ptr().cast());
        let lowered = CreateWellKnownSid(WinLowLabelSid, None, psid, &mut len).and_then(|()| {
            const SE_GROUP_INTEGRITY: u32 = 0x20;
            let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: psid, Attributes: SE_GROUP_INTEGRITY } };
            let size = std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 + len;
            SetTokenInformation(token, TokenIntegrityLevel, std::ptr::from_ref(&label).cast(), size)
        });
        match lowered {
            Ok(()) => Ok(token),
            Err(e) => {
                let _ = CloseHandle(token);
                Err(e.to_string())
            }
        }
    }
}

/// Appends `arg` to a command line, quoted the way the C runtime (and Rust's `args`) splits it.
pub fn push_arg(line: &mut Vec<u16>, arg: &OsStr) {
    if !line.is_empty() {
        line.push(b' ' as u16);
    }
    let units: Vec<u16> = arg.encode_wide().collect();
    let plain = !units.is_empty() && !units.iter().any(|&c| c == b' ' as u16 || c == b'\t' as u16 || c == b'"' as u16);
    if plain {
        line.extend(units);
        return;
    }
    line.push(b'"' as u16);
    let mut backslashes = 0;
    for &c in &units {
        if c == b'\\' as u16 {
            backslashes += 1;
        } else {
            if c == b'"' as u16 {
                // Backslashes before a quote are doubled, and the quote escaped.
                line.extend(std::iter::repeat_n(b'\\' as u16, backslashes + 1));
            }
            backslashes = 0;
        }
        line.push(c);
    }
    // Backslashes before the closing quote are doubled (a folder like `C:\`).
    line.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
    line.push(b'"' as u16);
}

/// This process's environment with `set` added (or replacing a variable of the same name), as
/// a block for `CreateProcess`.
fn environment(set: &[(&str, &OsStr)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (key, value) in std::env::vars_os() {
        if set.iter().any(|(k, _)| key.eq_ignore_ascii_case(k)) {
            continue;
        }
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    for (key, value) in set {
        block.extend(OsStr::new(key).encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Starts `exe args` at low integrity. With `std`, the child's standard input and output are
/// those handles; `extra` is one more handle it gets (the debug log, see `debug`). Both are
/// inheritable handles of this process, and nothing else is inherited; without either,
/// nothing is.
pub fn start(
    exe: &Path,
    args: &[&OsStr],
    set: &[(&str, &OsStr)],
    std: Option<(HANDLE, HANDLE)>,
    extra: Option<HANDLE>,
    no_window: bool,
) -> Result<Started, String> {
    let token = low_token()?;
    let mut line = Vec::new();
    push_arg(&mut line, exe.as_os_str());
    for a in args {
        push_arg(&mut line, a);
    }
    line.push(0);
    let env = environment(set);
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut flags = CREATE_UNICODE_ENVIRONMENT;
    if no_window {
        flags |= CREATE_NO_WINDOW;
    }
    unsafe { create(As::Low(token), &app, &mut line, &env, flags, std, extra.as_slice()) }
}

/// Starts `exe args` in the AppContainer `sid`, with no capabilities: it can't open the
/// user's files by name, use the network or reach other processes. `inherit` are inheritable
/// handles of this process the child gets (nothing else is inherited).
pub fn start_in_container(
    sid: PSID,
    exe: &Path,
    args: &[&OsStr],
    set: &[(&str, &OsStr)],
    std: Option<(HANDLE, HANDLE)>,
    inherit: &[HANDLE],
) -> Result<Started, String> {
    let mut line = Vec::new();
    push_arg(&mut line, exe.as_os_str());
    for a in args {
        push_arg(&mut line, a);
    }
    line.push(0);
    let env = environment(set);
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut flags = CREATE_UNICODE_ENVIRONMENT;
    if std.is_some() {
        // A decoder: no console window either.
        flags |= CREATE_NO_WINDOW;
    }
    unsafe { create(As::Container(sid), &app, &mut line, &env, flags, std, inherit) }
}

/// Who a process is started as.
enum As {
    /// This user at low integrity: the token from [`low_token`].
    Low(HANDLE),
    /// The AppContainer with this SID.
    Container(PSID),
}

unsafe fn create(
    who: As,
    app: &[u16],
    line: &mut [u16],
    env: &[u16],
    mut flags: PROCESS_CREATION_FLAGS,
    std: Option<(HANDLE, HANDLE)>,
    extra: &[HANDLE],
) -> Result<Started, String> {
    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    let mut handles: Vec<HANDLE> = Vec::with_capacity(2 + extra.len());
    if let Some((input, output)) = std {
        handles.extend([input, output]);
        si.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = input;
        si.StartupInfo.hStdOutput = output;
    }
    handles.extend_from_slice(extra);
    // The attribute list: which handles the child inherits, and its AppContainer.
    let mut list_buf: Vec<u8> = Vec::new();
    let inherit = !handles.is_empty();
    let mut caps = match who {
        As::Container(sid) => Some(SECURITY_CAPABILITIES { AppContainerSid: sid, Capabilities: std::ptr::null_mut(), CapabilityCount: 0, Reserved: 0 }),
        As::Low(_) => None,
    };
    let count = u32::from(inherit) + u32::from(caps.is_some());
    if count > 0 {
        let mut size = 0usize;
        let _ = InitializeProcThreadAttributeList(LPPROC_THREAD_ATTRIBUTE_LIST(std::ptr::null_mut()), count, 0, &mut size);
        list_buf = vec![0u8; size];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(list_buf.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(list, count, 0, &mut size).map_err(|e| e.to_string())?;
        const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
        const PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES: usize = 0x0002_0009;
        let mut set = Ok(());
        if inherit {
            set = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                Some(handles.as_ptr().cast::<c_void>()),
                std::mem::size_of_val(handles.as_slice()),
                None,
                None,
            );
        }
        if let (Ok(()), Some(caps)) = (&set, caps.as_mut()) {
            set = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                Some(std::ptr::from_mut(caps).cast::<c_void>()),
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                None,
                None,
            );
        }
        if let Err(e) = set {
            DeleteProcThreadAttributeList(list);
            return Err(e.to_string());
        }
        si.lpAttributeList = list;
        flags |= EXTENDED_STARTUPINFO_PRESENT;
    }
    let mut pi = PROCESS_INFORMATION::default();
    let env = Some(env.as_ptr().cast::<c_void>());
    let r = match who {
        As::Low(token) => CreateProcessAsUserW(
            token,
            PCWSTR(app.as_ptr()),
            PWSTR(line.as_mut_ptr()),
            None,
            None,
            inherit,
            flags,
            env,
            PCWSTR::null(),
            &si.StartupInfo,
            &mut pi,
        ),
        // The AppContainer comes from the attribute list; the token is this process's own.
        As::Container(_) => CreateProcessW(PCWSTR(app.as_ptr()), PWSTR(line.as_mut_ptr()), None, None, inherit, flags, env, PCWSTR::null(), &si.StartupInfo, &mut pi),
    };
    if !list_buf.is_empty() {
        DeleteProcThreadAttributeList(si.lpAttributeList);
    }
    r.map_err(|e| e.to_string())?;
    let _ = CloseHandle(pi.hThread);
    Ok(Started { pid: pi.dwProcessId, process: pi.hProcess })
}
