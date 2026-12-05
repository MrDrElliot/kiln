use crate::manifest::BuildSettings;
use anyhow::{bail, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub const SOURCE_EXTENSIONS: &[&str] = &["c", "cc", "cpp", "cxx"];
pub const ASSEMBLY_EXTENSIONS: &[&str] = &["s"];
pub const NASM_EXTENSIONS: &[&str] = &["asm"];
pub const HEADER_EXTENSIONS: &[&str] = &["h", "hh", "hpp", "hxx", "inl", "ipp"];
const DEFAULT_SOURCES: &str = "src/**";
const SKIPPED_FOLDERS: &[&str] = &["target", "node_modules"];

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extensions.contains(&extension.to_ascii_lowercase().as_str()))
}

pub fn is_source(path: &Path) -> bool {
    has_extension(path, SOURCE_EXTENSIONS) || is_assembly(path) || is_nasm(path)
}

pub fn is_nasm(path: &Path) -> bool {
    has_extension(path, NASM_EXTENSIONS)
}

pub fn is_assembly(path: &Path) -> bool {
    has_extension(path, ASSEMBLY_EXTENSIONS)
}

fn is_glob(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

fn normalize(pattern: &str) -> String {
    let unified = pattern.replace('\\', "/");
    unified.trim_start_matches("./").trim_end_matches('/').to_owned()
}

fn match_segment(pattern: &[u8], text: &[u8]) -> bool {
    match (pattern.first(), text.first()) {
        (None, None) => true,
        (Some(b'*'), _) => match_segment(&pattern[1..], text) || (!text.is_empty() && match_segment(pattern, &text[1..])),
        (Some(b'?'), Some(_)) => match_segment(&pattern[1..], &text[1..]),
        (Some(expected), Some(actual)) => expected.eq_ignore_ascii_case(actual) && match_segment(&pattern[1..], &text[1..]),
        _ => false,
    }
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.first() {
        None => path.is_empty(),
        Some(&"**") => (0..=path.len()).any(|skip| match_segments(&pattern[1..], &path[skip..])),
        Some(segment) => {
            !path.is_empty() && match_segment(segment.as_bytes(), path[0].as_bytes()) && match_segments(&pattern[1..], &path[1..])
        }
    }
}

pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern = normalize(pattern);
    let path = normalize(path);
    let pattern_parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
    let path_parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match_segments(&pattern_parts, &path_parts)
}

pub fn path_matches(pattern: &str, relative: &str) -> bool {
    if is_glob(pattern) {
        return glob_match(pattern, relative);
    }
    let pattern = normalize(pattern);
    let relative = normalize(relative);
    relative.eq_ignore_ascii_case(&pattern) || relative.to_ascii_lowercase().starts_with(&format!("{}/", pattern.to_ascii_lowercase()))
}

pub fn file_key_matches(key: &str, relative: &str) -> bool {
    let key = normalize(key);
    let relative = normalize(relative);
    if is_glob(&key) {
        return glob_match(&key, &relative);
    }
    let lower_key = key.to_ascii_lowercase();
    let lower_relative = relative.to_ascii_lowercase();
    lower_relative == lower_key || lower_relative.ends_with(&format!("/{lower_key}"))
}

pub fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if !name.starts_with('.') && !SKIPPED_FOLDERS.contains(&name.as_ref()) {
                walk(&path, found);
            }
        } else {
            found.push(path);
        }
    }
}

pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(dir, &mut found);
    found.sort();
    found
}

pub fn select(root: &Path, build: &BuildSettings) -> Result<Vec<PathBuf>> {
    let default_patterns = [DEFAULT_SOURCES.to_owned()];
    let patterns = build.sources.as_deref().unwrap_or(&default_patterns);
    let mut everything: Option<Vec<PathBuf>> = None;
    let mut chosen: Vec<PathBuf> = Vec::new();
    for pattern in patterns {
        if is_glob(pattern) {
            let all = everything.get_or_insert_with(|| files_under(root));
            chosen.extend(all.iter().filter(|path| is_source(path) && glob_match(pattern, &relative(root, path))).cloned());
            continue;
        }
        let path = root.join(normalize(pattern));
        if path.is_dir() {
            chosen.extend(files_under(&path).into_iter().filter(|path| is_source(path)));
        } else if path.is_file() {
            chosen.push(path);
        } else if build.sources.is_some() {
            bail!("the source `{pattern}` listed in [build] does not exist in {}", root.display());
        }
    }
    chosen.retain(|path| !build.exclude.iter().any(|pattern| path_matches(pattern, &relative(root, path))));
    chosen.sort();
    chosen.dedup();
    Ok(chosen)
}

pub fn headers(root: &Path, build: &BuildSettings) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = build.include_dirs().iter().chain(&build.private_include_dirs()).map(|dir| root.join(dir)).collect();
    dirs.sort();
    dirs.dedup();
    let mut found: Vec<PathBuf> = dirs
        .iter()
        .flat_map(|dir| files_under(dir))
        .filter(|path| has_extension(path, HEADER_EXTENSIONS))
        .filter(|path| !build.exclude.iter().any(|pattern| path_matches(pattern, &relative(root, path))))
        .collect();
    found.sort();
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_like_gitignore_paths() {
        assert!(glob_match("src/**", "src/a/b.cpp"));
        assert!(glob_match("src/**/*.cpp", "src/b.cpp"));
        assert!(glob_match("src/**/*.cpp", "src/x/y/b.cpp"));
        assert!(!glob_match("src/**/*.cpp", "src/x/b.c"));
        assert!(glob_match("**/panels/**", "src/tools/ui/panels/Panel.cpp"));
        assert!(glob_match("src/win32_*.c", "src/win32_init.c"));
        assert!(!glob_match("src/win32_*.c", "src/x11_init.c"));
        assert!(glob_match("Source/*.cpp", "source/Main.CPP"));
    }

    #[test]
    fn assembly_files_are_sources() {
        assert!(is_source(Path::new("src/arch/isr.S")));
        assert!(is_source(Path::new("src/start.s")));
        assert!(is_assembly(Path::new("src/arch/isr.S")));
        assert!(!is_assembly(Path::new("src/main.cpp")));
        assert!(is_source(Path::new("src/arch/isr.asm")));
        assert!(is_nasm(Path::new("src/arch/isr.asm")));
        assert!(!is_nasm(Path::new("src/arch/isr.S")));
        assert!(!is_source(Path::new("src/notes.txt")));
    }

    #[test]
    fn plain_paths_match_files_and_folders() {
        assert!(path_matches("src/tools/panels", "src/tools/panels/Panel.cpp"));
        assert!(!path_matches("src/tools/panels", "src/tools/panelsextra/Panel.cpp"));
        assert!(path_matches("ImageLoader.cpp", "ImageLoader.cpp"));
        assert!(path_matches("./src/a.c", "src/a.c"));
    }

    #[test]
    fn file_keys_match_by_name_or_path() {
        assert!(file_key_matches("CpuCheck.cpp", "src/platform/CpuCheck.cpp"));
        assert!(file_key_matches("src/platform/CpuCheck.cpp", "src/platform/CpuCheck.cpp"));
        assert!(!file_key_matches("Check.cpp", "src/platform/CpuCheck.cpp"));
        assert!(file_key_matches("src/anim/*.cpp", "src/anim/AnimCompression.cpp"));
    }
}
