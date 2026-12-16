//! Preferências persistentes em `%APPDATA%\VidPlayer\settings.json`.
//!
//! O arquivo é gravado sempre em UTF-8 sem BOM. A leitura tolera um BOM
//! eventualmente deixado por editores externos, mas nunca o produz.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub volume: f32,
    pub muted: bool,
    /// Altura máxima de decodificação; 0 = resolução nativa.
    pub max_height: u32,
    pub hardware: bool,
    pub auto_hide_controls: bool,
    /// Exibe o FPS do vídeo no canto superior esquerdo do player.
    pub show_fps: bool,
    /// Reinicia a reprodução ao chegar ao fim do vídeo.
    pub loop_playback: bool,
    /// Mantém a janela acima das demais (Always on Top).
    pub always_on_top: bool,
    /// Restaura tamanho e posição da janela na próxima abertura.
    pub remember_window: bool,
    pub window_pos: Option<[f32; 2]>,
    pub last_dir: Option<PathBuf>,
    pub window_size: Option<[f32; 2]>,
    /// Arquivos da playlist, na ordem exibida.
    pub playlist: Vec<PathBuf>,
    /// Painel da playlist exibido ao abrir o app.
    pub playlist_visible: bool,
    /// Ao abrir um arquivo, montar a playlist com todos os arquivos da
    /// pasta dele (quando ele ainda não está na lista).
    pub playlist_from_folder: bool,
    /// Exibir o painel quando a playlist é montada automaticamente.
    pub playlist_auto_show: bool,
    /// Reproduzir o próximo item da playlist ao fim do vídeo.
    pub playlist_auto_advance: bool,
    /// Adicionar uma pasta mescla com a lista (`true`) ou a substitui (`false`).
    pub playlist_folder_merge: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
            max_height: 1080,
            hardware: true,
            auto_hide_controls: true,
            show_fps: false,
            loop_playback: false,
            always_on_top: false,
            remember_window: false,
            window_pos: None,
            last_dir: None,
            window_size: Some(crate::DEFAULT_WINDOW_SIZE),
            playlist: Vec::new(),
            playlist_visible: false,
            playlist_from_folder: false,
            playlist_auto_show: true,
            playlist_auto_advance: false,
            playlist_folder_merge: false,
        }
    }
}

impl Settings {
    pub fn path() -> Option<PathBuf> {
        std::env::var_os("APPDATA")
            .map(|dir| PathBuf::from(dir).join("VidPlayer").join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return Self::default();
        };
        // Tolerar BOM na leitura; nunca gravá-lo.
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(json) = serde_json::to_string_pretty(self) else {
            return;
        };
        let _ = std::fs::write(path, json);
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        std::fs::write(path, json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_accents_and_values() {
        let settings = Settings {
            last_dir: Some(PathBuf::from(r"C:\Vídeos\Transmissão")),
            volume: 0.42,
            max_height: 720,
            ..Default::default()
        };

        let dir = std::env::temp_dir().join(format!(
            "vidplayer_settings_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join("settings.json");
        settings.save_to(&path).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_ne!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("Transmissão"));

        let loaded: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.max_height, 720);
        assert!((loaded.volume - 0.42).abs() < 1e-6);
        assert!(loaded.last_dir.unwrap().ends_with("Transmissão"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn playlist_preferences_round_trip_and_default() {
        let settings = Settings {
            playlist: vec![PathBuf::from(r"C:\Vídeos\um.mp4")],
            playlist_visible: true,
            playlist_from_folder: true,
            playlist_auto_show: false,
            playlist_auto_advance: true,
            playlist_folder_merge: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.playlist, settings.playlist);
        assert!(loaded.playlist_visible);
        assert!(loaded.playlist_from_folder);
        assert!(!loaded.playlist_auto_show);
        assert!(loaded.playlist_auto_advance);
        assert!(loaded.playlist_folder_merge);

        // JSON antigo, sem as chaves da playlist, ganha os defaults.
        let old: Settings = serde_json::from_str(r#"{"volume":0.5}"#).unwrap();
        assert!(old.playlist.is_empty());
        assert!(!old.playlist_visible);
        assert!(!old.playlist_from_folder);
        assert!(old.playlist_auto_show);
        assert!(!old.playlist_auto_advance);
        assert!(!old.playlist_folder_merge);
    }

    #[test]
    fn tolerates_bom_on_read() {
        let dir = std::env::temp_dir().join(format!(
            "vidplayer_bom_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"volume":0.5}"#);
        std::fs::write(&path, &bytes).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let loaded: Settings = serde_json::from_slice(bytes).unwrap();
        assert!((loaded.volume - 0.5).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fps_preference_round_trips_and_defaults_off() {
        let settings = Settings {
            show_fps: true,
            loop_playback: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&json).unwrap();
        assert!(loaded.show_fps);
        assert!(loaded.loop_playback);

        // Preferências antigas, sem as chaves, continuam válidas.
        let old: Settings = serde_json::from_str(r#"{"volume":0.5}"#).unwrap();
        assert!(!old.show_fps);
        assert!(!old.loop_playback);
    }
}
