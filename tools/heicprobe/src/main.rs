//! HEIC decode measurements on Windows. `heicprobe <files>` decodes each file several ways (WIC,
//! direct Media Foundation), each in its own process, and prints time, peak commit and peak
//! working set. `heicprobe --ab old\qlite.exe new\qlite.exe -- <files>` compares two builds'
//! photo decoder children on the same files, pixels included.
mod boxes;
mod heif;
mod mf;
mod ab;
use std::{os::windows::ffi::OsStrExt, process::Command, time::Instant};
use windows::{
    core::{Interface, GUID, PCWSTR},
    Win32::{
        Foundation::{GENERIC_READ, BOOL},
        Graphics::Imaging::*,
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        },
    },
};

const MODES: &[&str] = &["open", "cur", "mf-default", "mf-drain"];

fn mem() -> (usize, usize) {
    let mut c = PROCESS_MEMORY_COUNTERS::default();
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    unsafe { let _ = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb); }
    (c.PeakPagefileUsage >> 20, c.PeakWorkingSetSize >> 20)
}

fn fmt_name(g: &GUID) -> String {
    let known = [
        (GUID_WICPixelFormat32bppBGRA, "32bppBGRA"), (GUID_WICPixelFormat32bppPBGRA, "32bppPBGRA"),
        (GUID_WICPixelFormat32bppBGR, "32bppBGR"), (GUID_WICPixelFormat24bppBGR, "24bppBGR"),
        (GUID_WICPixelFormat64bppRGBA, "64bppRGBA"), (GUID_WICPixelFormat64bppPRGBA, "64bppPRGBA"),
        (GUID_WICPixelFormat64bppRGBAHalf, "64bppRGBAHalf"), (GUID_WICPixelFormat64bppPRGBAHalf, "64bppPRGBAHalf"),
        (GUID_WICPixelFormat128bppRGBAFloat, "128bppRGBAFloat"), (GUID_WICPixelFormat128bppPRGBAFloat, "128bppPRGBAFloat"),
        (GUID_WICPixelFormat48bppRGB, "48bppRGB"), (GUID_WICPixelFormat64bppRGB, "64bppRGB"),
        (GUID_WICPixelFormat32bppRGBA1010102, "32bppRGBA1010102"), (GUID_WICPixelFormat64bppBGRA, "64bppBGRA"),
    ];
    known.iter().find(|(k, _)| k == g).map(|(_, n)| n.to_string()).unwrap_or(format!("{g:?}"))
}

