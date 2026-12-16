//! Interface do VidPlayer (egui/eframe).
//!
//! A UI não conhece FFmpeg nem WASAPI: consome [`PlayerSession`] e desenha o
//! quadro mais recente. Controles flutuam sobre o vídeo, então a área de
//! imagem não muda de tamanho quando a barra aparece em tela cheia.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Margin, Pos2, Rect, RichText,
    Sense, Stroke, Vec2,
};
use vidplayer::engine::{MediaInfo, OpenOptions, PlaybackState, PlayerSession};
use vidplayer::playlist;
use vidplayer::settings::Settings;
use vidplayer::{APP_NAME, AUTHOR, INSTAGRAM_HANDLE, INSTAGRAM_URL, VERSION};

use crate::instance;
use crate::theme;

/// Posicionamentos rápidos acionados por Ctrl+0/1/2.
#[derive(Clone, Copy)]
enum LayoutMode {
    /// Volta ao tamanho padrão do app e centraliza na tela.
    Center,
    /// Faixa vertical na borda esquerda (30% da largura, altura da área útil).
    LeftStrip,
    /// Faixa vertical na borda direita (30% da largura, altura da área útil).
    RightStrip,
}

/// Tempo sem movimento do mouse até os controles se esconderem em tela cheia.
/// Em janela eles somem assim que o ponteiro sai do player.
const CONTROLS_IDLE_TIMEOUT: Duration = Duration::from_millis(2500);

/// Reserva no eixo Y para a barra de tarefas e margem de respiro, descontada
/// da altura do monitor nos modos Centralizado e Faixa lateral (Ctrl+0/1/2).
const TASKBAR_RESERVE: f32 = 72.0;

pub struct VidPlayerApp {
    settings: Settings,
    session: Option<PlayerSession>,
    logo: egui::TextureHandle,
    texture: Option<egui::TextureHandle>,
    texture_size: [usize; 2],
    last_frame_seq: u64,
    error: Option<String>,
    seek_preview: Option<f64>,
    fullscreen: bool,
    controls_visible: bool,
    /// Só revela os controles depois de um movimento ou clique do mouse, para
    /// que eles não apareçam sozinhos assim que o vídeo é aberto.
    controls_armed: bool,
    /// Posição de referência do ponteiro em coordenadas de tela, usada para
    /// medir o deslocamento real do mouse. Comparar posições de tela ignora o
    /// movimento relativo causado quando a janela se reposiciona.
    pointer_anchor: Option<Pos2>,
    /// Instante do último movimento ou clique do mouse. Em tela cheia o
    /// ponteiro está sempre sobre o player, então é o tempo que esconde os
    /// controles.
    last_mouse_activity: Option<Instant>,
    /// Retângulo interno da janela no quadro anterior.
    last_inner_rect: Option<Rect>,
    show_stats: bool,
    show_settings: bool,
    show_about: bool,
    show_info: bool,
    dragging: bool,
    last_window_size: Option<[f32; 2]>,
    last_window_pos: Option<[f32; 2]>,
    window_maximized: bool,
    window_minimized: bool,
    fitted_window: bool,
    last_request_poll: Instant,
    pending_layout: Option<(LayoutMode, u8)>,
    /// Retângulo do painel central (vídeo) no quadro anterior, nas
    /// coordenadas da janela (como `hover_pos` e `ui.max_rect`); os
    /// controles só aparecem com o ponteiro nele.
    last_video_rect: Option<Rect>,
    /// Arquivos da playlist exibidos no painel lateral.
    playlist: Vec<PathBuf>,
    show_playlist: bool,
    /// O auto-avanço já foi tentado para o vídeo encerrado atual; evita
    /// repetir a abertura do próximo item a cada quadro.
    ended_advance_done: bool,
}

