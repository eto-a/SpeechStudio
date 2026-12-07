#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod export;
mod models;
mod playback;
mod project;
mod recognition;
mod ui;
mod verification;
mod video;

fn main() -> anyhow::Result<()> {
    app::run()
}
