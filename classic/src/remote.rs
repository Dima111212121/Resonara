//! Windows exposes transport commands for existing players. No provider tokens are needed.
use eframe::egui::Context;
use std::sync::mpsc;
pub struct Session {
    pub name: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub prev: bool,
    pub toggle: bool,
    pub next: bool,
    #[cfg(windows)]
    raw: windows::Media::Control::GlobalSystemMediaTransportControlsSession,
}
#[derive(Clone, Copy)]
pub enum Command {
    Refresh,
    Prev(usize),
    Toggle(usize),
    Next(usize),
}
pub struct Remote {
    pub items: Vec<Session>,
    pub busy: bool,
    pub msg: String,
    rx: mpsc::Receiver<Result<Vec<Session>, String>>,
    tx: mpsc::Sender<Result<Vec<Session>, String>>,
}
impl Default for Remote {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            items: vec![],
            busy: false,
            msg: String::new(),
            rx,
            tx,
        }
    }
}
impl Remote {
    pub fn poll(&mut self) {
        if let Ok(r) = self.rx.try_recv() {
            self.busy = false;
            match r {
                Ok(items) => {
                    self.items = items;
                    self.msg = if self.items.is_empty() {
                        "Запустите музыку в другом приложении и нажмите «Обновить».".into()
                    } else {
                        String::new()
                    }
                }
                Err(e) => self.msg = e,
            }
        }
    }
    pub fn command(&mut self, cmd: Command, ctx: Context) {
        if self.busy {
            return;
        }
        let target = match cmd {
            Command::Refresh => None,
            Command::Prev(i) | Command::Toggle(i) | Command::Next(i) => self.items.get(i),
        };
        #[cfg(windows)]
        let target = target.map(|s| s.raw.clone());
        #[cfg(not(windows))]
        let _ = target;
        self.busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            #[cfg(windows)]
            let result = win::run(cmd, target);
            #[cfg(not(windows))]
            let result = Err("Доступно в сборке для Windows".into());
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
}
#[cfg(windows)]
mod win {
    use super::*;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Raw,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
    pub(super) fn run(cmd: Command, raw: Option<Raw>) -> Result<Vec<Session>, String> {
        // The worker is dedicated to one operation. Balance every successful WinRT initialization.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|e| e.to_string())?;
        let result = work(cmd, raw).map_err(|e| format!("Windows не выполнила команду. {e}"));
        unsafe { RoUninitialize() };
        result
    }
    fn work(cmd: Command, raw: Option<Raw>) -> windows::core::Result<Vec<Session>> {
        if let Some(s) = raw {
            let ok = match cmd {
                Command::Toggle(_) => s.TryTogglePlayPauseAsync()?.get()?,
                Command::Prev(_) => s.TrySkipPreviousAsync()?.get()?,
                Command::Next(_) => s.TrySkipNextAsync()?.get()?,
                Command::Refresh => true,
            };
            if !ok {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    "Плеер отклонил команду",
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(250))
        }
        let manager = Manager::RequestAsync()?.get()?;
        let sessions = manager.GetSessions()?;
        let mut out = vec![];
        for idx in 0..sessions.Size()? {
            if let Ok(info) = sessions.GetAt(idx).and_then(describe) {
                out.push(info)
            }
        }
        Ok(out)
    }
    fn describe(raw: Raw) -> windows::core::Result<Session> {
        let name = raw.SourceAppUserModelId()?.to_string();
        let p = raw.GetPlaybackInfo()?;
        let controls = p.Controls()?;
        let props = raw.TryGetMediaPropertiesAsync()?.get()?;
        Ok(Session {
            name,
            title: props.Title().unwrap_or_default().to_string(),
            artist: props.Artist().unwrap_or_default().to_string(),
            playing: p.PlaybackStatus()? == Status::Playing,
            prev: controls.IsPreviousEnabled()?,
            toggle: controls.IsPlayPauseToggleEnabled()?,
            next: controls.IsNextEnabled()?,
            raw,
        })
    }
}
