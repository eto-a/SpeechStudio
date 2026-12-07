mod guide;
mod model_storage;
mod motion;
mod transcript;
use motion::{interaction_fill, motion_fraction};

use crate::{
    audio,
    playback::Playback,
    project::{
        self, ComputeDevice, Project, RecognitionModel, RecognitionOptions, Segment, Settings,
    },
    recognition::Recognizer,
    video,
};
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontData, FontFamily, Frame, Layout, Margin,
    RichText, Stroke, TextEdit, Ui, Vec2, vec2,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

const INK: Color32 = Color32::from_rgb(244, 246, 247);
const MUTED: Color32 = Color32::from_rgb(169, 176, 180);
const LINE: Color32 = Color32::from_rgb(57, 64, 67);
const PAPER: Color32 = Color32::from_rgb(35, 40, 42);
const SIDE: Color32 = Color32::from_rgb(23, 24, 25);
const SIDEBAR: Color32 = Color32::from_rgb(25, 26, 27);
const NEUTRAL: Color32 = Color32::from_rgb(48, 53, 55);
const ACCENT: Color32 = Color32::from_rgb(117, 204, 160);
const ACCENT_TEXT: Color32 = Color32::from_rgb(172, 226, 198);
const PALE: Color32 = Color32::from_rgb(41, 64, 56);
const LIGHT_MUTED: Color32 = Color32::from_rgb(182, 191, 199);
const TECHNICAL: Color32 = Color32::from_rgb(19, 22, 24);
const VIDEO_BLACK: Color32 = Color32::from_rgb(10, 12, 14);
const ERROR: Color32 = Color32::from_rgb(255, 156, 148);
const WHITE: Color32 = Color32::WHITE;
const HOME_WIDTH: f32 = 720.0;
const BUTTON_HEIGHT: f32 = 38.0;
const BUTTON_RADIUS: u8 = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Transcribe,
    Settings,
}

struct Transcription {
    source: PathBuf,
    options: RecognitionOptions,
    directory: PathBuf,
}

enum Event {
    Progress(String, Option<(usize, usize)>),
    Preview(Project),
    ModelLoaded(RecognitionOptions),
    Segment(Segment),
    Project(Project),
    Error(String),
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Job {
    id: String,
    label: String,
    status: String,
    progress: Option<(usize, usize)>,
    done: bool,
    failed: bool,
}

type JobEvent = (String, Event);
enum Work {
    Transcribe(String, Transcription),
    ReleaseModel(Sender<()>),
}

fn process(
    root: &Path,
    engine: &mut Option<(RecognitionOptions, PathBuf, Recognizer)>,
    id: String,
    request: Transcription,
    output: &Sender<JobEvent>,
) -> anyhow::Result<Event> {
    let data = project::data_dir(root);
    fs::create_dir_all(&data)?;
    let emit = |event| {
        let _ = output.send((id.clone(), event));
    };
    let Transcription {
        source,
        options,
        directory,
    } = request;
    let name = source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    emit(Event::Progress("Подготовка аудиодорожки".to_owned(), None));
    let playback = data.join(format!("audio-{id}.wav"));
    let result = (|| {
        let recording = audio::prepare(&source, &playback, root)?;
        let mut project = Project {
            id: id.clone(),
            name,
            source: playback.clone(),
            duration: recording.duration,
            segments: Vec::new(),
            waveform: audio::waveform(&recording.samples),
            video: video::looks_like_video(&source).then_some(source),
        };
        emit(Event::Preview(project.clone()));
        if engine
            .as_ref()
            .is_none_or(|(current, path, _)| *current != options || path != &directory)
        {
            emit(Event::Progress(
                format!("Загрузка {}", options.model.label()),
                None,
            ));
            *engine = None;
            *engine = Some((
                options,
                directory.clone(),
                Recognizer::load(&directory, options)?,
            ));
        }
        emit(Event::ModelLoaded(options));
        project.segments = engine.as_mut().unwrap().2.transcribe_stream(
            &recording.samples,
            |done, total, segment| {
                emit(Event::Progress(
                    "Распознавание".to_owned(),
                    Some((done, total)),
                ));
                if let Some(segment) = segment {
                    emit(Event::Segment(segment.clone()));
                }
            },
        )?;
        Ok(Event::Project(project))
    })();
    if result.is_err() {
        let _ = fs::remove_file(playback);
    }
    result
}

#[derive(Default)]
struct SegmentLayout {
    key: Option<(String, i32, bool, bool)>,
    heights: Vec<Option<f32>>,
}

impl SegmentLayout {
    fn prepare(&mut self, project_id: &str, width: f32, editing: bool, timing: bool, count: usize) {
        let key = (project_id.to_owned(), width.round() as i32, editing, timing);
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.heights.clear();
        }
        self.heights.resize(count, None);
    }
}

pub struct Studio {
    root: PathBuf,
    view: View,
    projects: Vec<Project>,
    selected: Option<usize>,
    filter: String,
    player: Playback,
    sender: Sender<Work>,
    receiver: Receiver<JobEvent>,
    pending: usize,
    status: String,
    error: Option<String>,
    export_picker: Option<usize>,
    export_error: Option<String>,
    exported: Option<PathBuf>,
    export_task: Option<Receiver<(anyhow::Result<()>, PathBuf)>>,
    proof: Option<(PathBuf, bool, bool)>,
    guide: Option<guide::Guide>,
    settings: Settings,
    jobs: Vec<Job>,
    reveal_job: bool,
    active: Option<Project>,
    video: Option<video::Preview>,
    redraw: egui::Context,
    video_following: bool,
    playback_check: Option<PlaybackCheck>,
    video_texture: Option<egui::TextureHandle>,
    video_error: Option<String>,
    video_requested: Option<f64>,
    scrub: Option<f64>,
    last_position: f64,
    model_loaded: Option<RecognitionOptions>,
    confirm_model_removal: Option<(RecognitionModel, PathBuf)>,
    model_task: Option<model_storage::ModelTask>,
    focused_job: Option<String>,
    gpu_available: bool,
    notifications: Option<String>,
    edit_timing: bool,
    editing_segment: Option<usize>,
    compact_sidebar_open: bool,
    segment_layout: SegmentLayout,
    video_fullscreen: bool,
}

