//! HEIC photos decoded with Windows' HEVC decoder called directly through Media Foundation,
//! instead of through WIC's HEIF codec. Run only in the photo decoder child (see
//! `photo_child`).
//!
//! WIC hands the decoder the whole photo and converts it to RGB at full size before scaling,
//! which costs ~430 MB for a 12 MP photo. Here `codec::heif` finds the coded pictures (one,
//! or a grid of tiles) and plans the decode; this file is only the Media Foundation side of
//! it ([`PictureDecoder`]): each picture is decoded on its own and its YUV planes handed back
//! as they come out, so only one picture's decoder state and the output rows being filled
//! are ever held. Anything this can't do (no HEVC decoder installed, a codec
//! error, 4:4:4) falls back to WIC, which also gives the "install the extensions" message.


use windows::{
    core::Interface,
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED},
    },
};

use super::mfplat;
use qlite::documents::{
    codec::{
        heif::{Heif, Layout, PictureDecoder},
        yuv::Planes,
    },
    image::{enlarge, fit_within, stand_in_size, Source},
    Bitmap, Color, Size,
};

/// Most memory the photo decoder process may commit (see `photo_child`); set with the other
/// picture caps in `picture_decoding`.
pub const DECODER_MEMORY_CAP: usize = qlite::documents::picture_decoding::PHOTO_DECODER_MEMORY;

/// Decoder threads for a photo that is one big picture. Windows' HEVC decoder reserves memory
/// for each thread, one per logical processor by default, so on a big shared host it would
/// reserve the most. Measured with 20 threads as the default: a 45 MP 10-bit picture went
/// from 2.23 GB to 1.43 GB with 2, a 12 MP one from 351 to 244 MB, at the same speed. A grid's
/// small tiles keep the default: they decode side by side, and are 50-110 MB already.
const SINGLE_PICTURE_THREADS: u32 = 2;

/// What a single picture's decode commits with [`SINGLE_PICTURE_THREADS`], measured: about
/// 10.5 decoded pictures' worth of NV12 or P010 on top of the process itself (a 45 MP 10-bit
/// picture: 1.43 GB, just under the cap).
fn planned_commit(heif: &Heif) -> usize {
    let Layout::Single(p) = &heif.layout else { return 0 };
    let bytes_per_sample = if heif.bit_depth > 8 { 2 } else { 1 };
    let picture = p.width as usize * p.height as usize * 3 / 2 * bytes_per_sample;
    48 * 1024 * 1024 + picture * 21 / 2
}

/// A photo's bytes: handed over (the Viewer piped them in), or the file mapped.
pub enum PhotoBytes<'a> {
    Borrowed(&'a [u8]),
    Mapped(memmap2::Mmap),
}

impl std::ops::Deref for PhotoBytes<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            PhotoBytes::Borrowed(b) => b,
            PhotoBytes::Mapped(m) => m,
        }
    }
}

/// A HEIC opened for decoding by [`HevcDecoder`]: the file's bytes and its parsed shape.
pub struct HeifPhoto<'a> {
    data: PhotoBytes<'a>,
    size: Size,
    /// Decoding it would need more memory than the decoder may use, worked out when it opened.
    too_big: bool,
}

impl<'a> HeifPhoto<'a> {
    /// `None` if this isn't a HEIC this path can decode (WIC gets it instead).
    pub fn open(data: PhotoBytes<'a>) -> Option<Self> {
        let heif = Heif::parse(&data)?;
        if heif.chroma_format > 1 || heif.bit_depth > 10 || !HevcDecoder::installed() {
            return None;
        }
        let (size, too_big) = (heif.size(), planned_commit(&heif) > DECODER_MEMORY_CAP);
        Some(HeifPhoto { data, size, too_big })
    }
}

impl Source for HeifPhoto<'_> {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, _bg: Color) -> Result<Bitmap, String> {
        if self.too_big {
            return self.thumbnail(max);
        }
        decode(&Heif::parse(&self.data).ok_or("Cannot read this photo")?, max)
    }
}

impl HeifPhoto<'_> {
    /// Whether decoding the photo would need more memory than the decoder may use.
    pub fn too_big(&self) -> bool {
        self.too_big
    }

    /// The photo's embedded thumbnail, enlarged to fill the box the photo would have been shown
    /// in, keeping the thumbnail's own shape.
    pub fn thumbnail(&self, max: Size) -> Result<Bitmap, String> {
        const NONE: &str = "This photo is too large to preview";
        let thumb = Heif::parse_thumbnail(&self.data).ok_or(NONE)?;
        if thumb.chroma_format > 1 || thumb.bit_depth > 10 || planned_commit(&thumb) > DECODER_MEMORY_CAP {
            return Err(NONE.into());
        }
        let small = decode(&thumb, max)?;
        let to = stand_in_size(Size { width: small.width, height: small.height }, fit_within(self.size, max));
        Ok(enlarge(small, to))
    }
}

