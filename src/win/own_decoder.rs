//! qlite's own AV1 and VP9 decoders, for a Windows that has none (LTSC, or the Store
//! extensions removed): a Media Foundation transform over dav1d and libvpx, which are linked
//! into the exe (`tools/video-decoders`; the `own-decoders` feature). The player puts it in
//! the session itself, only for a file Windows can't decode, so the code is never read into
//! memory for any other file.

use std::{ffi::c_void, mem::ManuallyDrop, sync::Mutex};

use super::mfplat;
use windows::{
    core::{implement, Result, GUID},
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY},
        Media::MediaFoundation::*,
    },
};

/// Decoding threads at most: 4K at 60 frames a second needs more than two on an older
/// processor. Four take no more memory or processor time in all than two.
const THREADS: usize = 4;

// tools/video-decoders/qlite_video.c, which says what each does.
#[link(name = "qlite_video", kind = "static")]
extern "C" {
    fn qv_open(av1: i32, threads: i32) -> *mut c_void;
    fn qv_send(q: *mut c_void, data: *const u8, len: usize, pts: i64) -> i32;
    fn qv_next(q: *mut c_void, w: *mut i32, h: *mut i32, pts: *mut i64) -> i32;
    fn qv_copy(q: *mut c_void, out: *mut u8, w: i32, h: i32);
    fn qv_drain(q: *mut c_void);
    fn qv_flush(q: *mut c_void);
    fn qv_close(q: *mut c_void);
}

/// A decoder of qlite's own for this video, if it is one it knows.
/// `output`: the NV12 type the player asks of its grabber.
pub fn for_video(native: &IMFMediaType, output: &IMFMediaType) -> Option<IMFTransform> {
    let subtype = unsafe { native.GetGUID(&MF_MT_SUBTYPE) }.ok()?;
    let av1 = subtype == MFVideoFormat_AV1;
    if !av1 && subtype != MFVideoFormat_VP90 {
        return None;
    }
    let size = unsafe { native.GetUINT64(&MF_MT_FRAME_SIZE) }.ok()?;
    // NV12 has whole pairs of pixels and rows.
    let (w, h) = (((size >> 32) as u32).checked_add(1)? & !1, (size as u32).checked_add(1)? & !1);
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(THREADS);
    let ctx = unsafe { qv_open(av1 as i32, threads as i32) };
    if ctx.is_null() {
        return None;
    }
    super::trace(&format!("own {} decoder, {threads} threads", if av1 { "AV1" } else { "VP9" }));
    let state = State { ctx, input: None, output: None, duration: 0 };
    Some(Decoder { subtype, size: (w, h), offer: output.clone(), state: Mutex::new(state) }.into())
}

struct State {
    ctx: *mut c_void,
    input: Option<IMFMediaType>,
    output: Option<IMFMediaType>,
    /// How long the last packet's frame lasts.
    duration: i64,
}

/// One stream, one packet in, at most one frame out. Media Foundation calls it from its own
/// threads, one at a time; the lock makes sure.
#[implement(IMFTransform)]
struct Decoder {
    subtype: GUID,
    size: (u32, u32),
    offer: IMFMediaType,
    state: Mutex<State>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        unsafe { qv_close(state.ctx) };
    }
}

impl Decoder {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bytes(&self) -> u32 {
        self.size.0 * self.size.1 / 2 * 3
    }
}

fn only_stream(id: u32) -> Result<()> {
    if id == 0 { Ok(()) } else { Err(MF_E_INVALIDSTREAMNUMBER.into()) }
}

fn is(t: &IMFMediaType, subtype: &GUID) -> bool {
    unsafe { t.GetGUID(&MF_MT_MAJOR_TYPE).ok() == Some(MFMediaType_Video) && t.GetGUID(&MF_MT_SUBTYPE).ok().as_ref() == Some(subtype) }
}