impl Studio {
    pub fn new(
        context: &egui::Context,
        root: PathBuf,
        proof: Option<PathBuf>,
        section: Option<&str>,
        proof_file: Option<PathBuf>,
    ) -> Self {
        configure(context);
        let (sender, jobs) = mpsc::channel::<Work>();
        let (output, receiver) = mpsc::channel();
        let task_root = root.clone();
        std::thread::spawn(move || {
            let mut engine = None;
            while let Ok(work) = jobs.recv() {
                let (id, request) = match work {
                    Work::Transcribe(id, request) => (id, request),
                    Work::ReleaseModel(ack) => {
                        engine = None;
                        let _ = ack.send(());
                        continue;
                    }
                };
                let result = process(&task_root, &mut engine, id.clone(), request, &output)
                    .unwrap_or_else(|error| Event::Error(format!("{error:#}")));
                if output.send((id, result)).is_err() {
                    break;
                }
            }
        });
        let (projects, error) = match project::load(&root) {
            Ok(projects) => (projects, None),
            Err(error) => (
                Vec::new(),
                Some(format!("Не удалось открыть список проектов: {error}")),
            ),
        };
        let settings = Settings::load(&root).unwrap_or_default();
        let mut history: Vec<Job> = fs::read(project::data_dir(&root).join("queue.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // Older queues also contained non-project jobs with this reserved label.
        history
            .retain(|job| job.label != "Озвучка текста" || projects.iter().any(|p| p.id == job.id));
        for job in history.iter_mut().filter(|job| !job.done) {
            job.done = true;
            job.failed = true;
            job.status = "Прервано: приложение было закрыто".to_owned();
        }
        let mut studio = Self {
            root,
            view: View::Transcribe,
            projects,
            selected: None,
            filter: String::new(),
            player: Playback::new({
                let redraw = context.clone();
                move || redraw.request_repaint()
            }),
            sender,
            receiver,
            pending: 0,
            status: String::new(),
            error,
            export_picker: None,
            export_error: None,
            exported: None,
            export_task: None,
            guide: (!settings.guide_completed && proof.is_none())
                .then(|| guide::Guide::new(settings.recognition.model)),
            proof: proof.map(|path| (path, false, section == Some("processing"))),
            settings,
            jobs: history,
            reveal_job: false,
            active: None,
            video: None,
            redraw: context.clone(),
            video_following: false,
            playback_check: (section == Some("playback")).then(PlaybackCheck::default),
            video_texture: None,
            video_error: None,
            video_requested: None,
            scrub: None,
            last_position: 0.0,
            model_loaded: None,
            confirm_model_removal: None,
            model_task: None,
            focused_job: None,
            gpu_available: crate::recognition::gpu_available(),
            notifications: None,
            edit_timing: false,
            editing_segment: None,
            compact_sidebar_open: false,
            segment_layout: SegmentLayout::default(),
            video_fullscreen: false,
        };
        studio.choose_available_model();
        match section {
            Some("settings") => studio.view = View::Settings,
            Some("project" | "fullscreen" | "timing") if !studio.projects.is_empty() => {
                studio.open_project(studio.projects.len() - 1);
                studio.edit_timing = section == Some("timing");
                studio.last_position = 2.46;
                if section == Some("fullscreen") && studio.video.is_some() {
                    studio.set_video_fullscreen(context, true);
                }
            }
            Some("processing" | "jobs" | "playback") => {
                if let Some(path) = proof_file {
                    studio.submit_transcriptions([path]);
                }
            }
            _ => {}
        }
        studio
    }

    fn enqueue(&mut self, source: PathBuf) -> Option<String> {
        self.error = None;
        self.exported = None;
        let id = project::id();
        let label = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let request = Transcription {
            source,
            options: self.settings.recognition,
            directory: self
                .settings
                .model_location(&self.root, self.settings.recognition.model),
        };
        if self
            .sender
            .send(Work::Transcribe(id.clone(), request))
            .is_ok()
        {
            self.jobs.push(Job {
                id: id.clone(),
                label,
                status: "В очереди".to_owned(),
                progress: None,
                done: false,
                failed: false,
            });
            self.pending += 1;
            self.reveal_job = true;
            self.save_jobs();
            Some(id)
        } else {
            self.error = Some("Рабочий процесс завершился.".to_owned());
            None
        }
    }

    fn save(&mut self) {
        if let Err(error) = project::save(&self.root, &self.projects) {
            self.error = Some(format!("Не удалось сохранить проекты: {error}"));
        }
    }

    fn read_events(&mut self) {
        while let Ok((id, event)) = self.receiver.try_recv() {
            let terminal = matches!(&event, Event::Project(_) | Event::Error(_));
            let failed = matches!(&event, Event::Error(_));
            if terminal {
                if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                    job.done = true;
                    job.failed = failed;
                    job.status = if failed {
                        "Ошибка"
                    } else {
                        "Готово"
                    }
                    .to_owned();
                }
            }
            match event {
                Event::Progress(status, progress) => {
                    if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                        job.status = status.clone();
                        job.progress = progress;
                    }
                    self.status = status;
                }
                Event::ModelLoaded(options) => self.model_loaded = Some(options),
                Event::Preview(project) => {
                    if self.view == View::Transcribe && self.focused_job.as_ref() == Some(&id) {
                        self.reset_media(project.video.as_deref());
                        if self.playback_check.is_some() {
                            self.play(&project.source, 0.0);
                        } else if self.proof.as_ref().is_some_and(|(_, _, active)| *active) {
                            self.set_position(
                                &project.source,
                                2.46_f64.min(project.duration),
                                false,
                            );
                        }
                    }
                    self.active = Some(project);
                }
                Event::Segment(segment) => {
                    if let Some(project) = self.active.as_mut().filter(|draft| draft.id == id) {
                        project.segments.push(segment);
                    }
                }
                Event::Project(project) => {
                    self.pending = self.pending.saturating_sub(1);
                    let active = self.active.take().is_some_and(|job| job.id == id);
                    self.projects.push(project);
                    self.save();
                    if self.focused_job.as_ref() == Some(&id) {
                        let index = self.projects.len() - 1;
                        self.focused_job = None;
                        if active || self.view != View::Transcribe {
                            self.selected = Some(index);
                        } else {
                            self.open_project(index);
                        }
                    }
                }
                Event::Error(error) => {
                    self.pending = self.pending.saturating_sub(1);
                    if self.active.as_ref().is_some_and(|draft| draft.id == id) {
                        self.active = None;
                        if self.selected.is_none() && self.view == View::Transcribe {
                            self.reset_media(None);
                        }
                    }
                    if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                        job.status = format!("Ошибка: {error}");
                    }
                    if self.focused_job.as_ref() == Some(&id) {
                        self.error = Some(error);
                    }
                }
            }
            if terminal {
                self.save_jobs();
            }
        }
    }

    fn save_jobs(&self) {
        let directory = project::data_dir(&self.root);
        let first = self.jobs.len().saturating_sub(100);
        if let Ok(data) = serde_json::to_vec_pretty(&self.jobs[first..]) {
            let _ = fs::create_dir_all(&directory).and_then(|_| {
                let pending = directory.join("queue.json.tmp");
                fs::write(&pending, data)?;
                fs::rename(pending, directory.join("queue.json"))
            });
        }
    }

    fn open_project(&mut self, index: usize) {
        self.view = View::Transcribe;
        self.selected = Some(index);
        self.focused_job = None;
        self.compact_sidebar_open = false;
        let path = self.projects[index].video.clone();
        self.reset_media(path.as_deref());
        self.filter.clear();
        self.edit_timing = false;
        self.editing_segment = None;
        self.exported = None;
        self.error = None;
    }

    fn play(&mut self, file: &Path, start: f64) {
        self.set_position(file, start, true);
    }

    fn set_position(&mut self, file: &Path, start: f64, playing: bool) {
        self.last_position = start;
        if let Some(video) = &self.video {
            video.frame_at(start);
            self.video_requested = Some(start);
            self.video_following = false;
        }
        self.player.start(
            file,
            start,
            playing,
            self.settings.playback_speed,
            self.settings.volume,
        );
    }

    fn reset_media(&mut self, video: Option<&Path>) {
        self.player.clear();
        self.last_position = 0.0;
        self.scrub = None;
        self.video = video.map(|path| {
            let redraw = self.redraw.clone();
            video::Preview::open(path, self.player.clock(), move || redraw.request_repaint())
        });
        self.video_texture = None;
        self.video_following = false;
        self.video_requested = None;
        self.video_error = None;
    }

    fn browse(&mut self, frame: &eframe::Frame) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Открыть аудио или видео")
            .add_filter(
                "Аудио и видео",
                &["wav", "mp3", "m4a", "flac", "ogg", "mp4", "mov", "m4v"],
            )
            .pick_files()
        {
            self.submit_transcriptions(paths);
        }
    }

    fn submit_transcriptions(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let directory = self
            .settings
            .model_location(&self.root, self.settings.recognition.model);
        if self.model_task.is_some() || !self.settings.recognition.model.installed(&directory) {
            self.navigate(View::Settings);
            self.error = Some("Для новой расшифровки установите и выберите модель.".into());
            return;
        }
        let mut first = None;
        for path in paths {
            let id = self.enqueue(path);
            if first.is_none() {
                first = id;
            }
        }
        if let Some(id) = first {
            self.open_job(id);
            self.redraw.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn open_job(&mut self, id: String) {
        self.selected = None;
        self.focused_job = Some(id);
        self.filter.clear();
        self.edit_timing = false;
        self.navigate(View::Transcribe);
    }

    fn open_home(&mut self) {
        self.selected = None;
        self.focused_job = None;
        self.navigate(View::Transcribe);
    }

    fn sidebar(&mut self, context: &egui::Context, frame: &eframe::Frame) {
        egui::SidePanel::left("sidebar")
            .exact_width(236.0)
            .resizable(false)
            .frame(Frame::new().fill(SIDEBAR).inner_margin(Margin::same(16)))
            .show(context, |ui| {
                if home_button(ui).clicked() {
                    self.open_home();
                }
                ui.add_space(16.0);
                ui.with_layout(Layout::top_down(Align::Center), |ui| {
                    let width = ui.available_width();
                    let import = action(
                        "Добавить расшифровку",
                        ButtonTone::Secondary,
                        vec2(width, 44.0),
                    );
                    if ui.add(import).clicked() {
                        self.browse(frame);
                    }
                });

                ui.add_space(18.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 20.0;
                    ui.label(semibold("История", 13.0, MUTED));
                    if self.pending > 0 {
                        ui.label(semibold(
                            &format!("· {} в работе", self.pending),
                            12.0,
                            ACCENT_TEXT,
                        ))
                        .on_hover_text("Выполняющиеся и ожидающие задания");
                    }
                });
                if self.jobs.is_empty() && self.projects.is_empty() {
                    ui.label(
                        RichText::new("Пока нет расшифровок")
                            .size(13.0)
                            .color(MUTED),
                    );
                }
                let history_height = (ui.available_height() - 55.0).max(0.0);
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt("transcript-history")
                    .max_height(history_height);
                if std::mem::take(&mut self.reveal_job) {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                let mut selected = None;
                let mut open_job = None;
                scroll.show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for job in self.jobs.iter().rev() {
                        let result = self
                            .projects
                            .iter()
                            .position(|project| project.id == job.id);
                        let visible = self.view == View::Transcribe
                            && (result.is_some_and(|index| self.selected == Some(index))
                                || self.focused_job.as_ref() == Some(&job.id));
                        let label =
                            result.map_or(job.label.as_str(), |index| &self.projects[index].name);
                        let progress = job.progress.filter(|(_, total)| !job.done && *total > 0);
                        let status = if job.failed {
                            if job.status.starts_with("Прервано") {
                                "Прервано"
                            } else {
                                "Не удалось обработать"
                            }
                            .to_owned()
                        } else if let Some((done, all)) = progress {
                            format!("Распознаём · {done} из {all}")
                        } else if result.is_some() {
                            "Готово".to_owned()
                        } else {
                            job.status.clone()
                        };
                        ui.push_id(&job.id, |ui| {
                            let row = history_row(
                                ui,
                                label,
                                &status,
                                visible,
                                result.is_some() || !job.done || job.failed,
                                job.failed,
                            );
                            let row = if job.failed {
                                row.on_hover_text(&job.status)
                            } else {
                                row
                            };
                            if row.clicked() {
                                selected = result;
                                if result.is_none() {
                                    open_job = Some(job.id.clone());
                                }
                            }
                        });
                    }

                    for (index, project) in self.projects.iter().enumerate().rev() {
                        if self.jobs.iter().any(|job| job.id == project.id) {
                            continue;
                        }
                        let active = self.view == View::Transcribe && self.selected == Some(index);
                        if history_row(ui, &project.name, "Готово", active, true, false).clicked()
                        {
                            selected = Some(index);
                        }
                    }
                });
                if let Some(index) = selected {
                    self.open_project(index);
                } else if let Some(id) = open_job {
                    self.open_job(id);
                }

                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let active = self.view == View::Settings;
                    if nav_item(ui, "Настройки", active).clicked() && !active {
                        self.navigate(View::Settings);
                    }
                    ui.separator();
                });
            });
    }

    fn home(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let empty = self.projects.is_empty() && self.jobs.is_empty();
        let top = if empty {
            (ui.ctx().screen_rect().height() * 0.19).min(160.0)
        } else {
            16.0
        };
        ui.add_space(top);
        let width = ui.available_width().min(HOME_WIDTH);
        ui.with_layout(Layout::top_down(Align::Center), |ui| {
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.label(semibold(
                    "Новая расшифровка",
                    if width < 500.0 { 30.0 } else { 38.0 },
                    INK,
                ));
                ui.add_space(12.0);

                let dragging = ui.input(|input| !input.raw.hovered_files.is_empty());
                let (rect, response) =
                    ui.allocate_exact_size(vec2(width, 112.0), egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        "Открыть аудио или видео",
                    )
                });
                let painter = ui.painter_at(rect);
                let emphasized = dragging || response.hovered() || response.has_focus();
                let fill = if emphasized {
                    PALE
                } else {
                    Color32::from_rgb(34, 50, 49)
                };
                painter.rect_filled(rect, 14, fill);
                painter.rect_stroke(
                    rect,
                    14,
                    Stroke::new(
                        1.0_f32,
                        if emphasized {
                            ACCENT
                        } else {
                            Color32::from_rgb(60, 86, 80)
                        },
                    ),
                    egui::StrokeKind::Inside,
                );

                let center = rect.left_center() + vec2(45.0, 0.0);
                upload_symbol(&painter, center);
                let origin = rect.left_center() + vec2(88.0, 0.0);
                painter.text(
                    origin - vec2(0.0, 12.0),
                    egui::Align2::LEFT_CENTER,
                    if dragging {
                        "Отпустите файл здесь"
                    } else {
                        "Выберите или перетащите файл"
                    },
                    semibold_font(17.0),
                    INK,
                );
                painter.text(
                    origin + vec2(0.0, 14.0),
                    egui::Align2::LEFT_CENTER,
                    "WAV, MP3, M4A, FLAC, OGG, MP4, MOV, M4V",
                    egui::FontId::proportional(12.5),
                    MUTED,
                );

                // Keep the decorative signal clear of the format list at compact widths.
                if width >= 540.0 {
                    let bars = ((width - 428.0) / 5.0).floor() as usize;
                    for i in 0..bars {
                        let t = i as f32 / bars as f32;
                        let pulse = (t * 13.0).sin().abs() * (t * 31.0).cos().abs();
                        let half = 1.5 + 27.0 * pulse * (t * std::f32::consts::PI).sin();
                        let mid = rect.right_center() - vec2(24.0 + 5.0 * (bars - i) as f32, 0.0);
                        painter.line_segment(
                            [mid - vec2(0.0, half), mid + vec2(0.0, half)],
                            Stroke::new(2.0_f32, Color32::from_rgb(82, 141, 118)),
                        );
                    }
                }
                focus_ring(ui, &response, 14);
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.browse(frame);
                }
            });
        });
        self.recent_jobs(ui, frame);
    }

    fn recent_jobs(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let mut recent = Vec::new();
        for job in self.jobs.iter().rev().take(5) {
            let index = self.projects.iter().position(|p| p.id == job.id);
            recent.push((job.id.clone(), job.label.clone(), job.status.clone(), index));
        }
        for (index, project) in self.projects.iter().enumerate().rev() {
            if recent.len() == 5 {
                break;
            }
            if !self.jobs.iter().any(|job| job.id == project.id) {
                recent.push((
                    project.id.clone(),
                    project.name.clone(),
                    "Готово".into(),
                    Some(index),
                ));
            }
        }
        if recent.is_empty() {
            return;
        }
        ui.add_space(24.0);
        ui.with_layout(Layout::top_down(Align::Center), |ui| {
            let width = ui.available_width().min(HOME_WIDTH);
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.label(semibold("Последние задания", 18.0, INK));
                Frame::new()
                    .fill(PAPER)
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (row, (id, name, status, index)) in recent.into_iter().enumerate() {
                            if row > 0 {
                                ui.separator();
                            }
                            ui.push_id(&id, |ui| {
                                ui.horizontal(|ui| {
                                    let export_width = menu_button_width(ui, "Экспорт…");
                                    let reserve = if index.is_some() {
                                        export_width + ui.spacing().item_spacing.x
                                    } else {
                                        0.0
                                    };
                                    let (rect, hit) = ui.allocate_exact_size(
                                        vec2((ui.available_width() - reserve).max(1.0), 52.0),
                                        egui::Sense::click(),
                                    );
                                    let project = index.map(|i| &self.projects[i]);
                                    let title = project.map_or(name.as_str(), |p| p.name.as_str());
                                    let detail = project.map_or_else(
                                        || status.clone(),
                                        |p| {
                                            format!(
                                                "{} · {}",
                                                if p.video.is_some() {
                                                    "Видео"
                                                } else {
                                                    "Аудио"
                                                },
                                                project::short_time(p.duration)
                                            )
                                        },
                                    );
                                    hit.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            true,
                                            format!("Открыть {title}, {detail}"),
                                        )
                                    });
                                    let fill = interaction_fill(
                                        ui,
                                        &hit,
                                        Color32::TRANSPARENT,
                                        NEUTRAL,
                                        LINE,
                                    );
                                    ui.painter().rect_filled(rect, 7, fill);
                                    let painter = ui.painter_at(rect);
                                    let mut left = rect.left() + 10.0;
                                    if let Some(project) = project {
                                        let center = rect.left_center() + vec2(23.0, 0.0);
                                        let tile =
                                            egui::Rect::from_center_size(center, Vec2::splat(30.0));
                                        painter.rect_filled(tile, 7, NEUTRAL);
                                        if project.video.is_some() {
                                            paint_player_icon(
                                                &painter,
                                                center,
                                                PlayerIcon::Play,
                                                LIGHT_MUTED,
                                                0.72,
                                            );
                                        } else {
                                            for (i, half) in
                                                [3.0, 6.0, 8.0, 4.0, 2.0].into_iter().enumerate()
                                            {
                                                let bar =
                                                    center + vec2((i as f32 - 2.0) * 3.0, 0.0);
                                                painter.line_segment(
                                                    [bar - vec2(0.0, half), bar + vec2(0.0, half)],
                                                    Stroke::new(1.6_f32, LIGHT_MUTED),
                                                );
                                            }
                                        }
                                        left = tile.right() + 12.0;
                                    }
                                    let width = (rect.right() - left - 8.0).max(1.0);
                                    let title_galley =
                                        line_layout(ui, title, semibold_font(15.0), INK, width);
                                    let meta = line_layout(
                                        ui,
                                        &detail,
                                        egui::FontId::proportional(12.0),
                                        MUTED,
                                        width,
                                    );
                                    let top = rect.center().y
                                        - (title_galley.size().y + meta.size().y + 2.0) * 0.5;
                                    let detail_y = top + title_galley.size().y + 2.0;
                                    painter.galley(egui::pos2(left, top), title_galley, INK);
                                    painter.galley(egui::pos2(left, detail_y), meta, MUTED);
                                    focus_ring(ui, &hit, 7);
                                    if hit
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(title)
                                        .clicked()
                                    {
                                        if let Some(i) = index {
                                            self.open_project(i);
                                        } else {
                                            self.open_job(id.clone());
                                        }
                                    }
                                    if let Some(i) = index {
                                        self.export_menu(
                                            ui,
                                            i,
                                            frame,
                                            export_width,
                                            ButtonTone::Quiet,
                                        );
                                    }
                                })
                            });
                        }
                    });
            });
        });
    }

    fn navigate(&mut self, view: View) {
        self.view = view;
        self.compact_sidebar_open = false;
        self.editing_segment = None;
        self.exported = None;
        self.error = None;
        self.notifications = None;
        if view == View::Transcribe {
            let video = self
                .selected
                .and_then(|index| self.projects.get(index))
                .or_else(|| {
                    self.active
                        .as_ref()
                        .filter(|p| self.focused_job.as_ref() == Some(&p.id))
                })
                .and_then(|project| project.video.clone());
            self.reset_media(video.as_deref());
        } else {
            self.reset_media(None);
        }
    }

    fn settings_screen(&mut self, ui: &mut Ui) {
        ui.label(semibold("Настройки", 36.0, INK));
        ui.add_space(12.0);
        if ui.add(secondary("Открыть обучение")).clicked() {
            self.guide = Some(guide::Guide::new(self.settings.recognition.model));
        }
        ui.add_space(12.0);
        let dirty = self.model_preferences(ui);
        ui.add_space(12.0);
        let package = if self.root.join("installed.txt").is_file() {
            "Установлена через MSI"
        } else {
            "Запуск из папки проекта"
        };
        let options = self.settings.recognition;
        let model_state = if !options.model.installed(
            &self
                .settings
                .model_location(&self.root, self.settings.recognition.model),
        ) {
            "Файлы отсутствуют"
        } else if self.model_loaded == Some(options) {
            "Загружена в память"
        } else {
            "Установлена"
        };
        let details = [
            (
                "Приложение",
                format!("{} · {package}", env!("CARGO_PKG_VERSION")),
            ),
            (
                "Распознавание",
                format!(
                    "{} · {} · {model_state}",
                    options.model.label(),
                    options.device.label()
                ),
            ),
            (
                "Ревизия весов",
                options.model.official_revision().to_owned(),
            ),
            ("Декодер видео", "Windows Media Foundation".to_owned()),
            (
                "Состояние",
                if self.pending == 0 {
                    "Готово к работе".to_owned()
                } else {
                    format!("Заданий в работе и очереди: {}", self.pending)
                },
            ),
        ];
        card(ui, PAPER, |ui| {
            egui::CollapsingHeader::new(semibold("Версии и диагностика", 16.0, INK)).show(
                ui,
                |ui| {
                    let max_detail_width = (ui.available_width() - 153.0).max(170.0);
                    egui::Grid::new("diagnostic-details")
                        .num_columns(2)
                        .max_col_width(max_detail_width)
                        .spacing(vec2(16.0, 8.0))
                        .show(ui, |ui| {
                            ui.spacing_mut().interact_size.y = 21.0;
                            for (name, value) in &details {
                                ui.label(semibold(name, 13.0, INK));
                                ui.label(RichText::new(value).size(13.0).color(MUTED));
                                ui.end_row();
                            }
                        });
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(secondary("Открыть папку приложения")).clicked()
                        {
                            open_folder(&self.root);
                        }
                        if ui.add(secondary("Открыть папку данных")).clicked() {
                            let folder = project::data_dir(&self.root);
                            let _ = fs::create_dir_all(&folder);
                            open_folder(&folder);
                        }
                        if ui.add(secondary("Копировать диагностику")).clicked()
                        {
                            ui.ctx().copy_text(
                                details
                                    .iter()
                                    .map(|(key, value)| format!("{key}: {value}"))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            );
                            self.notifications = Some("Диагностика скопирована".to_owned());
                        }
                    });
                },
            );
        });

        if dirty {
            self.save_settings();
        }
    }

    fn save_settings(&mut self) {
        if let Err(error) = self.settings.save(&self.root) {
            self.error = Some(format!("Не удалось сохранить настройки: {error}"));
        }
    }

    fn export_popup(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.export_picker.is_none()
            && self.export_task.is_none()
            && self.exported.is_none()
            && self.export_error.is_none()
        {
            return;
        }
        let mut selected = None;
        let mut dismiss = false;
        let modal = egui::Modal::new("export-dialog".into())
            .frame(
                Frame::new()
                    .fill(PAPER)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .corner_radius(16)
                    .inner_margin(Margin::same(24)),
            )
            .show(ctx, |ui| {
                ui.set_width(384.0);
                if let Some(index) = self.export_picker {
                    ui.label(semibold("Экспорт расшифровки", 23.0, INK));
                    ui.label(RichText::new(&self.projects[index].name).color(MUTED));
                    let video = self.projects[index].video.is_some();
                    for (group, formats) in [
                        (
                            "Документ",
                            &[
                                ("pdf", "PDF"),
                                ("html", "HTML"),
                                ("md", "Markdown"),
                                ("txt", "Текст"),
                            ][..],
                        ),
                        ("Субтитры", &[("srt", "SubRip"), ("vtt", "WebVTT")][..]),
                    ] {
                        ui.add_space(6.0);
                        ui.label(semibold(group, 13.0, MUTED));
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for &(ext, label) in formats {
                            let name = if video && matches!(ext, "pdf" | "html") {
                                format!("{label} с кадрами")
                            } else {
                                label.to_owned()
                            };
                            let (rect, hit) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 36.0),
                                egui::Sense::click(),
                            );
                            hit.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name)
                            });
                            let fill = if hit.hovered() { LINE } else { NEUTRAL };
                            ui.painter().rect_filled(rect, 6, fill);
                            ui.painter().text(
                                rect.left_center() + vec2(12.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                name,
                                semibold_font(14.0),
                                INK,
                            );
                            ui.painter().text(
                                rect.right_center() - vec2(12.0, 0.0),
                                egui::Align2::RIGHT_CENTER,
                                format!(".{ext}"),
                                egui::FontId::proportional(13.0),
                                MUTED,
                            );
                            focus_ring(ui, &hit, 6);
                            if hit
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                selected = Some((index, ext));
                            }
                        }
                    }
                    ui.add_space(12.0);
                    dismiss = ui.add(secondary("Отмена")).clicked();
                } else if self.export_task.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(semibold("Сохраняем расшифровку…", 20.0, INK));
                    });
                } else {
                    if let Some(path) = &self.exported {
                        ui.horizontal(|ui| {
                            let (mark, _) =
                                ui.allocate_exact_size(Vec2::splat(27.0), egui::Sense::hover());
                            let c = mark.center();
                            ui.painter().circle_filled(c, 13.0, PALE);
                            ui.painter().add(egui::Shape::line(
                                vec![
                                    c + vec2(-5.0, 0.0),
                                    c + vec2(-1.5, 3.5),
                                    c + vec2(5.5, -4.0),
                                ],
                                Stroke::new(1.8_f32, ACCENT_TEXT),
                            ));
                            ui.label(semibold("Файл сохранён", 21.0, INK));
                        });
                        ui.add_space(8.0);
                        ui.label(semibold(
                            &path.file_name().unwrap_or_default().to_string_lossy(),
                            16.0,
                            INK,
                        ));
                        if let Some(folder) = path.parent() {
                            ui.label(
                                RichText::new(folder.display().to_string())
                                    .size(13.0)
                                    .color(MUTED),
                            );
                        }
                    } else if let Some(error) = &self.export_error {
                        ui.label(semibold("Ошибка экспорта", 21.0, ERROR));
                        ui.label(error);
                    }
                    ui.add_space(6.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        if let Some(folder) = self.exported.as_deref().and_then(Path::parent) {
                            if ui.add(secondary("Открыть папку")).clicked() {
                                open_folder(folder);
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            dismiss = ui
                                .add(action(
                                    "Готово",
                                    ButtonTone::Selected,
                                    vec2(90.0, BUTTON_HEIGHT),
                                ))
                                .clicked();
                        });
                    });
                }
            });
        if let Some((index, ext)) = selected {
            self.export_picker = None;
            self.export_transcript(frame, index, ext);
        } else if self.export_task.is_none() && (dismiss || modal.should_close()) {
            self.export_picker = None;
            self.exported = None;
            self.export_error = None;
        }
    }

    fn export_dialog(&self, frame: &eframe::Frame) -> rfd::FileDialog {
        let dialog = rfd::FileDialog::new().set_parent(frame);
        match self
            .settings
            .export_folder
            .as_ref()
            .filter(|path| path.is_dir())
        {
            Some(path) => dialog.set_directory(path),
            None => dialog,
        }
    }

    fn media_controls(
        &mut self,
        ui: &mut Ui,
        source: &Path,
        duration: f64,
        waveform: &[f32],
        video_path: Option<&Path>,
        caption: Option<&Segment>,
    ) {
        let position = self.position(duration);
        let playing = self.player.playing();
        if !ui.ctx().wants_keyboard_input() {
            let (toggle, offset) = ui.ctx().input_mut(|input| {
                let toggle = input.consume_key(egui::Modifiers::NONE, egui::Key::Space);
                let left = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft);
                let right = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight);
                (
                    toggle,
                    (i32::from(right) - i32::from(left)) * self.settings.seek_seconds as i32,
                )
            });
            if toggle {
                self.toggle_playback(source, position, duration);
            }
            if offset != 0 {
                self.set_position(
                    source,
                    (position + f64::from(offset)).clamp(0.0, duration),
                    playing,
                );
            }
        }
        let position = self.position(duration);
        let visible = self.scrub.unwrap_or(position);
        self.update_video(ui.ctx(), visible, duration);
        Frame::new()
            .fill(TECHNICAL)
            .corner_radius(14)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                if video_path.is_some() {
                    let box_width = ui.available_width();
                    let available_height = ui.available_height();
                    let aspect_ratio = self.video_texture.as_ref().map_or(16.0 / 9.0, |texture| {
                        let size = texture.size_vec2();
                        size.x / size.y
                    });
                    let video_height = if self.video_fullscreen {
                        (ui.available_height() - 77.0).max(120.0)
                    } else {
                        // Keep the toolbar and several timestamped phrases visible.
                        let list_reserve = 270.0;
                        let height_limit = (available_height * 0.44)
                            .min((available_height - list_reserve).max(64.0));
                        (box_width / aspect_ratio).min(height_limit.max(64.0))
                    };
                    let (rect, picture) =
                        ui.allocate_exact_size(vec2(box_width, video_height), egui::Sense::click());
                    picture.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Видеокадр")
                    });
                    if picture
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.toggle_playback(source, position, duration);
                    }
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, 12, VIDEO_BLACK);
                    if let Some(texture) = &self.video_texture {
                        let size = texture.size_vec2();
                        let fit = (rect.width() / size.x).min(rect.height() / size.y);
                        let dest = egui::Rect::from_center_size(rect.center(), size * fit);
                        painter.image(
                            texture.id(),
                            dest,
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            WHITE,
                        );
                        if let Some(segment) = caption.filter(|_| self.settings.captions) {
                            let size = if self.video_fullscreen {
                                (dest.height() * 0.035).clamp(17.0, 34.0)
                            } else {
                                14.0
                            };
                            paint_caption(&painter, dest, segment, visible, size);
                        }
                    } else {
                        painter.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            if self.video_error.is_some() {
                                "Видеоряд недоступен"
                            } else {
                                "Загрузка изображения…"
                            },
                            egui::FontId::proportional(14.0),
                            WHITE,
                        );
                    }
                    if let Some(error) = &self.video_error {
                        ui.label(RichText::new(error).size(12.0).color(LIGHT_MUTED));
                    }
                }
                let peaks = if video_path.is_some() {
                    &[][..]
                } else {
                    waveform
                };
                let (scrubbing, target) = seek_bar(ui, peaks, visible, duration);
                self.scrub = scrubbing;
                if let Some(target) = target {
                    self.set_position(source, target, playing);
                }

                let mut dirty = false;
                let control_height = if self.video_fullscreen { 45.0 } else { 37.0 };
                let controls = vec2(ui.available_width(), control_height);
                ui.allocate_ui_with_layout(controls, Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.spacing_mut().interact_size.y = control_height;
                    let (label, icon) = if playing {
                        ("Пауза", PlayerIcon::Pause)
                    } else {
                        ("Воспроизвести", PlayerIcon::Play)
                    };
                    if transport_icon(ui, label, icon, false).clicked() {
                        self.toggle_playback(source, position, duration);
                    }
                    let seconds = self.settings.seek_seconds;
                    for (offset, title) in [
                        (-f64::from(seconds), format!("Назад на {seconds} с")),
                        (f64::from(seconds), format!("Вперёд на {seconds} с")),
                    ] {
                        let shortcut = if offset < 0.0 {
                            format!("−{seconds} с")
                        } else {
                            format!("+{seconds} с")
                        };
                        if transport_text(ui, &shortcut, &title, 48.0).clicked() {
                            self.set_position(
                                source,
                                (position + offset).clamp(0.0, duration),
                                playing,
                            );
                        }
                    }
                    ui.add_space(6.0);
                    ui.label(semibold(
                        &format!(
                            "{} / {}",
                            project::short_time(visible),
                            project::short_time(duration)
                        ),
                        12.5,
                        LIGHT_MUTED,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if video_path.is_some() {
                            let (label, icon) = if self.video_fullscreen {
                                ("Выйти из полноэкранного", PlayerIcon::Collapse)
                            } else {
                                ("На весь экран", PlayerIcon::Expand)
                            };
                            if transport_icon(ui, label, icon, false).clicked() {
                                self.set_video_fullscreen(ui.ctx(), !self.video_fullscreen);
                            }
                            let captions = self.settings.captions;
                            let response =
                                transport_icon(ui, "Субтитры", PlayerIcon::Captions, captions);
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::Button,
                                    true,
                                    captions,
                                    "Субтитры",
                                )
                            });
                            if response.clicked() {
                                self.settings.captions = !captions;
                                dirty = true;
                            }
                        }
                        let volume_icon = if self.settings.volume > 0.0 {
                            PlayerIcon::Volume
                        } else {
                            PlayerIcon::Muted
                        };
                        transport_menu(
                            ui,
                            "Громкость",
                            "",
                            Some(volume_icon),
                            36.0,
                            |ui| {
                                ui.label("Громкость");
                                dirty |= ui
                                    .add(
                                        egui::Slider::new(&mut self.settings.volume, 0.0..=1.0)
                                            .custom_formatter(|value, _| {
                                                format!("{:.0}%", value * 100.0)
                                            }),
                                    )
                                    .changed();
                                if dirty {
                                    self.player.set_volume(self.settings.volume);
                                }
                            },
                        );
                        let previous_speed = self.settings.playback_speed;
                        transport_menu(
                            ui,
                            "Скорость воспроизведения",
                            &format!("{previous_speed}×"),
                            None,
                            53.0,
                            |ui| {
                                for speed in [0.75, 1.0, 1.25, 1.5, 2.0] {
                                    if ui
                                        .selectable_value(
                                            &mut self.settings.playback_speed,
                                            speed,
                                            format!("{speed}×"),
                                        )
                                        .clicked()
                                    {
                                        ui.close_menu();
                                    }
                                }
                            },
                        );
                        if previous_speed != self.settings.playback_speed {
                            dirty = true;
                            if self.player.state().loaded {
                                self.set_position(source, position, playing);
                            }
                        }
                    });
                });
                if dirty {
                    self.save_settings();
                }
            });
    }

    fn toggle_playback(&mut self, source: &Path, position: f64, duration: f64) {
        let state = self.player.state();
        if state.loaded && !state.finished {
            self.player.toggle();
        } else {
            self.play(
                source,
                if position >= duration - 0.12 {
                    0.0
                } else {
                    position
                },
            );
        }
    }

    fn set_video_fullscreen(&mut self, context: &egui::Context, fullscreen: bool) {
        self.video_fullscreen = fullscreen;
        context.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
    }

    fn position(&mut self, duration: f64) -> f64 {
        let state = self.player.state();
        if state.loaded {
            self.last_position = if state.finished {
                duration
            } else {
                state.position
            };
        }
        self.last_position.clamp(0.0, duration)
    }

    fn update_video(&mut self, context: &egui::Context, position: f64, duration: f64) {
        let Some(video) = &self.video else {
            return;
        };
        let frame = match video.take_frame() {
            Some(Ok(frame)) => Some(frame),
            Some(Err(error)) => {
                self.video_error = Some(error);
                None
            }
            None => None,
        };
        let state = self.player.state();
        let playing = state.playing && state.ready;
        if let Some(frame) = frame {
            if let Some(check) = self.playback_check.as_mut().filter(|_| playing) {
                check.frame(
                    frame.position,
                    frame.duration,
                    self.active.is_some() && self.status == "Распознавание",
                );
            }
            let image = frame.image;
            if let Some(texture) = self.video_texture.as_mut() {
                if texture.size() == image.size {
                    texture.set_partial([0, 0], image, egui::TextureOptions::LINEAR);
                } else {
                    texture.set(image, egui::TextureOptions::LINEAR);
                }
            } else {
                self.video_texture =
                    Some(context.load_texture("video", image, egui::TextureOptions::LINEAR));
            }
        }
        if self.video_error.is_some() {
            return;
        }
        let continuous = playing && self.scrub.is_none();
        if continuous {
            if !self.video_following && video.follow(duration) {
                self.video_following = true;
            }
        } else {
            let position = position.min((duration - 0.035).max(0.0));
            let changed = self
                .video_requested
                .is_none_or(|previous| (previous - position).abs() >= 0.008);
            if (self.video_following || changed) && video.frame_at(position) {
                self.video_following = false;
                self.video_requested = Some(position);
            }
        }
    }

    fn export_transcript(&mut self, frame: &eframe::Frame, index: usize, format: &'static str) {
        let project = &self.projects[index];
        if let Some(path) = self
            .export_dialog(frame)
            .set_title("Сохранить расшифровку")
            .add_filter(format.to_uppercase(), &[format])
            .set_file_name(format!("{}.{}", project.name, format))
            .save_file()
        {
            let project = project.clone();
            let redraw = self.redraw.clone();
            let (send, receive) = mpsc::channel();
            self.exported = None;
            self.error = None;
            self.export_task = Some(receive);
            std::thread::spawn(move || {
                let result = crate::export::write(&project, &path, format);
                let _ = send.send((result, path));
                redraw.request_repaint();
            });
        }
    }

    fn export_finished(&mut self, result: anyhow::Result<()>, path: PathBuf) {
        match result {
            Ok(()) => {
                self.error = None;
                self.exported = Some(path);
            }
            Err(error) => {
                self.export_error = Some(format!("Не удалось сохранить файл: {error}"));
            }
        }
    }
}

