//! HEIC photos decoded with Windows' HEVC decoder called directly through Media Foundation,
//! instead of through WIC's HEIF codec. Run only in the photo decoder child (see
//! `photo_child`).
//!
//! WIC hands the decoder the whole photo and converts it to RGB at full size before scaling,
//! which costs ~430 MB for a 12 MP photo. Here `codec::heif` finds the coded pictures (one,
//! or a grid of tiles), each is decoded on its own, and its YUV rows are shrunk to the window
//! as they come out (`codec::yuv`), so only one picture's decoder state and the output rows
//! being filled are ever held. Anything this can't do (no HEVC decoder installed, a codec
//! error, 4:4:4) falls back to WIC, which also gives the "install the extensions" message.

use std::borrow::Cow;

use windows::{
    core::Interface,
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED},
    },
};

use qlite::documents::{
    codec::{
        heif::Heif,
        yuv::{Planes, Shrink},
    },
    image::{fit_within, Source},
    Bitmap, Color, Size,
};

/// Rows shrunk at a time when a single picture is the whole photo.
const STRIP: usize = 64;

/// A HEIC opened for decoding by [`HevcDecoder`]: the file's bytes and its parsed shape.
pub struct HeifPhoto<'a> {
    data: Cow<'a, [u8]>,
    size: Size,
}

impl<'a> HeifPhoto<'a> {
    /// `None` if this isn't a HEIC this path can decode (WIC gets it instead).
    pub fn open(data: Cow<'a, [u8]>) -> Option<Self> {
        let heif = Heif::parse(&data)?;
        if heif.chroma_format > 1 || heif.bit_depth > 10 || !HevcDecoder::installed() {
            return None;
        }
        let size = heif.size();
        Some(HeifPhoto { data, size })
    }
}

impl Source for HeifPhoto<'_> {
    fn size(&self) -> Size {
        self.size
    }

    fn decode(&mut self, max: Size, _bg: Color) -> Result<Bitmap, String> {
        let heif = Heif::parse(&self.data).ok_or("Cannot read this photo")?;
        let target = heif.orientation.displayed(fit_within(self.size, max));
        let mut shrink =
            Shrink::new((heif.width, heif.height), (target.width as u32, target.height as u32), heif.bit_depth, heif.color);
        let pictures = heif.pictures();
        let cols = heif.columns() as usize;
        let single = pictures.len() == 1;
        // A grid's tiles wholly outside the image are not decoded.
        let wanted: Vec<usize> = (0..pictures.len())
            .filter(|&i| {
                let p = &pictures[i];
                (i % cols) * (p.width as usize) < heif.width as usize && (i / cols) * (p.height as usize) < heif.height as usize
            })
            .collect();
        let mut decoder = HevcDecoder::new(pictures[0].width, pictures[0].height).map_err(err)?;
        let streams = wanted.iter().map(|&i| heif.annex_b(&pictures[i]));
        let mut place = |n: usize, planes: Planes| {
            let i = wanted[n];
            let pic = &pictures[i];
            let (x0, y0) = ((i % cols) * pic.width as usize, (i / cols) * pic.height as usize);
            let planes = Planes { width: pic.width as usize, height: (pic.height as usize).min(planes.height), ..planes };
            if single {
                for y in (0..planes.height).step_by(STRIP) {
                    shrink.add(0, y, &planes.rows(y, STRIP));
                    shrink.done_above(y + STRIP);
                }
            } else {
                shrink.add(x0, y0, &planes);
                // The last tile of a row of tiles: the rows it covers are complete.
                if i % cols == cols - 1 || n + 1 == wanted.len() || wanted[n + 1] / cols != i / cols {
                    shrink.done_above(y0 + pic.height as usize);
                }
            }
        };
        let decoded = decoder.decode_all(streams, &mut place).map_err(err)?;
        if decoded != wanted.len() {
            return Err(format!("The HEVC decoder gave {decoded} of {} pictures", wanted.len()));
        }
        let flat = shrink.finish();
        Ok(if heif.orientation == qlite::documents::image::Orientation::UPRIGHT { flat } else { heif.orientation.apply(&flat) })
    }
}

fn err(e: windows::core::Error) -> String {
    format!("Cannot decode this photo: {}", e.message())
}

/// The software HEVC decoder from the HEVC Video Extensions, as a Media Foundation transform.
struct HevcDecoder {
    mft: IMFTransform,
}

const INPUT: MFT_REGISTER_TYPE_INFO = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };

fn startup() -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE)
    }
}

/// The installed HEVC decoders, best first.
fn decoders() -> windows::core::Result<Vec<IMFActivate>> {
    startup()?;
    unsafe {
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        MFTEnumEx(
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

    fn new(width: u32, height: u32) -> windows::core::Result<Self> {
        let act = decoders()?.into_iter().next().ok_or_else(|| windows::core::Error::from(MF_E_TOPO_CODEC_NOT_FOUND))?;
        unsafe {
            let mft: IMFTransform = act.ActivateObject()?;
            // No MF_LOW_LATENCY: it makes the decoder work one picture at a time, and a grid's
            // tiles decode about twice as fast as WIC when it can overlap them.
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_HEVC)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, (width as u64) << 32 | height as u64)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &t, 0)?;
            let d = HevcDecoder { mft };
            d.pick_output()?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(d)
        }
    }

    /// NV12 for 8-bit pictures, P010 for 10-bit.
    fn pick_output(&self) -> windows::core::Result<()> {
        for i in 0.. {
            let t = unsafe { self.mft.GetOutputAvailableType(0, i) }?;
            let s = unsafe { t.GetGUID(&MF_MT_SUBTYPE) }?;
            if s == MFVideoFormat_NV12 || s == MFVideoFormat_P010 {
                return unsafe { self.mft.SetOutputType(0, &t, 0) };
            }
        }
        unreachable!()
    }

    /// Decodes coded pictures (Annex-B, each one an intra picture) in order and passes each
    /// one's planes, with its position in `streams`, to `use_planes` as it comes out. Pictures
    /// go in one after another and the decoder is drained only at the end: it takes no more
    /// input after a drain. Returns how many came out. A `None` stream (bytes missing) fails.
    fn decode_all(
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
                let buf = MFCreateMemoryBuffer(stream.len() as u32)?;
                let mut p = std::ptr::null_mut();
                buf.Lock(&mut p, None, None)?;
                std::ptr::copy_nonoverlapping(stream.as_ptr(), p, stream.len());
                buf.Unlock()?;
                buf.SetCurrentLength(stream.len() as u32)?;
                let sample = MFCreateSample()?;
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
                    let s = MFCreateSample()?;
                    s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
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

impl Drop for HevcDecoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}
