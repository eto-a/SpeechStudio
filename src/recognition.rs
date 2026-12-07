use anyhow::{Context, ensure};
use ort::{
    ep::{
        ExecutionProvider,
        directml::{DeviceFilter, DirectML, PerformancePreference},
    },
    session::Session,
    value::Tensor,
};
use serde::Deserialize;
use std::path::Path;

use crate::{
    audio::SAMPLE_RATE,
    project::{ComputeDevice, RecognitionModel, RecognitionOptions, Segment},
};

const OFFICIAL_REVISION: &str = "5b81216afa29c8b5a1a3e64c424c8416e18c1e5b";
const OFFICIAL_CHECKSUM: &str = "f82cd5d3ef5158ac0318a21c207129da04040a191ca1c49078192826e3c01eed";

#[derive(Deserialize)]
struct ModelMetadata {
    revision: String,
    weights_sha256: String,
    tokens: Vec<String>,
    blank: usize,
    #[serde(default)]
    head: usize,
}

pub struct Recognizer {
    mel: Session,
    encoder: Session,
    advance: Option<Session>,
    model: ModelMetadata,
    multilingual: bool,
}

impl RecognitionModel {
    pub(crate) fn layout(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Ctc => (
                "gigaam-v4-onnx",
                "ctc_encoder.onnx",
                OFFICIAL_REVISION,
                OFFICIAL_CHECKSUM,
            ),
            Self::Multilingual => (
                "gigaam-multilingual-v2-int8",
                "rnnt_encoder.onnx",
                "c21483b5e185ff32f6fb2e2c801f92f4e7fbfee8",
                "b12c8d5734297287a97c7d8bf72af7deac1506e74cb08d4d103e64fa67c9da1c",
            ),
            Self::Rnnt => (
                "gigaam-v4-rnnt-onnx",
                "rnnt_encoder.onnx",
                "9fe3ebf50c9e0cce5eed60d546938632238b6a96",
                "2c38690c38edbd9dfc2190f1a2dacdcfbea2a692078457fc145a6034c031840a",
            ),
        }
    }

    pub fn installed(self, root: &Path) -> bool {
        let directory = root.join(self.layout().0);
        self.files()
            .iter()
            .all(|file| directory.join(file).is_file())
    }

    pub fn official_revision(self) -> &'static str {
        self.layout().2
    }
}

pub fn gpu_available() -> bool {
    DirectML::default().is_available().unwrap_or(false)
}

impl Recognizer {
    pub fn load(root: &Path, options: RecognitionOptions) -> anyhow::Result<Self> {
        let (directory, encoder, revision, checksum) = options.model.layout();
        let path = root.join(directory);
        let multilingual = options.model == RecognitionModel::Multilingual;
        let model = if multilingual {
            let tokens: Vec<String> =
                serde_json::from_slice(&std::fs::read(path.join("e2e_vocab.json"))?)?;
            ensure!(tokens.len() == 4026, "Некорректный многоязычный словарь.");
            ModelMetadata {
                revision: revision.into(),
                weights_sha256: checksum.into(),
                blank: tokens.len(),
                tokens,
                head: 0,
            }
        } else {
            let parsed: ModelMetadata = serde_json::from_slice(
                &std::fs::read(path.join("provenance.json")).with_context(|| {
                    format!(
                        "Модель {} отсутствует в папке приложения.",
                        options.model.label()
                    )
                })?,
            )?;
            ensure!(
                parsed.revision == revision && parsed.weights_sha256 == checksum,
                "Ревизия или контрольная сумма модели не соответствует официальному источнику."
            );
            parsed
        };
        ensure!(
            model.blank == model.tokens.len(),
            "Некорректный словарь модели."
        );
        let create = |name, gpu| -> anyhow::Result<Session> {
            let options = Session::builder()?
                .with_intra_threads(4)
                .and_then(|options| options.with_intra_op_spinning(false))
                .and_then(|options| options.with_inter_op_spinning(false))
                .map_err(|error| anyhow::anyhow!("{error}"))?;
            let mut options = if gpu {
                options
                    .with_memory_pattern(false)
                    .and_then(|builder| builder.with_parallel_execution(false))
                    .and_then(|builder| {
                        builder.with_execution_providers([DirectML::default()
                            .with_device_filter(DeviceFilter::Gpu)
                            .with_performance_preference(PerformancePreference::HighPerformance)
                            .build()
                            .error_on_failure()])
                    })
                    .map_err(|error| anyhow::anyhow!("{error}"))
                    .context("Не удалось использовать видеокарту через DirectML")?
            } else {
                options
            };
            Ok(options.commit_from_file(path.join(name))?)
        };
        Ok(Self {
            mel: create("mel.onnx", false)?,
            encoder: create(encoder, options.device == ComputeDevice::Gpu)?,
            advance: if options.model != RecognitionModel::Ctc {
                Some(create("rnnt_advance.onnx", false)?)
            } else {
                None
            },
            model,
            multilingual,
        })
    }