impl eframe::App for Studio {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::from(SIDE).to_array()
    }

    fn update(&mut self, context: &egui::Context, frame: &mut eframe::Frame) {
        self.read_events();
        self.poll_model_task();
        if let Some(error) = self.player.take_error() {
            self.error = Some(error);
        }
        if let Some(task) = &self.export_task {
            match task.try_recv() {
                Ok((result, path)) => {
                    self.export_task = None;
                    self.export_finished(result, path);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.export_task = None;
                    self.export_error = Some("Экспорт прерван.".to_owned());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.video_fullscreen
            && context
                .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.set_video_fullscreen(context, false);
        }
        if self.guide.is_none()
            && !self.video_fullscreen
            && context.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::O))
        {
            self.browse(frame);
        }
        let dropped = context.input(|input| input.raw.dropped_files.clone());
        if self.guide.is_none() && !dropped.is_empty() {
            if self.video_fullscreen {
                self.set_video_fullscreen(context, false);
            }
            self.submit_transcriptions(dropped.into_iter().filter_map(|file| file.path));
        }
        if self.pending > 0 || (self.video.is_none() && self.player.playing()) {
            context.request_repaint_after(Duration::from_millis(90));
        }
        if !self.video_fullscreen {
            let compact = context.screen_rect().width() < 850.0;
            if compact {
                egui::TopBottomPanel::top("compact-navigation").show(context, |ui| {
                    ui.horizontal(|ui| {
                        if home_button(ui).clicked() {
                            self.open_home();
                        }
                        if ui
                            .selectable_label(self.compact_sidebar_open, "История и настройки")
                            .clicked()
                        {
                            self.compact_sidebar_open = !self.compact_sidebar_open;
                        }
                    });
                });
            }
            if !compact || self.compact_sidebar_open {
                self.sidebar(context, frame);
            }
        }
        let document = self.view == View::Transcribe
            && (self.selected.is_some()
                || self
                    .active
                    .as_ref()
                    .is_some_and(|p| self.focused_job.as_ref() == Some(&p.id)));
        let video_document = document
            && self
                .selected
                .and_then(|index| self.projects.get(index))
                .or_else(|| {
                    self.active
                        .as_ref()
                        .filter(|p| self.focused_job.as_ref() == Some(&p.id))
                })
                .is_some_and(|project| project.video.is_some());
        if self.video_fullscreen && !video_document {
            self.set_video_fullscreen(context, false);
        }
        let fullscreen = self.video_fullscreen;
        egui::CentralPanel::default()
            .frame(Frame::new().fill(if fullscreen { TECHNICAL } else { SIDE }))
            .show(context, |ui| {
                if fullscreen {
                    self.transcript(ui, self.selected, frame);
                    return;
                }
                paint_background(ui);
                let mut draw = |ui: &mut Ui| {
                    let max_width = match self.view {
                        View::Transcribe => 1080.0,
                        View::Settings => 820.0,
                    };
                    let inner = (ui.available_width() - 48.0).min(max_width);
                    let side = ((ui.available_width() - inner) / 2.0).max(0.0);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(side);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.set_width(inner);
                            ui.add_space(18.0);
                            if let Some(error) = &self.error {
                                ui.colored_label(ERROR, error);
                                ui.add_space(8.0);
                            }
                            if let Some(text) = &self.notifications {
                                ui.label(semibold(text, 13.0, ACCENT_TEXT));
                            }
                            match self.view {
                                View::Transcribe if document => {
                                    self.transcript(ui, self.selected, frame)
                                }
                                View::Transcribe if self.focused_job.is_some() => {
                                    if let Some(job) = self
                                        .jobs
                                        .iter()
                                        .find(|job| Some(&job.id) == self.focused_job.as_ref())
                                    {
                                        heading(ui, &job.label, &job.status);
                                        if !job.done {
                                            ui.spinner();
                                        }
                                    }
                                }
                                View::Transcribe => self.home(ui, frame),
                                View::Settings => self.settings_screen(ui),
                            }
                        });
                    });
                };
                if document {
                    draw(ui);
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("section-scroll")
                        .show(ui, draw);
                }
            });

        self.guide_popup(context);
        self.model_removal_popup(context);
        self.export_popup(context, frame);
        let playback_ready = self
            .playback_check
            .as_ref()
            .is_none_or(PlaybackCheck::complete);
        let ready_to_capture = playback_ready
            && (self.video.is_none() || self.video_texture.is_some() || self.video_error.is_some());
        let active = self
            .active
            .as_ref()
            .is_some_and(|job| !job.segments.is_empty());
        if let Some((path, requested, _)) =
            self.proof
                .as_mut()
                .filter(|(_, requested, require_active)| {
                    *requested || (ready_to_capture && (!*require_active || active))
                })
        {
            if !*requested {
                *requested = true;
                context.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::UserData::default(),
                ));
            } else {
                let screenshot = context.input(|state| {
                    state.events.iter().find_map(|event| {
                        if let egui::Event::Screenshot { image, .. } = event {
                            Some(image.clone())
                        } else {
                            None
                        }
                    })
                });
                if let Some(screenshot) = screenshot {
                    let rgba: Vec<u8> = screenshot
                        .pixels
                        .iter()
                        .flat_map(|pixel| pixel.to_array())
                        .collect();
                    if let Err(error) = image::save_buffer(
                        &*path,
                        &rgba,
                        screenshot.size[0] as u32,
                        screenshot.size[1] as u32,
                        image::ColorType::Rgba8,
                    ) {
                        eprintln!("Failed to save render: {error}");
                    }
                    if let Some(check) = &self.playback_check {
                        check.write(&path.with_extension("json"));
                    }
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}

#[derive(Default)]
struct PlaybackCheck {
    first: Option<Instant>,
    last: Option<(Instant, f64)>,
    frames: u32,
    during_recognition: u32,
    longest_gap: Duration,
    frame_duration: f64,
}

impl PlaybackCheck {
    fn frame(&mut self, timestamp: f64, frame_duration: f64, recognizing: bool) {
        if (self.first.is_none() && !recognizing)
            || self.complete()
            || self.last.is_some_and(|(_, last)| timestamp <= last)
        {
            return;
        }
        let now = Instant::now();
        self.first.get_or_insert(now);
        self.frame_duration = frame_duration;
        if let Some((last, _)) = self.last {
            self.longest_gap = self.longest_gap.max(now.duration_since(last));
        }
        self.last = Some((now, timestamp));
        self.frames += 1;
        self.during_recognition += u32::from(recognizing);
    }

    fn complete(&self) -> bool {
        self.first
            .zip(self.last)
            .is_some_and(|(first, (last, _))| last.duration_since(first) >= Duration::from_secs(2))
    }

    fn write(&self, path: &Path) {
        if let Some((first, (last, _))) = self.first.zip(self.last) {
            let seconds = last.duration_since(first).as_secs_f64();
            let report = serde_json::json!({
                "seconds": seconds,
                "source_fps": self.frame_duration.recip(),
                "displayed_frames": self.frames,
                "fps": f64::from(self.frames.saturating_sub(1)) / seconds,
                "frames_while_recognizing": self.during_recognition,
                "longest_gap_ms": self.longest_gap.as_secs_f64() * 1000.0,
            });
            if let Err(error) = fs::write(path, report.to_string()) {
                eprintln!("Failed to save playback report: {error}");
            }
        }
    }
}

fn configure(context: &egui::Context) {
    let mut font = egui::FontDefinitions::default();
    for (name, data) in [
        (
            "DM Sans",
            include_bytes!("../assets/caldera/StudioSans.ttf").as_slice(),
        ),
        (
            "Manrope",
            include_bytes!("../assets/caldera/StudioBody.ttf").as_slice(),
        ),
        (
            "Manrope Semibold",
            include_bytes!("../assets/caldera/StudioBody-Semibold.ttf").as_slice(),
        ),
    ] {
        font.font_data
            .insert(name.to_owned(), FontData::from_static(data).into());
    }
    let proportional = font.families.entry(FontFamily::Proportional).or_default();
    proportional.splice(..0, ["DM Sans".to_owned(), "Manrope".to_owned()]);
    let mut semibold_fonts = proportional.clone();
    semibold_fonts.insert(0, "Manrope Semibold".to_owned());
    font.families
        .insert(FontFamily::Name("Studio Semibold".into()), semibold_fonts);
    context.set_fonts(font);
    let mut style = egui::Style::default();
    style.animation_time = motion::system_duration();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = SIDE;
    style.visuals.window_fill = PAPER;
    style.visuals.window_stroke = Stroke::new(1.0_f32, LINE);
    style.visuals.extreme_bg_color = TECHNICAL;
    style.visuals.error_fg_color = ERROR;
    style.visuals.selection.bg_fill = PALE;
    style.visuals.hyperlink_color = ACCENT_TEXT;
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.interact_size.y = BUTTON_HEIGHT;
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.slider_width = 180.0;
    let widgets = &mut style.visuals.widgets;
    widgets.noninteractive.bg_fill = PAPER;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, INK);
    widgets.inactive.bg_fill = NEUTRAL;
    widgets.inactive.weak_bg_fill = NEUTRAL;
    widgets.inactive.bg_stroke = Stroke::NONE;
    widgets.hovered.bg_fill = LINE;
    widgets.hovered.weak_bg_fill = LINE;
    widgets.hovered.bg_stroke = Stroke::new(1.0_f32, MUTED);
    widgets.active.bg_fill = PALE;
    widgets.active.weak_bg_fill = PALE;
    widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    widgets.open.bg_fill = LINE;
    widgets.open.weak_bg_fill = LINE;
    widgets.open.bg_stroke = Stroke::new(1.0_f32, MUTED);
    style.visuals.selection.stroke = Stroke::new(1.5_f32, ACCENT_TEXT);
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.fg_stroke = Stroke::new(1.0_f32, INK);
        state.corner_radius = CornerRadius::same(BUTTON_RADIUS);
        state.expansion = 0.0;
    }
    style.interaction.selectable_labels = false;
    for (name, size) in [
        (egui::TextStyle::Small, 12.0),
        (egui::TextStyle::Button, 14.0),
        (egui::TextStyle::Body, 15.0),
    ] {
        style
            .text_styles
            .insert(name, egui::FontId::proportional(size));
    }
    context.set_theme(egui::Theme::Dark);
    context.set_style(style);
    context.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
}