impl VidPlayerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: Settings,
        startup: Option<PathBuf>,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        // Ctrl+0 é usado para centralizar/fechar o vídeo; o zoom por teclado do
        // egui também consome Ctrl+0 antes da UI, então ele é desativado.
        cc.egui_ctx
            .options_mut(|options| options.zoom_with_keyboard = false);
        // Arquivos da playlist salva que não existem mais saem da lista.
        let mut playlist = settings.playlist.clone();
        playlist.retain(|path| path.is_file());
        let show_playlist = settings.playlist_visible;
        let mut app = Self {
            settings,
            session: None,
            logo: cc.egui_ctx.load_texture(
                "vidplayer-logo",
                vidplayer::icon::logo_color_image(),
                egui::TextureOptions::LINEAR,
            ),
            texture: None,
            texture_size: [0, 0],
            last_frame_seq: 0,
            error: None,
            seek_preview: None,
            fullscreen: false,
            controls_visible: true,
            controls_armed: false,
            pointer_anchor: None,
            last_mouse_activity: None,
            last_inner_rect: None,
            show_stats: false,
            show_settings: false,
            show_about: false,
            show_info: false,
            dragging: false,
            last_window_size: None,
            last_window_pos: None,
            window_maximized: false,
            window_minimized: false,
            fitted_window: false,
            last_request_poll: Instant::now(),
            pending_layout: None,
            last_video_rect: None,
            playlist,
            show_playlist,
            ended_advance_done: false,
        };
        if let Some(path) = startup {
            app.open_path(&cc.egui_ctx, path);
        }
        app
    }

    /// Traz a janela para frente ao abrir um vídeo, mesmo que esteja
    /// minimizada, oculta ou atrás de outras janelas.
    fn reveal_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        // `Minimized(false)` restaura a janela; só enviar quando necessário
        // para não desfazer uma janela maximizada.
        let minimized = ctx
            .input(|input| input.viewport().minimized)
            .unwrap_or(false);
        if minimized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn open_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        let options = OpenOptions {
            max_height: self.settings.max_height,
            hardware: self.settings.hardware,
            volume: self.settings.volume,
            muted: self.settings.muted,
            autoplay: true,
        };
        match PlayerSession::open(&path, options) {
            Ok(mut session) => {
                session.set_looping(self.settings.loop_playback);
                self.session = Some(session);
                self.texture = None;
                self.texture_size = [0, 0];
                self.last_frame_seq = 0;
                self.error = None;
                self.seek_preview = None;
                self.settings.last_dir = path.parent().map(Path::to_path_buf);
                // Os controles começam ocultos; só aparecem no primeiro
                // movimento ou clique do mouse sobre o player.
                self.controls_visible = false;
                self.controls_armed = false;
                // Recomeça a referência de movimento a partir daqui.
                self.pointer_anchor = None;
                self.last_mouse_activity = None;
                self.ended_advance_done = false;
                self.mount_playlist_for_path(ctx, &path, false);
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| APP_NAME.to_string());
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!("{name} — {APP_NAME}")));
                self.reveal_window(ctx);
            }
            Err(err) => {
                self.error = Some(err.to_string());
                self.reveal_window(ctx);
            }
        }
    }

    /// Grava a playlist e a visibilidade do painel nas preferências.
    fn persist_playlist(&mut self) {
        self.settings.playlist = self.playlist.clone();
        self.settings.playlist_visible = self.show_playlist;
        self.settings.save();
    }

    fn set_playlist_visible(&mut self, visible: bool, ctx: &egui::Context) {
        let opened = visible && !self.show_playlist;
        self.show_playlist = visible;
        self.persist_playlist();
        if opened {
            self.on_playlist_opened(ctx);
        }
    }

    /// Ao abrir a playlist, a janela vai para o layout centralizado
    /// (Ctrl+Num0), para vídeo e painel terem espaço lado a lado. Se ela
    /// estiver maximizada ou em tela cheia, nada muda: maximizada continua
    /// maximizada e a tela continua cheia.
    fn on_playlist_opened(&mut self, ctx: &egui::Context) {
        let maximized = ctx
            .input(|input| input.viewport().maximized)
            .unwrap_or(self.window_maximized);
        let fullscreen = self.fullscreen
            || ctx
                .input(|input| input.viewport().fullscreen)
                .unwrap_or(false);
        if maximized || fullscreen {
            return;
        }
        self.request_layout(ctx, LayoutMode::Center);
    }

    /// Pasta inicial dos diálogos da playlist: a do arquivo atual, a do
    /// primeiro item da lista ou o último diretório usado.
    fn playlist_dialog_dir(&self) -> Option<PathBuf> {
        if let Some(session) = &self.session {
            if let Some(dir) = session.info.path.parent() {
                return Some(dir.to_path_buf());
            }
        }
        if let Some(first) = self.playlist.first() {
            if let Some(dir) = first.parent() {
                return Some(dir.to_path_buf());
            }
        }
        self.settings.last_dir.clone()
    }

    /// Aplica uma pasta à playlist conforme o modo Substituir/Mesclar.
    fn add_folder_path(&mut self, folder: &Path) {
        playlist::apply_folder(
            &mut self.playlist,
            folder,
            self.settings.playlist_folder_merge,
        );
        self.settings.last_dir = Some(folder.to_path_buf());
        self.persist_playlist();
    }

    fn add_folder_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Adicionar pasta à playlist");
        if let Some(dir) = self.playlist_dialog_dir() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(folder) = dialog.pick_folder() {
            self.add_folder_path(&folder);
        }
    }

    /// Acrescenta um arquivo à playlist (sem reproduzi-lo).
    fn add_file_path(&mut self, path: &Path) -> bool {
        let added = playlist::add_file(&mut self.playlist, path);
        if added {
            if let Some(dir) = path.parent() {
                self.settings.last_dir = Some(dir.to_path_buf());
            }
            self.persist_playlist();
        }
        added
    }

    fn add_file_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Adicionar arquivo à playlist");
        if let Some(dir) = self.playlist_dialog_dir() {
            dialog = dialog.set_directory(dir);
        }
        let dialog = dialog
            .add_filter("Vídeos", playlist::VIDEO_EXTENSIONS)
            .add_filter("Áudio", playlist::AUDIO_EXTENSIONS)
            .add_filter("Todos os arquivos", &["*"]);
        if let Some(path) = dialog.pick_file() {
            self.add_file_path(&path);
        }
    }

    /// Montagem automática: se a opção "pasta ao abrir" estiver ativa e o
    /// arquivo ainda não estiver na lista, aplica a pasta dele conforme o
    /// modo Substituir/Mesclar. Com `force` (ligar a opção com um vídeo já
    /// aberto), monta mesmo se o arquivo atual já estiver na lista.
    fn mount_playlist_for_path(&mut self, ctx: &egui::Context, path: &Path, force: bool) {
        if !self.settings.playlist_from_folder {
            return;
        }
        if !force && playlist::contains_path(&self.playlist, path) {
            return;
        }
        let Some(folder) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) else {
            return;
        };
        let folder = folder.to_path_buf();
        playlist::apply_folder(
            &mut self.playlist,
            &folder,
            self.settings.playlist_folder_merge,
        );
        let opened = self.settings.playlist_auto_show && !self.show_playlist;
        if opened {
            self.show_playlist = true;
        }
        self.persist_playlist();
        if opened {
            self.on_playlist_opened(ctx);
        }
    }

    /// Abre o próximo/anterior item da playlist em relação ao arquivo atual.
    fn play_neighbor(&mut self, ctx: &egui::Context, next: bool) {
        let Some(current) = self
            .session
            .as_ref()
            .map(|session| session.info.path.clone())
        else {
            return;
        };
        let target = if next {
            playlist::next_path(&self.playlist, &current)
        } else {
            playlist::prev_path(&self.playlist, &current)
        }
        .cloned();
        if let Some(path) = target {
            self.open_path(ctx, path);
        }
    }

    /// Auto-avanço: ao fim do vídeo, abre o próximo item uma única vez.
    /// Com loop ligado a sessão nunca chega a `Ended`, então ele tem
    /// precedência. Se a abertura do próximo falhar, a sessão encerrada
    /// permanece e a guarda impede novas tentativas.
    fn maybe_advance_playlist(&mut self, ctx: &egui::Context) {
        if !self.settings.playlist_auto_advance || self.ended_advance_done {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        if session.state != PlaybackState::Ended {
            return;
        }
        self.ended_advance_done = true;
        let current = session.info.path.clone();
        if let Some(path) = playlist::next_path(&self.playlist, &current).cloned() {
            self.open_path(ctx, path);
        }
    }

    /// Consome pedidos deixados por uma segunda execução do app: abre o
    /// arquivo nela ou apenas traz a janela existente para frente.
    fn poll_open_request(&mut self, ctx: &egui::Context) {
        if self.last_request_poll.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.last_request_poll = Instant::now();
        match instance::take_request() {
            Some(instance::OpenRequest::File(path)) => self.open_path(ctx, path),
            Some(instance::OpenRequest::Reveal) => self.reveal_window(ctx),
            None => {}
        }
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new().set_title("Abrir vídeo");
        if let Some(dir) = &self.settings.last_dir {
            dialog = dialog.set_directory(dir);
        }
        let dialog = dialog
            .add_filter("Vídeos", playlist::VIDEO_EXTENSIONS)
            .add_filter("Áudio", playlist::AUDIO_EXTENSIONS)
            .add_filter("Todos os arquivos", &["*"]);

        if let Some(path) = dialog.pick_file() {
            self.open_path(ctx, path);
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
    }

    /// Agenda um posicionamento para o próximo quadro, dando tempo para o
    /// sistema aplicar comandos pendentes (como sair da tela cheia).
    fn request_layout(&mut self, ctx: &egui::Context, mode: LayoutMode) {
        let was_fullscreen = self.fullscreen;
        if was_fullscreen {
            self.toggle_fullscreen(ctx);
        }
        self.pending_layout = Some((mode, if was_fullscreen { 2 } else { 1 }));
    }

    fn apply_pending_layout(&mut self, ctx: &egui::Context) {
        let Some((mode, delay)) = self.pending_layout else {
            return;
        };
        if delay > 0 {
            self.pending_layout = Some((mode, delay - 1));
            return;
        }
        if ctx
            .input(|input| input.viewport().fullscreen)
            .unwrap_or(false)
        {
            return;
        }
        if self.apply_layout(ctx, mode) {
            self.pending_layout = None;
        }
    }

    /// Aplica o layout; retorna `false` quando o sistema ainda não informou a
    /// geometria da janela (o pedido é tentado novamente no quadro seguinte).
    fn apply_layout(&mut self, ctx: &egui::Context, mode: LayoutMode) -> bool {
        let (monitor, inner, outer) = ctx.input(|input| {
            let viewport = input.viewport();
            (
                viewport.monitor_size,
                viewport.inner_rect,
                viewport.outer_rect,
            )
        });
        let (Some(monitor), Some(inner), Some(outer)) = (monitor, inner, outer) else {
            return false;
        };

        let decoration = Vec2::new(
            (outer.width() - inner.width()).max(0.0),
            (outer.height() - inner.height()).max(0.0),
        );

        match mode {
            LayoutMode::Center => {
                // Volta ao tamanho padrão do app e centraliza na área útil.
                let area = Vec2::new(monitor.x, (monitor.y - TASKBAR_RESERVE).max(360.0));
                let inner_target = Vec2::new(
                    vidplayer::DEFAULT_WINDOW_SIZE[0].min((area.x - decoration.x).max(200.0)),
                    vidplayer::DEFAULT_WINDOW_SIZE[1].min((area.y - decoration.y).max(150.0)),
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(inner_target));
                let outer_size = inner_target + decoration;
                let position = Pos2::new(
                    ((area.x - outer_size.x) * 0.5).max(0.0),
                    ((area.y - outer_size.y) * 0.5).max(0.0),
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));
            }
            LayoutMode::LeftStrip | LayoutMode::RightStrip => {
                // Faixa vertical: 30% da largura do monitor e altura da área
                // útil, descontando a reserva da barra de tarefas para a
                // borda inferior não ficar escondida atrás dela.
                let outer_width = (monitor.x * 0.30).max(200.0);
                let inner_target = Vec2::new(
                    (outer_width - decoration.x).max(200.0),
                    (monitor.y - TASKBAR_RESERVE - decoration.y).max(150.0),
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(inner_target));
                let x = match mode {
                    LayoutMode::RightStrip => (monitor.x - outer_width).max(0.0),
                    _ => 0.0,
                };
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(Pos2::new(x, 0.0)));
            }
        }

        true
    }

    fn handle_dropped(&mut self, ctx: &egui::Context) {
        let files = ctx.input(|input| input.raw.dropped_files.clone());
        self.dragging = ctx.input(|input| !input.raw.hovered_files.is_empty());
        // Pastas entram na playlist conforme o modo Substituir/Mesclar;
        // arquivos de mídia são acrescentados e o primeiro é reproduzido.
        let mut first_media: Option<PathBuf> = None;
        let mut handled = false;
        for file in &files {
            let path = file.path();
            if path.as_os_str().is_empty() {
                continue;
            }
            if path.is_dir() {
                handled = true;
                self.add_folder_path(path);
            } else if playlist::is_media_file(path) {
                handled = true;
                if first_media.is_none() {
                    first_media = Some(path.to_path_buf());
                }
                self.add_file_path(path);
            }
        }
        if let Some(path) = first_media {
            self.open_path(ctx, path);
        } else if !handled {
            // Arquivo sem extensão conhecida: mantém o comportamento antigo
            // de tentar abrir o primeiro item solto.
            if let Some(path) = files.first().map(|file| file.path().to_path_buf()) {
                self.open_path(ctx, path);
            }
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|memory| memory.focused().is_some()) {
            return;
        }
        let (space, left, right, up, down, mute, fullscreen, escape, home, end, stats, enter) = ctx
            .input(|input| {
                (
                    input.key_pressed(egui::Key::Space),
                    input.key_pressed(egui::Key::ArrowLeft),
                    input.key_pressed(egui::Key::ArrowRight),
                    input.key_pressed(egui::Key::ArrowUp),
                    input.key_pressed(egui::Key::ArrowDown),
                    input.key_pressed(egui::Key::M),
                    input.key_pressed(egui::Key::F),
                    input.key_pressed(egui::Key::Escape),
                    input.key_pressed(egui::Key::Home),
                    input.key_pressed(egui::Key::End),
                    input.key_pressed(egui::Key::I),
                    input.key_pressed(egui::Key::Enter),
                )
            });
        // `consume_key` compara os modificadores do próprio evento: um Ctrl+O
        // rápido pode soltar o Ctrl antes do fim do quadro.
        let open = ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::O));
        let center_window =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::Num0));
        let dock_left =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::Num1));
        let dock_right =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::Num2));
        let toggle_playlist =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::P));
        let shift = ctx.input(|input| input.modifiers.shift);

        if open {
            self.open_dialog(ctx);
            return;
        }
        if toggle_playlist {
            let visible = !self.show_playlist;
            self.set_playlist_visible(visible, ctx);
        }
        if center_window {
            // Volta ao tamanho padrão e centraliza, sem interromper o vídeo.
            self.request_layout(ctx, LayoutMode::Center);
        }
        if dock_left {
            self.request_layout(ctx, LayoutMode::LeftStrip);
        }
        if dock_right {
            self.request_layout(ctx, LayoutMode::RightStrip);
        }
        if self.show_settings || self.show_about || self.show_info {
            if escape {
                self.show_about = false;
                self.show_settings = false;
                self.show_info = false;
            }
            return;
        }
        if space {
            if let Some(session) = &mut self.session {
                session.toggle();
            }
        }
        if stats {
            self.show_stats = !self.show_stats;
        }
        if mute {
            if let Some(session) = &mut self.session {
                let muted = !session.muted;
                session.set_muted(muted);
                self.settings.muted = muted;
            }
        }
        if up || down {
            let step = if up { 0.05 } else { -0.05 };
            if let Some(session) = &mut self.session {
                let volume = (session.volume + step).clamp(0.0, 1.0);
                session.set_volume(volume);
                if volume > 0.0 && session.muted {
                    session.set_muted(false);
                    self.settings.muted = false;
                }
                self.settings.volume = volume;
            }
        }
        if left || right {
            let delta = if shift { 30.0 } else { 5.0 };
            if let Some(session) = &mut self.session {
                let target = session.current_time() + if right { delta } else { -delta };
                session.seek(target);
            }
        }
        if home {
            if let Some(session) = &mut self.session {
                session.seek(0.0);
            }
        }
        if end {
            if let Some(session) = &mut self.session {
                let end = session.duration();
                session.seek(end);
            }
        }
        if fullscreen || enter {
            self.toggle_fullscreen(ctx);
        }
        if escape && self.fullscreen {
            self.toggle_fullscreen(ctx);
        }
    }

    fn poll_session(&mut self, ctx: &egui::Context) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.poll();
        if session.frame_seq != self.last_frame_seq {
            if let Some(frame) = &session.current {
                let size = [frame.width as usize, frame.height as usize];
                // O vídeo é opaco (alfa 255), então premultiplicado é
                // equivalente e evita uma multiplicação por pixel.
                let image = egui::ColorImage::from_rgba_premultiplied(size, &frame.data);
                if self.texture_size == size {
                    if let Some(texture) = &mut self.texture {
                        texture.set(image, egui::TextureOptions::LINEAR);
                    } else {
                        self.texture =
                            Some(ctx.load_texture("video", image, egui::TextureOptions::LINEAR));
                    }
                } else {
                    self.texture =
                        Some(ctx.load_texture("video", image, egui::TextureOptions::LINEAR));
                    self.texture_size = size;
                }
                self.last_frame_seq = session.frame_seq;
            }
        }
    }

    /// Ajusta a janela uma única vez, depois de o sistema informar o tamanho do
    /// monitor: limita à área útil (para não esconder os controles atrás da
    /// barra de tarefas) e centraliza na tela. Com "lembrar tamanho e posição",
    /// a geometria salva é restaurada exatamente como foi fechada.
    fn fit_and_center_window(&mut self, ctx: &egui::Context) {
        if self.fitted_window {
            return;
        }
        if self.settings.remember_window && self.settings.window_pos.is_some() {
            // Preserva também a faixa lateral (30% x altura da área útil) criada
            // pelas hotkeys, sem aplicar os limites da janela centralizada.
            self.fitted_window = true;
            return;
        }
        let (monitor, inner, outer) = ctx.input(|input| {
            let viewport = input.viewport();
            (
                viewport.monitor_size,
                viewport.inner_rect,
                viewport.outer_rect,
            )
        });
        let (Some(monitor), Some(inner), Some(outer)) = (monitor, inner, outer) else {
            return;
        };

        let decoration = Vec2::new(
            (outer.width() - inner.width()).max(0.0),
            (outer.height() - inner.height()).max(0.0),
        );
        // Reserva para barra de tarefas e margem de respiro.
        let usable = Vec2::new(
            (monitor.x - 24.0).max(640.0),
            (monitor.y - TASKBAR_RESERVE).max(360.0),
        );
        let target = Vec2::new(
            inner.width().min(usable.x - decoration.x).max(640.0),
            inner.height().min(usable.y - decoration.y).max(360.0),
        );
        if target.x < inner.width() - 1.0 || target.y < inner.height() - 1.0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
        }

        // Centraliza usando o tamanho externo já ajustado, descontando a
        // reserva inferior da barra de tarefas.
        let target_outer = target + decoration;
        let center_area = Vec2::new(monitor.x, (monitor.y - TASKBAR_RESERVE).max(360.0));
        let position = Pos2::new(
            ((center_area.x - target_outer.x) * 0.5).max(0.0),
            ((center_area.y - target_outer.y) * 0.5).max(0.0),
        );
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));

        self.fitted_window = true;
    }

    /// Em janela, os controles aparecem com o ponteiro sobre o player e somem
    /// na hora em que o mouse sai. Em tela cheia o ponteiro está sempre sobre o
    /// player, então eles aparecem com o movimento do mouse e se escondem
    /// quando ele para. Ao abrir um vídeo ficam ocultos até a primeira
    /// interação.
    fn update_controls_visibility(&mut self, ctx: &egui::Context) {
        let (hover_pos, pointer_pressed, inner_rect) = ctx.input(|input| {
            (
                input.pointer.hover_pos(),
                input.pointer.any_pressed(),
                input.viewport().inner_rect,
            )
        });
        // `hover_pos` é relativo à janela; somar o retângulo interno dá a
        // posição na tela, que não muda quando a janela se reposiciona.
        let pointer_screen = hover_pos
            .zip(inner_rect)
            .map(|(pos, rect)| rect.min + pos.to_vec2());
        // Os controles só valem sobre o vídeo: com o ponteiro sobre a
        // playlist (ou fora da janela) eles somem. Sem retângulo do quadro
        // anterior (primeira entrada no player), cai para "sobre a janela".
        // `hover_pos` e o retângulo do vídeo vivem no mesmo espaço (o da
        // janela); `pointer_screen` (espaço do monitor) NÃO serve aqui —
        // numa faixa à direita ele nunca cairia dentro do retângulo.
        let pointer_over_player = match (hover_pos, self.last_video_rect) {
            (Some(pos), Some(rect)) => rect.contains(pos),
            _ => hover_pos.is_some(),
        };

        // Movimento só conta com a janela parada: enquanto ela se move ou
        // redimensiona, o Windows manda eventos de cursor com coordenadas
        // relativas à nova posição, o que pareceria movimento do mouse.
        let window_stable = inner_rect.is_some() && inner_rect == self.last_inner_rect;
        let mut moved = false;
        if !window_stable || self.pointer_anchor.is_none() {
            // Nova referência: nada do que aconteceu antes conta como movimento.
            self.pointer_anchor = pointer_screen;
        } else if let (Some(anchor), Some(now)) = (self.pointer_anchor, pointer_screen) {
            // Mais de 2 pontos: ignora tremores e arredondamentos.
            if (now - anchor).length_sq() > 4.0 {
                self.pointer_anchor = Some(now);
                moved = true;
            }
        }
        // A janela pode abrir embaixo de um mouse parado: sem movimento (ou
        // clique) depois de abrir o vídeo, os controles continuam ocultos.
        if moved || pointer_pressed {
            self.controls_armed = true;
            self.last_mouse_activity = Some(Instant::now());
        }
        self.last_inner_rect = inner_rect;

        // Em tela cheia o ponteiro nunca sai do player; o tempo parado é o que
        // esconde os controles.
        let fullscreen_active = self
            .last_mouse_activity
            .is_some_and(|when| when.elapsed() < CONTROLS_IDLE_TIMEOUT);
        self.controls_visible = !self.settings.auto_hide_controls
            || (self.fullscreen && fullscreen_active)
            || (!self.fullscreen && self.controls_armed && pointer_over_player)
            || self.seek_preview.is_some()
            || self.show_settings
            || self.show_about
            || self.show_info;
        if self.session.is_some() && !self.controls_visible && pointer_over_player {
            // Sem controles, some também o ponteiro sobre o vídeo — mas
            // sobre a playlist o cursor continua visível e clicável.
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
    }

    fn track_window_geometry(&mut self, ctx: &egui::Context) {
        self.last_window_size = ctx.input(|input| {
            input
                .viewport()
                .inner_rect
                .map(|rect| [rect.width(), rect.height()])
        });
        self.last_window_pos = ctx.input(|input| {
            input
                .viewport()
                .outer_rect
                .map(|rect| [rect.min.x, rect.min.y])
        });
        self.window_maximized = ctx
            .input(|input| input.viewport().maximized)
            .unwrap_or(false);
        self.window_minimized = ctx
            .input(|input| input.viewport().minimized)
            .unwrap_or(false);
    }

    fn draw(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.session.is_some() {
            self.draw_player(ui, ctx);
        } else {
            self.draw_welcome(ui, ctx);
        }
        self.draw_modals(ctx);
        self.draw_drop_hint(ctx);
    }

    /// Painel lateral da playlist (à direita do vídeo). As ações são
    /// coletadas durante o desenho e aplicadas depois, como no player.
    fn draw_playlist_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.show_playlist || self.fullscreen {
            return;
        }
        let current = self
            .session
            .as_ref()
            .map(|session| session.info.path.clone());
        let mut from_folder = self.settings.playlist_from_folder;
        let mut auto_show = self.settings.playlist_auto_show;
        let mut auto_advance = self.settings.playlist_auto_advance;
        let mut folder_merge = self.settings.playlist_folder_merge;
        let mut play: Option<PathBuf> = None;
        let mut remove: Option<usize> = None;
        let mut add_folder = false;
        let mut add_file = false;
        let mut clear = false;
        let mut close = false;
        let mut prev = false;
        let mut next = false;

        egui::Panel::right("playlist")
            .resizable(true)
            .default_size(280.0)
            .min_size(200.0)
            .max_size(420.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Playlist").strong().size(15.0));
                    if !self.playlist.is_empty() {
                        ui.label(
                            RichText::new(format!("({})", self.playlist.len())).color(theme::MUTED),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("×").clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("+ Pasta").clicked() {
                        add_folder = true;
                    }
                    if ui.button("+ Arquivo").clicked() {
                        add_file = true;
                    }
                    if ui.small_button("Limpar").clicked() {
                        clear = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Pasta:").color(theme::MUTED).size(12.0));
                    ui.radio_value(&mut folder_merge, false, "Substituir");
                    ui.radio_value(&mut folder_merge, true, "Mesclar");
                });
                ui.checkbox(&mut from_folder, "Pasta automática ao abrir")
                    .on_hover_text(
                        "Ao abrir um arquivo que não está na playlist, montar a \
                         lista com todos os arquivos da pasta dele.",
                    );
                ui.checkbox(&mut auto_show, "Exibir ao montar")
                    .on_hover_text(
                        "Exibir o painel da playlist quando ela é montada \
                         automaticamente ao abrir um arquivo.",
                    );
                ui.checkbox(&mut auto_advance, "Avançar ao final do vídeo")
                    .on_hover_text("Ao terminar o vídeo, reproduzir o próximo item da playlist.");
                ui.horizontal(|ui| {
                    if ui.button("Anterior").clicked() {
                        prev = true;
                    }
                    if ui.button("Próximo").clicked() {
                        next = true;
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.playlist.is_empty() {
                        ui.label(
                            RichText::new(
                                "Nenhum arquivo na playlist.\n\
                                 Adicione uma pasta ou um arquivo.",
                            )
                            .color(theme::MUTED)
                            .size(12.5),
                        );
                    }
                    for (index, path) in self.playlist.iter().enumerate() {
                        let is_current = current
                            .as_ref()
                            .map(|current| playlist::same_path(path, current))
                            .unwrap_or(false);
                        let name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.to_string_lossy().to_string());
                        ui.horizontal(|ui| {
                            ui.set_max_width((ui.available_width() - 30.0).max(60.0));
                            let text = if is_current {
                                RichText::new(format!("» {name}"))
                                    .strong()
                                    .color(theme::ACCENT)
                                    .size(12.5)
                            } else {
                                RichText::new(name).size(12.5)
                            };
                            let response = ui
                                .add(egui::Label::new(text).sense(Sense::click()).truncate())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if response.clicked() {
                                play = Some(path.clone());
                            }
                            response.on_hover_text(path.to_string_lossy().to_string());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("×").clicked() {
                                    remove = Some(index);
                                }
                            });
                        });
                    }
                });
            });

        let folder_turned_on = from_folder && !self.settings.playlist_from_folder;
        if from_folder != self.settings.playlist_from_folder
            || auto_show != self.settings.playlist_auto_show
            || auto_advance != self.settings.playlist_auto_advance
            || folder_merge != self.settings.playlist_folder_merge
        {
            self.settings.playlist_from_folder = from_folder;
            self.settings.playlist_auto_show = auto_show;
            self.settings.playlist_auto_advance = auto_advance;
            self.settings.playlist_folder_merge = folder_merge;
            self.settings.save();
        }
        if folder_turned_on {
            if let Some(current) = self
                .session
                .as_ref()
                .map(|session| session.info.path.clone())
            {
                self.mount_playlist_for_path(ctx, &current, true);
            }
        }
        if close {
            self.set_playlist_visible(false, ctx);
        }
        if clear {
            self.playlist.clear();
            self.persist_playlist();
        }
        if let Some(index) = remove {
            if index < self.playlist.len() {
                self.playlist.remove(index);
                self.persist_playlist();
            }
        }
        if add_folder {
            self.add_folder_dialog();
        }
        if add_file {
            self.add_file_dialog();
        }
        if prev {
            self.play_neighbor(ctx, false);
        }
        if next {
            self.play_neighbor(ctx, true);
        }
        if let Some(path) = play {
            self.open_path(ctx, path);
        }
    }

    fn draw_welcome(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.draw_playlist_panel(ui, ctx);
        self.last_video_rect = None;
        let mut open = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.painter().circle_filled(
                    rect.center() + Vec2::new(0.0, -30.0),
                    280.0,
                    Color32::from_rgb(12, 16, 23),
                );
            });

        egui::Area::new(Id::unique("welcome"))
            .anchor(Align2::CENTER_CENTER, [0.0, -20.0])
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    draw_logo(ui, 86.0, &self.logo);
                    ui.add_space(16.0);
                    ui.label(RichText::new(APP_NAME).size(34.0).strong());
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Seu player leve para qualquer formato")
                            .size(15.0)
                            .color(theme::MUTED),
                    );
                    ui.add_space(24.0);
                    let button =
                        egui::Button::new(RichText::new("Abrir vídeo").size(15.0).strong())
                            .fill(theme::ACCENT)
                            .min_size(Vec2::new(184.0, 44.0));
                    if ui.add(button).clicked() {
                        open = true;
                    }
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("ou arraste um arquivo para a janela")
                            .size(12.5)
                            .color(theme::MUTED),
                    );
                    ui.add_space(30.0);
                    ui.label(
                        RichText::new(
                            "MP4 · MKV · WebM · AVI · MOV · MPEG-TS · FLV · WMV · GIF · áudio",
                        )
                        .size(11.5)
                        .color(theme::MUTED),
                    );
                });
            });

        egui::Area::new(Id::unique("credits"))
            .anchor(Align2::CENTER_BOTTOM, [0.0, -18.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Desenvolvido por {AUTHOR}"))
                            .size(12.0)
                            .color(theme::MUTED),
                    );
                    ui.label(RichText::new("·").color(theme::MUTED));
                    ui.hyperlink_to(RichText::new(INSTAGRAM_HANDLE).size(12.0), INSTAGRAM_URL);
                });
            });

        // Acesso às preferências e aos créditos sem precisar abrir um vídeo.
        egui::Area::new(Id::unique("welcome_actions"))
            .anchor(Align2::RIGHT_TOP, [-14.0, 10.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let playlist_label = if self.show_playlist {
                        "Ocultar playlist"
                    } else {
                        "Playlist"
                    };
                    if ui.button(playlist_label).clicked() {
                        let visible = !self.show_playlist;
                        self.set_playlist_visible(visible, ctx);
                    }
                    if ui.button("Ajustes").clicked() {
                        self.show_settings = true;
                    }
                    if ui.button("Sobre").clicked() {
                        self.show_about = true;
                    }
                });
            });

        if open {
            self.open_dialog(ctx);
        }
    }

    fn draw_player(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.draw_playlist_panel(ui, ctx);
        let Some(session) = &self.session else {
            return;
        };
        let texture = self.texture.clone();
        let aspect = session.info.display_aspect();
        let has_video = session.info.has_video();
        let state = session.state;
        let title = session
            .info
            .path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| APP_NAME.to_string());
        let duration = session.duration();
        let position = self.seek_preview.unwrap_or_else(|| session.current_time());
        let volume = session.volume;
        let muted = session.muted;
        let stalled = session.stalled;
        let audio_warning = session
            .audio_error
            .clone()
            .or_else(|| session.video_warning.clone());
        let stats_text = if self.show_stats {
            Some(stats_text(session))
        } else {
            None
        };
        let playing = state == PlaybackState::Playing;
        let fullscreen = self.fullscreen;
        let show_controls = self.controls_visible;

        let mut actions = Actions::default();
        // Largura do vídeo (sem o painel da playlist) para as barras de
        // controles não avançarem sob o painel lateral.
        let mut video_width = ctx.content_rect().width();
        let mut video_rect: Option<Rect> = None;

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::BLACK))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                video_width = rect.width();
                video_rect = Some(rect);
                let painter = ui.painter();
                painter.rect_filled(rect, 0.0, Color32::BLACK);
                if let Some(texture) = &texture {
                    let target = fit_rect(rect, aspect);
                    painter.image(
                        texture.id(),
                        target,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else if !has_video {
                    draw_audio_art(ui, rect);
                }
                if state == PlaybackState::Buffering || stalled {
                    draw_loading(
                        ui,
                        rect,
                        if stalled {
                            "Rebufferizando…"
                        } else {
                            "Carregando…"
                        },
                    );
                }
                let response = ui.interact(rect, Id::unique("video_surface"), Sense::click());
                if response.clicked() {
                    actions.toggle = true;
                }
                if response.double_clicked() {
                    actions.fullscreen = true;
                }
            });

        self.last_video_rect = video_rect;

        if show_controls {
            let width = video_width;
            egui::Area::new(Id::unique("top_bar"))
                .anchor(Align2::LEFT_TOP, [0.0, 0.0])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(Color32::from_black_alpha(215))
                        .inner_margin(Margin::symmetric(18, 10))
                        .show(ui, |ui| {
                            ui.set_width(width - 36.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&title).size(15.0).strong());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("Sobre").clicked() {
                                        actions.about = true;
                                    }
                                    if ui.button("Ajustes").clicked() {
                                        actions.settings = true;
                                    }
                                    if ui.button("Abrir").clicked() {
                                        actions.open = true;
                                    }
                                    if ui.button("Playlist").clicked() {
                                        actions.playlist = true;
                                    }
                                });
                            });
                        });
                });

            egui::Area::new(Id::unique("bottom_bar"))
                .anchor(Align2::LEFT_BOTTOM, [0.0, 0.0])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(Color32::from_black_alpha(195))
                        .inner_margin(Margin::symmetric(18, 8))
                        .show(ui, |ui| {
                            ui.set_width(width - 36.0);
                            let mut seek_value = position;
                            let response = seek_bar(ui, &mut seek_value, duration);
                            if response.dragged() {
                                self.seek_preview = Some(seek_value);
                            }
                            if response.drag_stopped()
                                || (response.clicked() && !response.dragged())
                            {
                                actions.seek = Some(seek_value);
                            }
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                let icon = if playing { Icon::Pause } else { Icon::Play };
                                if icon_button(ui, icon, false).clicked() {
                                    actions.toggle = true;
                                }
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(format_time(position)).monospace().size(12.5),
                                );
                                ui.label(RichText::new("/").size(12.0).color(theme::MUTED));
                                ui.label(
                                    RichText::new(format_time(duration))
                                        .monospace()
                                        .size(12.5)
                                        .color(theme::MUTED),
                                );
                                if audio_warning.is_some() {
                                    ui.label(
                                        RichText::new("áudio indisponível")
                                            .size(11.0)
                                            .color(theme::DANGER),
                                    );
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let icon = if fullscreen {
                                        Icon::ExitFullscreen
                                    } else {
                                        Icon::Fullscreen
                                    };
                                    if icon_button(ui, icon, false).clicked() {
                                        actions.fullscreen = true;
                                    }
                                    let icon = if muted { Icon::Muted } else { Icon::Volume };
                                    if icon_button(ui, icon, muted).clicked() {
                                        actions.mute = Some(!muted);
                                    }
                                    let mut value = volume;
                                    let slider = ui.add(
                                        egui::Slider::new(&mut value, 0.0..=1.0).show_value(false),
                                    );
                                    if slider.changed() {
                                        actions.volume = Some(value);
                                    }
                                    if icon_button(ui, Icon::Stats, self.show_stats).clicked() {
                                        actions.stats = true;
                                    }
                                    if icon_button(ui, Icon::Info, self.show_info).clicked() {
                                        actions.info = true;
                                    }
                                    if icon_button(ui, Icon::Loop, self.settings.loop_playback)
                                        .clicked()
                                    {
                                        actions.loop_playback = true;
                                    }
                                });
                            });
                        });
                });
        }

        let fps_value = (self.settings.show_fps && session.info.has_video())
            .then(|| fps_digits(session.info.fps));

        if fps_value.is_some() || stats_text.is_some() {
            let offset_y = if show_controls { 66.0 } else { 18.0 };
            egui::Area::new(Id::unique("overlays"))
                .anchor(Align2::LEFT_TOP, [18.0, offset_y])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    ui.vertical(|ui| {
                        if let Some(value) = &fps_value {
                            egui::Frame::new()
                                .fill(Color32::from_black_alpha(225))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    seven_segment_label(ui, value);
                                });
                        }
                        if let Some(text) = &stats_text {
                            if fps_value.is_some() {
                                ui.add_space(6.0);
                            }
                            egui::Frame::new()
                                .fill(Color32::from_black_alpha(175))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(text)
                                            .monospace()
                                            .size(11.5)
                                            .color(theme::TEXT),
                                    );
                                });
                        }
                    });
                });
        }

        if actions.toggle {
            if let Some(session) = &mut self.session {
                session.toggle();
            }
        }
        if let Some(target) = actions.seek {
            if let Some(session) = &mut self.session {
                session.seek(target);
            }
            self.seek_preview = None;
        }
        if let Some(value) = actions.volume {
            if let Some(session) = &mut self.session {
                session.set_volume(value);
                if value > 0.0 && session.muted {
                    session.set_muted(false);
                    self.settings.muted = false;
                }
            }
            self.settings.volume = value;
        }
        if let Some(muted) = actions.mute {
            if let Some(session) = &mut self.session {
                session.set_muted(muted);
            }
            self.settings.muted = muted;
        }
        if actions.stats {
            self.show_stats = !self.show_stats;
        }
        if actions.info {
            self.show_info = !self.show_info;
        }
        if actions.loop_playback {
            self.settings.loop_playback = !self.settings.loop_playback;
            if let Some(session) = &mut self.session {
                session.set_looping(self.settings.loop_playback);
                // Ativar o loop com o vídeo encerrado já reinicia a reprodução.
                if self.settings.loop_playback && session.state == PlaybackState::Ended {
                    session.play();
                }
            }
        }
        if actions.settings {
            self.show_settings = true;
        }
        if actions.about {
            self.show_about = true;
        }
        if actions.fullscreen {
            self.toggle_fullscreen(ctx);
        }
        if actions.open {
            self.open_dialog(ctx);
        }
        if actions.playlist {
            let visible = !self.show_playlist;
            self.set_playlist_visible(visible, ctx);
        }
    }

    fn draw_modals(&mut self, ctx: &egui::Context) {
        self.draw_about(ctx);
        self.draw_file_info(ctx);
        self.draw_settings(ctx);
        self.draw_error(ctx);
    }

    fn draw_about(&mut self, ctx: &egui::Context) {
        let mut open = self.show_about;
        egui::Window::new("Sobre o VidPlayer")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    draw_logo(ui, 54.0, &self.logo);
                    ui.vertical(|ui| {
                        ui.heading(APP_NAME);
                        ui.label(
                            RichText::new(format!("Versão {VERSION} · Licença MIT"))
                                .size(12.0)
                                .color(theme::MUTED),
                        );
                    });
                });
                ui.add_space(10.0);
                ui.label("Player de vídeos leve para Windows, feito em Rust.");
                ui.label(
                    RichText::new("Decodificação via FFmpeg · áudio WASAPI · interface egui")
                        .size(12.0)
                        .color(theme::MUTED),
                );
                ui.separator();
                ui.label(RichText::new(format!("Desenvolvido por {AUTHOR}")).strong());
                ui.hyperlink_to(
                    RichText::new(INSTAGRAM_HANDLE).color(theme::ACCENT),
                    INSTAGRAM_URL,
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Windows 10/11 · x64")
                        .size(11.5)
                        .color(theme::MUTED),
                );
            });
        self.show_about = open;
    }

    fn draw_file_info(&mut self, ctx: &egui::Context) {
        let mut open = self.show_info;
        if !open {
            return;
        }
        let Some(session) = &self.session else {
            self.show_info = false;
            return;
        };
        let info = &session.info;
        let file_name = info
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| info.path.display().to_string());
        let path = info.path.display().to_string();
        let size = std::fs::metadata(&info.path).ok().map(|meta| meta.len());

        let mut rows: Vec<(&str, String)> = vec![
            ("Duração", format_time(info.duration)),
            (
                "Tamanho",
                size.map(format_size)
                    .unwrap_or_else(|| "desconhecido".into()),
            ),
        ];
        if info.has_video() {
            rows.push((
                "Resolução",
                match info.rotation {
                    90 | 270 => format!(
                        "{}×{} (girado {}°)",
                        info.display_width(),
                        info.display_height(),
                        info.rotation
                    ),
                    _ => format!("{}×{}", info.display_width(), info.display_height()),
                },
            ));
            rows.push(("FPS", fps_label(info.fps)));
            rows.push(("Codec de vídeo", info.video_codec.clone()));
        }
        rows.push(("Container", container_label(info)));
        let audio = match &info.audio {
            Some(audio) => {
                let channels = match audio.channels {
                    1 => "mono".to_string(),
                    2 => "estéreo".to_string(),
                    channels => format!("{channels} canais"),
                };
                format!(
                    "{} · {:.1} kHz · {}",
                    audio.codec,
                    audio.sample_rate as f64 / 1000.0,
                    channels
                )
            }
            None => "sem faixa de áudio".to_string(),
        };
        rows.push(("Áudio", audio));
        rows.push((
            "Taxa de bits",
            size.map(|bytes| format_bitrate(bytes, info.duration))
                .unwrap_or_else(|| "desconhecida".into()),
        ));

        egui::Window::new("Informações do arquivo")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(560.0);
                ui.label(RichText::new(&file_name).size(15.0).strong());
                ui.add_space(6.0);
                egui::Grid::new("file_info_grid")
                    .num_columns(2)
                    .spacing([18.0, 6.0])
                    .show(ui, |ui| {
                        for (label, value) in &rows {
                            ui.label(RichText::new(*label).size(12.5).color(theme::MUTED));
                            ui.label(RichText::new(value).size(12.5));
                            ui.end_row();
                        }
                    });
                ui.add_space(8.0);
                ui.separator();
                ui.label(RichText::new("Caminho").size(11.5).color(theme::MUTED));
                ui.add(
                    egui::Label::new(RichText::new(&path).monospace().size(11.5))
                        .wrap()
                        .selectable(true),
                );
            });
        self.show_info = open;
    }

    fn draw_settings(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        let mut max_height = self.settings.max_height;
        let mut hardware = self.settings.hardware;
        let mut auto_hide = self.settings.auto_hide_controls;
        let mut always_on_top = self.settings.always_on_top;
        let mut remember_window = self.settings.remember_window;
        let mut show_fps = self.settings.show_fps;
        let mut playlist_from_folder = self.settings.playlist_from_folder;
        let mut playlist_auto_show = self.settings.playlist_auto_show;
        let mut playlist_auto_advance = self.settings.playlist_auto_advance;
        let mut playlist_folder_merge = self.settings.playlist_folder_merge;

        egui::Window::new("Ajustes")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new("Qualidade de decodificação").strong());
                egui::ComboBox::from_id_salt("max_height")
                    .selected_text(quality_label(max_height))
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for (value, label) in [
                            (2160, "4K (2160p)"),
                            (1440, "1440p"),
                            (1080, "1080p (recomendado)"),
                            (720, "720p"),
                            (480, "480p"),
                            (0, "Nativa (sem limite)"),
                        ] {
                            ui.selectable_value(&mut max_height, value, label);
                        }
                    });
                ui.label(
                    RichText::new(
                        "Reduzir a resolução de decodificação diminui CPU e memória \
                         sem perda visível em janelas menores.",
                    )
                    .size(11.5)
                    .color(theme::MUTED),
                );
                ui.add_space(8.0);
                ui.checkbox(&mut hardware, "Aceleração por hardware (quando disponível)");
                ui.checkbox(
                    &mut auto_hide,
                    "Ocultar controles automaticamente (aparecem ao mover o mouse)",
                );
                ui.checkbox(&mut remember_window, "Lembrar tamanho e posição da janela");
                ui.label(
                    RichText::new(
                        "Com esta opção, a janela reabre no mesmo tamanho e lugar. \
                         Desligada, ela abre centralizada na tela.",
                    )
                    .size(11.5)
                    .color(theme::MUTED),
                );
                ui.checkbox(
                    &mut always_on_top,
                    "Manter janela sempre visível (Always on Top)",
                );
                ui.checkbox(
                    &mut show_fps,
                    "Exibir FPS do vídeo no canto superior esquerdo",
                );
                ui.separator();
                ui.label(RichText::new("Playlist").strong());
                ui.checkbox(
                    &mut playlist_from_folder,
                    "Ao abrir um arquivo, montar a playlist com a pasta dele",
                );
                ui.checkbox(
                    &mut playlist_auto_show,
                    "Exibir o painel da playlist ao montar automaticamente",
                );
                ui.checkbox(
                    &mut playlist_auto_advance,
                    "Avançar para o próximo item ao terminar o vídeo",
                );
                ui.horizontal(|ui| {
                    ui.label("Ao adicionar uma pasta:");
                    ui.radio_value(&mut playlist_folder_merge, false, "Substituir a lista");
                    ui.radio_value(&mut playlist_folder_merge, true, "Mesclar com a lista");
                });
                ui.separator();
                ui.label(
                    RichText::new(
                        "O FFmpeg decodifica praticamente qualquer container/codec. \
                         Instale o FFmpeg no PATH ou coloque ffmpeg.exe ao lado do VidPlayer.",
                    )
                    .size(11.5)
                    .color(theme::MUTED),
                );
            });
        self.show_settings = open;

        if max_height != self.settings.max_height || hardware != self.settings.hardware {
            self.settings.max_height = max_height;
            self.settings.hardware = hardware;
            if let Some(session) = &mut self.session {
                session.reload(max_height, hardware);
            }
        }
        self.settings.auto_hide_controls = auto_hide;
        self.settings.show_fps = show_fps;
        if always_on_top != self.settings.always_on_top {
            self.settings.always_on_top = always_on_top;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }
        if remember_window && !self.settings.remember_window {
            // Ativar já registra a posição atual, sem esperar o fechamento.
            self.settings.window_pos = self.last_window_pos;
        }
        self.settings.remember_window = remember_window;
        let folder_turned_on = playlist_from_folder && !self.settings.playlist_from_folder;
        if playlist_from_folder != self.settings.playlist_from_folder
            || playlist_auto_show != self.settings.playlist_auto_show
            || playlist_auto_advance != self.settings.playlist_auto_advance
            || playlist_folder_merge != self.settings.playlist_folder_merge
        {
            self.settings.playlist_from_folder = playlist_from_folder;
            self.settings.playlist_auto_show = playlist_auto_show;
            self.settings.playlist_auto_advance = playlist_auto_advance;
            self.settings.playlist_folder_merge = playlist_folder_merge;
            self.settings.save();
        }
        if folder_turned_on {
            // Montar já a playlist da pasta do vídeo em reprodução.
            if let Some(current) = self
                .session
                .as_ref()
                .map(|session| session.info.path.clone())
            {
                self.mount_playlist_for_path(ctx, &current, true);
            }
        }
    }

    fn draw_error(&mut self, ctx: &egui::Context) {
        let message = self.error.clone().or_else(|| {
            self.session.as_ref().and_then(|session| {
                (session.state == PlaybackState::Error)
                    .then(|| session.error.clone())
                    .flatten()
            })
        });
        let Some(message) = message else {
            return;
        };

        let mut close = false;
        let mut open_other = false;
        egui::Window::new("Não foi possível reproduzir")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(RichText::new(message).color(theme::DANGER));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Abrir outro").clicked() {
                        open_other = true;
                    }
                    if ui.button("Fechar").clicked() {
                        close = true;
                    }
                });
            });

        if close {
            self.error = None;
            if self
                .session
                .as_ref()
                .map(|session| session.state == PlaybackState::Error)
                .unwrap_or(false)
            {
                self.session = None;
                self.texture = None;
                self.texture_size = [0, 0];
            }
        }
        if open_other {
            self.error = None;
            self.session = None;
            self.texture = None;
            self.texture_size = [0, 0];
            self.open_dialog(ctx);
        }
    }

    fn draw_drop_hint(&mut self, ctx: &egui::Context) {
        if !self.dragging {
            return;
        }
        let rect = ctx.content_rect().shrink(24.0);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::unique("drop_hint"),
        ));
        painter.rect_filled(rect, CornerRadius::same(16), Color32::from_black_alpha(150));
        painter.rect_stroke(
            rect,
            CornerRadius::same(16),
            Stroke::new(2.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Solte para reproduzir ou adicionar à playlist",
            FontId::proportional(20.0),
            theme::TEXT,
        );
    }

    fn schedule_repaint(&self, ctx: &egui::Context) {
        let active = self
            .session
            .as_ref()
            .map(|session| {
                matches!(
                    session.state,
                    PlaybackState::Playing | PlaybackState::Buffering
                )
            })
            .unwrap_or(false);
        ctx.request_repaint_after(if active {
            Duration::from_millis(8)
        } else {
            Duration::from_millis(200)
        });
    }
}

