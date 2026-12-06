//! Embute o ícone do executável (Explorer/atalho) no binário.
//!
//! A janela e a barra de tarefas usam o RGBA embutido por `src/main.rs`. Este
//! script cuida do recurso PE do `.exe`, compilado com `windres` (toolchain
//! GNU) quando disponível. Sem `windres`, o build continua normalmente e
//! apenas o ícone do arquivo `.exe` fica de fora.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Lado do ícone RGBA consumido por `egui::IconData` em `src/main.rs`.
const ICON_SIDE: u64 = 256;
const ICON_RGBA_BYTES: u64 = ICON_SIDE * ICON_SIDE * 4;

fn main() {
    println!("cargo:rerun-if-changed=icon/icon.rc");
    println!("cargo:rerun-if-changed=icon/icon_vidplayer.ico");
    println!("cargo:rerun-if-changed=icon/icon_vidplayer_256.rgba");

    let manifest =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    check_rgba(&manifest);

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let Some(windres) = find_windres() else {
        println!("cargo:warning=windres nao encontrado; o .exe ficara sem o icone embutido");
        return;
    };

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let res = out_dir.join("vidplayer_icon.res");
    let rc = manifest.join("icon").join("icon.rc");

    // O .rc referencia "icon/icon_vidplayer.ico" a partir da raiz do projeto.
    let output = Command::new(&windres)
        .current_dir(&manifest)
        .arg("-O")
        .arg("coff")
        .arg("-o")
        .arg(&res)
        .arg(&rc)
        .output();

    match output {
        Ok(output) if output.status.success() => {
            println!("cargo:rustc-link-arg={}", res.display());
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            println!(
                "cargo:warning=falha ao compilar o icone do .exe: {}",
                stderr.trim()
            );
        }
        Err(err) => println!("cargo:warning=nao foi possivel executar windres: {err}"),
    }
}

/// Garante que o RGBA embutido em `src/main.rs` condiz com o tamanho esperado.
fn check_rgba(manifest: &std::path::Path) {
    const HINT: &str = "rode `icon/build-icon.ps1` para regerar o icone";
    let path = manifest.join("icon").join("icon_vidplayer_256.rgba");
    match std::fs::metadata(&path) {
        Ok(meta) if meta.len() == ICON_RGBA_BYTES => {}
        Ok(meta) => panic!(
            "icone com tamanho inesperado: {} bytes (esperado {}); {HINT}",
            meta.len(),
            ICON_RGBA_BYTES
        ),
        Err(err) => panic!("nao foi possivel ler {}: {err}; {HINT}", path.display()),
    }
}

fn find_windres() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("WINDRES") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    for candidate in ["windres", "x86_64-w64-mingw32-windres"] {
        let available = Command::new(candidate)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if available {
            return Some(PathBuf::from(candidate));
        }
    }

    None
}
