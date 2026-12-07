# Как участвовать

Для предложения функции или воспроизводимой ошибки откройте [issue](https://github.com/eto-a/SpeechStudio/issues/new/choose). Для небольшой правки можно сразу отправить pull request из форка. См. также [правила общения](CODE_OF_CONDUCT.md) и [порядок сообщения об уязвимости](SECURITY.md).

## Сборка из чистой копии

Понадобятся Windows x64, Git, стабильный Rust для MSVC и Visual Studio 2022 или новее с рабочей нагрузкой «Разработка классических приложений на C++» и Windows SDK. Для упаковки MSI также нужен .NET SDK для запуска WiX 5. Команды выполняются в **Developer PowerShell for Visual Studio** с архитектурой x64. При первой сборке Cargo загружает зависимости и ONNX Runtime.

```powershell
git clone https://github.com/eto-a/SpeechStudio.git
cd SpeechStudio
rustup default stable-x86_64-pc-windows-msvc
New-Item -ItemType Directory -Force target/debug/build/examples,target/debug/build/deps | Out-Null
cargo build --locked
$env:PATH = "$PWD/target/debug;$PWD/target/debug/build;$env:PATH"
cargo run --locked
```

Сборка запускается без заранее установленных весов. Для проверки распознавания установите модель через настройки и используйте запись, которую вправе обрабатывать. В режиме разработки история хранится в `.local`. Переменная `SPEECH_STUDIO_DATA` задаёт отдельный каталог для тестового профиля.

## Перед pull request

```powershell
cargo fmt --all -- --check
cargo test --locked
```

Тесты с реальными моделями, видео или старыми MSI помечены `ignored`. Для сквозной проверки после установки модели используйте `cargo run --locked -- --smoke-test sample.wav`. Для UI-изменения проверьте действие в приложении и приложите снимок на демонстрационных данных. В PR опишите результат для пользователя, шаги проверки и связанные issues. CI собирает MSI и запускает тесты на Windows. Предлагая собственный код, вы предоставляете его на условиях Apache-2.0.

## Сборка установщика

```powershell
dotnet tool install wix --version 5.0.2 --tool-path .local/build-tools/wix
./installer/build.ps1
```

Результат — MSI и файл SHA-256 в `dist/`. Для проверки выполните `Get-FileHash dist/*.msi -Algorithm SHA256` и сравните с соответствующим файлом `.sha256`. CI также сохраняет оба файла в артефакте `windows-x64`. Для релиза мейнтейнер сверяет версию в Cargo и WiX, ставит тег `vX.Y.Z` на проверенный коммит и прикладывает MSI и SHA-256 к GitHub Release.