fn run(mode: &str, path: &str, tw: u32, th: u32) -> Result<String, windows::core::Error> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let wide: Vec<u16> = std::ffi::OsStr::new(path).encode_wide().chain(Some(0)).collect();
        if let Some(t) = mode.strip_prefix("mf-") {
            let d = std::fs::read(path).unwrap();
            let (pw, ph, tiles) = heif::primary_tiles(&d).map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e))?;
            return Ok(format!("{pw}x{ph} {}", mf::decode(&tiles, None, t == "drain")?));
        }
        let dec = f.CreateDecoderFromFilename(PCWSTR(wide.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let (w2, h2) = fit(w, h, tw, th);
        let mut out = format!("{w}x{h} -> {w2}x{h2}");
        match mode {
            "open" => {
                let pf = frame.GetPixelFormat()?;
                out += &format!(" native={}", fmt_name(&pf));
                if let Ok(x) = frame.cast::<IWICBitmapSourceTransform>() {
                    let (mut cw, mut ch) = (w2, h2);
                    x.GetClosestSize(&mut cw, &mut ch)?;
                    let mut g = GUID_WICPixelFormat32bppPBGRA;
                    x.GetClosestPixelFormat(&mut g)?;
                    out += &format!(" xform: closest {cw}x{ch} fmt {}", fmt_name(&g));
                } else { out += " no-xform"; }
                if let Ok(t) = frame.GetThumbnail() { let (mut a, mut b) = (0, 0); t.GetSize(&mut a, &mut b)?; out += &format!(" thumb {a}x{b}"); } else { out += " no-thumb"; }
                out += if frame.cast::<IWICPlanarBitmapSourceTransform>().is_ok() { " planar-iface" } else { " no-planar" };
            }
            "cur" => {
                let s = f.CreateBitmapScaler()?; s.Initialize(&frame, w2, h2, WICBitmapInterpolationModeFant)?;
                let c = f.CreateFormatConverter()?; c.Initialize(&s, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
                let mut buf = vec![0u8; (w2 * h2 * 4) as usize]; c.CopyPixels(std::ptr::null(), w2 * 4, &mut buf)?;
            }
            "convfirst" => {
                let c = f.CreateFormatConverter()?; c.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
                let s = f.CreateBitmapScaler()?; s.Initialize(&c, w2, h2, WICBitmapInterpolationModeFant)?;
                let mut buf = vec![0u8; (w2 * h2 * 4) as usize]; s.CopyPixels(std::ptr::null(), w2 * 4, &mut buf)?;
            }
            "xform" | "xform-scale" => {
                let x = frame.cast::<IWICBitmapSourceTransform>()?;
                let (mut cw, mut ch) = if mode == "xform" { (w2, h2) } else { (w, h) };
                x.GetClosestSize(&mut cw, &mut ch)?;
                let mut g = GUID_WICPixelFormat32bppPBGRA; x.GetClosestPixelFormat(&mut g)?;
                let bpp = if g == GUID_WICPixelFormat32bppPBGRA || g == GUID_WICPixelFormat32bppBGRA || g == GUID_WICPixelFormat32bppBGR { 4 } else { 16 };
                let mut buf = vec![0u8; (cw * ch * bpp) as usize];
                x.CopyPixels(std::ptr::null(), cw, ch, &g, WICBitmapTransformRotate0, cw * bpp, &mut buf)?;
                out += &format!(" got {cw}x{ch} {}", fmt_name(&g));
            }
            "thumb" => {
                let t = frame.GetThumbnail()?; let (mut a, mut b) = (0, 0); t.GetSize(&mut a, &mut b)?;
                let c = f.CreateFormatConverter()?; c.Initialize(&t, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
                let mut buf = vec![0u8; (a * b * 4) as usize]; c.CopyPixels(std::ptr::null(), a * 4, &mut buf)?;
                out += &format!(" thumb {a}x{b}");
            }
            "planar" => {
                let p = frame.cast::<IWICPlanarBitmapSourceTransform>()?;
                let fmts = [GUID_WICPixelFormat8bppY, GUID_WICPixelFormat16bppCbCr];
                let mut desc = [WICBitmapPlaneDescription::default(); 2];
                let (mut cw, mut ch) = (w2, h2);
                let mut ok = BOOL(0);
                p.DoesSupportTransform(&mut cw, &mut ch, WICBitmapTransformRotate0, WICPlanarOptionsDefault, fmts.as_ptr(), desc.as_mut_ptr(), 2, &mut ok)?;
                out += &format!(" planar ok={} {cw}x{ch} Y {}x{} C {}x{}", ok.as_bool(), desc[0].Width, desc[0].Height, desc[1].Width, desc[1].Height);
                if ok.as_bool() {
                    let mut y = vec![0u8; (desc[0].Width * desc[0].Height) as usize];
                    let mut c = vec![0u8; (desc[1].Width * desc[1].Height * 2) as usize];
                    let planes = [
                        WICBitmapPlane { Format: fmts[0], pbBuffer: y.as_mut_ptr(), cbStride: desc[0].Width, cbBufferSize: y.len() as u32 },
                        WICBitmapPlane { Format: fmts[1], pbBuffer: c.as_mut_ptr(), cbStride: desc[1].Width * 2, cbBufferSize: c.len() as u32 },
                    ];
                    p.CopyPixels(std::ptr::null(), cw, ch, WICBitmapTransformRotate0, WICPlanarOptionsDefault, &planes)?;
                }
            }
            _ => {}
        }
        Ok(out)
    }
}

fn fit(w: u32, h: u32, tw: u32, th: u32) -> (u32, u32) {
    let s = (tw as f64 / w as f64).min(th as f64 / h as f64).min(1.0);
    (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1))
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (tw, th) = (1920, 1080);
    if a.len() >= 4 && a[1] == "--one" {
        let t = Instant::now();
        let r = run(&a[2], &a[3], tw, th);
        let ms = t.elapsed().as_millis();
        let (c, ws) = mem();
        match r { Ok(s) => println!("{ms} ms, peak commit {c} MB, peak WS {ws} MB | {s}"), Err(e) => println!("{ms} ms, peak commit {c} MB, peak WS {ws} MB | ERROR {e}") }
        return;
    }
    if a.len() > 1 && a[1] == "--ab" {
        let sep = a.iter().position(|x| x == "--").expect("--ab exeA exeB -- files");
        ab::run(&a[2..sep], &a[sep + 1..]);
        return;
    }
    let exe = std::env::current_exe().unwrap();
    for file in &a[1..] {
        println!("== {file}");
        if let Ok(d) = std::fs::read(file) { print!("{}", boxes::describe(&d)); }
        for m in MODES {
            for run in 0..2 {
                let o = Command::new(&exe).args(["--one", m, file]).output().unwrap();
                println!("  {m:12} #{run} {}", String::from_utf8_lossy(&o.stdout).trim());
            }
        }
    }
}
