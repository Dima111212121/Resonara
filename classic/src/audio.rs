use crate::{
    catalog,
    library::{https, Source, Track},
};
use rodio::{buffer::SamplesBuffer, OutputStream, Sink, Source as AudioSource};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};
use symphonia::core::{
    audio::SampleBuffer,
    errors::Error,
    io::{MediaSource, MediaSourceStream, ReadOnlySource},
    probe::Hint,
};

type Input = Box<dyn MediaSource>;
fn open(t: &Track) -> Result<Input, String> {
    let url = match &t.src {
        Source::File(p) => {
            return std::fs::File::open(p)
                .map(|f| Box::new(f) as Input)
                .map_err(|e| format!("Файл недоступен. {e}"))
        }
        Source::Audius(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            format!("https://api.audius.co/v1/tracks/{id}/stream")
        }
        Source::Direct(raw) => https(raw)?.to_string(),
        _ => return Err("Внешняя ссылка не является потоком".into()),
    };
    let r = catalog::request(catalog::client().get(&url))?;
    let mime = r.header("content-type").unwrap_or("");
    if mime.contains("text/") || mime.contains("json") {
        return Err("Сервер вернул страницу вместо звука".into());
    }
    Ok(Box::new(ReadOnlySource::new(r.into_reader())))
}

struct Block {
    total: u64,
    rate: u32,
    channels: u16,
    samples: Vec<f32>,
}
fn decode(input: Input, mut consume: impl FnMut(Block) -> bool) -> Result<(), String> {
    let mss = MediaSourceStream::new(input, Default::default());
    let mut fmt = symphonia::default::get_probe()
        .format(&Hint::new(), mss, &Default::default(), &Default::default())
        .map_err(|_| "Не удалось распознать аудиоформат")?
        .format;
    let track = fmt.default_track().ok_or("Нет звуковой дорожки")?;
    let id = track.id;
    let cp = &track.codec_params;
    let total = cp
        .n_frames
        .zip(cp.time_base)
        .map(|(n, t)| {
            let time = t.calc_time(n);
            time.seconds
                .saturating_mul(1000)
                .saturating_add((time.frac * 1000.) as u64)
        })
        .unwrap_or(0);
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &Default::default())
        .map_err(|_| "Кодек не поддерживается")?;
    let mut block = Block {
        total,
        rate: 0,
        channels: 0,
        samples: vec![],
    };
    let mut started = false;
    let mut errors = 0;
    loop {
        let p = match fmt.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => return Err("Аудиопоток прерван".into()),
        };
        if p.track_id() != id {
            continue;
        }
        let buf = match decoder.decode(&p) {
            Ok(v) => v,
            Err(Error::DecodeError(_)) if errors < 8 => {
                errors += 1;
                continue;
            }
            Err(_) => return Err("Ошибка чтения аудиоданных".into()),
        };
        errors = 0;
        let spec = *buf.spec();
        let channels = spec.channels.count() as u16;
        if !(8000..=384000).contains(&spec.rate) || !(1..=8).contains(&channels) {
            return Err("Неизвестные параметры звука".into());
        }
        if block.rate != 0 && (block.rate != spec.rate || block.channels != channels) {
            return Err("В потоке сменился формат".into());
        }
        block.rate = spec.rate;
        block.channels = channels;
        let mut samples = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
        samples.copy_interleaved_ref(buf);
        block.samples.extend_from_slice(samples.samples());
        if block.samples.len() >= (block.rate as usize * channels as usize) / 3 {
            started = true;
            if !consume(Block {
                total,
                rate: block.rate,
                channels,
                samples: std::mem::take(&mut block.samples),
            }) {
                return Ok(());
            }
        }
    }
    if !block.samples.is_empty() {
        consume(block);
    } else if !started {
        return Err("Поток не содержит звука".into());
    }
    Ok(())
}

