use super::*;

struct Lesson {
    title: &'static str,
    text: &'static str,
    screenshot: &'static [u8],
}

const LESSONS: [Lesson; 3] = [
    Lesson {
        title: "Добро пожаловать в Note with GigaAM",
        text: "Чтобы получить расшифровку, перетащите аудио или видео в выделенную область. Можно также нажать на неё и выбрать файл.",
        screenshot: include_bytes!("../../assets/guide/home.png"),
    },
    Lesson {
        title: "Слушайте и правьте по фразам",
        text: "Нажмите на строку, чтобы перейти к этому моменту записи. Кнопка «Изменить» открывает текст фразы. Правки сохраняются автоматически.",
        screenshot: include_bytes!("../../assets/guide/project.png"),
    },
    Lesson {
        title: "Сохраните результат",
        text: "Нажмите «Экспорт…» вверху справа. Для чтения выберите PDF или HTML, для видеоредактора — субтитры SRT или VTT. Затем укажите, куда сохранить файл.",
        screenshot: include_bytes!("../../assets/guide/export.png"),
    },
];

pub(super) struct Guide {
    step: usize,
    model: RecognitionModel,
    picture: Option<(usize, egui::TextureHandle)>,
    attempted: bool,
}

impl Guide {
    pub(super) fn new(model: RecognitionModel) -> Self {
        Self {
            step: 0,
            model: if model == RecognitionModel::Ctc {
                RecognitionModel::Rnnt
            } else {
                model
            },
            picture: None,
            attempted: false,
        }
    }

    fn show_lesson(&mut self, ui: &mut Ui, lesson: &Lesson) {
        if self.picture.as_ref().map(|(step, _)| *step) != Some(self.step) {
            let rgba = image::load_from_memory(lesson.screenshot)
                .expect("embedded guide screenshot")
                .to_rgba8();
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                rgba.as_raw(),
            );
            self.picture = Some((
                self.step,
                ui.ctx().load_texture(
                    format!("guide-{}", self.step),
                    image,
                    egui::TextureOptions::LINEAR,
                ),
            ));
        }
        let texture = &self.picture.as_ref().unwrap().1;
        let width = ui.available_width();
        let size = texture.size_vec2() * (width / texture.size_vec2().x);
        let (panel, _) = ui.allocate_exact_size(vec2(width, width * 0.32), egui::Sense::hover());
        ui.painter().rect_filled(panel, 9.0, SIDE);
        ui.put(
            egui::Rect::from_center_size(panel.center(), size),
            egui::Image::new((texture.id(), size)).corner_radius(8.0),
        );
    }
}

