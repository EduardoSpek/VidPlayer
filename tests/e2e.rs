//! Testes de integração do motor: geram mídia real com FFmpeg e verificam
//! metadados, decodificação, PTS e o comando de áudio.
//!
//! Os testes que exigem dispositivo de áudio são marcados com `#[ignore]` e
//! podem ser executados com `cargo test -- --ignored`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vidplayer::engine::audio::AudioEngine;
use vidplayer::engine::probe::probe;
use vidplayer::engine::video::{VideoDecoder, VideoEvent};
use vidplayer::engine::{OpenOptions, PlaybackState, PlayerSession};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "vidplayer_e2e_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).expect("criar diretório temporário");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ffmpeg() -> Option<PathBuf> {
    let program = std::env::var_os("VIDPLAYER_FFMPEG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("ffmpeg"));
    Command::new(&program)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()
        .filter(|status| status.success())
        .map(|_| program)
}

fn generate(ffmpeg: &Path, output: &Path, extra: &[&str]) -> bool {
    let mut command = Command::new(ffmpeg);
    command.args([
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x180:rate=24",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        "2",
    ]);
    command.args(extra).arg(output);
    command
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn decode_all(decoder: &VideoDecoder, timeout: Duration) -> Vec<(f64, usize)> {
    let start = Instant::now();
    let mut frames = Vec::new();
    loop {
        match decoder.try_recv() {
            Some(VideoEvent::Frame(frame)) => {
                assert_eq!(
                    frame.data.len(),
                    frame.width as usize * frame.height as usize * 4
                );
                frames.push((frame.pts, frame.data.len()));
            }
            Some(VideoEvent::Ended) => break,
            Some(VideoEvent::Error(message)) => panic!("erro de decodificação: {message}"),
            None => {
                if start.elapsed() > timeout {
                    panic!("tempo esgotado aguardando o decodificador");
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
    frames
}

#[test]
fn decodes_common_containers_and_codecs() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("FFmpeg ausente; teste de containers ignorado");
        return;
    };
    let dir = TempDir::new("containers");

    let cases: &[(&str, &[&str])] = &[
        (
            "mp4",
            &[
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ],
        ),
        (
            "mkv",
            &[
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ],
        ),
        (
            "webm",
            &["-c:v", "libvpx-vp9", "-b:v", "250k", "-c:a", "libopus"],
        ),
        ("avi", &["-c:v", "mpeg4", "-q:v", "5", "-c:a", "libmp3lame"]),
        (
            "mov",
            &[
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "pcm_s16le",
            ],
        ),
    ];

    for (extension, codecs) in cases {
        let path = dir.path().join(format!("sample.{extension}"));
        assert!(
            generate(&ffmpeg, &path, codecs),
            "não foi possível gerar o arquivo .{extension}"
        );

        let info = probe(&path).unwrap_or_else(|err| panic!("probe .{extension}: {err}"));
        assert!(info.has_video(), ".{extension} sem vídeo");
        assert_eq!(
            (info.display_width(), info.display_height()),
            (320, 180),
            ".{extension} dimensões"
        );
        assert!(
            (info.duration - 2.0).abs() < 0.25,
            ".{extension} duração {}",
            info.duration
        );
        assert!(info.audio.is_some(), ".{extension} sem áudio");

        let (width, height) = info.decode_size(180);
        let decoder = VideoDecoder::spawn(&path, 0.0, width, height, info.fps, false)
            .unwrap_or_else(|err| panic!(".{extension}: {err}"));
        let frames = decode_all(&decoder, Duration::from_secs(15));
        assert!(
            frames.len() >= 40,
            ".{extension}: apenas {} quadros decodificados",
            frames.len()
        );
        for pair in frames.windows(2) {
            assert!(
                pair[1].0 > pair[0].0,
                ".{extension}: PTS não monotônico ({:?})",
                pair
            );
        }
    }
}

#[test]
fn seek_starts_at_requested_position() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("FFmpeg ausente; teste de seek ignorado");
        return;
    };
    let dir = TempDir::new("seek");
    let path = dir.path().join("seek.mp4");
    assert!(generate(
        &ffmpeg,
        &path,
        &[
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac"
        ]
    ));

    let info = probe(&path).unwrap();
    let (width, height) = info.decode_size(180);
    let decoder = VideoDecoder::spawn(&path, 1.0, width, height, info.fps, false).unwrap();
    let frames = decode_all(&decoder, Duration::from_secs(10));
    let first = frames.first().expect("nenhum quadro após o seek");
    assert!(
        (first.0 - 1.0).abs() < 0.10,
        "primeiro PTS após seek: {}",
        first.0
    );
}

#[test]
fn audio_command_produces_expected_pcm_duration() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("FFmpeg ausente; teste de áudio ignorado");
        return;
    };
    let dir = TempDir::new("audio");
    let path = dir.path().join("audio.m4a");
    assert!(generate(&ffmpeg, &path, &["-vn", "-c:a", "aac"]));

    let info = probe(&path).unwrap();
    let audio = info.audio.as_ref().expect("faixa de áudio");
    let output = Command::new(&ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .arg("-i")
        .arg(&path)
        .args(["-map", "0:a:0", "-vn", "-sn", "-dn", "-f", "f32le"])
        .args(["-ac", "2", "-ar", "48000"])
        .arg("pipe:1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());

    let seconds = output.stdout.len() as f64 / 4.0 / 2.0 / 48_000.0;
    assert!(
        (seconds - 2.0).abs() < 0.2,
        "PCM de {seconds:.3}s para uma faixa de {:.3}s",
        info.duration
    );
    assert!(audio.sample_rate > 0);
}

#[test]
fn looping_restarts_without_entering_ended() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("FFmpeg ausente; teste de loop ignorado");
        return;
    };
    let dir = TempDir::new("loop");
    let path = dir.path().join("loop.mp4");
    assert!(generate(
        &ffmpeg,
        &path,
        &[
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac"
        ]
    ));

    let options = OpenOptions {
        max_height: 180,
        hardware: false,
        volume: 0.0,
        muted: true,
        autoplay: true,
    };
    let mut session = PlayerSession::open(&path, options).expect("abrir vídeo");
    session.set_looping(true);

    let start = Instant::now();
    let mut near_end = false;
    let mut wrapped = false;
    let mut decoded_before_wrap = 0;
    while start.elapsed() < Duration::from_secs(6) {
        session.poll();
        assert_ne!(
            session.state,
            PlaybackState::Ended,
            "em loop a sessão não deve chegar a encerrado"
        );
        assert_ne!(session.state, PlaybackState::Error, "{:?}", session.error);
        let time = session.current_time();
        if time > 1.7 {
            near_end = true;
        } else if near_end && time < 0.5 && !wrapped {
            wrapped = true;
            decoded_before_wrap = session.stats.decoded;
        }
        if wrapped {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(wrapped, "a reprodução não recomeçou ao chegar ao fim");
    assert!(
        decoded_before_wrap > 40,
        "apenas {decoded_before_wrap} quadros antes de recomeçar"
    );
    // O reinício deve continuar entregando quadros normalmente.
    let seq = session.frame_seq;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && session.frame_seq == seq {
        session.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        session.frame_seq > seq,
        "a sessão não voltou a produzir quadros após o loop"
    );
}

#[test]
#[ignore = "requer um dispositivo de áudio WASAPI"]
fn audio_engine_advances_with_wall_clock() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("FFmpeg ausente; teste de áudio ignorado");
        return;
    };
    let dir = TempDir::new("audio_engine");
    let path = dir.path().join("clock.mp4");
    assert!(generate(
        &ffmpeg,
        &path,
        &[
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac"
        ]
    ));
    let info = probe(&path).unwrap();

    let engine = AudioEngine::spawn(&info, 0.0, 0.0).expect("abrir dispositivo de áudio");
    let start = Instant::now();
    let mut prebuffered = false;
    while start.elapsed() < Duration::from_millis(2500) {
        if !prebuffered && engine.buffered_seconds() >= 0.30 {
            engine.play();
            prebuffered = true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(prebuffered, "o áudio nunca pré-bufferizou");
    let frames = engine.frames_consumed() as f64;
    let seconds = frames / engine.sample_rate as f64;
    assert!(
        (1.8..=2.6).contains(&seconds),
        "relógio de áudio avançou {seconds:.3}s em 2,5s"
    );
    assert!(engine.underruns() <= 1, "underruns: {}", engine.underruns());
}
