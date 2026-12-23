// SPDX-License-Identifier: GPL-3.0-or-later
// qlite - minimal-RAM file previewer for Windows. Copyright (C) 2026 qlite contributors. See LICENSE.

//! A stand-in for Outlook's reading pane, to try `qlite::pane` on a PC without classic Outlook:
//! `pane_host.exe [--shot <new.bmp>] [--hold <seconds>] <file>...` shows each file with the
//! preview handler Windows has for its type, given as a read-only stream, and prints how long
//! each step took.

#[cfg(windows)]
fn main() {
    host::main();
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod host {
    use std::{io::Write, time::Duration, time::Instant};
    use windows::{
        core::*,
        Win32::{
            Foundation::*,
            Graphics::Gdi::*,
            System::{Com::*, LibraryLoader::GetModuleHandleW},
            UI::{
                Shell::{PropertiesSystem::IInitializeWithStream, *},
                WindowsAndMessaging::*,
            },
        },
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    fn pump(d: Duration) {
        let end = Instant::now() + d;
        let mut m = MSG::default();
        while Instant::now() < end {
            unsafe {
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn child_of(pane: HWND) -> Option<(HWND, u32, String)> {
        unsafe {
            let h = GetWindow(pane, GW_CHILD).ok()?;
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let mut b = [0u16; 128];
            let n = GetClassNameW(h, &mut b) as usize;
            Some((h, pid, String::from_utf16_lossy(&b[..n])))
        }
    }

    /// What is on the screen at the window, as a bitmap file. Returns how many colours it has.
    fn shot(h: HWND, path: Option<&str>) -> usize {
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            let (w, t) = (r.right - r.left, r.bottom - r.top);
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            let bmp = CreateCompatibleBitmap(screen, w, t);
            let old = SelectObject(dc, bmp);
            let _ = BitBlt(dc, 0, 0, w, t, screen, r.left, r.top, SRCCOPY);
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -t, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut px = vec![0u32; (w * t) as usize];
            GetDIBits(dc, bmp, 0, t as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
            SelectObject(dc, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            if let Some(p) = path {
                if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(p) {
                    let size = 54 + px.len() as u32 * 4;
                    let mut head = b"BM".to_vec();
                    for v in [size, 0, 54, 40, w as u32, (-t) as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
                        head.extend(v.to_le_bytes());
                    }
                    let _ = f.write_all(&head);
                    let _ = f.write_all(&px.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<u8>>());
                }
            }
            px.sort_unstable();
            px.dedup();
            px.len()
        }
    }

    fn one(pane: HWND, file: &str, shot_to: Option<&str>, hold: u64) -> Result<()> {
        unsafe {
            let ext = wide(&format!(".{}", file.rsplit('.').next().unwrap_or("")));
            let kind = wide("{8895b1c6-b41f-4c1c-a562-0d564250836f}");
            let mut buf = [0u16; 128];
            let mut n = 128;
            AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_SHELLEXTENSION, PCWSTR(ext.as_ptr()), PCWSTR(kind.as_ptr()), PWSTR(buf.as_mut_ptr()), &mut n).ok()?;
            let id = CLSIDFromString(PCWSTR(buf.as_ptr()))?;
            println!("handler {id:?}");
            let start = Instant::now();
            let handler: IPreviewHandler = CoCreateInstance(&id, None, CLSCTX_LOCAL_SERVER)?;
            let created = start.elapsed();
            let path = wide(file);
            let stream = SHCreateStreamOnFileEx(PCWSTR(path.as_ptr()), (STGM_READ | STGM_SHARE_DENY_NONE).0, 0, false, None)?;
            handler.cast::<IInitializeWithStream>()?.Initialize(&stream, STGM_READ.0)?;
            let mut r = RECT::default();
            GetClientRect(pane, &mut r)?;
            handler.SetWindow(pane, &r)?;
            handler.SetRect(&r)?;
            handler.DoPreview()?;
            let shown = start.elapsed();
            // Until something other than the pane's white is on the screen.
            let mut painted = None;
            while start.elapsed() < Duration::from_secs(5) {
                pump(Duration::from_millis(5));
                if shot(pane, None) > 3 {
                    painted = Some(start.elapsed());
                    break;
                }
            }
            println!("created {created:.0?}, shown {shown:.0?}, painted {painted:.0?}");
            println!("child {:?}", child_of(pane).map(|(h, pid, class)| (h.0 as usize, pid, class)));
            pump(Duration::from_millis(700));
            println!("colours {}", shot(pane, shot_to));
            handler.SetRect(&RECT { right: r.right / 2, ..r })?;
            pump(Duration::from_millis(200));
            let mut c = RECT::default();
            if let Some((h, ..)) = child_of(pane) {
                GetClientRect(h, &mut c)?;
            }
            println!("resized to {} of {}", c.right, r.right / 2);
            handler.SetRect(&r)?;
            pump(Duration::from_secs(hold));
            let unload = Instant::now();
            handler.Unload()?;
            println!("unloaded in {:.0?}", unload.elapsed());
            drop(handler);
            pump(Duration::from_millis(500));
            println!("child after {:?}", child_of(pane).map(|c| c.2));
        }
        Ok(())
    }

    pub fn main() {
        let (mut shot_to, mut hold, mut files) = (None, 1, Vec::new());
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            match a.as_str() {
                "--shot" => shot_to = args.next(),
                "--hold" => hold = args.next().and_then(|v| v.parse().ok()).unwrap_or(1),
                _ => files.push(a),
            }
        }
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hbrBackground: HBRUSH(6 as _), lpszClassName: w!("pane_host"), ..Default::default() };
            RegisterClassW(&wc);
            let pane = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE, w!("pane_host"), w!("Pane test"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, 100, 100, 900, 700, None, None, inst, None)
                .unwrap();
            let _ = ShowWindow(pane, SW_SHOWNOACTIVATE);
            pump(Duration::from_millis(300));
            for (i, f) in files.iter().enumerate() {
                println!("== {f}");
                let to = shot_to.as_ref().map(|s| format!("{s}-{i}.bmp"));
                if let Err(e) = one(pane, f, to.as_deref(), hold) {
                    println!("FAILED {e:?}");
                }
            }
        }
    }
}
