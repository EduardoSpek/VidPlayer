//! Decodificação de vídeo via FFmpeg.
//!
//! Um processo FFmpeg entrega quadros RGBA em resolução fixa pelo `stdout`.
//! O filtro `fps` normaliza a cadência, então o PTS de cada quadro é
//! determinístico (`início + índice / fps`) e não depende da velocidade com que
//! o processo decodifica. A fila limitada impõe backpressure: o FFmpeg para de
//! decodificar quando a UI está ocupada, em vez de acumular memória.
//!
//! Se a aceleração por hardware falhar antes do primeiro quadro, a mesma
//! thread tenta novamente em software, sem interromper a reprodução.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::error::PlayerError;
use super::tools;

#[derive(Clone)]
pub struct VideoFrame {
    pub pts: f64,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

pub enum VideoEvent {
    Frame(VideoFrame),
    Ended,
    Error(String),
}

pub struct VideoDecoder {
    rx: Option<Receiver<VideoEvent>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<JoinHandle<()>>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

impl VideoDecoder {
    pub fn spawn(
        path: &Path,
        start: f64,
        width: u32,
        height: u32,
        fps: f64,
        hardware: bool,
    ) -> Result<Self, PlayerError> {
        if width == 0 || height == 0 {
            return Err(PlayerError::Decode("dimensões inválidas".into()));
        }
        let (tx, rx) = mpsc::sync_channel(4);
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));

        let thread = {
            let job = DecodeJob {
                path: path.to_path_buf(),
                start,
                width,
                height,
                fps,
                hardware,
                tx,
                stop: Arc::clone(&stop),
                child_slot: Arc::clone(&child),
            };
            thread::Builder::new()
                .name("vidplayer-video".into())
                .spawn(move || decode_thread(job))
                .map_err(|err| PlayerError::Decode(format!("thread de vídeo: {err}")))?
        };

        Ok(Self {
            rx: Some(rx),
            stop,
            child,
            thread: Some(thread),
            width,
            height,
            fps,
        })
    }

    pub fn try_recv(&self) -> Option<VideoEvent> {
        self.rx.as_ref()?.try_recv().ok()
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        // A ordem importa: desconectar a fila acorda um `try_send` em espera e
        // matar o processo desbloqueia o `read_exact`.
        self.rx.take();
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut slot) = self.child.lock() {
            if let Some(child) = slot.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
            *slot = None;
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct DecodeJob {
    path: PathBuf,
    start: f64,
    width: u32,
    height: u32,
    fps: f64,
    hardware: bool,
    tx: SyncSender<VideoEvent>,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
}

fn decode_thread(job: DecodeJob) {
    let DecodeJob {
        path,
        start,
        width,
        height,
        fps,
        hardware,
        tx,
        stop,
        child_slot,
    } = job;

    let frame_bytes = width as usize * height as usize * 4;
    let mut use_hardware = hardware;

    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let ffmpeg = match tools::ffmpeg() {
            Ok(path) => path,
            Err(err) => {
                let _ = tx.send(VideoEvent::Error(err.to_string()));
                return;
            }
        };

        let filter = format!("scale={width}:{height}:flags=bicubic,setsar=1,fps={fps:.6}");
        let mut command = tools::hidden_command(&ffmpeg);
        command.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
        if use_hardware {
            command.args(["-hwaccel", "auto"]);
        }
        command
            .arg("-ss")
            .arg(format!("{start:.3}"))
            .arg("-i")
            .arg(&path)
            .args(["-map", "0:v:0", "-an", "-sn", "-dn"])
            .arg("-vf")
            .arg(&filter)
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = tx.send(VideoEvent::Error(format!(
                    "não foi possível abrir o FFmpeg: {err}"
                )));
                return;
            }
        };

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            let _ = tx.send(VideoEvent::Error("FFmpeg sem saída de vídeo".into()));
            return;
        };
        let stderr = child.stderr.take();
        if let Ok(mut slot) = child_slot.lock() {
            *slot = Some(child);
        }

        let stderr_buffer = Arc::new(Mutex::new(String::new()));
        let stderr_thread = stderr.map(|mut stderr| {
            let buffer = Arc::clone(&stderr_buffer);
            thread::spawn(move || {
                let mut text = String::new();
                let _ = stderr.read_to_string(&mut text);
                if let Ok(mut slot) = buffer.lock() {
                    *slot = text;
                }
            })
        });

        let mut buf = vec![0_u8; frame_bytes];
        let mut index = 0_u64;
        let mut disconnected = false;

        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match stdout.read_exact(&mut buf) {
                Ok(()) => {
                    let pts = start + index as f64 / fps;
                    index += 1;
                    let mut event = VideoEvent::Frame(VideoFrame {
                        pts,
                        width,
                        height,
                        data: std::mem::replace(&mut buf, vec![0_u8; frame_bytes]),
                    });
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        match tx.try_send(event) {
                            Ok(()) => break,
                            Err(TrySendError::Full(returned)) => {
                                event = returned;
                                thread::sleep(Duration::from_millis(1));
                            }
                            Err(TrySendError::Disconnected(_)) => {
                                disconnected = true;
                                break;
                            }
                        }
                    }
                    if disconnected {
                        break;
                    }
                }
                Err(_) => break,
            }
        }

        drop(stdout);

        // Espera o processo terminar para distinguir fim normal de erro.
        let status = {
            let mut slot = match child_slot.lock() {
                Ok(slot) => slot,
                Err(_) => return,
            };
            slot.take().and_then(|mut child| child.wait().ok())
        };
        if let Some(handle) = stderr_thread {
            let _ = handle.join();
        }
        if disconnected || stop.load(Ordering::Relaxed) {
            return;
        }

        let success = status.map(|status| status.success()).unwrap_or(false);
        if index > 0 || success {
            let _ = tx.send(VideoEvent::Ended);
            return;
        }

        // Nenhum quadro: provavelmente a aceleração por hardware não funciona
        // para este codec/driver. Tenta uma vez em software.
        if use_hardware {
            use_hardware = false;
            continue;
        }

        let detail = stderr_buffer
            .lock()
            .map(|text| last_lines(&text, 3))
            .unwrap_or_default();
        let message = if detail.is_empty() {
            "o FFmpeg não conseguiu decodificar este arquivo".to_string()
        } else {
            detail
        };
        let _ = tx.send(VideoEvent::Error(message));
        return;
    }
}

fn last_lines(text: &str, count: usize) -> String {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .rev()
        .take(count)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" ")
}