fn model_choice(
    ui: &mut Ui,
    model: RecognitionModel,
    detail: &str,
    selected: bool,
) -> egui::Response {
    const INSET: f32 = 16.0;
    const DIAMETER: f32 = 16.0;
    const TEXT_OFFSET: f32 = INSET + DIAMETER + 12.0;

    let width = ui.available_width();
    let text_width = (width - TEXT_OFFSET - INSET).max(1.0);
    let title = line_layout(ui, model.label(), semibold_font(16.0), INK, text_width);
    let subtitle = line_layout(
        ui,
        detail,
        egui::FontId::proportional(14.0),
        LIGHT_MUTED,
        text_width,
    );
    let text_height = title.size().y + 3.0 + subtitle.size().y;
    let (rect, hit) = ui.allocate_exact_size(vec2(width, text_height + 24.0), egui::Sense::click());
    hit.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::RadioButton,
            ui.is_enabled(),
            selected,
            format!("{} · {detail}", model.label()),
        )
    });

    let painter = ui.painter();
    painter.rect_filled(
        rect,
        8,
        if selected {
            PALE
        } else if hit.hovered() {
            NEUTRAL
        } else {
            SIDE
        },
    );
    let center = egui::pos2(rect.left() + INSET + DIAMETER / 2.0, rect.center().y);
    painter.circle_stroke(
        center,
        DIAMETER / 2.0,
        Stroke::new(1.5_f32, if selected { ACCENT_TEXT } else { MUTED }),
    );
    if selected {
        painter.circle_filled(center, 4.0, ACCENT_TEXT);
    }
    let top = rect.min + vec2(TEXT_OFFSET, 12.0);
    let second = top + vec2(0.0, title.size().y + 3.0);
    painter.galley(top, title, INK);
    painter.galley(second, subtitle, LIGHT_MUTED);
    focus_ring(ui, &hit, 8);
    hit.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl Studio {
    pub(super) fn guide_popup(&mut self, ctx: &egui::Context) {
        let Some(mut guide) = self.guide.take() else {
            return;
        };
        let mut finished = false;
        let busy = self.model_task.is_some();
        let width = (ctx.screen_rect().width() - 80.0).clamp(280.0, 620.0);
        egui::Modal::new("first-run-guide".into())
            .frame(Frame::new().fill(PAPER).stroke(Stroke::new(1.0_f32, LINE)).corner_radius(16).inner_margin(Margin::same(24)))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(semibold(&format!("Шаг {} из 4", guide.step + 1), 14.0, ACCENT_TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        finished = ui.add_enabled(!busy, action("Пропустить", ButtonTone::Quiet, vec2(0.0, 32.0))).clicked();
                    });
                });
                ui.add_space(8.0);
                let lesson = LESSONS.get(guide.step);
                ui.label(semibold(lesson.map_or("Выберите модель распознавания", |l| l.title), 26.0, INK));
                let text = lesson.map_or("Модель понадобится для первой расшифровки. Позже выбор можно изменить в настройках.", |l| l.text);
                ui.label(RichText::new(text).size(16.0).color(LIGHT_MUTED));
                ui.add_space(14.0);

                if let Some(lesson) = lesson {
                    guide.show_lesson(ui, lesson);
                } else {
                    for (model, detail) in [
                        (RecognitionModel::Rnnt, "Русский и английский · около 1 ГБ"),
                        (RecognitionModel::Multilingual, "21 язык · 802 МБ"),
                    ] {
                        let installed = model.installed(&self.settings.model_location(&self.root, model));
                        let detail = if installed { format!("{detail} · установлена") } else { detail.to_owned() };
                        ui.add_enabled_ui(!busy, |ui| {
                            if model_choice(ui, model, &detail, guide.model == model).clicked() {
                                guide.model = model;
                                guide.attempted = false;
                            }
                        });
                    }
                    if let Some(task) = &self.model_task {
                        ui.horizontal(|ui| { ui.spinner(); ui.label(format!("Установка модели · {:.1} МБ", task.downloaded_mb())); });
                    } else if guide.attempted {
                        if let Some(error) = &self.error { ui.colored_label(ERROR, error); }
                    }
                }
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if guide.step > 0 && ui.add_enabled(!busy, secondary("Назад")).clicked() { guide.step -= 1; }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let installed = guide.model.installed(&self.settings.model_location(&self.root, guide.model));
                        let label = if lesson.is_some() { "Далее" } else if installed { "Начать работу" } else { "Установить модель" };
                        if ui.add_enabled(!busy && (lesson.is_some() || self.pending == 0), action(label, ButtonTone::Selected, vec2(128.0, BUTTON_HEIGHT))).clicked() {
                            if lesson.is_some() { guide.step += 1; }
                            else if installed {
                                self.settings.recognition.model = guide.model;
                                self.choose_available_model();
                                finished = true;
                            } else {
                                guide.attempted = true;
                                self.change_installation(guide.model, self.settings.models(&self.root), false);
                            }
                        }
                    });
                });
            });
        if finished {
            self.settings.guide_completed = true;
            self.save_settings();
        } else {
            self.guide = Some(guide);
        }
    }
}
