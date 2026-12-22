//! Local Soloist control, always loopback. Never share credentials over this channel.
use crate::{
    sound::Cmd,
    spotify::{self, Kind},
};
use serde_json::{json, Value};
use std::{
    fs,
    net::{Ipv4Addr, TcpStream},
    path::Path,
    time::{Duration, Instant},
};
use tungstenite::{client::client_with_config, protocol::WebSocketConfig, Message, WebSocket};

const OFFLINE: &str = "Нет ответа от Soloist на этом ПК. Повторите запуск.";
const REJECTED: &str = "Soloist отклонил команду. Проверьте привязку в настройках звука.";
const LIMIT: usize = 1024 * 1024;

#[derive(Default)]
pub struct Link(Option<WebSocket<TcpStream>>);

impl Link {
    fn open(dir: &Path) -> Result<WebSocket<TcpStream>, String> {
        let port = fs::read_to_string(dir.join("ws.port"))
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|p| *p > 0)
            .ok_or(OFFLINE)?;
        let stream = TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(500),
        )
        .map_err(|_| OFFLINE)?;
        stream.set_nodelay(true).map_err(|_| OFFLINE)?;
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| OFFLINE)?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| OFFLINE)?;
        let cfg = WebSocketConfig::default()
            .read_buffer_size(8192)
            .write_buffer_size(4096)
            .max_frame_size(Some(LIMIT))
            .max_message_size(Some(LIMIT));
        let (mut ws, _) = client_with_config(format!("ws://127.0.0.1:{port}/"), stream, Some(cfg))
            .map_err(|_| OFFLINE)?;
        let auth = receive(&mut ws, "auth_state", "")?;
        if auth["logged_in"] == true {
            // Drain the unsolicited snapshot before issuing any requests.
            receive(&mut ws, "playback_state", "")?;
        }
        Ok(ws)
    }
    pub fn request(&mut self, dir: &Path, mut req: Value) -> Result<Value, String> {
        req["type"] = json!("command");
        let cmd = req["command"].as_str().ok_or(REJECTED)?;
        let event = match cmd {
            "get_auth_state" => "auth_state",
            "get_state" => "playback_state",
            _ => "command_result",
        };
        let attempt = || -> Result<Value, String> {
            if self.0.is_none() {
                self.0 = Some(Self::open(dir)?)
            }
            let ws = self.0.as_mut().ok_or(OFFLINE)?;
            ws.send(Message::text(req.to_string()))
                .map_err(|_| OFFLINE)?;
            receive(ws, event, cmd)
        };
        let mut attempt = attempt;
        // Only observations can be replayed safely after a dropped connection.
        let res = attempt();
        if res.is_err() {
            self.0 = None;
            if event != "command_result" && res.as_ref().err().map(String::as_str) == Some(OFFLINE)
            {
                let mut ws = Self::open(dir)?;
                ws.send(Message::text(req.to_string()))
                    .map_err(|_| OFFLINE)?;
                let v = receive(&mut ws, event, cmd)?;
                self.0 = Some(ws);
                return Ok(v);
            }
        }
        res
    }
}
fn receive(ws: &mut WebSocket<TcpStream>, event: &str, command: &str) -> Result<Value, String> {
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        match ws.read().map_err(|_| OFFLINE)? {
            Message::Text(text) => {
                let v: Value = serde_json::from_str(text.as_str()).map_err(|_| OFFLINE)?;
                if v["type"] == "error" {
                    return Err(REJECTED.into());
                }
                if v["type"] == event && (event != "command_result" || v["command"] == command) {
                    return Ok(v);
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    Err(OFFLINE.into())
}
pub fn command(cmd: &Cmd) -> Result<Value, String> {
    Ok(match cmd {
        Cmd::Play(h) | Cmd::Queue(h) if !h.blocked && spotify::valid_uri(&h.uri) => {
            if matches!(cmd, Cmd::Queue(_)) {
                if h.kind != Kind::Track {
                    return Err("В очередь можно добавить только трек.".into());
                }
                json!({"command":"add_to_queue","uri":h.uri})
            } else {
                json!({"command":"play","uri":h.uri})
            }
        }
        Cmd::Pause => json!({"command":"pause"}),
        Cmd::Resume => json!({"command":"play"}),
        Cmd::Next => json!({"command":"skip_next"}),
        Cmd::Prev => json!({"command":"skip_prev"}),
        Cmd::Volume(v) => json!({"command":"set_volume","volume":v.min(&100)}),
        Cmd::Seek(v) => json!({"command":"seek","position_ms":v}),
        Cmd::Shuffle(v) => json!({"command":"set_shuffle","enabled":v}),
        Cmd::State => json!({"command":"get_state"}),
        Cmd::Probe => json!({"command":"get_auth_state"}),
        _ => return Err("Запись недоступна.".into()),
    })
}
