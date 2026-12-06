//! Instância única do VidPlayer.
//!
//! A primeira execução mantém um mutex nomeado. Uma segunda execução detecta o
//! mutex, grava o arquivo pedido em `open-request.txt` e encerra; a instância
//! já aberta lê esse pedido, abre o vídeo e traz a janela para frente.

use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::ffi::c_void;

/// Nome do mutex que identifica a instância em execução.
#[cfg(windows)]
const MUTEX_NAME: &str = "Local\\VidPlayer.SingleInstance";

/// Pedido deixado por uma segunda execução.
pub enum OpenRequest {
    /// Abrir o arquivo indicado.
    File(PathBuf),
    /// Apenas trazer a janela existente para frente.
    Reveal,
}

/// Mantém o mutex aberto enquanto a instância principal estiver viva.
pub struct InstanceGuard {
    #[cfg(windows)]
    handle: *mut c_void,
}

#[cfg(windows)]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: o handle foi criado por `CreateMutexW` nesta thread e
            // ainda não foi fechado.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *mut c_void, owner: i32, name: *const u16) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetLastError() -> u32;
}

/// Tenta se tornar a instância principal. Retorna `None` quando já existe uma
/// instância em execução (que deve receber o pedido via [`send_open_request`]).
#[cfg(windows)]
pub fn acquire() -> Option<InstanceGuard> {
    const ERROR_ALREADY_EXISTS: u32 = 183;

    let name: Vec<u16> = MUTEX_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: `name` é uma string UTF-16 terminada em NUL e permanece válida
    // durante a chamada. Nenhuma outra chamada Win32 acontece entre
    // `CreateMutexW` e `GetLastError`.
    let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;

    if already_running {
        if !handle.is_null() {
            // SAFETY: handle válido obtido acima; esta execução vai encerrar.
            unsafe {
                CloseHandle(handle);
            }
        }
        None
    } else {
        Some(InstanceGuard { handle })
    }
}

#[cfg(not(windows))]
pub fn acquire() -> Option<InstanceGuard> {
    Some(InstanceGuard {})
}

fn request_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| {
        PathBuf::from(dir)
            .join("VidPlayer")
            .join("open-request.txt")
    })
}

/// Deixa um pedido para a instância principal. Sem caminho, apenas pede que a
/// janela existente venha para frente.
pub fn send_open_request(path: Option<&Path>) {
    let Some(target) = request_path() else {
        return;
    };
    let Some(parent) = target.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }

    let content = path
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Grava em um temporário e renomeia, para a instância principal nunca ler
    // um pedido pela metade.
    let temp = target.with_extension("tmp");
    if std::fs::write(&temp, content.as_bytes()).is_err() {
        return;
    }
    let _ = std::fs::remove_file(&target);
    let _ = std::fs::rename(&temp, &target);
}

/// Consome o pedido pendente, se houver. O arquivo é removido antes de abrir
/// para que a mesma solicitação não seja executada duas vezes.
pub fn take_request() -> Option<OpenRequest> {
    let path = request_path()?;
    let bytes = std::fs::read(&path).ok()?;
    let _ = std::fs::remove_file(&path);

    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_matches(|c| c == '\r' || c == '\n');
    if text.is_empty() {
        Some(OpenRequest::Reveal)
    } else {
        Some(OpenRequest::File(PathBuf::from(text)))
    }
}
