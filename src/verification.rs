use crate::{audio, export, playback, project, recognition, video};
use std::path::PathBuf;

pub(crate) fn verify_playback(
    wav: &std::path::Path,
    report: &std::path::Path,
) -> anyhow::Result<()> {
    use anyhow::ensure;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    let player = playback::Playback::new(|| {});
    let wait = |label, predicate: &dyn Fn(playback::State) -> bool| -> anyhow::Result<u128> {
        let start = Instant::now();
        loop {
            if let Some(error) = player.take_error() {
                anyhow::bail!("{label}: {error}");
            }
            if predicate(player.state()) {
                return Ok(start.elapsed().as_millis());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                "{label} timed out"
            );
            thread::sleep(Duration::from_millis(5));
        }
    };
    player.start(wav, 0.0, true, 1.0, 0.0);
    let initial = wait("initial playback", &|state| {
        state.ready && state.position > 0.035
    })?;
    player.toggle();
    thread::sleep(Duration::from_millis(80));
    let paused = player.state().position;
    thread::sleep(Duration::from_millis(120));
    ensure!(
        !player.playing() && (player.state().position - paused).abs() < 0.04,
        "Playback moved while paused"
    );

    let mut resume_ms = Vec::new();
    let mut seek_ms = Vec::new();
    for target in [1.50, 0.45, 2.40, 0.15, 3.20] {
        player.start(wav, target, false, 1.0, 0.0);
        seek_ms.push(wait("paused seek", &|state| {
            state.ready && (state.position - target).abs() < 0.06
        })?);
        player.toggle();
        resume_ms.push(wait("resume", &|state| state.position > target + 0.035)?);
        player.toggle();
        thread::sleep(Duration::from_millis(40));
    }
    player.clear();
    ensure!(!player.state().loaded, "Track was not cleared");

    std::fs::write(
        report,
        serde_json::to_string_pretty(&serde_json::json!({
            "play_clock_started_ms": initial,
            "paused_clock_stable": true,
            "seek_while_paused_ms": seek_ms,
            "resume_clock_started_ms": resume_ms,
        }))?,
    )?;
    Ok(())
}

pub(crate) fn smoke_test(root: &std::path::Path, media: &std::path::Path) -> anyhow::Result<()> {
    let dir = project::data_dir(root);
    std::fs::create_dir_all(&dir)?;
    let settings = project::Settings::load(root)?;
    let mut engine = recognition::Recognizer::load(
        &settings.model_location(root, settings.recognition.model),
        settings.recognition,
    )?;
    let decoded = dir.join(format!("smoke-{}.wav", project::id()));
    let recording = audio::prepare(media, &decoded, root);
    if decoded.exists() {
        std::fs::remove_file(decoded)?;
    }
    let recording = recording?;
    let segments = engine.transcribe(&recording.samples, |_, _| {})?;
    let text = project::transcript(&segments);
    anyhow::ensure!(!text.is_empty(), "Пустая расшифровка");
    println!("{text}");
    Ok(())
}

pub(crate) fn verify_route(
    root: &std::path::Path,
    media: &PathBuf,
    out: &PathBuf,
) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use std::fs;
    ensure!(
        std::env::var_os("SPEECH_STUDIO_DATA").is_some(),
        "Set an isolated test data directory"
    );
    fs::create_dir_all(out)?;
    let playback = out.join("playback.wav");
    let recording = audio::prepare(media, &playback, root)?;
    let settings = project::Settings::load(root)?;
    let mut engine = recognition::Recognizer::load(
        &settings.model_location(root, settings.recognition.model),
        settings.recognition,
    )?;
    let mut segments = engine.transcribe(&recording.samples, |_, _| {})?;
    let recognized = project::transcript(&segments);
    ensure!(
        segments.windows(2).all(|pair| pair[0].end <= pair[1].start),
        "Timestamp overlap"
    );
    segments
        .first_mut()
        .context("Missing segment")?
        .text
        .push_str(" [проверено]");
    let draft = project::Project {
        id: project::id(),
        name: "Проверка установленного приложения".into(),
        source: playback,
        duration: recording.duration,
        segments,
        waveform: audio::waveform(&recording.samples),
        video: video::looks_like_video(media).then(|| media.clone()),
    };
    project::save(root, std::slice::from_ref(&draft))?;
    let restored = project::load(root)?
        .pop()
        .context("Saved project is missing")?;
    ensure!(
        restored.id == draft.id && restored.segments[0].text.ends_with("[проверено]"),
        "Edit was not restored"
    );
    for extension in ["txt", "srt", "vtt", "md", "html", "pdf"] {
        let path = out.join(format!("transcript.{extension}"));
        export::write(&restored, &path, extension)?;
        if extension == "pdf" {
            ensure!(fs::read(&path)?.starts_with(b"%PDF-"), "Invalid PDF");
        } else {
            let text = fs::read_to_string(path)?;
            ensure!(text.contains("[проверено]"), "Missing edit in export");
            if extension == "html" && restored.video.is_some() {
                ensure!(
                    text.contains("data:image/jpeg;base64,"),
                    "HTML has no embedded frames"
                );
            }
        }
    }
    fs::write(
        out.join("verification.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "app_version": env!("CARGO_PKG_VERSION"), "installed": root.join("installed.txt").is_file(),
            "model": settings.recognition.model.label(), "compute": settings.recognition.device.label(),
            "input": media.file_name().map(|name| name.to_string_lossy()), "transcript": recognized, "segments": restored.segments.len(),
            "exports": ["TXT", "SRT", "VTT", "MD", "HTML", "PDF"]
        }))?,
    )?;
    Ok(())
}
