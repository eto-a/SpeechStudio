use anyhow::{Context, ensure};

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const SAMPLE_RATE: usize = 16000;

pub struct Recording {
    pub samples: Vec<f32>,
    pub duration: f64,
}

pub fn waveform(samples: &[f32]) -> Vec<f32> {
    let window = samples.len().div_ceil(480).max(1);
    samples
        .chunks(window)
        .map(|part| {
            (part.iter().map(|sample| sample * sample).sum::<f32>() / part.len() as f32).sqrt()
        })
        .collect()
}

fn ffmpeg(root: &Path) -> PathBuf {
    if let Some(path) = std::env::var_os("SPEECH_STUDIO_FFMPEG") {
        return PathBuf::from(path);
    }
    let alongside = root.join("tools/ffmpeg.exe");
    if alongside.is_file() {
        return alongside;
    }
    let existing = root
        .with_file_name("stt")
        .join(".venv/Lib/site-packages/imageio_ffmpeg/binaries");
    if let Some(path) = fs::read_dir(existing)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "exe"))
    {
        return path;
    }
    PathBuf::from("ffmpeg.exe")
}

fn wave_samples(path: &Path) -> anyhow::Result<Vec<f32>> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    let channels = spec.channels as usize;
    let frequency = spec.sample_rate as usize;
    ensure!(
        channels > 0 && frequency > 0 && wav.duration() > 0,
        "Пустая аудиодорожка."
    );
    let mut mono = Vec::new();
    mono.try_reserve_exact(wav.duration() as usize)
        .context("Недостаточно памяти для аудиодорожки.")?;
    let mut mix = |samples: &mut dyn Iterator<Item = hound::Result<f32>>| -> anyhow::Result<()> {
        let mut sum = 0.0;
        let mut count = 0;
        for value in samples {
            sum += value?;
            count += 1;
            if count == channels {
                mono.push(sum / channels as f32);
                sum = 0.0;
                count = 0;
            }
        }
        Ok(())
    };
    match spec.sample_format {
        hound::SampleFormat::Float => mix(&mut wav.samples::<f32>())?,
        hound::SampleFormat::Int => {
            let scale = (1_u64 << (spec.bits_per_sample - 1)) as f32;
            mix(&mut wav
                .samples::<i32>()
                .map(|v| v.map(|value| value as f32 / scale)))?;
        }
    }
    Ok(resample(mono, frequency))
}

fn resample(mono: Vec<f32>, frequency: usize) -> Vec<f32> {
    if frequency == SAMPLE_RATE {
        return mono;
    }
    let size = mono.len() * SAMPLE_RATE / frequency;
    (0..size)
        .map(|position| {
            let numerator = position * frequency;
            let index = numerator / SAMPLE_RATE;
            let fraction = (numerator % SAMPLE_RATE) as f32 / SAMPLE_RATE as f32;
            let a = mono[index];
            let b = mono.get(index + 1).copied().unwrap_or(a);
            a + fraction * (b - a)
        })
        .collect()
}

fn decode_media(path: &Path) -> anyhow::Result<Vec<f32>> {
    use symphonia::core::{
        audio::SampleBuffer,
        codecs::{CODEC_TYPE_NULL, DecoderOptions},
        errors::Error,
        formats::FormatOptions,
        io::MediaSourceStream,
        meta::MetadataOptions,
        probe::Hint,
    };
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(ext);
    }
    let stream = MediaSourceStream::new(Box::new(fs::File::open(path)?), Default::default());
    let probe = symphonia::default::get_probe().format(
        &hint,
        stream,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let mut reader = probe.format;
    let codecs = symphonia::default::get_codecs();
    let (track, mut decoder) = reader
        .tracks()
        .iter()
        .filter(|track| track.codec_params.codec != CODEC_TYPE_NULL)
        .find_map(|track| {
            codecs
                .make(&track.codec_params, &DecoderOptions::default())
                .ok()
                .map(|decoder| (track.id, decoder))
        })
        .context("Поддерживаемая аудиодорожка не найдена.")?;
    let mut mono = Vec::new();
    let mut frequency = None;
    loop {
        let packet = match reader.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if packet.track_id() != track {
            continue;
        }
        let decoded = decoder.decode(&packet)?;
        let spec = *decoded.spec();
        let rate = spec.rate as usize;
        ensure!(
            rate > 0 && spec.channels.count() > 0,
            "Некорректная аудиодорожка."
        );
        ensure!(
            *frequency.get_or_insert(rate) == rate,
            "Частота меняется внутри записи."
        );
        let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buffer.copy_interleaved_ref(decoded);
        mono.extend(
            buffer
                .samples()
                .chunks_exact(spec.channels.count())
                .map(|s| s.iter().sum::<f32>() / s.len() as f32),
        );
    }
    let rate = frequency.context("Файл не содержит аудио.")?;
    Ok(resample(mono, rate))
}

pub fn prepare(source: &Path, playback: &Path, root: &Path) -> anyhow::Result<Recording> {
    let samples = if source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        wave_samples(source)?
    } else if let Ok(samples) = decode_media(source) {
        samples
    } else {
        let mut command = Command::new(ffmpeg(root));
        command
            .args([
                "-v",
                "error",
                "-nostdin",
                "-protocol_whitelist",
                "file,pipe",
                "-i",
            ])
            .arg(source)
            .args([
                "-map", "0:a:0", "-vn", "-f", "f32le", "-ar", "16000", "-ac", "1", "pipe:1",
            ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let output = command
            .output()
            .context("Укажите FFmpeg через SPEECH_STUDIO_FFMPEG для сжатых форматов.")?;
        ensure!(
            output.status.success(),
            "FFmpeg не смог открыть аудиодорожку."
        );
        output
            .stdout
            .chunks_exact(4)
            .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
            .collect()
    };
    ensure!(!samples.is_empty(), "Пустая аудиодорожка.");
    let mut wav = hound::WavWriter::create(
        playback,
        hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE as u32,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for sample in &samples {
        wav.write_sample((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    wav.finalize()?;
    Ok(Recording {
        duration: samples.len() as f64 / SAMPLE_RATE as f64,
        samples,
    })
}
