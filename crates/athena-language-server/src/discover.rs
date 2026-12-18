//! Finding the `.ath` files of a workspace folder and the Athena installation.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use globset::{Glob, GlobSet, GlobSetBuilder};

/// Directories never searched when a folder is not a git repository.
const SKIPPED_DIRS: &[&str] = &[".git", "_build", "node_modules", "target", ".vscode-test"];

pub fn build_excludes(patterns: &[String]) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        match Glob::new(p) {
            Ok(g) => {
                b.add(g);
            }
            Err(e) => eprintln!("athena-language-server: ignoring exclude pattern {p:?}: {e}"),
        }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

/// The `.ath` files of `root`. In a git repository these are the files git does not ignore
/// (tracked or not), so generated copies listed in `.gitignore` stay out of the index.
pub fn ath_files(root: &Path, excludes: &GlobSet) -> Vec<PathBuf> {
    let mut files = git_files(root).unwrap_or_else(|| {
        let mut v = Vec::new();
        walk(root, &mut v, 0);
        v
    });
    files.retain(|p| {
        let rel = p.strip_prefix(root).unwrap_or(p);
        !excludes.is_match(rel) && !excludes.is_match(p)
    });
    files.sort();
    files
}

fn git_files(root: &Path) -> Option<Vec<PathBuf>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.ath",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let files = out
        .stdout
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| root.join(String::from_utf8_lossy(s).as_ref()))
        .filter(|p| p.is_file())
        .collect();
    Some(files)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 32 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !SKIPPED_DIRS.contains(&name.as_str()) {
                walk(&p, out, depth + 1);
            }
        } else if name.ends_with(".ath") {
            out.push(p);
        }
    }
}

/// The Athena installation: the setting, then `ATHENA_HOME`, then the directory of the `athena`
/// executable on `PATH`. Only a directory with `lib/basic` is accepted.
pub fn athena_home(setting: Option<&str>) -> Option<PathBuf> {
    let ok = |p: &Path| p.join("lib").join("basic").is_dir();
    if let Some(s) = setting.filter(|s| !s.trim().is_empty()) {
        let p = expand_home(s.trim());
        if ok(&p) {
            return Some(p);
        }
        eprintln!("athena-language-server: athena.home {s:?} has no lib/basic, ignored");
    }
    if let Some(env) = std::env::var_os("ATHENA_HOME") {
        let p = PathBuf::from(env);
        if ok(&p) {
            return Some(p);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let exe = dir.join("athena");
        if exe.is_file() {
            let real = std::fs::canonicalize(&exe).unwrap_or(exe);
            if let Some(d) = real.parent() {
                if ok(d) {
                    return Some(d.to_path_buf());
                }
            }
        }
    }
    None
}

fn expand_home(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(h) = std::env::var_os("HOME") {
            return PathBuf::from(h).join(rest);
        }
    }
    PathBuf::from(s)
}
