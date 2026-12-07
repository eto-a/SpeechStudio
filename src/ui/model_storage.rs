use super::*;
use crate::models;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub(super) struct ModelTask {
    model: RecognitionModel,
    removing: bool,
    bytes: Arc<AtomicU64>,
    result: Receiver<anyhow::Result<()>>,
}

impl ModelTask {
    pub(super) fn downloaded_mb(&self) -> f64 {
        self.bytes.load(Ordering::Relaxed) as f64 / 1_000_000.0
    }
}

impl Studio {
    pub(super) fn choose_available_model(&mut self) {
        let installed = |model: RecognitionModel| {
            model.installed(&self.settings.model_location(&self.root, model))
        };
        if !installed(self.settings.recognition.model) {
            if let Some(model) = models::ALL.into_iter().find(|&model| installed(model)) {
                self.settings.recognition.model = model;
            }
        }
        if self.settings.recognition.model == RecognitionModel::Multilingual {
            self.settings.recognition.device = ComputeDevice::Cpu;
        }
    }

    pub(super) fn model_preferences(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        card(ui, PAPER, |ui| {
            ui.label(semibold("Модель для новых расшифровок", 20.0, INK));
            ui.add_space(6.0);
            for (index, model) in models::ALL.into_iter().enumerate() {
                let location = self.settings.model_location(&self.root, model);
                let installed = model.installed(&location);
                if model == RecognitionModel::Ctc && !installed {
                    continue;
                }
                if index > 0 {
                    ui.separator();
                }
                let detail = match model {
                    RecognitionModel::Ctc => "Русский и английский · из предыдущей версии",
                    RecognitionModel::Rnnt => "Русский и английский",
                    RecognitionModel::Multilingual => "21 язык · автоопределение языка",
                };
                ui.push_id(model.label(), |ui| {
                    ui.horizontal(|ui| {
                        let text_width = (ui.available_width() - 150.0).max(120.0);
                        ui.vertical(|ui| {
                            ui.set_width(text_width);
                            ui.spacing_mut().interact_size.y = 24.0;
                            ui.spacing_mut().item_spacing.y = 3.0;
                            let selected = installed && self.settings.recognition.model == model;
                            if ui
                                .add_enabled(
                                    installed,
                                    egui::RadioButton::new(
                                        selected,
                                        semibold(model.label(), 16.0, INK),
                                    ),
                                )
                                .clicked()
                                && !selected
                            {
                                self.settings.recognition.model = model;
                                self.choose_available_model();
                                changed = true;
                            }
                            let inset =
                                (ui.spacing().icon_width + ui.spacing().icon_spacing).round() as i8;
                            Frame::new()
                                .inner_margin(Margin {
                                    left: inset,
                                    ..Margin::ZERO
                                })
                                .show(ui, |ui| {
                                    ui.label(RichText::new(detail).size(13.0).color(MUTED));
                                });
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(task) =
                                self.model_task.as_ref().filter(|task| task.model == model)
                            {
                                ui.spinner();
                                let bytes = task.bytes.load(Ordering::Relaxed);
                                let label = if task.removing {
                                    "Удаление…".to_owned()
                                } else if model == RecognitionModel::Rnnt
                                    && model.installed(&self.root.join("models"))
                                {
                                    "Установка…".to_owned()
                                } else if bytes == 0 {
                                    "Подключение…".to_owned()
                                } else {
                                    format!("{:.1} МБ", bytes as f64 / 1_000_000.0)
                                };
                                ui.label(label).on_hover_text("Операция с файлами модели");
                                return;
                            }
                            ui.add_enabled_ui(
                                self.model_task.is_none() && self.pending == 0,
                                |ui| {
                                    let label = if installed {
                                        "Удалить"
                                    } else {
                                        "Установить"
                                    };
                                    let mut button = ui.add(action(
                                        label,
                                        ButtonTone::Secondary,
                                        vec2(116.0, BUTTON_HEIGHT),
                                    ));
                                    if !installed && model == RecognitionModel::Multilingual {
                                        button = button.on_hover_text("Размер загрузки — 802 МБ");
                                    }
                                    if button.clicked() {
                                        let directory = if installed {
                                            location.clone()
                                        } else {
                                            self.settings.models(&self.root)
                                        };
                                        if installed {
                                            self.confirm_model_removal = Some((model, directory));
                                        } else {
                                            self.change_installation(model, directory, false);
                                        }
                                    }
                                },
                            )
                            .response
                            .on_disabled_hover_text("Доступно после завершения текущей операции");
                        });
                    });
                });
            }
        });
        ui.add_space(12.0);
        card(ui, PAPER, |ui| {
            ui.horizontal(|ui| {
                ui.label(semibold("Обработка", 16.0, INK));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.gpu_available
                        && self.settings.recognition.model != RecognitionModel::Multilingual
                    {
                        egui::ComboBox::from_id_salt("recognition-device")
                            .selected_text(self.settings.recognition.device.label())
                            .show_ui(ui, |ui| {
                                for device in [ComputeDevice::Cpu, ComputeDevice::Gpu] {
                                    changed |= ui
                                        .selectable_value(
                                            &mut self.settings.recognition.device,
                                            device,
                                            device.label(),
                                        )
                                        .changed();
                                }
                            });
                    } else {
                        ui.label(ComputeDevice::Cpu.label());
                    }
                });
            });
            ui.separator();
            let folder = self.settings.models(&self.root);
            ui.label(semibold("Папка для новых моделей", 16.0, INK));
            ui.label(
                RichText::new(folder.display().to_string())
                    .size(13.0)
                    .color(MUTED),
            );
            ui.horizontal_wrapped(|ui| {
                if ui.add(secondary("Открыть папку моделей")).clicked() {
                    match fs::create_dir_all(&folder) {
                        Ok(()) => open_folder(&folder),
                        Err(error) => {
                            self.error = Some(format!("Не удалось открыть папку моделей: {error}"))
                        }
                    }
                }
                if ui
                    .add_enabled(self.model_task.is_none(), secondary("Изменить…"))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Папка для новых моделей")
                        .set_directory(&folder)
                        .pick_folder()
                    {
                        self.settings.set_install_directory(&self.root, path);
                        self.choose_available_model();
                        changed = true;
                    }
                }
            });
        });
        changed
    }

    pub(super) fn model_removal_popup(&mut self, context: &egui::Context) {
        let Some((model, directory)) = &self.confirm_model_removal else {
            return;
        };
        let modal = egui::Modal::new("remove-model".into()).show(context, |ui| {
            Frame::new()
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(390.0);
                    ui.label(semibold(&format!("Удалить {}?", model.label()), 20.0, INK));
                    ui.label("Сохранённые расшифровки останутся доступны.");
                    ui.label(
                        RichText::new(directory.join(model.layout().0).display().to_string())
                            .size(12.0)
                            .color(MUTED),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let cancel = ui.add(secondary("Отмена")).clicked();
                        let remove = ui
                            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add(secondary("Удалить модель")).clicked()
                            })
                            .inner;
                        (cancel, remove)
                    })
                    .inner
                })
                .inner
        });
        if modal.inner.1 {
            let (model, directory) = self.confirm_model_removal.take().unwrap();
            if self.pending == 0 && self.model_task.is_none() {
                self.change_installation(model, directory, true);
            }
        } else if modal.inner.0 || modal.should_close() {
            self.confirm_model_removal = None;
        }
    }

    pub(super) fn change_installation(
        &mut self,
        model: RecognitionModel,
        directory: PathBuf,
        installed: bool,
    ) {
        self.error = None;
        let source = if !installed && model == RecognitionModel::Rnnt {
            let bundled = self.root.join("models");
            model
                .installed(&bundled)
                .then(|| bundled.join(model.layout().0))
        } else {
            None
        };
        let (ack, released) = mpsc::channel();
        if self.sender.send(Work::ReleaseModel(ack)).is_err() {
            self.error = Some("Служба распознавания недоступна.".into());
            return;
        }
        self.model_loaded = None;
        let (sender, receiver) = mpsc::channel();
        let bytes = Arc::new(AtomicU64::new(0));
        self.model_task = Some(ModelTask {
            model,
            removing: installed,
            bytes: bytes.clone(),
            result: receiver,
        });
        let context = self.redraw.clone();
        std::thread::spawn(move || {
            let result = released.recv().map_err(anyhow::Error::from).and_then(|_| {
                if installed {
                    models::uninstall(model, &directory)
                } else {
                    models::install(model, &directory, source.as_deref(), |value| {
                        if bytes.swap(value, Ordering::Relaxed) != value {
                            context.request_repaint();
                        }
                    })
                }
            });
            let _ = sender.send(result);
            context.request_repaint();
        });
    }

    pub(super) fn poll_model_task(&mut self) {
        let Some(task) = &self.model_task else {
            return;
        };
        let result = match task.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Операция прервана")),
        };
        if result.is_ok() {
            if task.removing {
                self.settings.model_locations.remove(&task.model);
            } else {
                self.settings
                    .model_locations
                    .insert(task.model, self.settings.models(&self.root));
            }
        }
        self.model_task = None;
        self.notifications = None;
        self.model_loaded = None;
        if let Err(error) = result {
            self.error = Some(format!("{error:#}"));
        }
        self.choose_available_model();
        self.save_settings();
    }
}
