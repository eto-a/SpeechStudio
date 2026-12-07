use super::*;

const ROW_INSET: i8 = 6;
const ROW_RADIUS: u8 = 8;

impl Studio {
    pub(super) fn transcript(&mut self, ui: &mut Ui, index: Option<usize>, frame: &eframe::Frame) {
        let project = match index {
            Some(index) => &self.projects[index],
            None => self.active.as_ref().expect("active preview"),
        };
        let project_id = project.id.clone();
        let (source, name, duration, waveform, video_path) = (
            project.source.clone(),
            project.name.clone(),
            project.duration,
            project.waveform.clone(),
            project.video.clone(),
        );
        let position = self.scrub.unwrap_or(self.last_position);
        let fullscreen = self.video_fullscreen;
        let caption = project
            .segments
            .iter()
            .find(|segment| position >= segment.start && position < segment.end)
            .filter(|segment| !segment.text.trim().is_empty())
            .cloned();
        if !self.video_fullscreen {
            let header_size = if ui.available_width() < 660.0 {
                22.0
            } else {
                28.0
            };
            ui.horizontal(|ui| {
                let export_width = menu_button_width(ui, "Экспорт…");
                let title_width = if index.is_some() {
                    ui.available_width() - export_width - ui.spacing().item_spacing.x
                } else {
                    ui.available_width()
                };
                ui.allocate_ui_with_layout(
                    vec2(title_width.max(1.0), BUTTON_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(title_width.max(1.0));
                        ui.label(line_layout(
                            ui,
                            &name,
                            semibold_font(header_size),
                            INK,
                            title_width.max(1.0),
                        ))
                        .on_hover_text(&name);
                    },
                );
                if let Some(index) = index {
                    self.export_menu(ui, index, frame, export_width, ButtonTone::Secondary);
                }
            });
            if index.is_none() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 21.0;
                    ui.add(egui::Spinner::new().size(14.0).color(ACCENT_TEXT));
                    if let Some((done, all)) = self
                        .jobs
                        .iter()
                        .find(|job| {
                            self.active
                                .as_ref()
                                .is_some_and(|active| active.id == job.id)
                        })
                        .and_then(|job| job.progress)
                    {
                        ui.label(semibold(
                            &format!("Распознаём · {done} из {all} фрагментов"),
                            13.0,
                            ACCENT_TEXT,
                        ));
                    } else {
                        ui.label(semibold(&self.status, 13.0, ACCENT_TEXT));
                    }
                });
            } else {
                ui.label(
                    RichText::new("Готово · правки сохраняются автоматически")
                        .size(12.0)
                        .color(MUTED),
                );
            }
            ui.add_space(6.0);
        }
        self.media_controls(
            ui,
            &source,
            duration,
            &waveform,
            video_path.as_deref(),
            caption.as_ref(),
        );

        if fullscreen || self.video_fullscreen {
            return;
        }
        ui.add_space(8.0);
        self.transcript_toolbar(ui, index.is_some());

        let needle = self.filter.to_lowercase();
        let segment_position = self.position(duration);
        let edit_timing = self.edit_timing && index.is_some();
        let segments = match index {
            Some(index) => &mut self.projects[index].segments,
            None => &mut self.active.as_mut().expect("active preview").segments,
        };
        let mut seek = None;
        let mut changed = false;
        let mut shown = 0;
        ui.add_space(5.0);
        let layout = &mut self.segment_layout;
        egui::ScrollArea::vertical()
            .id_salt(("transcript-segments", &project_id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                layout.prepare(
                    &project_id,
                    ui.available_width(),
                    index.is_some(),
                    edit_timing,
                    segments.len(),
                );
                let visible = ui.clip_rect().expand(110.0);
                let default_height = if edit_timing { 104.0 } else { 60.0 };
                for (i, segment) in segments.iter_mut().enumerate() {
                    if self.editing_segment != Some(i)
                        && !needle.is_empty()
                        && !segment.text.to_lowercase().contains(&needle)
                    {
                        continue;
                    }
                    shown += 1;
                    let top = ui.next_widget_position().y;
                    let height = layout.heights[i].unwrap_or(default_height);
                    if top + height < visible.top() || top > visible.bottom() {
                        ui.add_space(height);
                        continue;
                    }
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .id_salt(i)
                            .sense(egui::Sense::click()),
                        |ui| {
                            let hit = ui
                                .response()
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            hit.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    format!(
                                        "Воспроизвести с {}",
                                        project::short_time(segment.start)
                                    ),
                                )
                            });
                            if hit.clicked() {
                                seek = Some(segment.start);
                            }
                            let current =
                                segment_position >= segment.start && segment_position < segment.end;
                            let highlight = motion_fraction(
                                ui,
                                ui.id().with(("current-phrase", &project_id)),
                                current,
                            );
                            let row = Frame::new()
                                .fill(
                                    (if hit.hovered() { NEUTRAL } else { PAPER })
                                        .lerp_to_gamma(PALE, highlight),
                                )
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    PAPER.lerp_to_gamma(ACCENT, highlight),
                                ))
                                .inner_margin(Margin::same(ROW_INSET))
                                .corner_radius(ROW_RADIUS);
                            row.show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = f32::from(ROW_INSET);
                                ui.set_min_width(ui.available_width());
                                let row_height = BUTTON_HEIGHT;
                                ui.allocate_ui_with_layout(
                                    vec2(ui.available_width(), row_height),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        let ts = project::short_time(segment.start);
                                        timestamp_label(ui, &ts);
                                        let editing =
                                            index.is_some() && self.editing_segment == Some(i);
                                        let action_width = ui
                                            .painter()
                                            .layout_no_wrap(
                                                "Изменить".into(),
                                                semibold_font(14.0),
                                                INK,
                                            )
                                            .size()
                                            .x
                                            .ceil()
                                            + 2.0 * ui.spacing().button_padding.x
                                            + 4.0;
                                        let width = if index.is_some() {
                                            ui.available_width()
                                                - action_width
                                                - ui.spacing().item_spacing.x
                                        } else {
                                            ui.available_width()
                                        };
                                        let editor_id = ui.make_persistent_id("phrase-text");
                                        let size = vec2(width.max(1.0), BUTTON_HEIGHT);
                                        if editing {
                                            changed |= ui
                                                .add_sized(
                                                    size,
                                                    TextEdit::multiline(&mut segment.text)
                                                        .id(editor_id)
                                                        .margin(Margin::symmetric(8, 4))
                                                        .vertical_align(Align::Center)
                                                        .desired_rows(1)
                                                        .hint_text("Введите текст фразы"),
                                                )
                                                .changed();
                                        } else {
                                            let label = if segment.text.is_empty() {
                                                "Пустая фраза"
                                            } else {
                                                &segment.text
                                            };
                                            ui.allocate_ui_with_layout(
                                                size,
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_width(size.x);
                                                    if ui
                                                        .add(
                                                            egui::Label::new(label)
                                                                .selectable(true)
                                                                .wrap(),
                                                        )
                                                        .on_hover_cursor(
                                                            egui::CursorIcon::PointingHand,
                                                        )
                                                        .clicked()
                                                    {
                                                        seek = Some(segment.start);
                                                    }
                                                },
                                            );
                                        }
                                        if index.is_some()
                                            && ui
                                                .add(action(
                                                    if editing {
                                                        "Готово"
                                                    } else {
                                                        "Изменить"
                                                    },
                                                    if editing {
                                                        ButtonTone::Selected
                                                    } else {
                                                        ButtonTone::Quiet
                                                    },
                                                    vec2(action_width, BUTTON_HEIGHT),
                                                ))
                                                .clicked()
                                        {
                                            self.editing_segment =
                                                if editing { None } else { Some(i) };
                                            if !editing {
                                                ui.memory_mut(|m| m.request_focus(editor_id));
                                            }
                                        }
                                    },
                                );
                                if edit_timing {
                                    ui.add_space(2.0);
                                    changed |= timing_fields(ui, segment, duration);
                                }
                            });
                            focus_ring(ui, &hit, ROW_RADIUS);
                        },
                    );
                    layout.heights[i] = Some((ui.next_widget_position().y - top).max(1.0));
                }
                if shown == 0 {
                    ui.label(
                        RichText::new(if needle.is_empty() && index.is_none() {
                            "Фразы появятся здесь по мере распознавания."
                        } else if needle.is_empty() {
                            "В записи нет распознанных фраз."
                        } else {
                            "Нет фраз с таким запросом."
                        })
                        .color(MUTED),
                    );
                }
            });
        if changed {
            self.save();
        }
        if let Some(pos) = seek {
            self.play(&source, pos);
        }
    }

    fn transcript_toolbar(&mut self, ui: &mut Ui, editable: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let width = (ui.available_width() - 180.0).clamp(125.0, 245.0);
            ui.add_sized(
                [width, BUTTON_HEIGHT],
                TextEdit::singleline(&mut self.filter)
                    .vertical_align(Align::Center)
                    .margin(Margin::symmetric(12, 0))
                    .hint_text("Найти в расшифровке"),
            );
            if editable {
                ui.scope(|ui| {
                    ui.spacing_mut().icon_width = 16.0;
                    ui.spacing_mut().icon_spacing = 8.0;
                    let widgets = &mut ui.visuals_mut().widgets;
                    for style in [
                        &mut widgets.inactive,
                        &mut widgets.hovered,
                        &mut widgets.active,
                    ] {
                        style.corner_radius = CornerRadius::same(3);
                        style.bg_stroke = Stroke::new(1.0_f32, MUTED);
                    }
                    ui.checkbox(&mut self.edit_timing, "Править таймкоды");
                });
            }
        });
    }

    pub(super) fn export_menu(
        &mut self,
        ui: &mut Ui,
        index: usize,
        _frame: &eframe::Frame,
        width: f32,
        tone: ButtonTone,
    ) {
        if ui
            .add_enabled(
                self.export_task.is_none(),
                action("Экспорт…", tone, vec2(width, BUTTON_HEIGHT)),
            )
            .clicked()
        {
            self.export_picker = Some(index);
        }
    }
}

