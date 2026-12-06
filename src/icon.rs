//! Arte do ícone do aplicativo.
//!
//! Os pixels RGBA são gerados a partir de `icon/icon_vidplayer.png` por
//! `icon/build-icon.ps1` e embutidos no binário. Assim a janela, a barra de
//! tarefas e a interface usam exatamente a mesma arte.

use eframe::egui;

/// Lado (em texels) do RGBA embutido.
pub const LOGO_SIZE: u32 = 256;

const LOGO_RGBA: &[u8] = include_bytes!("../icon/icon_vidplayer_256.rgba");

/// Pixels RGBA (alpha não pré-multiplicado, linha de cima para baixo).
pub fn logo_rgba() -> &'static [u8] {
    LOGO_RGBA
}

/// Arte pronta para virar textura da interface.
pub fn logo_color_image() -> egui::ColorImage {
    let side = LOGO_SIZE as usize;
    egui::ColorImage::from_rgba_unmultiplied([side, side], logo_rgba())
}

/// Ícone da janela e da barra de tarefas.
pub fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: logo_rgba().to_vec(),
        width: LOGO_SIZE,
        height: LOGO_SIZE,
    }
}
