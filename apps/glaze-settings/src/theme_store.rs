//! The Glaze theme store: one JSON file with every theme in it, on
//! `themes.glaze.mandrusia.com`. Themes are data (`glaze_design::overrides`),
//! never code, and each one goes through the same checks as a file the user
//! adds by hand.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use glaze_design::overrides::ThemeOverrides;
use serde::Deserialize;

use crate::{themeio, validate};

const URL: &str = "https://themes.glaze.mandrusia.com/v1/index.json";
/// Far above what a few hundred themes need.
const MAX_BYTES: usize = 2 * 1024 * 1024;
const STAMP: &str = "# Glaze theme store: ";

#[derive(Deserialize)]
struct Index {
    themes: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    version: u32,
    toml: String,
}

#[derive(Debug, Clone)]
pub struct StoreTheme {
    pub id: String,
    pub version: u32,
    pub name: String,
    pub author: String,
    pub description: String,
    pub overrides: ThemeOverrides,
    toml: String,
}

#[derive(Debug, PartialEq)]
pub enum State {
    New,
    Update(PathBuf),
    Installed(PathBuf),
}

/// Themes this Glaze can use. One with an error in it is left out, the others
/// still show.
fn parse(json: &str) -> Result<Vec<StoreTheme>, String> {
    let index: Index = serde_json::from_str(json)
        .map_err(|_| "The theme store sent something Glaze cannot read.".to_string())?;
    Ok(index.themes.into_iter().filter_map(theme).collect())
}

fn theme(e: Entry) -> Option<StoreTheme> {
    let (overrides, issues) = ThemeOverrides::from_toml_str(&e.toml);
    // The id becomes a file name.
    if validate::theme_slug(&e.id) != e.id || issues.iter().any(|i| i.is_error()) {
        return None;
    }
    let table = e.toml.parse::<toml::Table>().ok()?;
    let meta = |key: &str| {
        table
            .get("meta")
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            .map(|s| s.chars().take(120).collect::<String>())
    };
    Some(StoreTheme {
        name: meta("name").and_then(|n| validate::theme_name(&n).ok())?,
        author: meta("author").unwrap_or_else(|| "unknown".into()),
        description: meta("description").unwrap_or_default(),
        id: e.id,
        version: e.version,
        overrides,
        toml: e.toml,
    })
}

fn cache_file() -> PathBuf {
    glaze_common::paths::cache_home().join("glaze/theme-store.json")
}

/// The list from the last visit, so the page has something offline.
pub fn cached() -> Vec<StoreTheme> {
    std::fs::read_to_string(cache_file())
        .ok()
        .and_then(|s| parse(&s).ok())
        .unwrap_or_default()
}

/// True once per run.
pub fn first_visit() -> bool {
    static VISITED: AtomicBool = AtomicBool::new(false);
    !VISITED.swap(true, Ordering::Relaxed)
}

/// Download the list. Blocks, call it off the main thread.
pub fn fetch() -> Result<Vec<StoreTheme>, String> {
    let offline = "The theme store cannot be reached. Check your connection.";
    let out = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--fail",
            "--silent",
            "--max-time",
            "15",
        ])
        .args(["--max-filesize", &MAX_BYTES.to_string(), URL])
        .output()
        .map_err(|_| "The theme store needs curl, which is not installed.".to_string())?;
    if !out.status.success() || out.stdout.len() > MAX_BYTES {
        return Err(offline.into());
    }
    let json = String::from_utf8(out.stdout).map_err(|_| offline.to_string())?;
    let themes = parse(&json)?;
    // Without the cache the next visit only has to load again.
    let _ = crate::store::atomic_write(&cache_file(), &json);
    Ok(themes)
}

/// Store id and version of an installed file, from its first line.
pub fn stamp(src: &str) -> Option<(&str, u32)> {
    let (id, version) = src.lines().next()?.strip_prefix(STAMP)?.rsplit_once(' ')?;
    Some((id, version.parse().ok()?))
}

pub fn state(t: &StoreTheme) -> State {
    state_in(&themeio::user_theme_dir(), t)
}

fn state_in(dir: &Path, t: &StoreTheme) -> State {
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = path.path();
        let Ok(src) = std::fs::read_to_string(&path) else {
            continue;
        };
        match stamp(&src) {
            Some((id, v)) if id == t.id && v < t.version => return State::Update(path),
            Some((id, _)) if id == t.id => return State::Installed(path),
            _ => {}
        }
    }
    State::New
}

pub fn install(t: &StoreTheme) -> Result<PathBuf, String> {
    install_in(&themeio::user_theme_dir(), t)
}

fn install_in(dir: &Path, t: &StoreTheme) -> Result<PathBuf, String> {
    let text = format!("{STAMP}{} {}\n{}", t.id, t.version, t.toml);
    let path = match state_in(dir, t) {
        State::Update(path) | State::Installed(path) => path,
        // Never write over a theme the user made with the same name.
        State::New => themeio::destination(dir, &t.id, &text),
    };
    crate::store::atomic_write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::tmp_dir;

    fn index(id: &str, version: u32, toml: &str) -> String {
        serde_json::json!({"themes": [{"id": id, "version": version, "toml": toml}]}).to_string()
    }

    const CLASSIC: &str = include_str!("../../../theme-store/themes/classic.toml");

    #[test]
    fn classic_from_the_store_has_no_issues() {
        let (_, issues) = ThemeOverrides::from_toml_str(CLASSIC);
        assert!(issues.is_empty(), "{issues:?}");
        let t = &parse(&index("classic", 1, CLASSIC)).unwrap()[0];
        assert_eq!((t.name.as_str(), t.author.as_str()), ("Classic", "Glaze"));
    }

    #[test]
    fn bad_entries_are_left_out() {
        assert!(parse("<html>").is_err());
        for (id, toml) in [
            ("../x", CLASSIC),
            ("a", "[meta\n"),
            ("a", "[meta]\nname = \"A\"\n[metrics]\npanel_height = 900\n"),
            ("a", "[palette]\naccent = \"#ffffff\"\n"),
        ] {
            assert!(parse(&index(id, 1, toml)).unwrap().is_empty(), "{id}");
        }
    }

    #[test]
    fn install_update_and_own_files() {
        let dir = tmp_dir("theme-store");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("classic.toml"), "# mine\n").unwrap();
        let old = parse(&index("classic", 1, CLASSIC)).unwrap().remove(0);
        let new = parse(&index("classic", 2, CLASSIC)).unwrap().remove(0);
        assert_eq!(state_in(&dir, &old), State::New);
        let path = install_in(&dir, &old).unwrap();
        assert_eq!(path, dir.join("classic-2.toml"));
        assert_eq!(state_in(&dir, &old), State::Installed(path.clone()));
        assert_eq!(state_in(&dir, &new), State::Update(path.clone()));
        assert_eq!(install_in(&dir, &new).unwrap(), path);
        assert_eq!(state_in(&dir, &new), State::Installed(path));
        let mine = std::fs::read_to_string(dir.join("classic.toml")).unwrap();
        assert_eq!(mine, "# mine\n");
    }
}