impl eframe::App for VidPlayerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.fit_and_center_window(&ctx);
        self.poll_open_request(&ctx);
        self.handle_dropped(&ctx);
        self.handle_keys(&ctx);
        self.poll_session(&ctx);
        self.maybe_advance_playlist(&ctx);
        self.update_controls_visibility(&ctx);
        self.track_window_geometry(&ctx);
        self.apply_pending_layout(&ctx);
        self.draw(ui, &ctx);
        self.schedule_repaint(&ctx);
    }
}

impl Drop for VidPlayerApp {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            self.settings.volume = session.volume;
            self.settings.muted = session.muted;
        }
        // Maximizado/minimizado/tela cheia não representam o tamanho "normal"
        // da janela; salvar esse valor faria o app abrir quase maximizado.
        if !self.window_maximized && !self.window_minimized && !self.fullscreen {
            if let Some([width, height]) = self.last_window_size {
                // Com "lembrar tamanho e posição", salva também a faixa lateral
                // (que fica abaixo do mínimo de 640 usado na janela centralizada).
                if self.settings.remember_window || (width >= 640.0 && height >= 360.0) {
                    self.settings.window_size = Some([width, height]);
                }
            }
            if let Some(position) = self.last_window_pos {
                self.settings.window_pos = Some(position);
            }
        }
        self.settings.playlist = self.playlist.clone();
        self.settings.playlist_visible = self.show_playlist;
        self.settings.save();
    }
}

