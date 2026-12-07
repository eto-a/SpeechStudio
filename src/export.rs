use crate::{
    project::{self, Project},
    video,
};
use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, ImageBuffer, RgbaImage, codecs::jpeg::JpegEncoder, imageops::FilterType,
};
use printpdf::{
    Color, FontId, Mm, Op, ParsedFont, PdfDocument, PdfPage, PdfSaveOptions, Point, Pt, RawImage,
    RawImageData, RawImageFormat, Rgb, TextItem, XObjectTransform,
};
use std::{fmt::Write, fs, path::Path};

const FONT: &[u8] = include_bytes!("../assets/caldera/StudioBody.ttf");
const PAGE_WIDTH: f32 = 595.28;
const PAGE_HEIGHT: f32 = 841.89;
const MARGIN: f32 = 45.0;
const TEXT_WIDTH: f32 = PAGE_WIDTH - MARGIN * 2.0;
const MAX_FRAMES: usize = 96;

pub fn write(project: &Project, path: &Path, extension: &str) -> Result<()> {
    match extension {
        "pdf" | "html" => {
            let frames = illustrations(project)?;
            let bytes = if extension == "pdf" {
                pdf(project, frames)?
            } else {
                html(project, frames)?.into_bytes()
            };
            fs::write(path, bytes)?;
        }
        "md" => {
            let mut text = format!("# {}\n\n", project.name.replace(['\r', '\n'], " "));
            for segment in &project.segments {
                let _ = writeln!(
                    text,
                    "**{}**  \n{}\n",
                    project::short_time(segment.start),
                    segment.text
                );
            }
            fs::write(path, text)?;
        }
        _ => project::export(project, path, extension)?,
    }
    Ok(())
}

struct Illustration {
    index: usize,
    timestamp: f64,
    image: DynamicImage,
}