#[allow(non_snake_case)]
impl IMFTransform_Impl for Decoder_Impl {
    fn GetStreamLimits(&self, in_min: *mut u32, in_max: *mut u32, out_min: *mut u32, out_max: *mut u32) -> Result<()> {
        for p in [in_min, in_max, out_min, out_max] {
            if !p.is_null() {
                unsafe { *p = 1 };
            }
        }
        Ok(())
    }
    fn GetStreamCount(&self, inputs: *mut u32, outputs: *mut u32) -> Result<()> {
        self.GetStreamLimits(inputs, std::ptr::null_mut(), outputs, std::ptr::null_mut())
    }
    fn GetStreamIDs(&self, _: u32, _: *mut u32, _: u32, _: *mut u32) -> Result<()> {
        // Said by a transform whose streams are numbered from 0.
        Err(E_NOTIMPL.into())
    }
    fn GetInputStreamInfo(&self, id: u32, info: *mut MFT_INPUT_STREAM_INFO) -> Result<()> {
        only_stream(id)?;
        if info.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let flags = MFT_INPUT_STREAM_WHOLE_SAMPLES.0 | MFT_INPUT_STREAM_SINGLE_SAMPLE_PER_BUFFER.0;
        unsafe { *info = MFT_INPUT_STREAM_INFO { dwFlags: flags as u32, ..Default::default() } };
        Ok(())
    }
    fn GetOutputStreamInfo(&self, id: u32) -> Result<MFT_OUTPUT_STREAM_INFO> {
        only_stream(id)?;
        let flags = MFT_OUTPUT_STREAM_WHOLE_SAMPLES.0 | MFT_OUTPUT_STREAM_SINGLE_SAMPLE_PER_BUFFER.0 | MFT_OUTPUT_STREAM_FIXED_SAMPLE_SIZE.0;
        Ok(MFT_OUTPUT_STREAM_INFO { dwFlags: flags as u32, cbSize: self.bytes(), cbAlignment: 0 })
    }
    fn GetAttributes(&self) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn GetInputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn GetOutputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        Err(E_NOTIMPL.into())
    }
    fn DeleteInputStream(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn AddInputStreams(&self, _: u32, _: *const u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetInputAvailableType(&self, id: u32, index: u32) -> Result<IMFMediaType> {
        only_stream(id)?;
        if index > 0 {
            return Err(MF_E_NO_MORE_TYPES.into());
        }
        unsafe {
            let t = mfplat::create_media_type()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &self.subtype)?;
            Ok(t)
        }
    }
    fn GetOutputAvailableType(&self, id: u32, index: u32) -> Result<IMFMediaType> {
        only_stream(id)?;
        if self.state().input.is_none() {
            return Err(MF_E_TRANSFORM_TYPE_NOT_SET.into());
        }
        if index > 0 {
            return Err(MF_E_NO_MORE_TYPES.into());
        }
        unsafe {
            let t = mfplat::create_media_type()?;
            self.offer.CopyAllItems(&t)?;
            Ok(t)
        }
    }
    fn SetInputType(&self, id: u32, t: Option<&IMFMediaType>, flags: u32) -> Result<()> {
        only_stream(id)?;
        if t.is_some_and(|t| !is(t, &self.subtype)) {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        if flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 == 0 {
            self.state().input = t.cloned();
        }
        Ok(())
    }
    fn SetOutputType(&self, id: u32, t: Option<&IMFMediaType>, flags: u32) -> Result<()> {
        only_stream(id)?;
        let mut state = self.state();
        if let Some(t) = t {
            if state.input.is_none() {
                return Err(MF_E_TRANSFORM_TYPE_NOT_SET.into());
            }
            let size = unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
            let even = (((size >> 32) as u32 + 1) & !1, (size as u32 + 1) & !1);
            if !is(t, &MFVideoFormat_NV12) || even != self.size {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
        }
        if flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 == 0 {
            state.output = t.cloned();
        }
        Ok(())
    }
    fn GetInputCurrentType(&self, id: u32) -> Result<IMFMediaType> {
        only_stream(id)?;
        self.state().input.clone().ok_or_else(|| MF_E_TRANSFORM_TYPE_NOT_SET.into())
    }
    fn GetOutputCurrentType(&self, id: u32) -> Result<IMFMediaType> {
        only_stream(id)?;
        self.state().output.clone().ok_or_else(|| MF_E_TRANSFORM_TYPE_NOT_SET.into())
    }
    fn GetInputStatus(&self, id: u32) -> Result<u32> {
        only_stream(id)?;
        Ok(MFT_INPUT_STATUS_ACCEPT_DATA.0 as u32)
    }
    fn GetOutputStatus(&self) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn SetOutputBounds(&self, _: i64, _: i64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ProcessEvent(&self, _: u32, _: Option<&IMFMediaEvent>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ProcessMessage(&self, message: MFT_MESSAGE_TYPE, _: usize) -> Result<()> {
        let state = self.state();
        match message {
            MFT_MESSAGE_COMMAND_FLUSH => unsafe { qv_flush(state.ctx) },
            MFT_MESSAGE_COMMAND_DRAIN => unsafe { qv_drain(state.ctx) },
            _ => {}
        }
        Ok(())
    }
    fn ProcessInput(&self, id: u32, sample: Option<&IMFSample>, _: u32) -> Result<()> {
        only_stream(id)?;
        let sample = sample.ok_or(E_INVALIDARG)?;
        let mut state = self.state();
        if state.output.is_none() {
            return Err(MF_E_TRANSFORM_TYPE_NOT_SET.into());
        }
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            // SAFETY: the buffer holds `len` bytes while it is locked; the library copies or
            // reads them before it returns.
            let took = qv_send(state.ctx, data, len as usize, sample.GetSampleTime().unwrap_or(0));
            let _ = buffer.Unlock();
            state.duration = sample.GetSampleDuration().unwrap_or(0);
            match took {
                0 => Ok(()),
                1 => Err(MF_E_NOTACCEPTING.into()),
                _ => Err(E_OUTOFMEMORY.into()),
            }
        }
    }
    fn ProcessOutput(&self, _: u32, count: u32, out: *mut MFT_OUTPUT_DATA_BUFFER, status: *mut u32) -> Result<()> {
        if count != 1 || out.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let state = self.state();
        if state.output.is_none() {
            return Err(MF_E_TRANSFORM_TYPE_NOT_SET.into());
        }
        unsafe {
            if !status.is_null() {
                *status = 0;
            }
            let (mut w, mut h, mut time) = (0, 0, 0i64);
            if qv_next(state.ctx, &mut w, &mut h, &mut time) != 1 {
                return Err(MF_E_TRANSFORM_NEED_MORE_INPUT.into());
            }
            let sample: &ManuallyDrop<Option<IMFSample>> = &(*out).pSample;
            let sample = (**sample).as_ref().ok_or(E_INVALIDARG)?;
            let buffer = sample.GetBufferByIndex(0)?;
            let (mut data, mut room) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, Some(&mut room), None)?;
            let fits = room >= self.bytes();
            if fits {
                // SAFETY: `size` in NV12 is `bytes()` long, which the buffer has room for.
                qv_copy(state.ctx, data, self.size.0 as i32, self.size.1 as i32);
            }
            buffer.Unlock()?;
            if !fits {
                return Err(E_FAIL.into());
            }
            buffer.SetCurrentLength(self.bytes())?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(state.duration)?;
            (*out).dwStatus = 0;
        }
        Ok(())
    }
}

/// Decodes real clips (`cargo test --bin qlite --features own-decoders` on Windows).
#[cfg(test)]
#[path = "../../tests/win/own_decoder_checks.rs"]
mod checks;
