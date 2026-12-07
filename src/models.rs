mod package;
use crate::project::{self, RecognitionModel};
use anyhow::{Context, ensure};
use std::os::windows::{fs::MetadataExt, process::CommandExt};
use std::{fs, io::Read, path::Path, process::Command};

pub const ALL: [RecognitionModel; 3] = [
    RecognitionModel::Rnnt,
    RecognitionModel::Multilingual,
    RecognitionModel::Ctc,
];
const CDN: &str = "https://huggingface.co/voffkal/gigaam-multilingual-v2-onnx-int8/resolve/71b5b282d8f22012d83a85b7040467307893853f";

impl RecognitionModel {
    pub fn files(self) -> &'static [&'static str] {
        match self {
            Self::Ctc => &["mel.onnx", "ctc_encoder.onnx", "provenance.json"],
            Self::Rnnt => &[
                "mel.onnx",
                "rnnt_encoder.onnx",
                "rnnt_advance.onnx",
                "provenance.json",
            ],
            Self::Multilingual => &[
                "mel.onnx",
                "rnnt_encoder.onnx",
                "rnnt_advance.onnx",
                "e2e_vocab.json",
                "LICENSE",
            ],
        }
    }
}

fn download(
    stage: &Path,
    file: &str,
    url: &str,
    digest: Option<&str>,
    mut progress: impl FnMut(u64),
) -> anyhow::Result<u64> {
    let path = stage.join(file);
    let mut command = Command::new(
        std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .context("Windows")?
            .join("System32/curl.exe"),
    );
    command
        .args([
            "--disable",
            "--fail",
            "--location",
            "--silent",
            "--continue-at",
            "-",
            "--connect-timeout",
            "20",
            "--speed-limit",
            "1024",
            "--speed-time",
            "90",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--output",
        ])
        .arg(&path)
        .arg(url)
        .creation_flags(0x08000000);
    let mut retries = 0;
    let status = loop {
        let mut child = command.spawn()?;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            // On Windows directory metadata can lag while curl holds the file open.
            if let Ok(meta) = fs::File::open(&path).and_then(|file| file.metadata()) {
                progress(meta.len());
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
        };
        if retries == 3 || !matches!(status.code(), Some(6 | 7 | 18 | 28 | 52 | 55 | 56 | 92)) {
            break status;
        }
        retries += 1;
        std::thread::sleep(std::time::Duration::from_secs(retries));
    };
    ensure!(
        status.success(),
        "Не удалось скачать {file} (curl {status})."
    );
    let size = fs::metadata(&path)?.len();
    progress(size);
    if let Some(expected) = digest {
        let mut reader = fs::File::open(&path)?;
        let mut hash = hmac_sha256::Hash::new();
        let mut buf = [0; 65536];
        loop {
            let count = reader.read(&mut buf)?;
            if count == 0 {
                break;
            }
            hash.update(&buf[..count]);
        }
        let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        ensure!(actual == expected, "Ошибка проверки SHA-256 файла {file}.");
    }
    Ok(size)
}

