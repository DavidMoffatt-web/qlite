//! Checks of `src/win/own_decoder.rs` against FFmpeg's frames. Needs QLITE_CLIPS naming a
//! folder of `<name>.ivf` with `<name>.nv12` (FFmpeg's own decode of it, raw, an odd size
//! padded with black); passes without them.

use super::*;

/// The packets of an IVF file, and its codec and size.
fn ivf(b: &[u8]) -> (GUID, u32, u32, Vec<&[u8]>) {
    let u16at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u32;
    let subtype = if &b[8..12] == b"AV01" { MFVideoFormat_AV1 } else { MFVideoFormat_VP90 };
    let (mut at, mut packets) = (32, vec![]);
    while at + 12 <= b.len() {
        let n = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        packets.push(&b[at + 12..at + 12 + n]);
        at += 12 + n;
    }
    (subtype, u16at(12), u16at(14), packets)
}

unsafe fn video_type(subtype: &GUID, w: u32, h: u32) -> IMFMediaType {
    let t = mfplat::create_media_type().unwrap();
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
    t.SetGUID(&MF_MT_SUBTYPE, subtype).unwrap();
    t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64).unwrap();
    t
}

/// Takes the waiting frames; true once the decoder wants more input.
unsafe fn take(d: &IMFTransform, frames: &mut Vec<(i64, Vec<u8>)>) {
    loop {
        let size = d.GetOutputStreamInfo(0).unwrap().cbSize;
        let sample = mfplat::create_sample().unwrap();
        sample.AddBuffer(&mfplat::create_memory_buffer(size).unwrap()).unwrap();
        let mut out = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(sample.clone())), ..Default::default() }];
        let mut status = 0;
        let r = d.ProcessOutput(0, &mut out, &mut status);
        ManuallyDrop::drop(&mut out[0].pSample);
        match r {
            Ok(()) => {
                let b = sample.GetBufferByIndex(0).unwrap();
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n)).unwrap();
                frames.push((sample.GetSampleTime().unwrap(), std::slice::from_raw_parts(p, n as usize).to_vec()));
                b.Unlock().unwrap();
            }
            Err(e) => {
                assert_eq!(e.code(), MF_E_TRANSFORM_NEED_MORE_INPUT);
                return;
            }
        }
    }
}

unsafe fn send(d: &IMFTransform, packet: &[u8], time: i64) {
    let sample = mfplat::create_sample().unwrap();
    let b = mfplat::create_memory_buffer(packet.len() as u32).unwrap();
    let mut p = std::ptr::null_mut();
    b.Lock(&mut p, None, None).unwrap();
    std::ptr::copy_nonoverlapping(packet.as_ptr(), p, packet.len());
    b.Unlock().unwrap();
    b.SetCurrentLength(packet.len() as u32).unwrap();
    sample.AddBuffer(&b).unwrap();
    sample.SetSampleTime(time).unwrap();
    d.ProcessInput(0, &sample, 0).unwrap();
}

#[test]
fn frames_are_the_ones_ffmpeg_decodes() {
    let Some(dir) = std::env::var_os("QLITE_CLIPS") else { return };
    let mut clips = 0;
    for f in std::fs::read_dir(dir).unwrap().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "ivf")) {
        let file = std::fs::read(&f).unwrap();
        let want = std::fs::read(f.with_extension("nv12")).unwrap();
        let (subtype, w, h, packets) = ivf(&file);
        unsafe {
            mfplat::startup(MF_VERSION, MFSTARTUP_LITE).unwrap();
            let native = video_type(&subtype, w, h);
            let output = video_type(&MFVideoFormat_NV12, w, h);
            let d = for_video(&native, &output).expect("qlite-video.dll beside the test exe");
            assert!(d.SetOutputType(0, &output, 0).is_err(), "input first");
            d.SetInputType(0, &native, 0).unwrap();
            d.SetOutputType(0, &d.GetOutputAvailableType(0, 0).unwrap(), 0).unwrap();
            let start = std::time::Instant::now();
            let mut got = vec![];
            for (i, p) in packets.iter().enumerate() {
                send(&d, p, i as i64);
                take(&d, &mut got);
            }
            d.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).unwrap();
            take(&d, &mut got);
            println!("{}: {} frames in {:?}", f.display(), got.len(), start.elapsed());
            let size = (((w + 1) & !1) * ((h + 1) & !1) * 3 / 2) as usize;
            assert_eq!(got.len(), want.len() / size, "every frame, once");
            // 10-bit clips are rounded differently.
            let slack = if f.to_string_lossy().contains("10bit") { 1 } else { 0 };
            for (i, ((time, a), b)) in got.iter().zip(want.chunks(size)).enumerate() {
                assert_eq!(*time, i as i64, "in order");
                let same = a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= slack);
                assert!(same, "frame {i} of {}", f.display());
            }
            // A jump back to the start gives the same first frame again.
            d.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0).unwrap();
            let mut again = vec![];
            for (i, p) in packets.iter().take(8).enumerate() {
                send(&d, p, 1000 + i as i64);
                take(&d, &mut again);
            }
            assert!(again[0].0 == 1000 && again[0].1 == got[0].1, "after a jump");
            // Damaged packets are refused or skipped, not fatal.
            let mut bad = packets[1].to_vec();
            bad.iter_mut().skip(3).step_by(7).for_each(|b| *b ^= 0x5a);
            send(&d, &bad, 2000);
            take(&d, &mut again);
        }
        clips += 1;
    }
    assert!(clips > 0, "no clips");
}