fn decode(heif: &Heif, max: Size) -> Result<Bitmap, String> {
    let first = &heif.pictures()[0];
    let threads = matches!(heif.layout, Layout::Single(_)).then_some(SINGLE_PICTURE_THREADS);
    let mut decoder = HevcDecoder::new(first.width, first.height, heif.bit_depth > 8, threads).map_err(err)?;
    heif.decode(max, &mut decoder)
}

fn err(e: windows::core::Error) -> String {
    format!("Cannot decode this photo: {}", e.message())
}

/// The software HEVC decoder from the HEVC Video Extensions, as a Media Foundation transform.
struct HevcDecoder {
    mft: IMFTransform,
    /// P010 output wanted (a 10-bit picture), else NV12.
    wide: bool,
}

const INPUT: MFT_REGISTER_TYPE_INFO = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };

fn startup() -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        mfplat::startup(MF_VERSION, MFSTARTUP_LITE)
    }
}

/// The installed HEVC decoders, best first.
fn decoders() -> windows::core::Result<Vec<IMFActivate>> {
    startup()?;
    unsafe {
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        mfplat::tenum_ex(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&INPUT),
            None,
            &mut list,
            &mut n,
        )?;
        if list.is_null() {
            return Ok(vec![]);
        }
        // Take ownership of each entry, then free the array itself.
        let found = (0..n as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
        CoTaskMemFree(Some(list as *const _));
        Ok(found)
    }
}

impl HevcDecoder {
    fn installed() -> bool {
        decoders().is_ok_and(|d| !d.is_empty())
    }

    /// `threads`: how many decoding threads, if not the decoder's own choice.
    fn new(width: u32, height: u32, wide: bool, threads: Option<u32>) -> windows::core::Result<Self> {
        let act = decoders()?.into_iter().next().ok_or_else(|| windows::core::Error::from(MF_E_TOPO_CODEC_NOT_FOUND))?;
        unsafe {
            let mft: IMFTransform = act.ActivateObject()?;
            // The decoder has no ICodecAPI, but reads this from its attributes. Before the
            // input type is set: that is when it sizes its threads. If it is refused, the
            // decode still works, with the default.
            if let Some(n) = threads {
                let _ = mft.GetAttributes().and_then(|a| a.SetUINT32(&CODECAPI_AVDecNumWorkerThreads, n));
            }
            // No MF_LOW_LATENCY: it makes the decoder work one picture at a time, and a grid's
            // tiles decode about twice as fast as WIC when it can overlap them.
            let t = mfplat::create_media_type()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_HEVC)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, (width as u64) << 32 | height as u64)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &t, 0)?;
            let d = HevcDecoder { mft, wide };
            d.pick_output()?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(d)
        }
    }

    /// P010 for 10-bit pictures and NV12 for 8-bit, or the other one if that is all the decoder
    /// offers (the planes say which they are, so either decodes right).
    fn pick_output(&self) -> windows::core::Result<()> {
        let want = if self.wide { MFVideoFormat_P010 } else { MFVideoFormat_NV12 };
        let mut other = None;
        for i in 0.. {
            let t = match unsafe { self.mft.GetOutputAvailableType(0, i) } {
                Ok(t) => t,
                Err(e) if e.code() == MF_E_NO_MORE_TYPES => break,
                Err(e) => return Err(e),
            };
            let s = unsafe { t.GetGUID(&MF_MT_SUBTYPE) }?;
            if s == want {
                return unsafe { self.mft.SetOutputType(0, &t, 0) };
            }
            if other.is_none() && (s == MFVideoFormat_NV12 || s == MFVideoFormat_P010) {
                other = Some(t);
            }
        }
        match other {
            Some(t) => unsafe { self.mft.SetOutputType(0, &t, 0) },
            None => Err(MF_E_INVALIDMEDIATYPE.into()),
        }
    }

    /// The next decoded picture, or `None` when the decoder wants more input.
    fn next_output(&self) -> windows::core::Result<Option<IMFSample>> {
        use std::mem::ManuallyDrop;
        loop {
            unsafe {
                let info = self.mft.GetOutputStreamInfo(0)?;
                let provides = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
                let sample = if info.dwFlags & provides != 0 {
                    None
                } else {
                    let s = mfplat::create_sample()?;
                    s.AddBuffer(&mfplat::create_memory_buffer(info.cbSize)?)?;
                    Some(s)
                };
                let mut out =
                    [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(sample), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
                let mut status = 0;
                let r = self.mft.ProcessOutput(0, &mut out, &mut status);
                let sample = ManuallyDrop::into_inner(std::mem::replace(&mut out[0].pSample, ManuallyDrop::new(None)));
                drop(ManuallyDrop::into_inner(std::mem::replace(&mut out[0].pEvents, ManuallyDrop::new(None))));
                match r {
                    Ok(()) => return Ok(sample),
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.pick_output()?,
                    Err(e) => return Err(e),
                }
            }
        }
    }

    fn with_planes(&self, sample: &IMFSample, use_planes: &mut dyn FnMut(Planes)) -> windows::core::Result<()> {
        unsafe {
            let t = self.mft.GetOutputCurrentType(0)?;
            let wide = t.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12;
            let size = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as usize, (size & 0xFFFF_FFFF) as usize);
            let buf = sample.ConvertToContiguousBuffer()?;
            let planes = |base: *const u8, len: usize, pitch: usize| {
                let all = std::slice::from_raw_parts(base, len);
                let (y, uv) = all.split_at((pitch * h).min(len));
                Planes { y, y_stride: pitch, uv, uv_stride: pitch, width: w, height: h, wide }
            };
            if let Ok(b2) = buf.cast::<IMF2DBuffer2>() {
                let (mut scan0, mut pitch, mut start, mut len) = (std::ptr::null_mut(), 0i32, std::ptr::null_mut(), 0u32);
                b2.Lock2DSize(MF2DBuffer_LockFlags_Read, &mut scan0, &mut pitch, &mut start, &mut len)?;
                if pitch > 0 {
                    let len = (len as usize).saturating_sub(scan0.offset_from(start) as usize);
                    use_planes(planes(scan0, len, pitch as usize));
                }
                b2.Unlock2D()?;
                if pitch > 0 {
                    return Ok(());
                }
            }
            let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(w * if wide { 2 } else { 1 }, |s| s as i32 as usize);
            let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
            buf.Lock(&mut p, None, Some(&mut len))?;
            use_planes(planes(p, len as usize, stride));
            buf.Unlock()
        }
    }
}

