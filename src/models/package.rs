use crate::project::RecognitionModel;
use anyhow::{Context, Result, ensure};
use std::{fs, io, path::Path};

// Read only the model component. The split distribution keeps large encoders next
// to the MSI; the self-contained distribution stores them in the embedded cabinet.
pub(super) fn extract(model: RecognitionModel, path: &Path, stage: &Path) -> Result<()> {
    let component = match model {
        RecognitionModel::Ctc => "Weights",
        RecognitionModel::Rnnt => "RnntWeights",
        _ => anyhow::bail!("Эта модель устанавливается через загрузку."),
    };
    let mut package = msi::open(path).context("Не удалось прочитать установщик")?;
    let mut files = Vec::new();
    for row in package.select_rows(msi::Select::table("File"))? {
        if row["Component_"].as_str() != Some(component) {
            continue;
        }
        let name = row["FileName"]
            .as_str()
            .unwrap_or("")
            .rsplit('|')
            .next()
            .unwrap_or("");
        if !model.files().contains(&name) && name != "GigaAM-LICENSE.txt" {
            continue;
        }
        files.push((
            name.to_owned(),
            row["File"]
                .as_str()
                .context("Нет идентификатора файла")?
                .to_owned(),
            row["Attributes"].as_int().unwrap_or(0) & 8192 != 0,
            row["FileSize"].as_int().context("Нет размера файла")?,
            row["Sequence"].as_int().context("Нет номера файла в MSI")?,
        ));
    }
    ensure!(
        !files.is_empty(),
        "В установщике отсутствует {}.",
        model.label()
    );
    let mut media = Vec::new();
    for row in package.select_rows(msi::Select::table("Media"))? {
        let last = row["LastSequence"]
            .as_int()
            .context("Нет границы тома MSI")?;
        media.push((last, row["Cabinet"].as_str().unwrap_or("").to_owned()));
    }
    media.sort_by_key(|(last, _)| *last);
    for (name, id, loose, expected, sequence) in files {
        let target = stage.join(&name);
        let copied = if loose {
            let from = path.with_file_name(&name);
            fs::copy(&from, target).with_context(|| {
                format!(
                    "Рядом с установщиком нужен файл {name}. Скопируйте полный комплект приложения."
                )
            })?
        } else {
            let (_, cabinet) = media
                .iter()
                .find(|(last, _)| sequence <= *last)
                .with_context(|| format!("В MSI не указан том для {name}"))?;
            let stream = cabinet
                .strip_prefix('#')
                .with_context(|| format!("В MSI отсутствует встроенный архив для {name}"))?;
            let mut cab = cab::Cabinet::new(package.read_stream(stream)?)?;
            let mut reader = cab
                .read_file(&id)
                .with_context(|| format!("Файл {name} отсутствует в архиве {stream}"))?;
            io::copy(&mut reader, &mut fs::File::create(target)?)?
        };
        ensure!(copied == expected as u64, "Неполный файл модели: {name}");
    }
    Ok(())
}