fn heading(ui: &mut Ui, title: &str, description: &str) {
    ui.label(semibold(title, 36.0, INK));
    ui.label(RichText::new(description).size(15.0).color(MUTED));
    ui.add_space(13.0);
}

fn semibold_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name("Studio Semibold".into()))
}

fn semibold(text: &str, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(semibold_font(size)).color(color)
}

fn paint_background(ui: &Ui) {
    const COLUMNS: u32 = 32;
    const ROWS: u32 = 24;
    let rect = ui.max_rect();
    let mut mesh = egui::Mesh::default();

    for row in 0..=ROWS {
        let y = row as f32 / ROWS as f32;
        for column in 0..=COLUMNS {
            let x = column as f32 / COLUMNS as f32;
            let teal = (-(((x - 0.28) / 0.35).powi(2) + ((y - 0.15) / 0.64).powi(2))).exp();
            let blue = (-(((x - 0.74) / 0.35).powi(2) + ((y - 0.05) / 0.62).powi(2))).exp();
            let edge = (x * 9.0).min((1.0 - x) * 6.0).clamp(0.0, 1.0);
            let color = Color32::from_rgb(
                (SIDE.r() as f32 + edge * (10.0 * teal - 5.0 * blue)).round() as u8,
                (SIDE.g() as f32 + edge * (14.0 * teal + 6.0 * blue)).round() as u8,
                (SIDE.b() as f32 + edge * (12.0 * teal + 16.0 * blue)).round() as u8,
            );
            mesh.colored_vertex(
                egui::pos2(
                    rect.left() + x * rect.width(),
                    rect.top() + y * rect.height(),
                ),
                color,
            );
            if row < ROWS && column < COLUMNS {
                let top_left = row * (COLUMNS + 1) + column;
                let bottom_left = top_left + COLUMNS + 1;
                mesh.add_triangle(top_left, top_left + 1, bottom_left);
                mesh.add_triangle(top_left + 1, bottom_left + 1, bottom_left);
            }
        }
    }

    ui.painter().add(egui::Shape::mesh(mesh));
}