pub struct Playback {
    pub sink: Arc<Sink>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<(), String>>,
    ended: bool,
    pub recorded: bool,
    position: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    _device: OutputStream,
}
impl Playback {
    pub fn timing(&self) -> (u64, u64) {
        (
            self.position.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
    pub fn start(t: Track, volume: f32, ctx: eframe::egui::Context) -> Result<Self, String> {
        let (device, handle) =
            OutputStream::try_default().map_err(|_| "Не найдено устройство вывода звука")?;
        let sink = Arc::new(Sink::try_new(&handle).map_err(|_| "Не удалось открыть устройство")?);
        sink.set_volume(volume);
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, done) = mpsc::channel();
        let out = sink.clone();
        let flag = stop.clone();
        let position = Arc::new(AtomicU64::new(0));
        let total = Arc::new(AtomicU64::new(t.ms));
        let clock = position.clone();
        let length = total.clone();
        thread::spawn(move || {
            let mut first = true;
            let mut offset = Duration::ZERO;
            let result = open(&t).and_then(|input| {
                decode(input, |block| {
                    // Limit the queue to about two seconds. Never do network I/O inside the audio callback.
                    while out.len() >= 6 && !flag.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(35))
                    }
                    if flag.load(Ordering::Relaxed) {
                        return false;
                    }
                    if first && block.total > 0 {
                        length.store(block.total, Ordering::Relaxed)
                    }
                    let samples = SamplesBuffer::new(block.channels, block.rate, block.samples);
                    let start = offset;
                    offset += samples.total_duration().unwrap_or_default();
                    let clock = clock.clone();
                    out.append(samples.track_position().periodic_access(
                        Duration::from_millis(50),
                        move |buf| {
                            clock.store(
                                (start + buf.get_pos()).as_millis() as u64,
                                Ordering::Relaxed,
                            )
                        },
                    ));
                    if first {
                        ctx.request_repaint();
                        first = false
                    }
                    true
                })
            });
            if length.load(Ordering::Relaxed) == 0 && result.is_ok() {
                length.store(offset.as_millis() as u64, Ordering::Relaxed)
            }
            let _ = tx.send(result);
            ctx.request_repaint()
        });
        Ok(Self {
            sink,
            stop,
            done,
            ended: false,
            recorded: false,
            total,
            position,
            _device: device,
        })
    }
    pub fn poll(&mut self) -> Result<bool, String> {
        if !self.ended {
            match self.done.try_recv() {
                Ok(r) => {
                    r?;
                    self.ended = true
                }
                Err(mpsc::TryRecvError::Disconnected) => return Err("Декодер остановлен".into()),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        Ok(self.ended && self.sink.empty())
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.sink.stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_broken_audio() {
        assert!(decode(Box::new(std::io::Cursor::new(vec![0u8; 3500])), |_| true).is_err())
    }
    #[test]
    fn decode_wave() {
        let mut wav = b"RIFF".to_vec();
        wav.extend(16036u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(16000u32.to_le_bytes());
        for i in 0..8000i16 {
            wav.extend(i.to_le_bytes())
        }
        let mut n = 0;
        decode(Box::new(std::io::Cursor::new(wav)), |b| {
            assert_eq!(b.rate, 8000);
            n += b.samples.len();
            true
        })
        .unwrap();
        assert_eq!(n, 8000);
    }
    #[test]
    #[ignore = "Calls Audius and decodes a short part in memory"]
    fn audius_live() {
        let ts = catalog::search("lofi", false).unwrap();
        assert!(!ts.is_empty());
        println!(
            "{} results, first: {} — {}",
            ts.len(),
            ts[0].artist,
            ts[0].title
        );
        let mut n = 0;
        decode(open(&ts[0]).unwrap(), |b| {
            n += b.samples.len();
            println!("{} samples at {} Hz", n, b.rate);
            n < 100000
        })
        .unwrap();
        assert!(n >= 100000)
    }
}