#[derive(Default)]
struct Actions {
    toggle: bool,
    seek: Option<f64>,
    volume: Option<f32>,
    mute: Option<bool>,
    open: bool,
    settings: bool,
    about: bool,
    stats: bool,
    info: bool,
    loop_playback: bool,
    fullscreen: bool,
    playlist: bool,
}

#[derive(Clone, Copy)]
enum Icon {
    Play,
    Pause,
    Volume,
    Muted,
    Fullscreen,
    ExitFullscreen,
    Stats,
    Info,
    Loop,
}

fn icon_button(ui: &mut egui::Ui, icon: Icon, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(34.0, 34.0), Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(8), theme::SURFACE_HI);
    }
    let color = if active { theme::ACCENT } else { theme::TEXT };
    let stroke = Stroke::new(1.7, color);
    let center = rect.center();

    match icon {
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    center + Vec2::new(-4.0, -7.0),
                    center + Vec2::new(-4.0, 7.0),
                    center + Vec2::new(8.0, 0.0),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            painter.rect_filled(
                Rect::from_center_size(center + Vec2::new(-4.0, 0.0), Vec2::new(3.5, 14.0)),
                CornerRadius::same(1),
                color,
            );
            painter.rect_filled(
                Rect::from_center_size(center + Vec2::new(4.0, 0.0), Vec2::new(3.5, 14.0)),
                CornerRadius::same(1),
                color,
            );
        }
        Icon::Volume | Icon::Muted => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    center + Vec2::new(-10.0, -3.0),
                    center + Vec2::new(-6.0, -3.0),
                    center + Vec2::new(-1.0, -8.0),
                    center + Vec2::new(-1.0, 8.0),
                    center + Vec2::new(-6.0, 3.0),
                    center + Vec2::new(-10.0, 3.0),
                ],
                color,
                Stroke::NONE,
            ));
            if matches!(icon, Icon::Muted) {
                painter.line_segment(
                    [center + Vec2::new(2.0, -4.0), center + Vec2::new(9.0, 4.0)],
                    stroke,
                );
                painter.line_segment(
                    [center + Vec2::new(9.0, -4.0), center + Vec2::new(2.0, 4.0)],
                    stroke,
                );
            } else {
                painter.add(egui::Shape::line(
                    vec![
                        center + Vec2::new(3.0, -4.0),
                        center + Vec2::new(6.0, -1.5),
                        center + Vec2::new(6.0, 1.5),
                        center + Vec2::new(3.0, 4.0),
                    ],
                    stroke,
                ));
                painter.add(egui::Shape::line(
                    vec![
                        center + Vec2::new(6.0, -7.5),
                        center + Vec2::new(10.0, -3.5),
                        center + Vec2::new(10.0, 3.5),
                        center + Vec2::new(6.0, 7.5),
                    ],
                    Stroke::new(1.5, color),
                ));
            }
        }
        Icon::Fullscreen | Icon::ExitFullscreen => {
            let exit = matches!(icon, Icon::ExitFullscreen);
            let reach = if exit { 4.0 } else { 10.0 };
            let arm = if exit { 7.0 } else { 4.0 };
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let corner = center + Vec2::new(sx * reach, sy * reach);
                painter.line_segment([corner, corner - Vec2::new(sx * arm, 0.0)], stroke);
                painter.line_segment([corner, corner - Vec2::new(0.0, sy * arm)], stroke);
            }
        }
        Icon::Stats => {
            // Gráfico de barras: métricas de reprodução.
            for (index, height) in [6.0f32, 10.0, 14.0].into_iter().enumerate() {
                let x = center.x - 7.0 + index as f32 * 6.5;
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(x - 1.6, center.y + 7.0 - height),
                        Pos2::new(x + 1.6, center.y + 7.0),
                    ),
                    CornerRadius::same(1),
                    color,
                );
            }
        }
        Icon::Info => {
            painter.circle_stroke(center, 10.0, Stroke::new(1.4, color));
            painter.text(
                center + Vec2::new(0.0, -1.0),
                Align2::CENTER_CENTER,
                "i",
                FontId::proportional(13.0),
                color,
            );
        }
        Icon::Loop => {
            // Seta circular: reprodução em loop.
            const START: f32 = 0.55;
            const END: f32 = 5.45;
            const RADIUS: f32 = 8.5;
            const STEPS: usize = 30;
            let points: Vec<Pos2> = (0..=STEPS)
                .map(|step| {
                    let angle = START + (END - START) * step as f32 / STEPS as f32;
                    center + Vec2::new(angle.cos(), angle.sin()) * RADIUS
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            let tip = center + Vec2::new(END.cos(), END.sin()) * RADIUS;
            let tangent = Vec2::new(-END.sin(), END.cos());
            let normal = Vec2::new(-tangent.y, tangent.x);
            for side in [-1.0f32, 1.0] {
                painter.line_segment([tip, tip - tangent * 4.6 + normal * 3.4 * side], stroke);
            }
        }
    }

    response
}

