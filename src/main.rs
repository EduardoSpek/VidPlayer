//! Aplicação de janela: sem console próprio. Quando iniciada a partir de um
//! terminal, `console::attach_parent` reaproveita o console do pai para que
//! `--diagnose`, `--help` e `--version` continuem imprimindo normalmente.
#![windows_subsystem = "windows"]

mod app;
mod instance;
mod theme;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use vidplayer::engine::{OpenOptions, PlaybackState, PlayerSession};
use vidplayer::settings::Settings;

fn main() {
    #[cfg(windows)]
    console::attach_parent();

    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return;
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("{} {}", vidplayer::APP_NAME, vidplayer::VERSION);
        return;
    }
    if let Some(index) = args.iter().position(|arg| arg == "--diagnose") {
        let Some(path) = args.get(index + 1) else {
            eprintln!("uso: vidplayer --diagnose <arquivo> [segundos]");
            std::process::exit(2);
        };
        let seconds = args
            .get(index + 2)
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(3.0);
        std::process::exit(run_diagnose(&PathBuf::from(path), seconds));
    }

    let startup = args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .map(PathBuf::from);

    // Instância única: se já existe uma janela aberta, encaminha o arquivo para
    // ela e encerra esta execução.
    #[cfg(windows)]
    let _guard = match instance::acquire() {
        Some(guard) => guard,
        None => {
            instance::send_open_request(startup.as_deref());
            return;
        }
    };

    if let Err(err) = run_gui(startup) {
        eprintln!("erro ao abrir a janela: {err}");
    }
}

fn print_help() {
    println!("{} {}", vidplayer::APP_NAME, vidplayer::VERSION);
    println!("Player de vídeos leve para Windows.\n");
    println!("uso: vidplayer [arquivo]");
    println!("     vidplayer --diagnose <arquivo> [segundos]");
    println!("     vidplayer --version");
    println!(
        "\nDesenvolvido por {} ({})",
        vidplayer::AUTHOR,
        vidplayer::INSTAGRAM_HANDLE
    );
}

fn run_gui(startup: Option<PathBuf>) -> eframe::Result<()> {
    let settings = Settings::load();
    let size = settings
        .window_size
        .unwrap_or(vidplayer::DEFAULT_WINDOW_SIZE);
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(size)
        // Permite o modo lateral (30% da tela) em monitores pequenos.
        .with_min_inner_size([200.0, 150.0])
        .with_icon(make_icon())
        .with_title(vidplayer::APP_NAME)
        .with_window_level(if settings.always_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        });
    // Com "lembrar tamanho e posição" ativo, a janela reabre no mesmo lugar.
    if settings.remember_window {
        if let Some(position) = settings.window_pos {
            viewport = viewport.with_position(position);
        }
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        vidplayer::APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(app::VidPlayerApp::new(cc, settings, startup)))),
    )
}

fn make_icon() -> egui::IconData {
    let size = 64_u32;
    let mut rgba = vec![0_u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let index = ((y * size + x) * 4) as usize;
            if rounded_rect_inside(px, py, size as f32, 14.0) {
                rgba[index..index + 4].copy_from_slice(&[18, 21, 28, 255]);
            }
        }
    }

    let center = (size as f32 * 0.52, size as f32 * 0.50);
    let scale = size as f32 * 0.26;
    let a = (center.0 - scale * 0.60, center.1 - scale);
    let b = (center.0 - scale * 0.60, center.1 + scale);
    let c = (center.0 + scale * 1.00, center.1);
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            if point_in_triangle(px, py, a, b, c) {
                let index = ((y * size + x) * 4) as usize;
                rgba[index..index + 4].copy_from_slice(&[86, 190, 255, 255]);
            }
        }
    }

    egui::IconData {
        rgba,
        width: size,
        height: size,
    }
}

fn rounded_rect_inside(x: f32, y: f32, size: f32, radius: f32) -> bool {
    let half = size / 2.0;
    let qx = (x - half).abs() - (half - radius);
    let qy = (y - half).abs() - (half - radius);
    let distance = qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - radius;
    distance <= 0.0
}

fn point_in_triangle(px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let d1 = edge(px, py, a, b);
    let d2 = edge(px, py, b, c);
    let d3 = edge(px, py, c, a);
    let has_negative = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_positive = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_negative && has_positive)
}