fn upload_symbol(painter: &egui::Painter, center: egui::Pos2) {
    painter.circle_filled(center, 23.0, ACCENT_TEXT);
    let stroke = Stroke::new(2.0_f32, SIDE);
    painter.line_segment([center + vec2(0.0, -13.0), center + vec2(0.0, 5.0)], stroke);
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-6.0, -7.0),
            center + vec2(0.0, -13.0),
            center + vec2(6.0, -7.0),
        ],
        stroke,
    ));
    painter.add(egui::Shape::line(
        vec![
            center + vec2(-12.0, 3.0),
            center + vec2(-12.0, 11.0),
            center + vec2(12.0, 11.0),
            center + vec2(12.0, 3.0),
        ],
        stroke,
    ));
}

fn card(ui: &mut Ui, background: Color32, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(background)
        .stroke(if background == PAPER {
            Stroke::new(1.0_f32, LINE)
        } else {
            Stroke::NONE
        })
        .inner_margin(Margin::same(16))
        .corner_radius(16)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            body(ui);
        });
}

fn seek_bar(ui: &mut Ui, peaks: &[f32], time: f64, duration: f64) -> (Option<f64>, Option<f64>) {
    let width = ui.available_width();
    let mut time = time;
    let waveform = ui.painter().add(egui::Shape::Noop);
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = width;
            ui.spacing_mut().interact_size.y = 21.0;
            ui.spacing_mut().slider_rail_height = 4.0;
            ui.visuals_mut().selection.bg_fill = Color32::from_rgb(91, 214, 131);
            let widgets = &mut ui.visuals_mut().widgets;
            widgets.inactive.bg_fill = Color32::from_rgb(92, 107, 124);
            widgets.inactive.corner_radius = CornerRadius::same(2);
            for state in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.bg_fill = if state.bg_fill == Color32::from_rgb(92, 107, 124) {
                    state.bg_fill
                } else {
                    WHITE
                };
                state.fg_stroke = Stroke::new(1.0_f32, LIGHT_MUTED);
            }
            ui.add(
                egui::Slider::new(&mut time, 0.0..=duration)
                    .show_value(false)
                    .trailing_fill(true),
            )
        })
        .inner;
    response.widget_info(|| egui::WidgetInfo::slider(true, time, "Позиция воспроизведения"));
    if !peaks.is_empty() {
        let rect = response.rect.shrink2(vec2(8.0, 0.0));
        let count = (rect.width() / 4.0).floor().max(1.0) as usize;
        let maximum = peaks.iter().copied().fold(0.001, f32::max);
        let bars = (0..count)
            .map(|i| {
                let at = i as f32 / count as f32;
                let height = 1.0 + (peaks[i * peaks.len() / count] / maximum).sqrt() * 9.0;
                let x = rect.left() + at * rect.width();
                let y = rect.center().y;
                let color = if f64::from(at) * duration <= time {
                    Color32::from_rgb(73, 185, 113)
                } else {
                    Color32::from_rgb(106, 122, 140)
                };
                egui::Shape::line_segment(
                    [egui::pos2(x, y - height), egui::pos2(x, y + height)],
                    Stroke::new(1.45_f32, color),
                )
            })
            .collect();
        ui.painter().set(waveform, egui::Shape::Vec(bars));
    }
    let hover = ui.input(|input| input.pointer.hover_pos());
    if let Some(pointer) = hover.filter(|_| response.hovered()) {
        let fraction = (pointer.x - response.rect.left()) / response.rect.width().max(1.0);
        response
            .clone()
            .on_hover_text_at_pointer(project::short_time(
                duration * f64::from(fraction.clamp(0.0, 1.0)),
            ));
    }
    focus_ring(ui, &response, 8);
    if response.dragged() {
        (Some(time), None)
    } else if response.drag_stopped() || response.changed() {
        (None, Some(time))
    } else {
        (None, None)
    }
}