fn seek_bar(ui: &mut egui::Ui, position: &mut f64, duration: f64) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 20.0),
        Sense::click_and_drag(),
    );
    let painter = ui.painter();
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 4.0));
    painter.rect_filled(track, CornerRadius::same(2), Color32::from_rgb(52, 58, 70));

    let fraction = if duration > 0.0 {
        (*position / duration).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let filled = Rect::from_min_size(
        track.min,
        Vec2::new(track.width() * fraction, track.height()),
    );
    painter.rect_filled(filled, CornerRadius::same(2), theme::ACCENT);

    let hovered = response.hovered() || response.dragged();
    if hovered {
        painter.circle_filled(
            Pos2::new(filled.max.x, track.center().y),
            6.0,
            Color32::WHITE,
        );
    }

    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let value = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64;
            *position = value * duration;
        }
    }

    if hovered && duration > 0.0 {
        if let Some(pos) = response.hover_pos() {
            let value = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64;
            response
                .clone()
                .on_hover_text(format_time(value * duration));
        }
    }

    response
}

fn fit_rect(container: Rect, aspect: f32) -> Rect {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        16.0 / 9.0
    };
    let mut width = container.width();
    let mut height = width / aspect;
    if height > container.height() {
        height = container.height();
        width = height * aspect;
    }
    Rect::from_center_size(container.center(), Vec2::new(width, height))
}

