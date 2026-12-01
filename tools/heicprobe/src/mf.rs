//! Decode HEVC pictures straight with the Media Foundation HEVC decoder, one picture at a time.
use std::mem::ManuallyDrop;
use windows::{core::{Interface, VARIANT}, Win32::Media::MediaFoundation::*};
use crate::heif::Tile;

pub fn decode(tiles: &[Tile], threads: Option<u32>, drain_each: bool) -> windows::core::Result<String> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };
        let mut acts: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), None, &mut acts, &mut n)?;
        if n == 0 { return Ok("no HEVC MFT".into()); }
        let act = (*acts).clone().unwrap();
        let mft: IMFTransform = act.ActivateObject()?;
        let mut note = String::new();
        if let Some(t) = threads {
            match mft.cast::<ICodecAPI>() {
                Ok(c) => { let r = c.SetValue(&CODECAPI_AVDecNumWorkerThreads, &VARIANT::from(t)); note += &format!(" threads={t}:{}", r.is_ok()); }
                Err(_) => note += " no ICodecAPI",
            }
        }
        if let Ok(c) = mft.cast::<ICodecAPI>() { let _ = c.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(1u32)); }
        let (w, h) = (tiles[0].w, tiles[0].h);
        let it = MFCreateMediaType()?;
        it.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        it.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_HEVC)?;
        it.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
        it.SetUINT32(&MF_MT_INTERLACE_MODE, 2)?;
        mft.SetInputType(0, &it, 0)?;
        let set_out = |mft: &IMFTransform| -> windows::core::Result<String> {
            let mut i = 0;
            loop {
                let t = mft.GetOutputAvailableType(0, i)?;
                let s = t.GetGUID(&MF_MT_SUBTYPE)?;
                if s == MFVideoFormat_NV12 || s == MFVideoFormat_P010 { mft.SetOutputType(0, &t, 0)?; return Ok(if s == MFVideoFormat_NV12 { "NV12".into() } else { "P010".into() }); }
                i += 1;
            }
        };
        note += &format!(" out={}", set_out(&mft)?);
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let frames = std::cell::Cell::new(0usize); let mut bytes_out = 0usize;
        let mut pull = |mft: &IMFTransform, note: &mut String| -> windows::core::Result<()> {
            loop {
                let info = mft.GetOutputStreamInfo(0)?;
                let own = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
                let sample = if own { None } else { let s = MFCreateSample()?; s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?; Some(s) };
                let mut buf = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(sample), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
                let mut st = 0;
                let r = mft.ProcessOutput(0, &mut buf, &mut st);
                let s = ManuallyDrop::into_inner(std::mem::replace(&mut buf[0].pSample, ManuallyDrop::new(None)));
                let _ = ManuallyDrop::into_inner(std::mem::replace(&mut buf[0].pEvents, ManuallyDrop::new(None)));
                match r {
                    Ok(()) => { frames.set(frames.get() + 1); if let Some(s) = s { bytes_out += s.GetTotalLength()? as usize; } }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => { *note += &format!(" change->{}", set_out(mft)?); }
                    Err(e) => return Err(e),
                }
            }
        };
        for (k, t) in tiles.iter().enumerate() {
            let b = MFCreateMemoryBuffer(t.annexb.len() as u32)?;
            let mut p = std::ptr::null_mut(); b.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(t.annexb.as_ptr(), p, t.annexb.len()); b.Unlock()?; b.SetCurrentLength(t.annexb.len() as u32)?;
            let s = MFCreateSample()?; s.AddBuffer(&b)?; s.SetSampleTime(k as i64 * 400_000)?; s.SetSampleDuration(400_000)?;
            loop {
                match mft.ProcessInput(0, &s, 0) {
                    Ok(()) => break,
                    Err(e) if e.code() == MF_E_NOTACCEPTING => pull(&mft, &mut note)?,
                    Err(e) if drain_each => return Err(windows::core::Error::new(e.code(), format!("tile {k} input: {}", e.message()))),
                    Err(e) => return Err(e),
                }
            }
            pull(&mft, &mut note).map_err(|e| windows::core::Error::new(e.code(), format!("tile {k} pull: {}", e.message())))?;
            if drain_each {
                mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).map_err(|e| windows::core::Error::new(e.code(), format!("tile {k} drain: {}", e.message())))?;
                let before = frames.get();
                pull(&mft, &mut note).map_err(|e| windows::core::Error::new(e.code(), format!("tile {k} pull after drain: {}", e.message())))?;
                if k < 3 { note += &format!(" t{k}:+{}", frames.get() - before); }
            }
        }
        mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        pull(&mft, &mut note)?;
        Ok(format!("mf tiles {} of {}x{}, frames out {}, {} MB out{note}", tiles.len(), w, h, frames.get(), bytes_out >> 20))
    }
}