    fn decode_window(&mut self, audio: &[f32]) -> anyhow::Result<String> {
        let length = audio.len();
        let input = Tensor::from_array(([1, length], audio.to_vec()))?;
        let count = Tensor::from_array(([1], vec![length as i64]))?;
        let mf = self.mel.run(ort::inputs![input, count])?;
        let (shape, features) = mf[0].try_extract_tensor::<f32>()?;
        let (_, lengths) = mf[1].try_extract_tensor::<i64>()?;
        let features = Tensor::from_array((shape.to_vec(), features.to_vec()))?;
        let lengths = Tensor::from_array(([1], lengths.to_vec()))?;
        let outputs = if self.multilingual {
            let mut language = vec![0.0_f32; 32];
            language[0] = 1.0; // Automatic language detection.
            self.encoder.run(ort::inputs![
                features,
                lengths,
                Tensor::from_array(([1, 32], language))?
            ])?
        } else {
            self.encoder.run(ort::inputs![features, lengths])?
        };
        let (_, encoded_lengths) = outputs[0].try_extract_tensor::<i64>()?;
        if let Some(advance) = &mut self.advance {
            let (shape, projected) = outputs[1].try_extract_tensor::<f32>()?;
            let labels = advance.run(ort::inputs![
                Tensor::from_array((shape.to_vec(), projected.to_vec()))?,
                Tensor::from_array(([1], encoded_lengths.to_vec()))?,
            ])?;
            let (shape, labels) = labels[0].try_extract_tensor::<i64>()?;
            ensure!(
                shape.len() == 3 && shape[2] == 1 && (self.model.head as i64) < shape[1],
                "Некорректный формат RNN-T."
            );
            let heads = shape[1] as usize;
            let mut text = String::new();
            for label in labels
                .chunks_exact(heads)
                .map(|row| row[self.model.head])
                .filter(|&id| id >= 0)
            {
                text.push_str(
                    self.model
                        .tokens
                        .get(label as usize)
                        .context("Неизвестный токен GigaAM RNN-T.")?,
                );
            }
            return Ok(text.replace('▁', " ").trim().to_owned());
        }
        let (shape, labels) = outputs[1].try_extract_tensor::<i64>()?;
        ensure!(
            shape.len() == 3 && shape[0] == 2 && shape[1] == 1,
            "Некорректный формат CTC."
        );
        let valid = usize::try_from(encoded_lengths[0])?;
        ensure!(
            valid <= shape[2] as usize && valid <= labels.len(),
            "Некорректная длина CTC."
        );
        let mut previous = self.model.blank;
        let mut text = String::new();
        for value in labels.iter().take(valid) {
            let id = usize::try_from(*value)?;
            if id != previous && id != self.model.blank {
                text.push_str(
                    self.model
                        .tokens
                        .get(id)
                        .context("Неизвестный токен GigaAM.")?,
                );
            }
            previous = id;
        }
        Ok(text.trim().to_owned())
    }

    pub fn transcribe(
        &mut self,
        samples: &[f32],
        progress: impl Fn(usize, usize),
    ) -> anyhow::Result<Vec<Segment>> {
        self.transcribe_stream(samples, |done, total, _| progress(done, total))
    }

    pub fn transcribe_stream(
        &mut self,
        samples: &[f32],
        progress: impl Fn(usize, usize, Option<&Segment>),
    ) -> anyhow::Result<Vec<Segment>> {
        let windows = speech_windows(samples);
        progress(0, windows.len(), None);
        let mut segments = Vec::new();
        for (i, (start, end)) in windows.iter().copied().enumerate() {
            let text = self.decode_window(&samples[start..end])?;
            let has_text = !text.is_empty();
            if has_text {
                segments.push(Segment {
                    start: start as f64 / SAMPLE_RATE as f64,
                    end: end as f64 / SAMPLE_RATE as f64,
                    text,
                });
            }
            progress(
                i + 1,
                windows.len(),
                if has_text { segments.last() } else { None },
            );
        }
        ensure!(!segments.is_empty(), "В записи не обнаружена речь.");
        Ok(segments)
    }
}

fn speech_windows(samples: &[f32]) -> Vec<(usize, usize)> {
    let frame = SAMPLE_RATE / 50;
    let threshold = 0.002_f32.max(
        samples
            .iter()
            .step_by(4)
            .map(|v| v.abs())
            .fold(0.0, f32::max)
            * 0.015,
    );
    let mut result = Vec::new();
    let mut begin = None;
    let mut last_voice = 0;
    let mut silence = 0;
    for (index, chunk) in samples.chunks(frame).enumerate() {
        let pos = index * frame;
        let loud = (chunk.iter().map(|value| value * value).sum::<f32>() / chunk.len() as f32)
            .sqrt()
            >= threshold;
        if loud {
            begin.get_or_insert(
                pos.saturating_sub(frame * 5)
                    .max(result.last().map_or(0, |p: &(usize, usize)| p.1)),
            );
            last_voice = pos + chunk.len();
            silence = 0;
        } else {
            silence += 1;
        }
        if let Some(start) = begin {
            let maxed_out = pos + chunk.len() >= start + SAMPLE_RATE * 18;
            if silence >= 23 || maxed_out || pos + chunk.len() == samples.len() {
                let end = if maxed_out {
                    pos + chunk.len()
                } else {
                    (last_voice + frame * 6).min(samples.len())
                };
                if end.saturating_sub(start) >= frame * 6 {
                    result.push((start, end));
                }
                begin = None;
            }
        }
    }
    result
}
