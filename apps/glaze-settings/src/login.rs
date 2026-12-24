//! Detect the configured display manager without starting a service or
//! confusing an installed greeter with the one used at login.
use std::{fs, path::Path};
pub const HELPER: &str = "/usr/libexec/glaze/glaze-login-theme";
pub const ASSETS: &str = "/usr/share/glaze/login";
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Manager {
    Gdm,
    Sddm,
    Gtk,
    Slick,
    Regreet,
    GtkGreet,
    Other(String),
}

fn key(path: &Path, name: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()?
        .lines()
        .filter_map(|s| s.split_once('='))
        .filter(|(k, _)| k.trim() == name)
        .map(|(_, v)| v.trim().trim_matches(['"', '\'']).to_owned())
        .last()
}
impl Manager {
    pub fn detect(root: &Path) -> Self {
        let service = fs::read_link(root.join("etc/systemd/system/display-manager.service"))
            .ok()
            .and_then(|path| path.file_stem()?.to_str().map(str::to_owned))
            .or_else(|| {
                fs::read_to_string(root.join("etc/X11/default-display-manager"))
                    .ok()
                    .and_then(|s| Path::new(s.trim()).file_name()?.to_str().map(str::to_owned))
            })
            .or_else(|| key(&root.join("etc/conf.d/display-manager"), "DISPLAYMANAGER"))
            .or_else(|| key(&root.join("etc/conf.d/xdm"), "DISPLAYMANAGER"))
            .or_else(|| {
                [
                    "gdm", "gdm3", "lightdm", "sddm", "greetd", "ly", "xdm", "slim", "lxdm",
                ]
                .into_iter()
                .find(|name| {
                    root.join("run").join(format!("{name}.pid")).is_file()
                        || root.join("run/openrc/started").join(name).exists()
                })
                .map(str::to_owned)
            });
        match service.as_deref() {
            Some("gdm" | "gdm3") => Self::Gdm,
            Some("sddm") => Self::Sddm,
            Some("lightdm") => match lightdm(root).as_deref() {
                Some("slick-greeter") => Self::Slick,
                Some("lightdm-gtk-greeter") => Self::Gtk,
                None if root
                    .join("usr/share/xgreeters/lightdm-gtk-greeter.desktop")
                    .is_file() =>
                {
                    Self::Gtk
                }
                Some(other) => Self::Other(format!("LightDM · {other}")),
                None => Self::Other("LightDM".into()),
            },
            Some("greetd") => {
                let config =
                    fs::read_to_string(root.join("etc/greetd/config.toml")).unwrap_or_default();
                let table = config.parse::<toml::Table>().unwrap_or_default();
                let cmd = table
                    .get("default_session")
                    .and_then(|v| v.get("command"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let has = |name: &str| {
                    cmd.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                        .any(|s| s == name)
                };
                if has("regreet") {
                    Self::Regreet
                } else if has("gtkgreet") {
                    Self::GtkGreet
                } else if has("tuigreet") {
                    Self::Other("greetd · tuigreet".into())
                } else {
                    Self::Other("greetd".into())
                }
            }
            Some(other) => Self::Other(other.to_owned()),
            None => Self::Other("Unknown display manager".into()),
        }
    }
    pub fn label(&self) -> &str {
        match self {
            Self::Gdm => "GDM",
            Self::Sddm => "SDDM",
            Self::Gtk => "LightDM · GTK",
            Self::Slick => "LightDM · Slick",
            Self::Regreet => "greetd · ReGreet",
            Self::GtkGreet => "greetd · gtkgreet",
            Self::Other(s) => s,
        }
    }
    pub fn backend(&self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::Sddm => ("sddm", "/etc/sddm.conf.d/99-glaze.conf"),
            Self::Gtk => (
                "gtk",
                "/etc/xdg/lightdm/lightdm-gtk-greeter.conf.d/90-glaze.conf",
            ),
            Self::Slick => ("slick", "/etc/lightdm/slick-greeter.conf"),
            Self::Regreet => ("regreet", "/etc/greetd/regreet.toml"),
            _ => return None,
        })
    }
}