impl PictureDecoder for HevcDecoder {
    fn decode_all(
        &mut self,
        streams: impl Iterator<Item = Option<Vec<u8>>>,
        use_planes: &mut impl FnMut(usize, Planes),
    ) -> Result<usize, String> {
        self.feed_and_drain(streams, use_planes).map_err(err)
    }
}

impl HevcDecoder {
    /// [`PictureDecoder::decode_all`]. Pictures go in one after another and the decoder is
    /// drained only at the end: it takes no more input after a drain.
    fn feed_and_drain(
        &mut self,
        streams: impl Iterator<Item = Option<Vec<u8>>>,
        use_planes: &mut impl FnMut(usize, Planes),
    ) -> windows::core::Result<usize> {
        let mut out = 0usize;
        let mut drain_to = |d: &Self, out: &mut usize| -> windows::core::Result<()> {
            while let Some(sample) = d.next_output()? {
                let n = *out;
                d.with_planes(&sample, &mut |p| use_planes(n, p))?;
                *out += 1;
            }
            Ok(())
        };
        for (k, stream) in streams.enumerate() {
            let stream = stream.ok_or_else(|| windows::core::Error::from(MF_E_INVALID_STREAM_DATA))?;
            unsafe {
                let buf = mfplat::create_memory_buffer(stream.len() as u32)?;
                let mut p = std::ptr::null_mut();
                buf.Lock(&mut p, None, None)?;
                std::ptr::copy_nonoverlapping(stream.as_ptr(), p, stream.len());
                buf.Unlock()?;
                buf.SetCurrentLength(stream.len() as u32)?;
                let sample = mfplat::create_sample()?;
                sample.AddBuffer(&buf)?;
                sample.SetSampleTime(k as i64 * 400_000)?;
                sample.SetSampleDuration(400_000)?;
                loop {
                    match self.mft.ProcessInput(0, &sample, 0) {
                        Ok(()) => break,
                        Err(e) if e.code() == MF_E_NOTACCEPTING => drain_to(self, &mut out)?,
                        Err(e) => return Err(e),
                    }
                }
            }
            drain_to(self, &mut out)?;
        }
        unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
        drain_to(self, &mut out)?;
        Ok(out)
    }

}

impl Drop for HevcDecoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}
