//! Leitura de metadados via `ffprobe`.
//!
//! Todo o resto do motor depende destas informações: duração, dimensões
//! efetivas (respeitando rotação), taxa de quadros e presença de áudio.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::Deserialize;

use super::error::PlayerError;
use super::tools;

#[derive(Debug, Clone)]
pub struct AudioInfo {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub container: String,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub audio: Option<AudioInfo>,
    /// Rotação de exibição em graus (0, 90, 180 ou 270).
    pub rotation: i32,
}

impl MediaInfo {
    pub fn has_video(&self) -> bool {
        self.width > 0 && self.height > 0
    }

    pub fn display_width(&self) -> u32 {
        if self.rotation == 90 || self.rotation == 270 {
            self.height
        } else {
            self.width
        }
    }

    pub fn display_height(&self) -> u32 {
        if self.rotation == 90 || self.rotation == 270 {
            self.width
        } else {
            self.height
        }
    }

    pub fn display_aspect(&self) -> f32 {
        let w = self.display_width().max(1) as f32;
        let h = self.display_height().max(1) as f32;
        w / h
    }

    /// Dimensões de decodificação: preserva a proporção, nunca aumenta a
    /// resolução da fonte e arredonda para números pares (exigência do
    /// `scale` do FFmpeg em YUV 4:2:0).
    pub fn decode_size(&self, max_height: u32) -> (u32, u32) {
        if !self.has_video() {
            return (0, 0);
        }
        let mut w = self.display_width() as f64;
        let mut h = self.display_height() as f64;

        if max_height > 0 && h > max_height as f64 {
            let scale = max_height as f64 / h;
            w *= scale;
            h *= scale;
        }
        // 4K é o teto absoluto: acima disso o custo de upload de textura
        // cresce sem ganho visual real.
        const MAX_W: f64 = 3840.0;
        if w > MAX_W {
            let scale = MAX_W / w;
            w *= scale;
            h *= scale;
        }

        let even = |v: f64| ((v.round() as u32).max(2)) & !1;
        (even(w), even(h))
    }
}

/// Executa o `ffprobe` e converte o JSON em [`MediaInfo`].
pub fn probe(path: &Path) -> Result<MediaInfo, PlayerError> {
    if !path.is_file() {
        return Err(PlayerError::Probe(format!(
            "arquivo não encontrado: {}",
            path.display()
        )));
    }

    let ffprobe = tools::ffprobe()?;
    let output = tools::hidden_command(&ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.lines().rev().take(3).collect::<Vec<_>>().join(" ");
        return Err(PlayerError::Probe(if detail.is_empty() {
            format!("ffprobe retornou {}", output.status)
        } else {
            detail
        }));
    }

    let parsed: ProbeOutput = serde_json::from_slice(&output.stdout)
        .map_err(|err| PlayerError::Probe(format!("JSON inválido do ffprobe: {err}")))?;

    let mut video = None;
    let mut audio = None;
    let mut stream_duration = 0.0_f64;

    for stream in &parsed.streams {
        if let Some(duration) = stream.duration.as_deref().and_then(parse_f64) {
            stream_duration = stream_duration.max(duration);
        }
        match stream.codec_type.as_str() {
            "video" if video.is_none() => {
                let rotation = stream.rotation();
                video = Some((
                    stream.width.unwrap_or(0),
                    stream.height.unwrap_or(0),
                    stream.fps().unwrap_or(30.0).clamp(1.0, 240.0),
                    stream
                        .codec_name
                        .clone()
                        .unwrap_or_else(|| "desconhecido".into()),
                    rotation,
                ));
            }
            "audio" if audio.is_none() => {
                audio = Some(AudioInfo {
                    codec: stream
                        .codec_name
                        .clone()
                        .unwrap_or_else(|| "desconhecido".into()),
                    sample_rate: stream
                        .sample_rate
                        .as_deref()
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(48_000),
                    channels: stream.channels.unwrap_or(2).clamp(1, 8),
                });
            }
            _ => {}
        }
    }

    let (width, height, fps, video_codec, rotation) = video.unwrap_or_default();
    let duration = parsed
        .format
        .as_ref()
        .and_then(|format| format.duration.as_deref())
        .and_then(parse_f64)
        .unwrap_or(stream_duration)
        .max(0.0);

    let container = parsed
        .format
        .as_ref()
        .and_then(|format| format.format_name.clone())
        .unwrap_or_else(|| "desconhecido".into());

    if width == 0 && height == 0 && audio.is_none() {
        return Err(PlayerError::Probe(
            "o arquivo não contém faixas de vídeo ou áudio reconhecíveis".into(),
        ));
    }

    Ok(MediaInfo {
        path: path.to_path_buf(),
        container,
        duration,
        width,
        height,
        fps,
        video_codec,
        audio,
        rotation,
    })
}

fn parse_f64(value: &str) -> Option<f64> {
    value.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_ratio(value: &str) -> Option<f64> {
    let (num, den) = value.split_once('/')?;
    let num = num.parse::<f64>().ok()?;
    let den = den.parse::<f64>().ok()?;
    if num > 0.0 && den > 0.0 {
        Some(num / den)
    } else {
        None
    }
}

#[derive(Debug, Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    format: Option<Format>,
    #[serde(default)]
    streams: Vec<Stream>,
}

#[derive(Debug, Deserialize)]
struct Format {
    format_name: Option<String>,
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Stream {
    codec_type: String,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u16>,
    duration: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Debug, Deserialize)]
struct SideData {
    rotation: Option<f64>,
}

impl Stream {
    fn fps(&self) -> Option<f64> {
        self.avg_frame_rate
            .as_deref()
            .and_then(parse_ratio)
            .or_else(|| self.r_frame_rate.as_deref().and_then(parse_ratio))
    }

    fn rotation(&self) -> i32 {
        let raw = self
            .side_data_list
            .iter()
            .filter_map(|data| data.rotation)
            .next()
            .or_else(|| {
                self.tags
                    .get("rotate")
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .unwrap_or(0.0);
        let mut degrees = (raw.round() as i32) % 360;
        if degrees < 0 {
            degrees += 360;
        }
        // Só múltiplos de 90 afetam as dimensões efetivas.
        match degrees {
            45..=134 => 90,
            135..=224 => 180,
            225..=314 => 270,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ratio_rejects_zero() {
        assert_eq!(parse_ratio("30000/1001"), Some(29.97002997002997));
        assert_eq!(parse_ratio("0/0"), None);
        assert_eq!(parse_ratio("30"), None);
    }

    #[test]
    fn decode_size_preserves_aspect_and_even_dimensions() {
        let info = MediaInfo {
            path: PathBuf::from("x"),
            container: "mp4".into(),
            duration: 1.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            video_codec: "h264".into(),
            audio: None,
            rotation: 0,
        };
        assert_eq!(info.decode_size(720), (1280, 720));
        assert_eq!(info.decode_size(0), (1920, 1080));
        assert_eq!(info.decode_size(100), (178, 100));
    }

    #[test]
    fn rotation_swaps_display_dimensions() {
        let mut info = MediaInfo {
            path: PathBuf::from("x"),
            container: "mp4".into(),
            duration: 1.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            video_codec: "h264".into(),
            audio: None,
            rotation: 90,
        };
        assert_eq!((info.display_width(), info.display_height()), (1080, 1920));
        assert_eq!(info.decode_size(720), (404, 720));
        info.rotation = 0;
        assert_eq!((info.display_width(), info.display_height()), (1920, 1080));
    }
}