/// Desenha a arte do ícone (`icon/icon_vidplayer.png`) como logo da interface.
fn draw_logo(ui: &mut egui::Ui, size: f32, logo: &egui::TextureHandle) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().image(
        logo.id(),
        rect,
        Rect::from_min_size(Pos2::ZERO, Vec2::splat(1.0)),
        Color32::WHITE,
    );
}

fn draw_audio_art(ui: &mut egui::Ui, rect: Rect) {
    let painter = ui.painter();
    let center = rect.center();
    let heights = [18.0, 34.0, 54.0, 74.0, 54.0, 34.0, 18.0];
    for (index, height) in heights.iter().enumerate() {
        let x = center.x + (index as f32 - 3.0) * 15.0;
        painter.rect_filled(
            Rect::from_center_size(Pos2::new(x, center.y), Vec2::new(6.0, *height)),
            CornerRadius::same(3),
            Color32::from_rgb(56, 118, 158),
        );
    }
    painter.text(
        center + Vec2::new(0.0, 78.0),
        Align2::CENTER_CENTER,
        "Faixa de áudio",
        FontId::proportional(13.0),
        theme::MUTED,
    );
}

fn draw_loading(ui: &mut egui::Ui, rect: Rect, label: &str) {
    let card = Rect::from_center_size(rect.center(), Vec2::new(180.0, 62.0));
    ui.painter()
        .rect_filled(card, CornerRadius::same(10), Color32::from_black_alpha(175));
    ui.put(
        Rect::from_min_size(card.min + Vec2::new(16.0, 17.0), Vec2::new(28.0, 28.0)),
        egui::Spinner::new().color(theme::ACCENT),
    );
    ui.painter().text(
        card.center() + Vec2::new(16.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        theme::TEXT,
    );
}

fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn quality_label(height: u32) -> &'static str {
    match height {
        0 => "Nativa (sem limite)",
        2160 => "4K (2160p)",
        1440 => "1440p",
        720 => "720p",
        480 => "480p",
        _ => "1080p (recomendado)",
    }
}

