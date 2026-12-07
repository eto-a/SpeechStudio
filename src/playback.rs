use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::Duration,
};

const CLOCK_TICK: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Default)]
pub struct State {
    pub loaded: bool,
    pub ready: bool,
    pub playing: bool,
    pub finished: bool,
    pub position: f64,
    pub speed: f32,
}

#[derive(Default)]
struct Shared {
    generation: u64,
    state: State,
    error: Option<String>,
}

struct Load {
    generation: u64,
    path: PathBuf,
    position: f64,
    speed: f32,
    volume: f32,
}

enum Command {
    Load(Load),
    Toggle(u64),
    Volume(f32),
    Clear,
}

#[derive(Clone)]
pub struct Clock(Arc<Mutex<Shared>>);

impl Clock {
    pub fn state(&self) -> State {
        self.0.lock().unwrap().state
    }
}

pub struct Playback {
    commands: Sender<Command>,
    shared: Arc<Mutex<Shared>>,
}

impl Playback {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (commands, requests) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let clock = Arc::clone(&shared);
        std::thread::spawn(move || playback_thread(requests, clock, wake));
        Self { commands, shared }
    }

    pub fn start(&self, path: &Path, position: f64, playing: bool, speed: f32, volume: f32) {
        let generation = {
            let mut shared = self.shared.lock().unwrap();
            shared.generation += 1;
            shared.error = None;
            shared.state = State {
                loaded: true,
                ready: false,
                playing,
                finished: false,
                position,
                speed,
            };
            shared.generation
        };
        let request = Load {
            generation,
            path: path.to_owned(),
            position,
            speed,
            volume,
        };
        if self.commands.send(Command::Load(request)).is_err() {
            set_error(
                &self.shared,
                generation,
                "Поток воспроизведения завершился.".to_owned(),
            );
        }
    }

    pub fn clock(&self) -> Clock {
        Clock(Arc::clone(&self.shared))
    }

    pub fn state(&self) -> State {
        self.shared.lock().unwrap().state
    }

    pub fn playing(&self) -> bool {
        self.state().playing
    }

    pub fn toggle(&self) {
        let mut shared = self.shared.lock().unwrap();
        if shared.state.loaded && !shared.state.finished {
            shared.state.playing = !shared.state.playing;
            let _ = self.commands.send(Command::Toggle(shared.generation));
        }
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.commands.send(Command::Volume(volume));
    }

    pub fn clear(&self) {
        let mut shared = self.shared.lock().unwrap();
        shared.generation += 1;
        shared.state = State::default();
        shared.error = None;
        let _ = self.commands.send(Command::Clear);
    }

    pub fn take_error(&self) -> Option<String> {
        self.shared.lock().unwrap().error.take()
    }
}

struct DeviceStream {
    _stream: OutputStream,
    handle: OutputStreamHandle,
}

struct Track {
    generation: u64,
    sink: Sink,
    start: f64,
    speed: f32,
}

fn playback_thread(requests: Receiver<Command>, shared: Arc<Mutex<Shared>>, wake: impl Fn()) {
    let mut device = None::<DeviceStream>;
    let mut track = None::<Track>;
    loop {
        let request = if track.as_ref().is_some_and(|track| !track.sink.is_paused())
            && !shared.lock().unwrap().state.finished
        {
            match requests.recv_timeout(CLOCK_TICK) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match requests.recv_timeout(Duration::from_secs(30)) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => {
                    // Keep a paused track in place. Otherwise release an unused audio device.
                    if track.is_none() || shared.lock().unwrap().state.finished {
                        track = None;
                        device = None;
                    }
                    None
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        match request {
            Some(Command::Load(load)) => {
                if shared.lock().unwrap().generation != load.generation {
                    continue;
                }
                track = None;
                match load_track(&mut device, &load) {
                    Ok(next) => {
                        let mut current = shared.lock().unwrap();
                        if current.generation == load.generation {
                            current.state.ready = true;
                            if current.state.playing {
                                next.sink.play();
                            }
                            track = Some(next);
                        }
                    }
                    Err(error) => {
                        device = None;
                        set_error(
                            &shared,
                            load.generation,
                            format!("Не удалось воспроизвести аудио: {error:#}"),
                        );
                    }
                }
                wake();
            }
            Some(Command::Toggle(generation)) => {
                if let Some(track) = track
                    .as_ref()
                    .filter(|track| track.generation == generation)
                {
                    let playing = shared.lock().unwrap().state.playing;
                    if playing {
                        track.sink.play();
                    } else {
                        track.sink.pause();
                    }
                }
                wake();
            }
            Some(Command::Volume(volume)) => {
                if let Some(track) = &track {
                    track.sink.set_volume(volume);
                }
            }
            Some(Command::Clear) => track = None,
            None => {}
        }
        if let Some(active) = &track {
            let mut current = shared.lock().unwrap();
            if current.generation == active.generation {
                current.state.position =
                    active.start + active.sink.get_pos().as_secs_f64() * f64::from(active.speed);
                if active.sink.empty() && !current.state.finished {
                    current.state.finished = true;
                    current.state.playing = false;
                    drop(current);
                    wake();
                }
            }
        }
    }
}

fn load_track(stream: &mut Option<DeviceStream>, load: &Load) -> anyhow::Result<Track> {
    if stream.is_none() {
        let (output, handle) = OutputStream::try_default()?;
        *stream = Some(DeviceStream {
            _stream: output,
            handle,
        });
    }
    let mut source = Decoder::new(BufReader::new(File::open(&load.path)?))?;
    if load.position > 0.0 {
        source
            .try_seek(Duration::from_secs_f64(load.position))
            .map_err(|error| anyhow::anyhow!("{error}"))?;
    }
    let sink = Sink::try_new(&stream.as_ref().unwrap().handle)?;
    sink.pause();
    sink.set_speed(load.speed);
    sink.set_volume(load.volume);
    sink.append(source);
    Ok(Track {
        generation: load.generation,
        sink,
        start: load.position,
        speed: load.speed,
    })
}

fn set_error(state: &Mutex<Shared>, generation: u64, message: String) {
    let mut current = state.lock().unwrap();
    if current.generation == generation {
        current.state.loaded = false;
        current.state.playing = false;
        current.error = Some(message);
    }
}
