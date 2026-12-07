use crate::playback::Clock;
use eframe::egui;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub position: f64,
    pub duration: f64,
}

pub struct PreviewFrame {
    pub image: egui::ColorImage,
    pub position: f64,
    pub duration: f64,
}

enum Request {
    Still(f64),
    Follow { duration: f64 },
}

pub struct Preview {
    request: Sender<(u64, Request)>,
    generation: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<(u64, Result<PreviewFrame, String>)>>>,
}

impl Preview {
    pub fn open(path: &Path, clock: Clock, repaint: impl Fn() + Send + 'static) -> Self {
        let path = path.to_path_buf();
        let (request, work) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let out = Arc::clone(&latest);
        let generation = Arc::new(AtomicU64::new(0));
        let requested = Arc::clone(&generation);
        std::thread::spawn(move || {
            let publish = |id, result| {
                let previous = out.lock().unwrap().replace((id, result));
                if previous.is_none() {
                    repaint();
                }
            };
            let mut reader = match Decoder::open_preview(&path) {
                Ok(reader) => reader,
                Err(error) => {
                    publish(u64::MAX, Err(format!("{error:#}")));
                    return;
                }
            };
            let mut current = 0;
            let mut follow = None;
            let mut frame_time: Option<(f64, f64)> = None;
            let mut wake_at = Instant::now();
            loop {
                let request = if follow.is_some() {
                    let delay = wake_at.saturating_duration_since(Instant::now());
                    match work.recv_timeout(delay) {
                        Ok(request) => Some(request),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match work.recv() {
                        Ok(request) => Some(request),
                        Err(_) => break,
                    }
                };

                let request = if let Some((mut id, mut request)) = request {
                    while let Ok(newest) = work.try_recv() {
                        (id, request) = newest;
                    }
                    current = id;
                    Some(request)
                } else {
                    None
                };
                if let Some(Request::Follow { duration }) = request {
                    follow = Some(duration);
                }

                let time = if let Some(Request::Still(time)) = request {
                    follow = None;
                    time
                } else {
                    let Some(duration) = follow else {
                        continue;
                    };
                    let state = clock.state();
                    if !state.playing || !state.ready {
                        wake_at = Instant::now() + Duration::from_millis(25);
                        continue;
                    }
                    let position = state.position.min((duration - 0.035).max(0.0));
                    let speed = f64::from(state.speed.max(0.1));
                    if let Some((last, next)) = frame_time {
                        let time_until_next = next - position;
                        if time_until_next >= 0.006 && position + 0.07 >= last {
                            wake_at = Instant::now()
                                + Duration::from_secs_f64(
                                    ((time_until_next - 0.004) / speed).clamp(0.002, 0.045),
                                );
                            continue;
                        }
                    }
                    position
                };

                match reader.frame_until(time, || requested.load(Ordering::Acquire) != current) {
                    Ok(Some(frame)) => {
                        frame_time = Some((frame.position, frame.position + frame.duration));
                        publish(
                            current,
                            Ok(PreviewFrame {
                                position: frame.position,
                                duration: frame.duration,
                                image: egui::ColorImage::from_rgba_premultiplied(
                                    [frame.width, frame.height],
                                    &frame.rgba,
                                ),
                            }),
                        );
                        wake_at = Instant::now();
                    }
                    Ok(None) => wake_at = Instant::now() + Duration::from_millis(32),
                    Err(error) => {
                        publish(u64::MAX, Err(format!("{error:#}")));
                        break;
                    }
                }
            }
        });
        Self {
            request,
            latest,
            generation,
        }
    }

    pub fn frame_at(&self, seconds: f64) -> bool {
        let id = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.request.send((id, Request::Still(seconds))).is_ok()
    }

    pub fn follow(&self, duration: f64) -> bool {
        self.request
            .send((
                self.generation.load(Ordering::Acquire),
                Request::Follow { duration },
            ))
            .is_ok()
    }

    pub fn take_frame(&self) -> Option<Result<PreviewFrame, String>> {
        self.latest.lock().unwrap().take().and_then(|(id, frame)| {
            (id == u64::MAX || id == self.generation.load(Ordering::Acquire)).then_some(frame)
        })
    }
}

pub fn looks_like_video(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["mp4", "mov", "m4v"]
                .iter()
                .any(|video| ext.eq_ignore_ascii_case(video))
        })
}