fn stats_text(session: &PlayerSession) -> String {
    let info = &session.info;
    let stats = &session.stats;
    let mut text = format!(
        "{}×{} @ {:.3} fps · {}\n\
         quadros {} · descartados {} · fila {}\n\
         buffer {:.0} ms · underruns {} · drift {:+.0} ms\n\
         áudio {}",
        info.display_width(),
        info.display_height(),
        info.fps,
        info.video_codec,
        stats.decoded,
        stats.dropped,
        stats.queue,
        stats.buffered * 1000.0,
        stats.underruns,
        stats.drift * 1000.0,
        if stats.audio { "ativo" } else { "mudo" },
    );
    if let Some(audio) = &info.audio {
        text.push_str(&format!(
            " ({} {} Hz {} ch)",
            audio.codec, audio.sample_rate, audio.channels
        ));
    }
    if let Some(warning) = &session.audio_error {
        text.push_str(&format!("\naviso de áudio: {warning}"));
    }
    if let Some(warning) = &session.video_warning {
        text.push_str(&format!("\naviso de vídeo: {warning}"));
    }
    text
}

/// Nome do container amigável: o FFprobe devolve listas como
/// `mov,mp4,m4a,3gp,3g2,mj2`; a extensão identifica o formato real.
fn container_label(info: &MediaInfo) -> String {
    if let Some(ext) = info.path.extension().and_then(|ext| ext.to_str()) {
        let ext = ext.trim();
        if !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
            return ext.to_ascii_uppercase();
        }
    }
    let primary = info.container.split(',').next().unwrap_or("").trim();
    if primary.is_empty() || primary == "desconhecido" {
        "desconhecido".into()
    } else {
        let mut chars = primary.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => primary.to_string(),
        }
    }
}