pub fn install(
    model: RecognitionModel,
    directory: &Path,
    source: Option<&Path>,
    mut progress: impl FnMut(u64),
) -> anyhow::Result<()> {
    fs::create_dir_all(directory)?;
    let target = directory.join(model.layout().0);
    ensure!(
        !target.exists(),
        "Папка модели уже существует: {}",
        target.display()
    );
    let stage = directory.join(format!(".speech-install-{}", project::id()));
    fs::create_dir(&stage)?;
    let result = (|| {
        if let Some(source) = source {
            if source.is_file() {
                package::extract(model, source, &stage)?;
            } else {
                for file in model.files() {
                    fs::copy(source.join(file), stage.join(file))?;
                }
                for file in ["LICENSE", "GigaAM-LICENSE.txt"] {
                    if source.join(file).is_file() {
                        fs::copy(source.join(file), stage.join(file))?;
                    }
                }
            }
            let info: serde_json::Value = serde_json::from_slice(
                &fs::read(stage.join("provenance.json"))
                    .context("В комплекте отсутствует описание модели")?,
            )?;
            ensure!(
                info["revision"] == model.official_revision()
                    && info["weights_sha256"] == model.layout().3,
                "Выбрана другая модель."
            );
            ensure!(
                model.files().iter().all(|file| stage.join(file).is_file()),
                "В комплекте отсутствуют файлы {}.",
                model.label()
            );
        } else if model == RecognitionModel::Rnnt {
            let base = "https://huggingface.co/ai-babai/gigaam-v4-onnx/resolve/b383b237364db47ff2e0682cde51be5396c97b7b/rnnt/fp32";
            let mut completed = 0;
            for (file, digest) in [
                (
                    "rnnt_encoder.onnx",
                    "39aab161988e6aada5f7b5b6c26a883d735bd6556d329a263a02fdfc1d42a590",
                ),
                (
                    "rnnt_advance.onnx",
                    "d992302d83f03367202d4200cbdf2f74e65cb36d1e553f5ce330e73f26949b45",
                ),
            ] {
                completed += download(
                    &stage,
                    file,
                    &format!("{base}/v4_{file}"),
                    Some(digest),
                    |bytes| progress(completed + bytes),
                )?;
            }
            fs::write(
                stage.join("mel.onnx"),
                include_bytes!("../assets/gigaam-mel.onnx"),
            )?;
            fs::write(
                stage.join("provenance.json"),
                include_bytes!("../assets/rnnt-metadata.json"),
            )?;
            fs::write(
                stage.join("GigaAM-LICENSE.txt"),
                include_bytes!("../assets/GigaAM-LICENSE.txt"),
            )?;
        } else {
            ensure!(
                model == RecognitionModel::Multilingual,
                "Требуется папка исходной модели."
            );
            let mut completed = 0;
            for (file, digest) in [
                ("rnnt_encoder.onnx", Some(model.layout().3)),
                (
                    "rnnt_advance.onnx",
                    Some("33d5bf98eecd655f1507f09531a2cbfd53896c9a5200a356368643af49ec20b3"),
                ),
                (
                    "e2e_vocab.json",
                    Some("bb6d45fe0d6d5c3c5df0fb1a07c654b54039d4c664da84c347b8314b37d5b7e5"),
                ),
                ("LICENSE", None),
            ] {
                completed += download(&stage, file, &format!("{CDN}/{file}"), digest, |bytes| {
                    progress(completed + bytes)
                })?;
            }
            fs::write(
                stage.join("mel.onnx"),
                include_bytes!("../assets/gigaam-mel.onnx"),
            )?;
        }
        fs::rename(&stage, target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

pub fn uninstall(model: RecognitionModel, directory: &Path) -> anyhow::Result<()> {
    let parent = directory.canonicalize()?;
    let target = parent.join(model.layout().0);
    ensure!(
        fs::symlink_metadata(&target)?.file_attributes() & 0x400 == 0,
        "Папка модели является ссылкой."
    );
    ensure!(
        target.canonicalize()?.parent() == Some(parent.as_path()),
        "Путь вне каталога моделей."
    );
    for entry in fs::read_dir(&target)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("Неизвестный файл в папке модели")?;
        ensure!(
            entry.file_type()?.is_file()
                && (model.files().contains(&name)
                    || matches!(name, "LICENSE" | "GigaAM-LICENSE.txt" | "ctc.yaml")),
            "В папке модели есть посторонний файл: {name}"
        );
    }
    let retired = parent.join(format!(".speech-remove-{}", project::id()));
    fs::rename(&target, &retired)?;
    fs::remove_dir_all(&retired).with_context(|| format!("Очистка каталога {}", retired.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires the app distribution in SPEECH_TEST_MSI"]
    fn restore_removed_v4_models_from_distribution() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("speech-restore-{}", project::id()));
        let package = std::path::PathBuf::from(std::env::var("SPEECH_TEST_MSI")?);
        for model in [RecognitionModel::Ctc, RecognitionModel::Rnnt] {
            for _ in 0..2 {
                install(model, &root, Some(&package), |_| {})?;
                assert!(model.installed(&root));
                uninstall(model, &root)?;
                assert!(!model.installed(&root));
            }
        }
        fs::remove_dir(root)?;
        Ok(())
    }
    #[test]
    #[ignore = "Requires a multi-cabinet MSI in SPEECH_TEST_MSI"]
    fn restore_rnnt_across_msi_cabinets() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("speech-rnnt-restore-{}", project::id()));
        let package = std::path::PathBuf::from(std::env::var("SPEECH_TEST_MSI")?);
        let model = RecognitionModel::Rnnt;
        for _ in 0..2 {
            install(model, &root, Some(&package), |_| {})?;
            assert!(model.installed(&root));
            uninstall(model, &root)?;
            assert!(!model.installed(&root));
        }
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    #[ignore = "Downloads 802 MB and runs real CPU inference"]
    fn multilingual_round_trip() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("speech-model-qa-{}", project::id()));
        let model = RecognitionModel::Multilingual;
        let mut received = 0;
        install(model, &root, None, |bytes| received = bytes)?;
        assert!(
            received >= fs::metadata(root.join(model.layout().0).join("rnnt_encoder.onnx"))?.len()
        );
        assert!(model.installed(&root));
        let cfg = project::RecognitionOptions {
            model,
            ..Default::default()
        };
        let mut recognizer = crate::recognition::Recognizer::load(&root, cfg)?;
        let mut reader = hound::WavReader::open(std::env::var("SPEECH_TEST_WAV")?)?;
        let samples: Vec<_> = reader
            .samples::<i16>()
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|s| f32::from(s) / 32768.)
            .collect();
        let segments = recognizer.transcribe(&samples, |_, _| {})?;
        println!("{}", project::transcript(&segments));
        drop(recognizer);
        uninstall(model, &root)?;
        assert!(!model.installed(&root));
        fs::remove_dir(root)?;
        Ok(())
    }
}
