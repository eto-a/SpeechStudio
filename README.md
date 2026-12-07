# Note with GigaAM

**Аудио и видео в редактируемый текст на Windows.** Откройте запись, нажмите на фразу, чтобы послушать её в контексте, и сохраните расшифровку или субтитры. Распознавание выполняется на компьютере. Интернет нужен для загрузки модели.

[![Windows CI](https://github.com/eto-a/SpeechStudio/actions/workflows/ci.yml/badge.svg)](https://github.com/eto-a/SpeechStudio/actions/workflows/ci.yml)
[![Релиз](https://img.shields.io/github/v/release/eto-a/SpeechStudio)](https://github.com/eto-a/SpeechStudio/releases/latest)
[![Лицензия](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

[Сайт проекта](https://eto-a.github.io/SpeechStudio/) · [Скачать для Windows x64](https://github.com/eto-a/SpeechStudio/releases/latest) · [Сборка и участие](CONTRIBUTING.md) · [Модели и экспорт](docs/models.md) · [Сообщить об ошибке](https://github.com/eto-a/SpeechStudio/issues/new/choose)

![Редактор демонстрационной записи с плеером, поиском и фразами с таймкодами](docs/editor.png)

## Начало работы

1. Скачайте файл **.msi** из раздела **Assets** последнего релиза и запустите его. Пакет устанавливается для текущего пользователя. Эта сборка без подписи издателя. Рядом с MSI опубликована контрольная сумма SHA-256.
2. Откройте **Note with GigaAM** из меню «Пуск». В конце обучения выберите **GigaAM v4 RNN-T** для русского и английского (около 1 ГБ) или **GigaAM Multilingual v2** для 21 языка (802 МБ). Модели загружаются отдельно. Удалить модель или сменить каталог можно в настройках.
3. Перетащите запись в окно приложения. Поддерживаются WAV, MP3, M4A, FLAC, OGG Vorbis и видео MP4/MOV с аудио AAC. Для предпросмотра H.264 используется Windows Media Foundation.
4. Нажмите на строку для перехода к фразе, на «Изменить» для правки текста. В режиме «Править таймкоды» можно уточнить границы фразы. Правки сохраняются автоматически.
5. Нажмите **Экспорт…**. Для документов доступны PDF, HTML, Markdown и TXT, для субтитров — SRT и WebVTT. В PDF и HTML можно получить расшифровку видео с кадрами.

## Хранение записей

История и данные проектов установленной версии находятся в `%LOCALAPPDATA%\SpeechStudio\Data`. Для воспроизведения видео и экспорта кадров приложению нужен исходный видеофайл. Двуязычная модель поддерживает CPU и DirectML, многоязычная работает на CPU.

## Для разработчиков

Приложение написано на Rust с egui и ONNX Runtime. Для первой сборки нужны Windows x64, Rust MSVC и Visual Studio с инструментами C++. Минимальный путь от клонирования до тестов и сборки MSI описан в [руководстве участника](CONTRIBUTING.md). Устройство приложения описано в [DESIGN.md](DESIGN.md).

Собственный код распространяется по [Apache-2.0](LICENSE). Условия для моделей, шрифтов и библиотек перечислены в [THIRD-PARTY.txt](installer/THIRD-PARTY.txt).