fn edge(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    (px - b.0) * (a.1 - b.1) - (a.0 - b.0) * (py - b.1)
}

fn run_diagnose(path: &Path, seconds: f64) -> i32 {
    let options = OpenOptions {
        max_height: 1080,
        hardware: true,
        volume: 0.0,
        muted: true,
        autoplay: true,
    };
    let mut session = match PlayerSession::open(path, options) {
        Ok(session) => session,
        Err(err) => {
            eprintln!("ERRO: {err}");
            return 1;
        }
    };

    let info = &session.info;
    let has_video = info.has_video();
    println!("arquivo={}", info.path.display());
    println!("container={}", info.container);
    println!(
        "video={} {}x{}@{:.3}fps rotacao={}",
        info.video_codec,
        info.display_width(),
        info.display_height(),
        info.fps,
        info.rotation
    );
    match &info.audio {
        Some(audio) => println!(
            "audio={} {}Hz {}ch",
            audio.codec, audio.sample_rate, audio.channels
        ),
        None => println!("audio=nenhum"),
    }
    println!("duracao={:.3}", info.duration);

    let start = Instant::now();
    let limit = (seconds + 2.0).max(0.5);
    loop {
        session.poll();
        match session.state {
            PlaybackState::Error => {
                eprintln!(
                    "ERRO: {}",
                    session
                        .error
                        .clone()
                        .unwrap_or_else(|| "desconhecido".into())
                );
                return 1;
            }
            PlaybackState::Ended => break,
            _ => {}
        }
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed >= seconds && session.stats.decoded > 0 {
            break;
        }
        if elapsed >= limit {
            break;
        }
        std::thread::sleep(Duration::from_millis(4));
    }

    let stats = &session.stats;
    println!(
        "quadros={} descartados={} fila={} buffer_ms={:.1} underruns={} drift_ms={:.1} audio_ativo={}",
        stats.decoded,
        stats.dropped,
        stats.queue,
        stats.buffered * 1000.0,
        stats.underruns,
        stats.drift * 1000.0,
        stats.audio
    );
    if let Some(warning) = &session.audio_error {
        println!("aviso_audio={warning}");
    }
    if let Some(warning) = &session.video_warning {
        println!("aviso_video={warning}");
    }
    println!(
        "posicao={:.3} audio_rate={:?} audio_frames={}",
        session.current_time(),
        session.audio_rate(),
        session.audio_frames()
    );

    if has_video && stats.decoded == 0 {
        eprintln!("ERRO: nenhum quadro decodificado");
        return 1;
    }
    if session.state == PlaybackState::Error {
        return 1;
    }
    println!("RESULTADO=OK");
    0
}

/// Reaproveita o console do terminal que iniciou o app, sem criar uma janela
/// de console no modo gráfico.
#[cfg(windows)]
mod console {
    use std::ffi::c_void;

    type Handle = *mut c_void;

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;
    const INVALID_HANDLE_VALUE: Handle = usize::MAX as Handle;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleWindow() -> Handle;
        fn AttachConsole(process_id: u32) -> i32;
        fn GetStdHandle(kind: u32) -> Handle;
        fn SetStdHandle(kind: u32, handle: Handle) -> i32;
        fn CreateFileA(
            name: *const u8,
            access: u32,
            share: u32,
            security: *mut c_void,
            creation: u32,
            flags: u32,
            template: Handle,
        ) -> Handle;
    }

    pub fn attach_parent() {
        // SAFETY: chamadas Win32 padrão, sem estado compartilhado. Os handles
        // abertos aqui permanecem válidos durante toda a execução.
        unsafe {
            if !GetConsoleWindow().is_null() {
                return;
            }
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                return;
            }
            // Não sobrescrever handles redirecionados para arquivo/pipe.
            bind(STD_OUTPUT_HANDLE, b"CONOUT$\0");
            bind(STD_ERROR_HANDLE, b"CONOUT$\0");
            bind(STD_INPUT_HANDLE, b"CONIN$\0");
        }
    }

    unsafe fn bind(kind: u32, name: &[u8]) {
        let current = GetStdHandle(kind);
        if !current.is_null() && current != INVALID_HANDLE_VALUE {
            return;
        }
        let handle = CreateFileA(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if handle != INVALID_HANDLE_VALUE {
            SetStdHandle(kind, handle);
        }
    }
}