pub fn extract_frames(path: &Path, times: &[f64]) -> anyhow::Result<Vec<Frame>> {
    use anyhow::Context;
    let mut reader = Decoder::open(path)?;
    times
        .iter()
        .map(|time| {
            reader
                .frame(*time)?
                .with_context(|| format!("Кадр на {:.2} с недоступен", time))
        })
        .collect()
}

pub fn verify(path: &Path, output: &Path) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    let mut decoder = Decoder::open(path)?;
    let first = decoder.frame(0.0)?.context("No first frame")?;
    let target = decoder.frame(2.46)?.context("No frame after seeking")?;
    let back = decoder
        .frame(0.18)?
        .context("No frame after backward seek")?;
    ensure!(
        first.rgba != target.rgba,
        "Playback returned the same frame"
    );
    ensure!(
        target.position >= 2.44 && target.position < 2.61,
        "Seek returned the wrong timestamp"
    );
    ensure!(
        back.position >= 0.16 && back.position < 0.36,
        "Back seek returned the wrong timestamp"
    );
    std::fs::create_dir_all(output)?;
    for (name, image) in [("first", first), ("seek", target), ("back", back)] {
        image::save_buffer(
            output.join(format!("{name}.png")),
            &image.rgba,
            image.width as u32,
            image.height as u32,
            image::ColorType::Rgba8,
        )?;
    }
    Ok(())
}

