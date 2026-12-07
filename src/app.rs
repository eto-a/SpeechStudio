use crate::{ui, verification, video};
use std::path::PathBuf;

pub(crate) fn run() -> anyhow::Result<()> {
    let root = std::env::var_os("SPEECH_STUDIO_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|path| path.parent().map(PathBuf::from))
                .filter(|directory| {
                    directory.join("installed.txt").is_file() || directory.join("models").is_dir()
                })
        })
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--smoke-test") {
        let media = args
            .get(1)
            .ok_or_else(|| anyhow::anyhow!("Expected a media file"))?;
        return verification::smoke_test(&root, media.as_ref());
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--verify-playback-transitions")
    {
        anyhow::ensure!(args.len() == 3, "Expected long WAV and JSON output paths");
        return verification::verify_playback(&PathBuf::from(&args[1]), &PathBuf::from(&args[2]));
    }
    if args.first().is_some_and(|arg| arg == "--verify-video") {
        let input = args
            .get(1)
            .ok_or_else(|| anyhow::anyhow!("Expected an MP4 path"))?;
        let output = args
            .get(2)
            .ok_or_else(|| anyhow::anyhow!("Expected an output directory"))?;
        return video::verify(input.as_ref(), output.as_ref());
    }
    if args.first().is_some_and(|arg| arg == "--verify-route") {
        anyhow::ensure!(args.len() == 3, "Expected media and output directory");
        return verification::verify_route(&root, &args[1].clone().into(), &args[2].clone().into());
    }
    let proof = if args.first().is_some_and(|arg| arg == "--capture-ui") {
        Some(PathBuf::from(
            args.get(1)
                .ok_or_else(|| anyhow::anyhow!("Expected a PNG path"))?,
        ))
    } else {
        None
    };
    let proof_section = proof
        .as_ref()
        .and_then(|_| args.get(2))
        .map(|section| section.to_string_lossy().into_owned());
    let proof_file = if matches!(
        proof_section.as_deref(),
        Some("processing" | "jobs" | "playback")
    ) {
        Some(PathBuf::from(
            args.get(3)
                .ok_or_else(|| anyhow::anyhow!("Expected a media file"))?,
        ))
    } else {
        None
    };

    let window_size = if proof_section
        .as_deref()
        .is_some_and(|section| section.starts_with("compact"))
    {
        [760.0, 580.0]
    } else {
        [1150.0, 790.0]
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size([760.0, 580.0])
            .with_icon(eframe::egui::IconData {
                rgba: include_bytes!("../installer/studio.rgba").to_vec(),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "Note with GigaAM",
        options,
        Box::new(move |cc| {
            Ok(Box::new(ui::Studio::new(
                &cc.egui_ctx,
                root,
                proof,
                proof_section
                    .as_deref()
                    .map(|section| section.strip_prefix("compact-").unwrap_or(section)),
                proof_file,
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}