fn illustrations(project: &Project) -> Result<Vec<Illustration>> {
    let Some(path) = project.video.as_deref() else {
        return Ok(Vec::new());
    };
    let count = project.segments.len().min(MAX_FRAMES);
    let mut points = Vec::new();
    if count == 0 {
        points.push((0, 0.0));
    }
    for i in 0..count {
        let index = i * (project.segments.len() - 1) / (count - 1).max(1);
        let segment = &project.segments[index];
        points.push((
            index,
            ((segment.start + segment.end) / 2.0).clamp(0.0, (project.duration - 0.05).max(0.0)),
        ));
    }

    let times = points.iter().map(|(_, time)| *time).collect::<Vec<_>>();
    let decoded = video::extract_frames(path, &times)
        .context("Не удалось извлечь кадры из исходного видео")?;
    points
        .into_iter()
        .zip(decoded)
        .map(|((index, _), frame)| {
            let timestamp = frame.position;
            let rgba: RgbaImage =
                ImageBuffer::from_raw(frame.width as u32, frame.height as u32, frame.rgba)
                    .context("Некорректный кадр видео")?;
            Ok(Illustration {
                index,
                timestamp,
                image: DynamicImage::ImageRgba8(rgba).resize(640, 380, FilterType::Triangle),
            })
        })
        .collect()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html(project: &Project, frames: Vec<Illustration>) -> Result<String> {
    let title = escape(&project.name);
    let duration = project::short_time(project.duration);
    let kind = if project.video.is_some() {
        "Видеозапись"
    } else {
        "Аудиозапись"
    };
    let mut document = format!(
        r#"<!doctype html>
<html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title><style>
*{{box-sizing:border-box}} body{{margin:0;background:#eff2ef;color:#202b29;font:16px/1.55 "Segoe UI",system-ui,sans-serif}}
main{{margin:clamp(0px,4vw,48px) auto;max-width:980px;background:#fff;padding:clamp(22px,6vw,72px);min-height:85vh}}
header{{border-top:4px solid #347464;padding-top:20px;margin-bottom:32px}} header p,figure,p{{margin:0}}
header p,time,figcaption{{color:#43665e;font-size:14px;font-variant-numeric:tabular-nums}}
h1{{font-size:clamp(32px,5vw,56px);line-height:1.12;letter-spacing:-.035em;margin:12px 0;overflow-wrap:anywhere}}
article{{display:grid;grid-template-columns:58px minmax(0,1fr);align-items:start;gap:12px 20px;padding:20px 0;border-top:1px solid #d5dfda;break-inside:avoid}}
article:has(figure){{grid-template-columns:58px minmax(0,1fr) 132px}}
time{{padding-top:3px;font-weight:600}}article p{{white-space:pre-wrap;overflow-wrap:anywhere;font-size:17px}}
figure{{text-align:right}}img{{display:block;max-width:100%;max-height:150px;height:auto;width:auto;margin-left:auto}}
figcaption{{font-size:12px;margin-top:5px}}
@media(max-width:600px){{main{{margin:0}}article,article:has(figure){{grid-template-columns:48px minmax(0,1fr);gap:10px}}figure{{grid-column:2;text-align:left}}img{{margin:0}}}}
@media print{{body{{background:white}}main{{max-width:none;margin:0;padding:0}}@page{{margin:17mm}}}}
</style></head><body><main><header><p>Расшифровка</p><h1>{title}</h1><p>{kind} · {duration}</p></header>
"#
    );
    let mut frames = frames.into_iter().peekable();
    for (index, segment) in project.segments.iter().enumerate() {
        let _ = writeln!(
            document,
            "<article><time>{}</time><p>{}</p>",
            project::short_time(segment.start),
            escape(&segment.text)
        );
        if frames.peek().is_some_and(|frame| frame.index == index) {
            write_html_frame(&mut document, frames.next().unwrap())?;
        }
        document.push_str("</article>\n");
    }
    if project.segments.is_empty() {
        document.push_str("<p>Нет распознанных фрагментов.</p>");
        if let Some(frame) = frames.next() {
            write_html_frame(&mut document, frame)?;
        }
    }
    document.push_str("</main></body></html>\n");
    Ok(document)
}

fn write_html_frame(document: &mut String, frame: Illustration) -> Result<()> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 83).encode_image(&frame.image)?;
    let timestamp = project::short_time(frame.timestamp);
    let _ = writeln!(
        document,
        "<figure><img alt=\"Кадр из видео на {timestamp}\" src=\"data:image/jpeg;base64,{}\"><figcaption>Кадр · {timestamp}</figcaption></figure>",
        STANDARD.encode(jpeg)
    );
    Ok(())
}

fn pdf(project: &Project, frames: Vec<Illustration>) -> Result<Vec<u8>> {
    let mut report = Report::new(&project.name)?;
    report.rule(2.2);
    report.y -= 14.0;
    report.line("Расшифровка", 10.0, true);
    for line in wrap(&report.face, &project.name, 28.0, TEXT_WIDTH) {
        report.line(&line, 28.0, false);
    }
    let kind = if project.video.is_some() {
        "Видеозапись"
    } else {
        "Аудиозапись"
    };
    report.line(
        &format!("{kind} · {}", project::short_time(project.duration)),
        11.0,
        true,
    );
    report.y -= 20.0;
    let mut frames = frames.into_iter().peekable();
    for (index, segment) in project.segments.iter().enumerate() {
        let frame = frames.next_if(|frame| frame.index == index);
        report.segment(&project::short_time(segment.start), &segment.text, frame);
    }
    if project.segments.is_empty() {
        report.segment("", "Нет распознанных фрагментов.", frames.next());
    }
    report.finish_page();
    let options = PdfSaveOptions {
        subset_fonts: false,
        image_optimization: None,
        ..PdfSaveOptions::default()
    };
    Ok(report
        .document
        .with_pages(report.pages)
        .save(&options, &mut Vec::new()))
}

struct Report {
    document: PdfDocument,
    face: ttf_parser::Face<'static>,
    font: FontId,
    pages: Vec<PdfPage>,
    ops: Vec<Op>,
    y: f32,
}

impl Report {
    fn new(title: &str) -> Result<Self> {
        let mut document = PdfDocument::new(title);
        let font = ParsedFont::from_bytes(FONT, 0, &mut Vec::new())
            .context("Не удалось встроить шрифт PDF")?;
        let font = document.add_font(&font);
        let face =
            ttf_parser::Face::parse(FONT, 0).context("Не удалось прочитать метрики шрифта")?;
        Ok(Self {
            document,
            face,
            font,
            pages: Vec::new(),
            ops: Vec::new(),
            y: PAGE_HEIGHT - MARGIN,
        })
    }

    fn ensure_space(&mut self, height: f32) {
        if self.y - height < 58.0 {
            self.finish_page();
        }
    }

    fn line(&mut self, text: &str, size: f32, accent: bool) {
        let height = size * 1.4;
        self.ensure_space(height);
        self.y -= size;
        text_line(
            &mut self.ops,
            &self.font,
            text,
            MARGIN,
            self.y,
            size,
            accent,
        );
        self.y -= height - size;
    }

    fn rule(&mut self, weight: f32) {
        let color = if weight > 1.0 {
            (0.20, 0.45, 0.39)
        } else {
            (0.82, 0.87, 0.84)
        };
        let points = [MARGIN, PAGE_WIDTH - MARGIN].map(|x| printpdf::LinePoint {
            p: Point {
                x: Pt(x),
                y: Pt(self.y),
            },
            bezier: false,
        });
        self.ops.extend([
            Op::SetOutlineColor {
                col: Color::Rgb(Rgb::new(color.0, color.1, color.2, None)),
            },
            Op::SetOutlineThickness { pt: Pt(weight) },
            Op::DrawLine {
                line: printpdf::Line {
                    points: points.into(),
                    is_closed: false,
                },
            },
        ]);
    }

    fn segment(&mut self, time: &str, text: &str, frame: Option<Illustration>) {
        const GUTTER: f32 = 52.0;
        const IMAGE_WIDTH: f32 = 105.0;
        let x = MARGIN + GUTTER;
        let width = TEXT_WIDTH
            - GUTTER
            - if frame.is_some() {
                IMAGE_WIDTH + 14.0
            } else {
                0.0
            };
        let lines = wrap(&self.face, text, 11.5, width);
        let image_size = frame.as_ref().map(|f| {
            let scale = (IMAGE_WIDTH / f.image.width() as f32).min(106.0 / f.image.height() as f32);
            (scale, f.image.height() as f32 * scale)
        });
        let image_height = image_size.map_or(0.0, |(_, h)| h + 15.0);
        let height = (lines.len().max(1) as f32 * 16.0).max(image_height);
        self.ensure_space((height + 26.0).min(PAGE_HEIGHT - MARGIN - 58.0));
        self.rule(0.6);
        self.y -= 12.0;
        let top = self.y;
        let page = self.pages.len();
        text_line(
            &mut self.ops,
            &self.font,
            time,
            MARGIN,
            top - 11.5,
            10.0,
            true,
        );
        if let (Some(frame), Some((scale, h))) = (frame, image_size) {
            let left = PAGE_WIDTH - MARGIN - IMAGE_WIDTH;
            text_line(
                &mut self.ops,
                &self.font,
                &format!("Кадр · {}", project::short_time(frame.timestamp)),
                left,
                top - h - 11.0,
                8.5,
                true,
            );
            self.figure(frame, left, top - h, scale);
        }
        for line in lines {
            self.ensure_space(16.0);
            text_line(
                &mut self.ops,
                &self.font,
                &line,
                x,
                self.y - 11.5,
                11.5,
                false,
            );
            self.y -= 16.0;
        }
        if self.pages.len() == page {
            self.y = self.y.min(top - image_height.max(16.0));
        }
        self.y -= 14.0;
    }

    fn figure(&mut self, frame: Illustration, x: f32, y: f32, scale: f32) {
        let image = frame.image.to_rgb8();
        let (width, height) = (image.width() as usize, image.height() as usize);
        let id = self.document.add_image(&RawImage {
            pixels: RawImageData::U8(image.into_raw()),
            width,
            height,
            data_format: RawImageFormat::RGB8,
            tag: Vec::new(),
        });
        self.ops.push(Op::UseXobject {
            id,
            transform: XObjectTransform {
                translate_x: Some(Pt(x)),
                translate_y: Some(Pt(y)),
                scale_x: Some(scale),
                scale_y: Some(scale),
                dpi: Some(72.0),
                ..Default::default()
            },
        });
    }

    fn finish_page(&mut self) {
        text_line(
            &mut self.ops,
            &self.font,
            "Note with GigaAM",
            MARGIN,
            32.0,
            9.0,
            true,
        );
        text_line(
            &mut self.ops,
            &self.font,
            &(self.pages.len() + 1).to_string(),
            PAGE_WIDTH - MARGIN - 18.0,
            32.0,
            9.0,
            true,
        );
        self.pages.push(PdfPage::new(
            Mm(210.0),
            Mm(297.0),
            std::mem::take(&mut self.ops),
        ));
        self.y = PAGE_HEIGHT - MARGIN;
    }
}

fn text_line(
    ops: &mut Vec<Op>,
    font: &FontId,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    accent: bool,
) {
    let (r, g, b) = if accent {
        (0.22, 0.36, 0.29)
    } else {
        (0.11, 0.14, 0.17)
    };
    ops.extend([
        Op::StartTextSection,
        Op::SetFillColor {
            col: Color::Rgb(Rgb::new(r, g, b, None)),
        },
        Op::SetFontSize {
            size: Pt(size),
            font: font.clone(),
        },
        Op::SetTextCursor {
            pos: Point { x: Pt(x), y: Pt(y) },
        },
        Op::WriteText {
            items: vec![TextItem::Text(text.to_owned())],
            font: font.clone(),
        },
        Op::EndTextSection,
    ]);
}

fn wrap(face: &ttf_parser::Face<'_>, text: &str, size: f32, max_width: f32) -> Vec<String> {
    let factor = size / f32::from(face.units_per_em());
    let advance = |ch| {
        face.glyph_index(ch)
            .and_then(|id| face.glyph_hor_advance(id))
            .map_or(size * 0.6, |width| f32::from(width) * factor)
    };
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut width = 0.0;
        for word in paragraph.split_whitespace() {
            let word_width = word.chars().map(advance).sum::<f32>();
            if !line.is_empty() && width + advance(' ') + word_width > max_width {
                lines.push(std::mem::take(&mut line));
                width = 0.0;
            }
            if !line.is_empty() {
                line.push(' ');
                width += advance(' ');
            }
            for ch in word.chars() {
                let span = advance(ch);
                if width + span > max_width && !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    width = 0.0;
                }
                line.push(ch);
                width += span;
            }
        }
        lines.push(line);
    }
    lines
}
