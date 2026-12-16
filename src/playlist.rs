//! Playlist: arquivos de mídia exibidos ao lado do player.
//!
//! Lógica pura (sem egui): varredura de pasta, ordenação natural, dedup de
//! caminhos e navegação anterior/próximo. Quem decide substituir ou mesclar
//! ao adicionar uma pasta é a preferência `playlist_folder_merge`.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Extensões de vídeo reconhecidas (mesmas do diálogo "Abrir vídeo").
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "m4v", "wmv", "flv", "ts", "m2ts", "mpg", "mpeg", "ogv",
    "3gp", "gif", "vob", "mts", "mxf", "asf", "rmvb",
];

/// Extensões de áudio reconhecidas (mesmas do diálogo "Abrir vídeo").
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "aac", "flac", "wav", "ogg", "opus", "wma", "alac",
];

/// Verdadeiro se o arquivo tem extensão de vídeo ou áudio conhecida
/// (comparação sem diferenciar maiúsculas).
pub fn is_media_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    VIDEO_EXTENSIONS.contains(&ext.as_str()) || AUDIO_EXTENSIONS.contains(&ext.as_str())
}

/// Lista os arquivos de mídia **diretos** da pasta (sem recursão), ordenados
/// pelo nome com ordenação natural. Pasta ilegível resulta em lista vazia.
pub fn scan_folder(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_media_file(path))
        .collect();
    files.sort_by(|a, b| natural_cmp(&sort_key(a), &sort_key(b)));
    files
}

fn sort_key(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

/// Compara dois nomes tratando sequências de dígitos como números
/// (`ep2` < `ep10`), sem diferenciar maiúsculas fora dos dígitos.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let mut a_chars = a.chars().peekable();
    let mut b_chars = b.chars().peekable();
    loop {
        match (a_chars.peek(), b_chars.peek()) {
            (None, None) => return a.cmp(&b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let a_num: String = a_chars
                    .by_ref()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                let b_num: String = b_chars
                    .by_ref()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                let a_trim = a_num.trim_start_matches('0');
                let b_trim = b_num.trim_start_matches('0');
                // Sem zeros à esquerda, mais dígitos = número maior.
                let ord = a_trim
                    .len()
                    .cmp(&b_trim.len())
                    .then_with(|| a_trim.cmp(b_trim));
                if ord != Ordering::Equal {
                    return ord;
                }
                // Empate numérico ("07" x "7"): continua comparando o resto;
                // o desempate final pela string inteira garante ordem total.
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(y);
                }
                a_chars.next();
                b_chars.next();
            }
        }
    }
}

/// Chave de comparação de caminhos no Windows: canonicalizada quando o
/// caminho existe (resolve `.`/`..` e links) e em minúsculas; para caminhos
/// inexistentes, absolutiza em relação ao diretório atual.
fn path_key(path: &Path) -> String {
    if let Ok(canonical) = path.canonicalize() {
        return canonical.to_string_lossy().to_lowercase();
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    absolute.to_string_lossy().to_lowercase()
}

/// Verdadeiro se os dois caminhos apontam para o mesmo arquivo,
/// ignorando forma (relativo/absoluto) e caixa.
pub fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// Verdadeiro se `path` já está na lista.
pub fn contains_path(list: &[PathBuf], path: &Path) -> bool {
    list.iter().any(|item| same_path(item, path))
}

/// Acrescenta o arquivo ao fim da lista, se ainda não estiver nela.
/// Retorna `true` quando inseriu.
pub fn add_file(list: &mut Vec<PathBuf>, path: &Path) -> bool {
    if contains_path(list, path) {
        return false;
    }
    list.push(path.to_path_buf());
    true
}

/// Aplica uma pasta à lista: substituindo o conteúdo, ou mesclando os
/// arquivos que ainda não estão nela (na ordem da varredura).
/// Retorna quantos itens a lista passou a ter vindos dessa pasta
/// (no modo mesclar, apenas os novos).
pub fn apply_folder(list: &mut Vec<PathBuf>, dir: &Path, merge: bool) -> usize {
    let scanned = scan_folder(dir);
    if !merge {
        let count = scanned.len();
        *list = scanned;
        return count;
    }
    let mut added = 0;
    for path in scanned {
        if add_file(list, &path) {
            added += 1;
        }
    }
    added
}

/// Índice de `current` na lista, se estiver presente.
fn index_of(list: &[PathBuf], current: &Path) -> Option<usize> {
    list.iter().position(|item| same_path(item, current))
}

/// Próximo item após `current`. Se ele não estiver na lista, é o primeiro.
/// No fim da lista, `None` (a reprodução para; não circula).
pub fn next_path<'a>(list: &'a [PathBuf], current: &Path) -> Option<&'a PathBuf> {
    match index_of(list, current) {
        Some(index) => list.get(index + 1),
        None => list.first(),
    }
}

