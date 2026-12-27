//! Non-app results for the two-pane launcher.
use std::path::PathBuf;

#[derive(Clone)]
pub(super) enum Target {
    App(String),
    Page(&'static str, &'static str),
    File(PathBuf),
    Copy(String),
}

pub(super) fn pages(query: &str) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    [
        ("wifi", "Wi-Fi", "wifi wireless internet iwd"),
        ("network", "Network", "wired internet ethernet ip address"),
        ("bluetooth", "Bluetooth", "pair devices"),
        ("sound", "Sound", "audio volume mute"),
        ("displays", "Displays", "scale monitor resolution"),
        ("power", "Power", "battery"),
        ("windows", "Windows", "shortcuts snap task view desktops"),
        ("appearance", "Appearance", "light dark accent colours"),
        ("themes", "Themes", "theme store fonts"),
        ("wallpaper", "Wallpaper", "background"),
        ("keyboard", "Keyboard", "layout"),
        ("taskbar", "Taskbar", "panel clock"),
        ("animation", "Animation", "motion"),
        ("start-menu", "Launcher", "start menu"),
        ("default-apps", "Default apps", "browser"),
        (
            "login-screen",
            "Login screen",
            "sign in gdm sddm lightdm greetd greeter",
        ),
        ("about", "About", "system information"),
    ]
    .into_iter()
    .filter(move |(_, title, keys)| {
        let hay = format!("{} {keys}", title.to_lowercase());
        query.split_whitespace().all(|word| hay.contains(word))
    })
    .map(|(slug, title, _)| (slug, title))
}

// A single binary operation. Never evaluate the search text as code.
pub(super) fn calculate(input: &str) -> Option<String> {
    let expr = input.trim_start_matches('=').trim();
    let (index, op) = expr
        .char_indices()
        .skip(1)
        .find(|(_, c)| matches!(c, '+' | '-' | '/' | '*' | '×' | '÷'))?;
    let a = expr[..index].trim().parse::<f64>().ok()?;
    let b = expr[index + op.len_utf8()..].trim().parse::<f64>().ok()?;
    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    let result = match op {
        '+' => a + b,
        '-' => a - b,
        '*' | '×' => a * b,
        _ => a / b,
    };
    result.is_finite().then(|| result.to_string())
}

pub(super) fn files(query: &str) -> Vec<PathBuf> {
    use glib::UserDirectory::*;
    let mut paths = Vec::new();
    for dir in [Documents, Downloads, Desktop]
        .into_iter()
        .filter_map(glib::user_special_dir)
    {
        if dir == glib::home_dir() {
            continue;
        }
        let Ok(entries) = dir.read_dir() else {
            continue;
        };
        for entry in entries.take(2048).flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if !name.starts_with('.')
                && name.contains(query)
                && entry.file_type().is_ok_and(|t| t.is_file() || t.is_dir())
            {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths.sort_by_key(|p| {
        !p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .starts_with(query)
    });
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arithmetic_is_bounded() {
        assert_eq!(calculate("= -6 × 0.5").as_deref(), Some("-3"));
        for text in ["2/0", "NaN+1", "1+2+3", "cmd -a", "1+1; echo"] {
            assert_eq!(calculate(text), None)
        }
    }
    #[test]
    fn wifi_terms_reach_wifi() {
        for q in ["wi-fi", "iwd", "wifi", "wireless"] {
            assert_eq!(pages(q).next().unwrap().0, "wifi");
        }
    }
}