#[derive(Clone, Copy)]
enum PlayerIcon {
    Play,
    Pause,
    Volume,
    Muted,
    Captions,
    Expand,
    Collapse,
}

fn paint_caption(
    painter: &egui::Painter,
    frame: egui::Rect,
    segment: &Segment,
    time: f64,
    size: f32,
) {
    let font = egui::FontId::proportional(size);
    let lines = painter.layout(
        segment.text.trim().to_owned(),
        font.clone(),
        WHITE,
        (frame.width() - 32.0).max(1.0),
    );
    // Keep at most two lines over the picture. The full phrase stays in the transcript.
    let pages = lines.rows.len().div_ceil(2);
    if pages == 0 {
        return;
    }
    let progress =
        ((time - segment.start) / (segment.end - segment.start).max(0.01)).clamp(0.0, 1.0);
    let first = 2 * ((progress * pages as f64) as usize).min(pages - 1);
    let rows = &lines.rows[first..(first + 2).min(lines.rows.len())];
    let height: f32 = rows.iter().map(|row| row.rect.height()).sum();
    let width = rows
        .iter()
        .map(|row| row.rect.width())
        .fold(0.0_f32, f32::max);
    let mut y = frame.bottom() - height - 10.0;
    let bg = egui::Rect::from_min_size(
        egui::pos2(frame.center().x - width / 2.0, y),
        vec2(width, height),
    );
    painter.rect_filled(bg.expand(4.0), 4, Color32::from_black_alpha(220));
    for row in rows {
        painter.text(
            egui::pos2(frame.center().x, y),
            egui::Align2::CENTER_TOP,
            row.text().trim_end(),
            font.clone(),
            WHITE,
        );
        y += row.rect.height();
    }
}