/// Cores do visor de sete segmentos usado para o FPS.
const LED_ON: Color32 = Color32::from_rgb(60, 255, 110);
const LED_OFF: Color32 = Color32::from_rgb(0, 52, 20);
const LED_GLOW: Color32 = Color32::from_rgba_premultiplied(0, 52, 18, 75);
const LED_UNIT: Color32 = Color32::from_rgb(0, 150, 60);

fn fps_digits(fps: f64) -> String {
    if !fps.is_finite() || fps <= 0.0 {
        return "0".into();
    }
    let rounded = fps.round();
    if (fps - rounded).abs() < 0.01 {
        format!("{rounded:.0}")
    } else {
        format!("{fps:.2}")
    }
}

fn fps_label(fps: f64) -> String {
    if !fps.is_finite() || fps <= 0.0 {
        return "—".into();
    }
    format!("{} fps", fps_digits(fps))
}

/// Desenha o FPS como um visor de sete segmentos verde, no estilo de um
/// relógio digital: segmentos apagados continuam levemente visíveis e os
/// acesos ganham um halo.
fn seven_segment_label(ui: &mut egui::Ui, digits: &str) {
    const HEIGHT: f32 = 26.0;
    const DIGIT_W: f32 = 15.0;
    const GAP: f32 = 3.0;
    const DOT_W: f32 = 4.5;
    const UNIT_W: f32 = 28.0;

    let mut width = UNIT_W + 8.0;
    for ch in digits.chars() {
        width += if ch == '.' { DOT_W } else { DIGIT_W } + GAP;
    }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::hover());
    let painter = ui.painter();
    let thickness = (HEIGHT * 0.13).max(1.8);

    let mut x = rect.left();
    for ch in digits.chars() {
        match ch {
            '0'..='9' => {
                paint_led_digit(
                    painter,
                    Pos2::new(x, rect.top()),
                    Vec2::new(DIGIT_W, HEIGHT),
                    thickness,
                    ch,
                );
                x += DIGIT_W + GAP;
            }
            '.' => {
                paint_led_dot(
                    painter,
                    Pos2::new(x, rect.top()),
                    Vec2::new(DOT_W, HEIGHT),
                    thickness,
                );
                x += DOT_W + GAP;
            }
            _ => {}
        }
    }
    painter.text(
        Pos2::new(rect.right(), rect.bottom() - 1.0),
        Align2::RIGHT_BOTTOM,
        "FPS",
        FontId::monospace(10.0),
        LED_UNIT,
    );
}

fn paint_led_digit(painter: &egui::Painter, origin: Pos2, size: Vec2, thickness: f32, digit: char) {
    for (index, lit) in segment_bits(digit).iter().enumerate() {
        if *lit {
            paint_led_segment(painter, origin, size, thickness + 3.0, index, LED_GLOW);
            paint_led_segment(painter, origin, size, thickness, index, LED_ON);
        } else {
            paint_led_segment(painter, origin, size, thickness, index, LED_OFF);
        }
    }
}

fn paint_led_segment(
    painter: &egui::Painter,
    origin: Pos2,
    size: Vec2,
    thickness: f32,
    index: usize,
    color: Color32,
) {
    let (w, h) = (size.x, size.y);
    let mid = h / 2.0;
    let inset_x = w * 0.10;
    let inset_y = h * 0.08;
    let half = thickness / 2.0;
    let points = match index {
        0 => led_horizontal(origin, inset_x, w - inset_x, half, thickness),
        1 => led_vertical(origin, w - half, inset_y, mid - thickness * 0.55, thickness),
        2 => led_vertical(
            origin,
            w - half,
            mid + thickness * 0.55,
            h - inset_y,
            thickness,
        ),
        3 => led_horizontal(origin, inset_x, w - inset_x, h - half, thickness),
        4 => led_vertical(origin, half, mid + thickness * 0.55, h - inset_y, thickness),
        5 => led_vertical(origin, half, inset_y, mid - thickness * 0.55, thickness),
        _ => led_horizontal(origin, inset_x, w - inset_x, mid, thickness),
    };
    painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
}

fn led_horizontal(origin: Pos2, x0: f32, x1: f32, y: f32, thickness: f32) -> Vec<Pos2> {
    let half = thickness / 2.0;
    let chamfer = thickness * 0.5;
    vec![
        origin + Vec2::new(x0 + chamfer, y - half),
        origin + Vec2::new(x1 - chamfer, y - half),
        origin + Vec2::new(x1, y),
        origin + Vec2::new(x1 - chamfer, y + half),
        origin + Vec2::new(x0 + chamfer, y + half),
        origin + Vec2::new(x0, y),
    ]
}

fn led_vertical(origin: Pos2, x: f32, y0: f32, y1: f32, thickness: f32) -> Vec<Pos2> {
    let half = thickness / 2.0;
    let chamfer = thickness * 0.5;
    vec![
        origin + Vec2::new(x, y0),
        origin + Vec2::new(x + half, y0 + chamfer),
        origin + Vec2::new(x + half, y1 - chamfer),
        origin + Vec2::new(x, y1),
        origin + Vec2::new(x - half, y1 - chamfer),
        origin + Vec2::new(x - half, y0 + chamfer),
    ]
}

fn paint_led_dot(painter: &egui::Painter, origin: Pos2, size: Vec2, thickness: f32) {
    let center = origin + Vec2::new(size.x / 2.0, size.y - thickness * 0.8);
    painter.circle_filled(center, thickness * 1.5, LED_GLOW);
    painter.circle_filled(center, thickness * 0.6, LED_ON);
}

/// Segmentos acesos de cada dígito: a, b, c, d, e, f, g.
fn segment_bits(digit: char) -> [bool; 7] {
    match digit {
        '0' => [true, true, true, true, true, true, false],
        '1' => [false, true, true, false, false, false, false],
        '2' => [true, true, false, true, true, false, true],
        '3' => [true, true, true, true, false, false, true],
        '4' => [false, true, true, false, false, true, true],
        '5' => [true, false, true, true, false, true, true],
        '6' => [true, false, true, true, true, true, true],
        '7' => [true, true, true, false, false, false, false],
        '8' => [true; 7],
        '9' => [true, true, true, true, false, true, true],
        _ => [false; 7],
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.2} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} bytes")
    }
}

fn format_bitrate(bytes: u64, duration: f64) -> String {
    if duration <= 0.0 {
        return "desconhecida".into();
    }
    let bits_per_second = bytes as f64 * 8.0 / duration;
    if bits_per_second >= 1_000_000.0 {
        format!("{:.2} Mb/s", bits_per_second / 1_000_000.0)
    } else {
        format!("{:.0} kb/s", bits_per_second / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        container_label, format_bitrate, format_size, fps_digits, fps_label, segment_bits,
    };
    use std::path::PathBuf;
    use vidplayer::engine::MediaInfo;

    fn media_info(path: &str, container: &str) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from(path),
            container: container.into(),
            duration: 2.0,
            width: 320,
            height: 180,
            fps: 24.0,
            video_codec: "h264".into(),
            audio: None,
            rotation: 0,
        }
    }

    #[test]
    fn container_prefers_the_file_extension() {
        assert_eq!(
            container_label(&media_info(
                "C:/videos/Transmissão.mp4",
                "mov,mp4,m4a,3gp,3g2,mj2"
            )),
            "MP4"
        );
        assert_eq!(
            container_label(&media_info("C:/videos/clip.mkv", "matroska,webm")),
            "MKV"
        );
    }

    #[test]
    fn container_falls_back_to_the_demuxer_name() {
        assert_eq!(
            container_label(&media_info("C:/videos/sem_extensao", "mpegts")),
            "Mpegts"
        );
        assert_eq!(
            container_label(&media_info("C:/videos/x", "desconhecido")),
            "desconhecido"
        );
    }

    #[test]
    fn fps_label_uses_integers_when_exact() {
        assert_eq!(fps_label(60.0), "60 fps");
        assert_eq!(fps_label(23.976), "23.98 fps");
        assert_eq!(fps_label(0.0), "—");
        assert_eq!(fps_digits(29.97), "29.97");
    }

    #[test]
    fn seven_segment_table_matches_the_digits() {
        assert_eq!(segment_bits('8'), [true; 7]);
        assert_eq!(
            segment_bits('1'),
            [false, true, true, false, false, false, false]
        );
        // Cada dígito precisa de pelo menos dois segmentos acesos.
        for digit in '0'..='9' {
            let lit = segment_bits(digit).iter().filter(|on| **on).count();
            assert!(lit >= 2, "dígito {digit} com {lit} segmentos");
        }
    }

    #[test]
    fn size_is_formatted_in_binary_units() {
        assert_eq!(format_size(512), "512 bytes");
        assert_eq!(format_size(1536), "2 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn bitrate_needs_a_positive_duration() {
        assert_eq!(format_bitrate(1_000_000, 0.0), "desconhecida");
        assert_eq!(format_bitrate(1_250_000, 10.0), "1.00 Mb/s");
        assert_eq!(format_bitrate(125_000, 10.0), "100 kb/s");
    }
}
