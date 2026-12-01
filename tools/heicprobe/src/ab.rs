//! A/B two qlite.exe builds' photo decoder children on the same files: time, the child's own
//! peak commit and working set, and how far apart their pixels are.
use std::{io::{Read, Write}, os::windows::io::AsRawHandle, process::{Command, Stdio}, time::Instant};
use windows::Win32::{Foundation::HANDLE, System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS}};

fn i32le(r: &mut impl Read) -> i32 { let mut b = [0u8; 4]; r.read_exact(&mut b).unwrap(); i32::from_le_bytes(b) }

pub fn decode(exe: &str, file: &str, max: (i32, i32)) -> Result<(u128, usize, usize, i32, i32, Vec<u8>), String> {
    let t = Instant::now();
    let mut c = Command::new(exe).arg("--decode-photo").arg(file).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let mut out = c.stdout.take().unwrap();
    let mut inp = c.stdin.take().unwrap();
    let mut tag = [0u8; 1];
    out.read_exact(&mut tag).map_err(|e| e.to_string())?;
    if tag[0] != 0 { let n = i32le(&mut out); let mut m = vec![0u8; n as usize]; out.read_exact(&mut m).ok(); return Err(String::from_utf8_lossy(&m).into()); }
    let (_w, _h) = (i32le(&mut out), i32le(&mut out));
    let mut req = max.0.to_le_bytes().to_vec(); req.extend(max.1.to_le_bytes()); req.extend([255, 255, 255, 0]);
    inp.write_all(&req).unwrap(); inp.flush().unwrap();
    out.read_exact(&mut tag).map_err(|e| e.to_string())?;
    if tag[0] != 1 { let n = i32le(&mut out); let mut m = vec![0u8; n as usize]; out.read_exact(&mut m).ok(); return Err(String::from_utf8_lossy(&m).into()); }
    let (w, h, _peak) = (i32le(&mut out), i32le(&mut out), i32le(&mut out));
    let mut px = vec![0u8; (w * h * 4) as usize];
    out.read_exact(&mut px).map_err(|e| e.to_string())?;
    let ms = t.elapsed().as_millis();
    drop(inp);
    let _ = c.wait();
    let mut m = PROCESS_MEMORY_COUNTERS::default();
    m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    unsafe { let _ = K32GetProcessMemoryInfo(HANDLE(c.as_raw_handle()), &mut m, m.cb); }
    Ok((ms, m.PeakPagefileUsage >> 20, m.PeakWorkingSetSize >> 20, w, h, px))
}

pub fn run(exes: &[String], files: &[String]) {
    let max = (1920, 1080);
    for f in files {
        println!("== {f}");
        let mut first: Option<(i32, i32, Vec<u8>)> = None;
        for (k, exe) in exes.iter().enumerate() {
            for r in 0..3 {
                match decode(exe, f, max) {
                    Ok((ms, c, ws, w, h, px)) => {
                        let n = (w * h) as f64;
                        let mean: Vec<f64> = (0..3).map(|ch| px.chunks(4).map(|p| p[2 - ch] as f64).sum::<f64>() / n).collect();
                        let mut cmp = String::new();
                        if r == 0 {
                            if let Some((fw, fh, fp)) = &first {
                                if (*fw, *fh) == (w, h) {
                                    let d: Vec<i32> = fp.iter().zip(&px).enumerate().filter(|(i, _)| i % 4 != 3).map(|(_, (a, b))| (*a as i32 - *b as i32).abs()).collect();
                                    let mean_d = d.iter().map(|&v| v as f64).sum::<f64>() / d.len() as f64;
                                    let big = d.iter().filter(|&&v| v > 16).count() as f64 / d.len() as f64 * 100.0;
                                    cmp = format!(" | vs exe0: mean diff {mean_d:.2}, >16 off {big:.2}%, max {}", d.iter().max().unwrap());
                                } else { cmp = format!(" | vs exe0: size differs {fw}x{fh}"); }
                            } else { first = Some((w, h, px.clone())); }
                        }
                        let at = |x: i32, y: i32| { let i = ((y * w + x) * 4) as usize; format!("{},{},{}", px[i + 2], px[i + 1], px[i]) };
                        if r == 0 { cmp += &format!(" | px(10,10)={} px(center)={}", at(10, 10), at(w / 2, h / 2)); }
                        println!("  exe{k} #{r} {ms} ms, child peak commit {c} MB, peak WS {ws} MB, {w}x{h}, mean rgb {:.1} {:.1} {:.1}{cmp}", mean[0], mean[1], mean[2]);
                    }
                    Err(e) => println!("  exe{k} #{r} ERROR {e}"),
                }
            }
        }
    }
}