#[cfg(windows)]
mod windows_decode {
    use super::*;
    use anyhow::{Context, ensure};
    use std::{ptr, slice};
    use windows::Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    };
    use windows::core::{GUID, HSTRING, Interface, PROPVARIANT};

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    const TICKS: f64 = 10_000_000.0;

    struct Runtime;
    impl Runtime {
        fn new() -> anyhow::Result<Self> {
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                    CoUninitialize();
                    return Err(error.into());
                }
            }
            Ok(Self)
        }
    }
    impl Drop for Runtime {
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
                CoUninitialize();
            }
        }
    }

    #[derive(Clone, Copy)]
    struct YuvMatrix {
        offset: i32,
        luma: i32,
        red_v: i32,
        green_u: i32,
        green_v: i32,
        blue_u: i32,
    }

    impl YuvMatrix {
        fn for_format(hd: bool, full: bool) -> Self {
            let (offset, luma, red_v, green_u, green_v, blue_u) = match (hd, full) {
                (true, false) => (16, 298, 459, 55, 136, 541),
                (false, false) => (16, 298, 409, 100, 208, 516),
                (true, true) => (0, 256, 403, 48, 120, 475),
                (false, true) => (0, 256, 359, 88, 183, 454),
            };
            Self {
                offset,
                luma,
                red_v,
                green_u,
                green_v,
                blue_u,
            }
        }

        fn pixel(self, y: u8, u: u8, v: u8) -> [u8; 4] {
            let y = (i32::from(y) - self.offset) * self.luma + 128;
            let u = i32::from(u) - 128;
            let v = i32::from(v) - 128;
            let channel = |value: i32| (value >> 8).clamp(0, 255) as u8;
            [
                channel(y + self.red_v * v),
                channel(y - self.green_u * u - self.green_v * v),
                channel(y + self.blue_u * u),
                255,
            ]
        }
    }

    pub struct Decoder {
        reader: IMFSourceReader,
        width: usize,
        height: usize,
        stride: i32,
        nv12: Option<YuvMatrix>,
        frame_duration: f64,
        last: Option<i64>,
        _runtime: Runtime,
    }

    impl Decoder {
        pub fn open(path: &Path) -> anyhow::Result<Self> {
            Self::with_format(path, false)
        }

        pub fn open_preview(path: &Path) -> anyhow::Result<Self> {
            Self::with_format(path, true)
        }

        fn with_format(path: &Path, preview: bool) -> anyhow::Result<Self> {
            ensure!(path.is_file(), "Исходное видео недоступно.");
            let runtime = Runtime::new()?;
            unsafe {
                let mut attributes = None;
                MFCreateAttributes(&mut attributes, 1)?;
                let attributes =
                    attributes.context("Не удалось создать Media Foundation Source Reader")?;
                attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
                let url = HSTRING::from(path.to_string_lossy().as_ref());
                let reader = MFCreateSourceReaderFromURL(&url, &attributes)?;
                let native = reader
                    .GetNativeMediaType(VIDEO, 0)
                    .context("В файле нет поддерживаемой видеодорожки.")?;
                let frame_duration = native
                    .GetUINT64(&MF_MT_FRAME_RATE)
                    .ok()
                    .and_then(|rate| {
                        let numerator = (rate >> 32) as u32;
                        let denominator = rate as u32;
                        (numerator > 0 && denominator > 0).then(|| {
                            (f64::from(denominator) / f64::from(numerator)).clamp(0.008, 1.0)
                        })
                    })
                    .unwrap_or(1.0 / 30.0);
                reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                reader.SetStreamSelection(VIDEO, true)?;
                let output = MFCreateMediaType()?;
                output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                let size = native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or_default();
                let matrix = native.GetUINT32(&MF_MT_YUV_MATRIX).unwrap_or(0);
                let full = native.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).unwrap_or(0)
                    == MFNominalRange_0_255.0 as u32;
                // Keep intermediate seek samples in the decoder's YUV format.
                // Convert only the frame that will actually be displayed.
                let nv12 = if preview
                    && size != 0
                    && (size as u32) % 2 == 0
                    && (size >> 32) % 2 == 0
                    && matrix <= 2
                {
                    output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
                    reader
                        .SetCurrentMediaType(VIDEO, None, &output)
                        .ok()
                        .map(|_| {
                            YuvMatrix::for_format(
                                matrix == 1 || matrix == 0 && (size as u32) >= 720,
                                full,
                            )
                        })
                } else {
                    None
                };
                if nv12.is_none() {
                    output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                    reader.SetCurrentMediaType(VIDEO, None, &output)?;
                }
                let (width, height, stride) = Self::format(&reader)?;
                Ok(Self {
                    reader,
                    width,
                    height,
                    stride,
                    nv12,
                    frame_duration,
                    last: None,
                    _runtime: runtime,
                })
            }
        }

        fn format(reader: &IMFSourceReader) -> anyhow::Result<(usize, usize, i32)> {
            unsafe {
                let format = reader.GetCurrentMediaType(VIDEO)?;
                let size = format.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let width = (size >> 32) as usize;
                let height = (size & 0xFFFF_FFFF) as usize;
                ensure!(
                    width > 0 && height > 0 && width <= 8192 && height <= 8192,
                    "Неподдерживаемый размер видео."
                );
                let stride = format
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .map_or((width * 4) as i32, |value| value as i32);
                Ok((width, height, stride))
            }
        }

        pub fn frame(&mut self, time: f64) -> anyhow::Result<Option<Frame>> {
            self.frame_until(time, || false)
        }

        pub fn frame_until(
            &mut self,
            time: f64,
            cancelled: impl Fn() -> bool,
        ) -> anyhow::Result<Option<Frame>> {
            let wanted = (time.max(0.0) * TICKS) as i64;
            unsafe {
                if (wanted > 0 && self.last.is_none())
                    || self.last.is_some_and(|last| {
                        wanted < last.saturating_sub((self.frame_duration * TICKS * 0.55) as i64)
                            || wanted > last + 12_000_000
                    })
                {
                    self.reader
                        .SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(wanted))?;
                    self.last = None;
                }
                for _ in 0..3600 {
                    if cancelled() {
                        return Ok(None);
                    }
                    let (mut flags, mut timestamp, mut sample) = (0, 0, None);
                    self.reader.ReadSample(
                        VIDEO,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut timestamp),
                        Some(&mut sample),
                    )?;
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        return Ok(None);
                    }
                    if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                        (self.width, self.height, self.stride) = Self::format(&self.reader)?;
                    }
                    let Some(sample) = sample else {
                        continue;
                    };
                    self.last = Some(timestamp);
                    if timestamp.saturating_add((self.frame_duration * TICKS * 0.5) as i64)
                        >= wanted
                    {
                        return Ok(Some(self.copy(&sample, timestamp)?));
                    }
                }
                anyhow::bail!("Не удалось перейти к выбранному кадру.")
            }
        }

        unsafe fn copy(&self, sample: &IMFSample, timestamp: i64) -> anyhow::Result<Frame> {
            let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
            let mut top = ptr::null_mut();
            let (width, height) = {
                let scale = (self.width as f64 / 960.0)
                    .max(self.height as f64 / 720.0)
                    .max(1.0);
                (
                    (self.width as f64 / scale).round() as usize,
                    (self.height as f64 / scale).round() as usize,
                )
            };
            if let Some(matrix) = self.nv12 {
                let pixels = self.width * self.height;
                ensure!(
                    self.width % 2 == 0 && self.height % 2 == 0,
                    "Некорректный размер NV12."
                );
                let length = pixels + pixels / 2;
                let mut packed = vec![0u8; length];
                if let Ok(two_d) = buffer.cast::<IMF2DBuffer>() {
                    unsafe {
                        two_d.ContiguousCopyTo(&mut packed)?;
                    }
                } else {
                    let mut len = 0;
                    unsafe {
                        buffer.Lock(&mut top, None, Some(&mut len))?;
                    }
                    let valid = !top.is_null() && len as usize == length;
                    if valid {
                        unsafe {
                            ptr::copy_nonoverlapping(top, packed.as_mut_ptr(), length);
                        }
                    }
                    unsafe {
                        buffer.Unlock()?;
                    }
                    ensure!(valid, "Некорректный буфер NV12.");
                }
                let xs: Vec<_> = (0..width).map(|x| x * self.width / width).collect();
                let mut rgba = Vec::with_capacity(width * height * 4);
                for y in 0..height {
                    let sy = y * self.height / height;
                    let uv = pixels + (sy / 2) * self.width;
                    for &x in &xs {
                        let c = uv + (x & !1);
                        rgba.extend_from_slice(&matrix.pixel(
                            packed[sy * self.width + x],
                            packed[c],
                            packed[c + 1],
                        ));
                    }
                }
                return Ok(Frame {
                    width,
                    height,
                    rgba,
                    position: timestamp as f64 / TICKS,
                    duration: unsafe { sample.GetSampleDuration() }
                        .ok()
                        .map(|v| v as f64 / TICKS)
                        .filter(|v| (0.008..=1.0).contains(v))
                        .unwrap_or(self.frame_duration),
                });
            }
            let convert = |top: *const u8, pitch: i32| {
                let mut rgba = Vec::with_capacity(width * height * 4);
                let offsets: Vec<_> = (0..width).map(|x| (x * self.width / width) * 4).collect();
                for y in 0..height {
                    let row = unsafe {
                        slice::from_raw_parts(
                            top.offset((y * self.height / height) as isize * pitch as isize),
                            self.width * 4,
                        )
                    };
                    for &at in &offsets {
                        rgba.extend_from_slice(&[row[at + 2], row[at + 1], row[at], 255]);
                    }
                }
                Frame {
                    width,
                    height,
                    rgba,
                    position: timestamp as f64 / TICKS,
                    duration: unsafe { sample.GetSampleDuration() }
                        .ok()
                        .map(|value| value as f64 / TICKS)
                        .filter(|value| (0.008..=1.0).contains(value))
                        .unwrap_or(self.frame_duration),
                }
            };
            if let Ok(two_d) = buffer.cast::<IMF2DBuffer2>() {
                let mut pitch = 0;
                let mut start = ptr::null_mut();
                let mut length = 0;
                unsafe {
                    two_d.Lock2DSize(
                        MF2DBuffer_LockFlags_Read,
                        &mut top,
                        &mut pitch,
                        &mut start,
                        &mut length,
                    )?;
                }
                let first = top as i64;
                let last = first + i64::from(pitch) * (self.height - 1) as i64;
                let minimum = start as i64;
                let maximum = minimum + i64::from(length);
                let frame = (!top.is_null()
                    && !start.is_null()
                    && pitch.unsigned_abs() as usize >= self.width * 4
                    && first.min(last) >= minimum
                    && first.max(last) + self.width as i64 * 4 <= maximum)
                    .then(|| convert(top, pitch));
                unsafe {
                    two_d.Unlock2D()?;
                }
                return frame.context("Некорректный буфер видеокадра.");
            }
            let mut length = 0;
            unsafe {
                buffer.Lock(&mut top, None, Some(&mut length))?;
            }
            let pitch = self.stride.unsigned_abs() as usize;
            let frame = if !top.is_null()
                && pitch >= self.width * 4
                && pitch * self.height <= length as usize
            {
                let first = if self.stride < 0 {
                    unsafe { top.add((self.height - 1) * pitch) }
                } else {
                    top
                };
                Some(convert(first, self.stride))
            } else {
                None
            };
            unsafe {
                buffer.Unlock()?;
            }
            frame.context("Некорректный буфер видеокадра.")
        }
    }
}
#[cfg(windows)]
use windows_decode::Decoder;