fn paint_player_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    icon: PlayerIcon,
    color: Color32,
    scale: f32,
) {
    let stroke = Stroke::new(1.7 * scale, color);
    let point = |x, y| center + vec2(x, y) * scale;
    let line = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            stroke,
        ));
    };
    match icon {
        PlayerIcon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![point(-5.0, -8.0), point(8.0, 0.0), point(-5.0, 8.0)],
                color,
                Stroke::NONE,
            ));
        }
        PlayerIcon::Pause => {
            for x in [-3.8, 3.8] {
                painter.rect_filled(
                    egui::Rect::from_center_size(point(x, 0.0), vec2(3.0, 15.0) * scale),
                    1,
                    color,
                );
            }
        }
        PlayerIcon::Volume | PlayerIcon::Muted => {
            line(&[
                (-8.0, -3.0),
                (-5.0, -3.0),
                (0.5, -7.0),
                (0.5, 7.0),
                (-5.0, 3.0),
                (-8.0, 3.0),
                (-8.0, -3.0),
            ]);
            if matches!(icon, PlayerIcon::Muted) {
                line(&[(4.0, -3.0), (9.0, 3.0)]);
                line(&[(9.0, -3.0), (4.0, 3.0)]);
            } else {
                line(&[(4.0, -4.0), (6.0, -1.0), (6.0, 1.0), (4.0, 4.0)]);
                line(&[(6.0, -7.0), (9.0, -3.0), (9.0, 3.0), (6.0, 7.0)]);
            }
        }
        PlayerIcon::Captions => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, vec2(20.0, 14.0) * scale),
                3,
                stroke,
                egui::StrokeKind::Inside,
            );
            for x in [-4.0, 4.0] {
                line(&[
                    (x + 2.0, -2.5),
                    (x - 2.0, -2.5),
                    (x - 2.0, 2.5),
                    (x + 2.0, 2.5),
                ]);
            }
        }
        PlayerIcon::Expand | PlayerIcon::Collapse => {
            let (outside, inside) = if matches!(icon, PlayerIcon::Expand) {
                (8.0, 3.0)
            } else {
                (3.0, 8.0)
            };
            for (x, y) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
                line(&[
                    (x * inside, y * outside),
                    (x * outside, y * outside),
                    (x * outside, y * inside),
                ]);
            }
        }
    }
}

fn transport_base(text: &str, width: f32, height: f32) -> Button<'_> {
    Button::new(semibold(
        text,
        if height > 40.0 { 15.0 } else { 13.0 },
        WHITE,
    ))
    .fill(Color32::TRANSPARENT)
    .stroke(Stroke::NONE)
    .corner_radius(8)
    .min_size(vec2(width, height))
}

