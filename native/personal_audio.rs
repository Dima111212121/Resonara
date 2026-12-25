//! Playback isolated from Spotify. Opening a device, reading tags, decoding and
//! seeking must never wait on the egui thread. Dropping Session cancels its worker.
use super::Song;
use fastframe_audio::{Output, OutputOptions, Render};
use rodio::{Sink, Source};
use std::{
    io::Cursor,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

type Slot = Arc<Mutex<Option<rodio::mixer::Mixer>>>;
struct Renderer {
    made: Slot,
    samples: Option<rodio::mixer::MixerSource>,
}
impl Render for Renderer {
    fn configure(&mut self, rate: u32, channels: u16) {
        let (m, s) = rodio::mixer::mixer(channels, rate);
        self.samples = Some(s);
        *self.made.lock().unwrap() = Some(m);
    }
    fn render(&mut self, output: &mut [f32]) {
        if let Some(samples) = self.samples.as_mut() {
            for x in output {
                *x = samples.next().unwrap_or(0.);
            }
        } else {
            output.fill(0.);
        }
    }
}
#[derive(Debug)]
pub enum Command {
    Toggle,
    Seek(u32),
    Volume(u8),
    Repeat(bool),
    Stop,
}
#[derive(Default, Clone, Debug)]
pub struct Status {
    pub position: u32,
    pub length: u32,
    pub paused: bool,
    pub ready: bool,
    pub done: bool,
    pub error: Option<String>,
}
pub struct Session {
    sender: Sender<Command>,
    status: Arc<Mutex<Status>>,
    pub song: Song,
}
impl Session {
    pub fn start(song: Song, volume: u8, repeat: bool, ctx: &egui::Context) -> Self {
        let (sender, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(Status::default()));
        let session = Self {
            sender,
            status: state.clone(),
            song: song.clone(),
        };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = run(&song, volume, repeat, rx, &state, &ctx);
            let mut status = state.lock().unwrap();
            status.done = true;
            status.error = result.err();
            drop(status);
            ctx.request_repaint();
        });
        session
    }
    pub fn send(&self, c: Command) {
        let _ = self.sender.send(c);
    }
    pub fn state(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.send(Command::Stop);
    }
}

fn attach(sink: &Sink, song: &Song, data: &Option<Arc<[u8]>>) -> Result<u32, String> {
    fn append(s: &Sink, audio: impl Source<Item = f32> + Send + 'static) -> u32 {
        let duration = audio
            .total_duration()
            .unwrap_or_default()
            .as_millis()
            .min(u32::MAX as u128) as u32;
        s.append(audio);
        duration
    }
    let bad = "Не удалось прочитать аудио. Выберите другой файл.";
    if let Some(bytes) = data {
        let source = rodio::Decoder::builder()
            .with_data(Cursor::new(bytes.clone()))
            .with_byte_len(bytes.len() as u64)
            .with_seekable(true)
            .build()
            .map_err(|_| bad)?;
        Ok(append(sink, source))
    } else {
        let path = song.file.as_ref().ok_or("Сначала выберите аудиофайл.")?;
        let file = std::fs::File::open(path)
            .map_err(|_| "Не удалось открыть файл. Укажите его новое расположение.")?;
        Ok(append(
            sink,
            rodio::Decoder::try_from(file).map_err(|_| bad)?,
        ))
    }
}
fn run(
    song: &Song,
    mut volume: u8,
    mut repeat: bool,
    rx: Receiver<Command>,
    state: &Mutex<Status>,
    ctx: &egui::Context,
) -> Result<(), String> {
    let data = if let Some(url) = &song.remote {
        Some(Arc::from(super::community::audio(url)?))
    } else {
        None
    };
    let made = Slot::default();
    let render = Renderer {
        made: made.clone(),
        samples: None,
    };
    let output = Output::open(
        OutputOptions {
            channels: 2,
            sample_rate: Some(44100),
            media_name: Some("Resonara".to_owned()),
            ..Default::default()
        },
        render,
    )
    .map_err(|_| "Не удалось открыть устройство вывода Windows. Проверьте настройки звука.")?;
    let mixer = made
        .lock()
        .unwrap()
        .take()
        .ok_or("Устройство вывода недоступно.")?;
    let sink = Sink::connect_new(&mixer);
    sink.pause();
    sink.set_volume(f32::from(volume) / 100.);
    let length = attach(&sink, song, &data)?;
    let mut paused = false;
    let mut first = true;
    loop {
        let timeout = if first {
            Duration::ZERO
        } else {
            Duration::from_millis(100)
        };
        let mut command = rx.recv_timeout(timeout);
        loop {
            match command {
                Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(Command::Toggle) => paused = !paused,
                Ok(Command::Volume(v)) => {
                    volume = v;
                    sink.set_volume(f32::from(volume) / 100.);
                }
                Ok(Command::Repeat(value)) => repeat = value,
                Ok(Command::Seek(ms)) => {
                    let _ = sink.try_seek(Duration::from_millis(u64::from(ms)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
            command = rx.recv_timeout(Duration::ZERO);
        }
        if output.failed() {
            return Err("Звуковое устройство отключено. Выберите трек ещё раз.".into());
        }
        if sink.empty() {
            if !repeat {
                return Ok(());
            }
            attach(&sink, song, &data)?;
        }
        if paused {
            sink.pause();
        } else {
            sink.play();
        }
        let mut status = state.lock().unwrap();
        let position = sink.get_pos().as_millis() as u32;
        let refresh = first || !paused || paused != status.paused || position != status.position;
        *status = Status {
            position,
            length,
            paused,
            ready: true,
            ..Default::default()
        };
        drop(status);
        if refresh {
            ctx.request_repaint();
        }
        first = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_wav_decodes_through_the_same_sink_as_the_player() {
        // Synthetic non-musical fixture with known length and nonzero samples.
        let mut wav = b"RIFF".to_vec();
        wav.extend(16036u32.to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend(b"\x02\0\x10\0data");
        wav.extend(16000u32.to_le_bytes());
        for i in 0..8000i16 {
            wav.extend((i % 2000).to_le_bytes());
        }
        let (sink, mut samples) = Sink::new();
        let song = Song::default();
        assert_eq!(attach(&sink, &song, &Some(wav.into())).unwrap(), 1000);
        assert!(samples.by_ref().take(2000).any(|x| x > 0.01));
        sink.set_volume(0.);
        assert!(samples.skip(2000).take(500).all(|x| x == 0.));
        assert!(attach(&sink, &song, &None).is_err());
    }
}