pub fn themes(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join("usr/share/sddm/themes")) else {
        return vec![];
    };
    let mut names: Vec<_> = entries
        .flatten()
        .filter(|d| d.path().join("metadata.desktop").is_file())
        .filter_map(|d| d.file_name().into_string().ok())
        .filter(|name| {
            !name.starts_with('.')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
        .collect();
    names.sort();
    names
}

fn lightdm(root: &Path) -> Option<String> {
    // LightDM reads vendor defaults, local drop-ins and finally lightdm.conf.
    let mut greeter = None;
    for dir in [
        "usr/share/lightdm/lightdm.conf.d",
        "usr/local/share/lightdm/lightdm.conf.d",
        "etc/xdg/lightdm/lightdm.conf.d",
        "etc/lightdm/lightdm.conf.d",
    ] {
        let Ok(entries) = fs::read_dir(root.join(dir)) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|s| s == "conf"))
            .collect();
        paths.sort();
        for path in paths {
            read_seat(&path, &mut greeter);
        }
    }
    read_seat(&root.join("etc/lightdm/lightdm.conf"), &mut greeter);
    // Debian configures the name of an alternative: ask what it points to.
    if greeter.as_deref() == Some("lightdm-greeter") {
        greeter = fs::read_link(root.join("etc/alternatives/lightdm-greeter"))
            .ok()
            .and_then(|path| path.file_stem()?.to_str().map(str::to_owned));
    }
    greeter
}

fn read_seat(path: &Path, greeter: &mut Option<String>) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let mut seat = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            seat = matches!(line, "[Seat:*]" | "[Seat:seat0]" | "[SeatDefaults]");
        } else if seat {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim() == "greeter-session" {
                    *greeter = Some(value.trim().to_owned());
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn detect_configured_manager_and_frontend() {
        let root = std::env::temp_dir().join(format!(
            "glaze-dms-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let write = |name: &str, text: &str| {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let detect = || Manager::detect(&root);
        assert!(matches!(detect(), Manager::Other(_)));
        write("etc/conf.d/display-manager", "DISPLAYMANAGER=\"lightdm\"");
        write(
            "usr/share/lightdm/lightdm.conf.d/10-default.conf",
            "[Seat:*]\ngreeter-session=slick-greeter",
        );
        assert_eq!(detect(), Manager::Slick);
        write(
            "etc/lightdm/lightdm.conf",
            "[Seat:*]\ngreeter-session=lightdm-gtk-greeter\n[Seat:seat1]\ngreeter-session=other",
        );
        assert_eq!(detect(), Manager::Gtk);
        write(
            "etc/lightdm/lightdm.conf",
            "[Seat:*]\ngreeter-session=lightdm-greeter",
        );
        fs::create_dir_all(root.join("etc/alternatives")).unwrap();
        std::os::unix::fs::symlink(
            "/usr/share/xgreeters/lightdm-gtk-greeter.desktop",
            root.join("etc/alternatives/lightdm-greeter"),
        )
        .unwrap();
        assert_eq!(detect(), Manager::Gtk);
        write("etc/X11/default-display-manager", "/usr/sbin/greetd");
        for (bin, expected) in [
            ("regreet", Manager::Regreet),
            ("gtkgreet", Manager::GtkGreet),
        ] {
            write(
                "etc/greetd/config.toml",
                &format!("[default_session]\ncommand='cage -s -- /usr/bin/{bin}'"),
            );
            assert_eq!(detect(), expected);
        }
        write("etc/X11/default-display-manager", "/usr/bin/sddm");
        assert_eq!(detect(), Manager::Sddm);
        write("usr/share/sddm/themes/Test-1/metadata.desktop", "");
        write("usr/share/sddm/themes/uninstalled/Main.qml", "");
        assert_eq!(themes(&root), vec!["Test-1"]);
        fs::create_dir_all(root.join("etc/systemd/system")).unwrap();
        std::os::unix::fs::symlink(
            "/usr/lib/systemd/system/gdm.service",
            root.join("etc/systemd/system/display-manager.service"),
        )
        .unwrap();
        assert_eq!(detect(), Manager::Gdm);
        assert_eq!(detect().backend(), None);
        fs::remove_dir_all(root).unwrap();
    }
}