fn transport_feedback(
    ui: &Ui,
    response: egui::Response,
    background: egui::layers::ShapeIdx,
    label: &str,
    icon: Option<PlayerIcon>,
    active: bool,
) -> egui::Response {
    let primary = icon.is_some_and(|icon| matches!(icon, PlayerIcon::Play | PlayerIcon::Pause));
    let normal = if primary {
        Color32::from_rgb(44, 58, 68)
    } else {
        Color32::TRANSPARENT
    };
    let fill = interaction_fill(
        ui,
        &response,
        normal,
        Color32::from_rgb(47, 59, 73),
        Color32::from_rgb(64, 77, 91),
    );
    ui.painter()
        .set(background, egui::Shape::rect_filled(response.rect, 8, fill));
    if let Some(icon) = icon {
        let scale = (response.rect.height() / 37.0) * if primary { 1.12 } else { 1.0 };
        let ink = if active {
            Color32::from_rgb(157, 238, 181)
        } else {
            WHITE
        };
        paint_player_icon(ui.painter(), response.rect.center(), icon, ink, scale);
        if active {
            ui.painter().rect_filled(
                egui::Rect::from_center_size(
                    response.rect.center_bottom() - vec2(0.0, 4.0),
                    vec2(13.0, 2.0),
                ),
                1,
                ink,
            );
        }
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    focus_ring(ui, &response, 8);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

fn transport_icon(ui: &mut Ui, label: &str, icon: PlayerIcon, active: bool) -> egui::Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let height = ui.spacing().interact_size.y;
    let width = if matches!(icon, PlayerIcon::Play | PlayerIcon::Pause) {
        height + 5.0
    } else {
        height - 1.0
    };
    let response = ui.add(transport_base("", width, height));
    transport_feedback(ui, response, background, label, Some(icon), active)
}

fn transport_text(ui: &mut Ui, text: &str, label: &str, width: f32) -> egui::Response {
    let background = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(transport_base(text, width, ui.spacing().interact_size.y));
    transport_feedback(ui, response, background, label, None, false)
}

fn transport_menu(
    ui: &mut Ui,
    label: &str,
    text: &str,
    icon: Option<PlayerIcon>,
    width: f32,
    content: impl FnOnce(&mut Ui),
) {
    let background = ui.painter().add(egui::Shape::Noop);
    let menu = egui::menu::menu_custom_button(
        ui,
        transport_base(text, width, ui.spacing().interact_size.y),
        content,
    );
    transport_feedback(ui, menu.response, background, label, icon, false);
}

fn open_folder(path: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
}

#[derive(Clone, Copy)]
enum ButtonTone {
    Secondary,
    Quiet,
    Selected,
    Disabled,
}

impl ButtonTone {
    fn colors(self) -> (Color32, Color32, Color32, Color32) {
        match self {
            Self::Secondary => (
                NEUTRAL,
                Color32::from_rgb(56, 63, 66),
                Color32::from_rgb(63, 72, 74),
                INK,
            ),
            Self::Quiet => (Color32::TRANSPARENT, NEUTRAL, LINE, INK),
            Self::Selected => (
                PALE,
                Color32::from_rgb(47, 73, 64),
                Color32::from_rgb(54, 83, 72),
                ACCENT_TEXT,
            ),
            Self::Disabled => (NEUTRAL, NEUTRAL, NEUTRAL, MUTED),
        }
    }
}

fn base_button(title: &str, tone: ButtonTone, size: Vec2) -> Button<'_> {
    let (_, _, _, ink) = tone.colors();
    Button::new(semibold(title, 14.0, ink))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(BUTTON_RADIUS)
        .min_size(size)
        .truncate()
}

fn finish_button(
    ui: &Ui,
    response: egui::Response,
    tone: ButtonTone,
    background: egui::layers::ShapeIdx,
) -> egui::Response {
    let (normal, hover, pressed, _) = tone.colors();
    let fill = interaction_fill(ui, &response, normal, hover, pressed);
    ui.painter().set(
        background,
        egui::Shape::rect_filled(response.rect, BUTTON_RADIUS, fill),
    );
    if response.enabled() {
        focus_ring(ui, &response, BUTTON_RADIUS);
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn focus_ring(ui: &Ui, response: &egui::Response, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            radius + 2,
            Stroke::new(2.0_f32, ACCENT),
            egui::StrokeKind::Outside,
        );
    }
}

fn action(title: &str, tone: ButtonTone, size: Vec2) -> impl egui::Widget + '_ {
    move |ui: &mut Ui| {
        let tone = if ui.is_enabled() {
            tone
        } else {
            ButtonTone::Disabled
        };
        let background = ui.painter().add(egui::Shape::Noop);
        let response = ui.add(base_button(title, tone, size));
        finish_button(ui, response, tone, background)
    }
}

fn menu_button_width(ui: &Ui, title: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(title.to_owned(), semibold_font(14.0), INK)
        .size()
        .x
        .ceil()
        + 2.0 * ui.spacing().button_padding.x
}

fn line_layout(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    ink: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, ink, width);
    job.wrap.max_rows = 2;
    ui.fonts(|fonts| fonts.layout_job(job))
}

fn history_row(
    ui: &mut Ui,
    title: &str,
    status: &str,
    selected: bool,
    can_open: bool,
    failed: bool,
) -> egui::Response {
    let width = ui.available_width();
    let ink = if selected { ACCENT_TEXT } else { INK };
    let status_ink = if failed { ERROR } else { MUTED };
    let text_width = (width - 24.0).max(0.0);
    let title_galley = line_layout(ui, title, semibold_font(13.0), ink, text_width);
    let status_galley = line_layout(
        ui,
        status,
        egui::FontId::proportional(11.5),
        status_ink,
        text_width,
    );
    let y = 8.0 + title_galley.size().y + 3.0;
    let height = (y + status_galley.size().y + 8.0).max(48.0);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, height),
        if can_open {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let painter = ui.painter_at(rect);
    let hovered = motion_fraction(
        ui,
        response.id.with("history-hover"),
        can_open && response.hovered(),
    );
    let active = motion_fraction(ui, response.id.with("history-selection"), selected);
    let fill = Color32::TRANSPARENT
        .lerp_to_gamma(NEUTRAL, hovered)
        .lerp_to_gamma(PALE, active);
    painter.rect_filled(rect, BUTTON_RADIUS, fill);
    painter.galley(rect.left_top() + vec2(12.0, 8.0), title_galley, ink);
    painter.galley(rect.left_top() + vec2(12.0, y), status_galley, status_ink);
    response.widget_info(|| {
        if can_open {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title)
        } else {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{title}, {status}"))
        }
    });
    if failed {
        return response;
    }
    if can_open {
        focus_ring(ui, &response, BUTTON_RADIUS);
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(title)
    } else {
        response.on_hover_text(format!("{title}\n{status}"))
    }
}

fn nav_item(ui: &mut Ui, title: &str, current: bool) -> egui::Response {
    let tone = if current {
        ButtonTone::Selected
    } else {
        ButtonTone::Quiet
    };
    let width = ui.available_width();
    let background = ui.painter().add(egui::Shape::Noop);
    let response = ui.add(base_button(title, tone, vec2(width, BUTTON_HEIGHT)).selected(current));
    finish_button(ui, response, tone, background).on_hover_text(title)
}

fn secondary(title: &str) -> impl egui::Widget + '_ {
    action(title, ButtonTone::Secondary, vec2(0.0, BUTTON_HEIGHT))
}

fn home_button(ui: &mut Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(174.0, 36.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Note with GigaAM — главная")
    });
    let icon =
        egui::Rect::from_center_size(rect.left_center() + vec2(16.0, 0.0), Vec2::splat(30.0));
    ui.painter()
        .rect_filled(icon, 8, if response.hovered() { NEUTRAL } else { PALE });
    ui.painter().text(
        icon.right_center() + vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "Note w/ GigaAM",
        semibold_font(15.0),
        INK,
    );
    let center = icon.center();
    let size = icon.width();
    for (i, height) in [0.18, 0.34, 0.57, 0.36, 0.20].iter().enumerate() {
        let x = center.x + (i as f32 - 2.0) * size * 0.125;
        let span = height * size / 2.0;
        ui.painter().line_segment(
            [
                egui::pos2(x, center.y - span),
                egui::pos2(x, center.y + span),
            ],
            Stroke::new(2.0_f32, ACCENT_TEXT),
        );
    }
    focus_ring(ui, &response, 8);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("На главную")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importing_from_settings_opens_first_new_job_and_keeps_focus() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("speech-focus-{}", project::id()));
        let model = RecognitionModel::Ctc;
        let dir = root.join("models").join(model.layout().0);
        fs::create_dir_all(&dir)?;
        for name in model.files() {
            fs::write(dir.join(name), [])?;
        }
        let mut studio = Studio::new(
            &egui::Context::default(),
            root.clone(),
            None,
            Some("settings"),
            None,
        );
        let (sender, requests) = mpsc::channel();
        let (events, receiver) = mpsc::channel();
        studio.sender = sender;
        studio.receiver = receiver;
        studio.compact_sidebar_open = true;
        studio.submit_transcriptions(["first.wav".into(), "second.wav".into()]);
        let Work::Transcribe(first, _) = requests.recv()? else {
            panic!()
        };
        let Work::Transcribe(second, _) = requests.recv()? else {
            panic!()
        };
        assert!(studio.view == View::Transcribe && !studio.compact_sidebar_open);
        assert_eq!(studio.focused_job.as_ref(), Some(&first));

        studio.open_job(second.clone());
        let project = |id: &str| Project {
            id: id.into(),
            name: id.into(),
            source: "audio.wav".into(),
            duration: 1.0,
            segments: vec![],
            waveform: vec![],
            video: None,
        };
        events.send((first.clone(), Event::Preview(project(&first))))?;
        events.send((first.clone(), Event::Project(project(&first))))?;
        studio.read_events();
        assert_eq!(studio.focused_job.as_ref(), Some(&second));
        assert!(studio.selected.is_none());

        events.send((second.clone(), Event::Preview(project(&second))))?;
        events.send((second.clone(), Event::Project(project(&second))))?;
        studio.read_events();
        assert_eq!(studio.projects[studio.selected.unwrap()].id, second);
        drop(studio);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