fn timing_fields(ui: &mut Ui, segment: &mut Segment, duration: f64) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.spacing_mut().interact_size.y = 30.0;
        let mut field = |label, value: &mut f64, range: std::ops::RangeInclusive<f64>| {
            ui.label(RichText::new(label).size(13.0).color(MUTED));
            ui.add_sized(
                vec2(84.0, 30.0),
                egui::DragValue::new(value)
                    .range(range)
                    .speed(0.025)
                    .fixed_decimals(2)
                    .suffix(" с"),
            )
            .changed()
        };
        let start = field(
            "Начало",
            &mut segment.start,
            0.0..=(segment.end - 0.01).max(0.0),
        );
        field(
            "Конец",
            &mut segment.end,
            (segment.start + 0.01).min(duration)..=duration,
        ) || start
    })
    .inner
}

fn timestamp_label(ui: &mut Ui, time: &str) {
    let digits = ui
        .painter()
        .layout_no_wrap(time.to_owned(), semibold_font(14.0), INK);
    let triangle_width = 9.0;
    let gap = 6.0;
    let width = triangle_width + gap + digits.mesh_bounds.width();
    let (rect, _) = ui.allocate_exact_size(
        vec2((width + 20.0).max(78.0), BUTTON_HEIGHT),
        egui::Sense::hover(),
    );
    let center = rect.center();
    let left = center.x - width * 0.5;
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(left, center.y - 5.0),
            egui::pos2(left + triangle_width, center.y),
            egui::pos2(left, center.y + 5.0),
        ],
        INK,
        Stroke::NONE,
    ));
    let origin = egui::pos2(
        left + triangle_width + gap - digits.mesh_bounds.left(),
        center.y - digits.mesh_bounds.center().y,
    );
    ui.painter().galley(origin, digits, INK);
}