#[cfg(not(windows))]
struct Decoder;
#[cfg(not(windows))]
impl Decoder {
    fn open_preview(path: &Path) -> anyhow::Result<Self> {
        Self::open(path)
    }
    fn open(_: &Path) -> anyhow::Result<Self> {
        anyhow::bail!("Видеоплеер доступен в Windows.")
    }
    fn frame_until(&mut self, _: f64, _: impl Fn() -> bool) -> anyhow::Result<Option<Frame>> {
        Ok(None)
    }
    fn frame(&mut self, _: f64) -> anyhow::Result<Option<Frame>> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires speech seek video and matching WAV fixtures"]
    fn repeated_video_seeks() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("SPEECH_SEEK_FIXTURE")?);
        let player = crate::playback::Playback::new(|| {});
        let preview = Preview::open(&dir.join("seek.mp4"), player.clock(), || {});
        let wait_frame = |target: f64| -> anyhow::Result<Duration> {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                if let Some(frame) = preview.take_frame() {
                    let frame = frame.map_err(anyhow::Error::msg)?;
                    if (frame.position - target).abs() < 0.06 {
                        return Ok(start.elapsed());
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            anyhow::bail!("Seek timeout at {target}")
        };
        preview.frame_at(0.0);
        wait_frame(0.0)?;
        for target in [6.8, 14.4, 2.1, 19.5, 5.1, 13.2, 1.0, 12.4] {
            preview.frame_at(target);
            std::thread::sleep(Duration::from_millis(12));
        }
        let latency = wait_frame(12.4)?;
        player.start(&dir.join("seek.wav"), 12.4, true, 1.0, 0.0);
        preview.follow(24.);
        let start = Instant::now();
        let mut last = None;
        let mut max_gap = Duration::ZERO;
        let mut count = 0;
        while start.elapsed() < Duration::from_secs(2) {
            if let Some(frame) = preview.take_frame() {
                let frame = frame.map_err(anyhow::Error::msg)?;
                assert!(frame.position >= 12.35);
                let now = Instant::now();
                max_gap = max_gap.max(now.duration_since(last.unwrap_or(start)));
                last = Some(now);
                count += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        println!(
            "1080p30: final seek {} ms; {} frames in 2 s; maximum interval {} ms",
            latency.as_millis(),
            count,
            max_gap.as_millis()
        );
        anyhow::ensure!(count > 35, "Insufficient frames after seek");
        Ok(())
    }
}