/// Item anterior a `current`. Se ele não estiver na lista, é o último.
/// No início da lista, `None`.
pub fn prev_path<'a>(list: &'a [PathBuf], current: &Path) -> Option<&'a PathBuf> {
    match index_of(list, current) {
        Some(0) => None,
        Some(index) => list.get(index - 1),
        None => list.last(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "vidplayer_playlist_{label}_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn touch(&self, relative: &str) -> PathBuf {
            let path = self.path().join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&path, b"x").unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(list: &[PathBuf]) -> Vec<String> {
        list.iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn scan_lists_direct_media_files_sorted_naturally() {
        let dir = TempDir::new("scan");
        dir.touch("ep10.mp4");
        dir.touch("ep2.mp4");
        dir.touch("B.mkv");
        dir.touch("a.MP4");
        dir.touch("song.mp3");
        dir.touch("notes.txt");
        dir.touch("sub/inner.mp4");

        let scanned = scan_folder(dir.path());
        assert_eq!(
            names(&scanned),
            ["a.MP4", "B.mkv", "ep2.mp4", "ep10.mp4", "song.mp3"]
        );
    }

    #[test]
    fn scan_missing_folder_is_empty() {
        let missing = std::env::temp_dir().join("vidplayer_playlist_missing_xyz");
        assert!(scan_folder(&missing).is_empty());
    }

    #[test]
    fn natural_cmp_orders_numbers_numerically() {
        assert_eq!(natural_cmp("ep2", "ep10"), Ordering::Less);
        assert_eq!(natural_cmp("EP10", "ep2"), Ordering::Greater);
        assert_eq!(natural_cmp("a01", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("a1", "a1"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
    }

    #[test]
    fn apply_folder_replaces_or_merges_without_duplicates() {
        let dir = TempDir::new("apply");
        let a = dir.touch("a.mp4");
        dir.touch("b.mp4");
        let other_dir = TempDir::new("apply_other");
        let other = other_dir.touch("c.mp3");

        // Substituir: a lista vira exatamente o conteúdo da pasta.
        let mut list = vec![other.clone()];
        assert_eq!(apply_folder(&mut list, dir.path(), false), 2);
        assert_eq!(names(&list), ["a.mp4", "b.mp4"]);

        // Mesclar reaproveita o que já está na lista (inclusive com caixa
        // diferente, via canonicalização).
        let upper = dir.path().join("A.MP4");
        assert!(contains_path(&list, &upper));
        assert!(!add_file(&mut list, &a));
        list.push(other);
        assert_eq!(apply_folder(&mut list, dir.path(), true), 0);
        assert_eq!(list.len(), 3);
        assert!(add_file(&mut list, &dir.touch("d.mp4")));
    }

    #[test]
    fn navigation_walks_the_list_and_stops_at_the_ends() {
        let base = PathBuf::from(r"C:\videos");
        let list = vec![
            base.join("one.mp4"),
            base.join("two.mp4"),
            base.join("three.mp4"),
        ];
        assert_eq!(
            next_path(&list, &list[0]).map(|p| p.file_name().unwrap()),
            Some(std::ffi::OsStr::new("two.mp4"))
        );
        assert_eq!(next_path(&list, &list[2]), None);
        assert_eq!(prev_path(&list, &list[0]), None);
        assert_eq!(
            prev_path(&list, &list[2]).map(|p| p.file_name().unwrap()),
            Some(std::ffi::OsStr::new("two.mp4"))
        );
        // Fora da lista: próximo é o primeiro, anterior é o último.
        let outsider = base.join("outsider.mp4");
        assert_eq!(next_path(&list, &outsider), Some(&list[0]));
        assert_eq!(prev_path(&list, &outsider), Some(&list[2]));
        assert_eq!(next_path(&[], &outsider), None);
    }

    #[test]
    fn is_media_file_matches_extensions_case_insensitively() {
        assert!(is_media_file(Path::new("video.MKV")));
        assert!(is_media_file(Path::new("song.Flac")));
        assert!(!is_media_file(Path::new("notes.txt")));
        assert!(!is_media_file(Path::new("noext")));
    }
}
