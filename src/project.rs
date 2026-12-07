use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub source: PathBuf,
    pub duration: f64,
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub waveform: Vec<f32>,
    #[serde(default)]
    pub video: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecognitionModel {
    Ctc,
    #[default]
    Rnnt,
    Multilingual,
}

impl RecognitionModel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ctc => "GigaAM v4 CTC",
            Self::Rnnt => "GigaAM v4 RNN-T",
            Self::Multilingual => "GigaAM Multilingual v2",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeDevice {
    #[default]
    Cpu,
    Gpu,
}

impl ComputeDevice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "Процессор (CPU)",
            Self::Gpu => "Видеокарта (DirectML)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecognitionOptions {
    pub model: RecognitionModel,
    pub device: ComputeDevice,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub guide_completed: bool,
    pub seek_seconds: u32,
    pub playback_speed: f32,
    pub volume: f32,
    pub captions: bool,
    pub export_folder: Option<PathBuf>,
    pub recognition: RecognitionOptions,
    pub model_directory: Option<PathBuf>,
    pub model_locations: std::collections::BTreeMap<RecognitionModel, PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            guide_completed: false,
            seek_seconds: 10,
            playback_speed: 1.0,
            volume: 1.0,
            captions: true,
            export_folder: None,
            recognition: RecognitionOptions::default(),
            model_directory: None,
            model_locations: Default::default(),
        }
    }
}

impl Settings {
    pub fn models(&self, root: &Path) -> PathBuf {
        self.model_directory
            .clone()
            .unwrap_or_else(|| root.join("models"))
    }

    pub fn model_location(&self, root: &Path, model: RecognitionModel) -> PathBuf {
        self.model_locations
            .get(&model)
            .cloned()
            .unwrap_or_else(|| self.models(root))
    }

    pub fn set_install_directory(&mut self, root: &Path, directory: PathBuf) {
        for model in crate::models::ALL {
            let previous = self.model_location(root, model);
            if model.installed(&previous) {
                self.model_locations.insert(model, previous);
            } else {
                self.model_locations.remove(&model);
            }
        }
        self.model_directory = Some(directory);
    }

    pub fn load(root: &Path) -> anyhow::Result<Self> {
        let path = data_dir(root).join("settings.json");
        match fs::read(path) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        let directory = data_dir(root);
        fs::create_dir_all(&directory)?;
        let staged = directory.join("settings.json.tmp");
        fs::write(&staged, serde_json::to_vec_pretty(self)?)?;
        fs::rename(staged, directory.join("settings.json"))?;
        Ok(())
    }
}

pub fn id() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string()
}

pub fn data_dir(root: &Path) -> PathBuf {
    if let Some(path) = std::env::var_os("SPEECH_STUDIO_DATA") {
        return PathBuf::from(path);
    }
    if root.join("installed.txt").is_file() {
        if let Some(path) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(path).join("SpeechStudio/Data");
        }
    }
    root.join(".local")
}

pub fn load(root: &Path) -> anyhow::Result<Vec<Project>> {
    let path = data_dir(root).join("projects.json");
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

pub fn save(root: &Path, projects: &[Project]) -> anyhow::Result<()> {
    let directory = data_dir(root);
    fs::create_dir_all(&directory)?;
    let pending = directory.join("projects.json.tmp");
    fs::write(&pending, serde_json::to_vec_pretty(projects)?)?;
    fs::rename(pending, directory.join("projects.json"))?;
    Ok(())
}

pub fn transcript(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(|segment| segment.text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn captions(segments: &[Segment], webvtt: bool) -> String {
    let mut rendered = if webvtt {
        "WEBVTT\n\n".to_owned()
    } else {
        String::new()
    };
    for (index, segment) in segments
        .iter()
        .filter(|s| !s.text.trim().is_empty())
        .enumerate()
    {
        use std::fmt::Write;
        if !webvtt {
            let _ = writeln!(rendered, "{}", index + 1);
        }
        let text = segment
            .text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let text = if webvtt {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        } else {
            text
        };
        let _ = writeln!(
            rendered,
            "{} --> {}\n{}\n",
            time(segment.start, webvtt),
            time(segment.end, webvtt),
            text
        );
    }
    rendered
}

pub fn export(project: &Project, path: &Path, format: &str) -> std::io::Result<()> {
    let text = match format {
        "txt" => transcript(&project.segments),
        "srt" => captions(&project.segments, false),
        "vtt" => captions(&project.segments, true),
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Неизвестный формат",
            ));
        }
    };
    fs::write(path, text)
}

fn time(seconds: f64, webvtt: bool) -> String {
    let ms = (seconds * 1000.0).round() as u64;
    let mark = if webvtt { '.' } else { ',' };
    format!(
        "{:02}:{:02}:{:02}{mark}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub fn short_time(seconds: f64) -> String {
    let seconds = seconds as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}
