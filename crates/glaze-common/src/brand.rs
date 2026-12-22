//! Distro-aware branding. Taoci artwork shows on Taoci. Other distributions
//! get their own artwork when the system ships it (a known per-distro path or
//! the os-release `LOGO` icon), else the neutral Glaze mark plus their name.

use std::path::PathBuf;

use crate::config::BrandingConfig;

/// Fields of os-release(5) that Glaze uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OsRelease {
    pub id: String,
    pub id_like: Vec<String>,
    pub name: String,
    pub pretty_name: String,
    pub version_id: String,
    /// Icon-theme name from `LOGO=`.
    pub logo: String,
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    let b = v.as_bytes();
    if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
        let inner = &v[1..v.len() - 1];
        if b[0] == b'"' {
            // os-release allows backslash escapes inside double quotes.
            let mut out = String::new();
            let mut it = inner.chars();
            while let Some(c) = it.next() {
                if c == '\\' {
                    if let Some(n) = it.next() {
                        out.push(n);
                    }
                } else {
                    out.push(c);
                }
            }
            return out;
        }
        return inner.to_string();
    }
    v.to_string()
}

impl OsRelease {
    /// The distribution's own small mark: the `LOGO=` icon, else
    /// `<ID>-menu-icon` (Kedi's cat) or `<ID>-logo`. Callers use it as a mask,
    /// so any colour works.
    pub fn mark_path(&self) -> Option<PathBuf> {
        self.mark_path_with(&|p| p.is_file())
    }

    fn mark_path_with(&self, exists: &dyn Fn(&std::path::Path) -> bool) -> Option<PathBuf> {
        let mut names = Vec::new();
        if !self.logo.is_empty() {
            names.push(self.logo.clone());
        }
        if !self.id.is_empty() {
            names.push(format!("{}-menu-icon", self.id));
            names.push(format!("{}-logo", self.id));
        }
        const DIRS: [&str; 4] = [
            "/usr/share/pixmaps",
            "/usr/share/icons/hicolor/scalable/apps",
            "/usr/share/icons/hicolor/256x256/apps",
            "/usr/share/icons/hicolor/48x48/apps",
        ];
        names.iter().find_map(|name| {
            DIRS.iter()
                .flat_map(|dir| {
                    ["svg", "png"].map(|ext| PathBuf::from(format!("{dir}/{name}.{ext}")))
                })
                .find(|p| exists(p))
        })
    }

    /// Parse os-release text. Unknown keys, comments and junk lines are ignored.
    pub fn parse(text: &str) -> OsRelease {
        let mut o = OsRelease::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = unquote(v);
            match k.trim() {
                "ID" => o.id = v.to_ascii_lowercase(),
                "ID_LIKE" => {
                    o.id_like = v
                        .split_whitespace()
                        .map(|s| s.to_ascii_lowercase())
                        .collect()
                }
                "NAME" => o.name = v,
                "PRETTY_NAME" => o.pretty_name = v,
                "VERSION_ID" => o.version_id = v,
                "LOGO" => o.logo = v,
                _ => {}
            }
        }
        o
    }

    /// Read `/etc/os-release`, falling back to `/usr/lib/os-release`; an
    /// empty value when neither exists.
    pub fn load() -> OsRelease {
        for p in ["/etc/os-release", "/usr/lib/os-release"] {
            if let Ok(t) = std::fs::read_to_string(p) {
                return OsRelease::parse(&t);
            }
        }
        OsRelease::default()
    }

    pub fn is_taoci(&self) -> bool {
        self.id == "taoci" || self.id_like.iter().any(|i| i == "taoci")
    }

    /// `PRETTY_NAME`, else `NAME`, else empty.
    pub fn display_name(&self) -> &str {
        if !self.pretty_name.is_empty() {
            &self.pretty_name
        } else {
            &self.name
        }
    }
}

/// Which artwork to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Logo {
    Taoci,
    Glaze,
    /// Image file chosen in `[branding] logo`.
    File(PathBuf),
    /// Artwork the distribution itself installed (never bundled with Glaze).
    Distro(DistroArt),
}

/// One logo image and whether it already contains the distribution's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtImage {
    pub path: PathBuf,
    /// A lockup (mark + name): callers then skip the separate name label.
    pub has_name: bool,
}

/// A distribution's own logo files, found on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistroArt {
    /// For light backgrounds.
    pub light: Option<ArtImage>,
    /// For dark backgrounds.
    pub dark: Option<ArtImage>,
}

impl DistroArt {
    /// The image for the current scheme, falling back to the other one.
    pub fn pick(&self, dark: bool) -> Option<&ArtImage> {
        if dark {
            self.dark.as_ref().or(self.light.as_ref())
        } else {
            self.light.as_ref().or(self.dark.as_ref())
        }
    }
}

/// Folder a distribution package can fill for Glaze:
/// `/usr/share/glaze/branding/<os-release ID>/` with `lockup-light.*` /
/// `lockup-dark.*` (mark + name) or `logo-light.*` / `logo-dark.*` (mark only).
pub const BRANDING_DIR: &str = "/usr/share/glaze/branding";

/// Known artwork installed by a distribution's own packages, by os-release
/// `ID`: (light candidates, dark candidates), each `(path, has_name)`.
#[allow(clippy::type_complexity)]
const KNOWN_ART: &[(&str, &[(&str, bool)], &[(&str, bool)])] = &[(
    "kedi",
    // kedi-installer: dark lockup "cat face + Kedi GNU/Linux".
    &[("/etc/calamares/branding/kedi/kedi-logo-black.png", true)],
    // kedi-desktop-lxqt: the white cat face.
    &[("/usr/share/pixmaps/kedi-menu-icon.png", false)],
)];

/// Where an icon-theme name from os-release `LOGO` is looked up.
fn logo_icon_candidates(name: &str) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for dir in [
        "/usr/share/icons/hicolor/scalable/apps",
        "/usr/share/icons/hicolor/512x512/apps",
        "/usr/share/icons/hicolor/256x256/apps",
        "/usr/share/icons/hicolor/128x128/apps",
        "/usr/share/pixmaps",
    ] {
        for ext in ["svg", "png"] {
            v.push(PathBuf::from(format!("{dir}/{name}.{ext}")));
        }
    }
    v
}

fn branding_dir_image(
    dir: &std::path::Path,
    id: &str,
    variant: &str,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Option<ArtImage> {
    for (stem, has_name) in [("lockup", true), ("logo", false)] {
        for ext in ["svg", "png"] {
            let p = dir.join(id).join(format!("{stem}-{variant}.{ext}"));
            if exists(&p) {
                return Some(ArtImage { path: p, has_name });
            }
        }
    }
    None
}

/// Find this distribution's own artwork; `exists` is injectable for tests.
pub fn find_distro_art(
    os: &OsRelease,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Option<DistroArt> {
    find_distro_art_in(os, &crate::paths::data_dirs(), exists)
}

fn find_distro_art_in(
    os: &OsRelease,
    data_dirs: &[PathBuf],
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Option<DistroArt> {
    let ids: Vec<&str> = std::iter::once(os.id.as_str())
        .chain(os.id_like.iter().map(String::as_str))
        .filter(|i| !i.is_empty() && !i.contains('/') && *i != "." && *i != "..")
        .collect();
    let roots: Vec<_> = std::iter::once(PathBuf::from(BRANDING_DIR))
        .chain(data_dirs.iter().map(|dir| dir.join("glaze/branding")))
        .collect();
    for id in &ids {
        for dir in &roots {
            let art = DistroArt {
                light: branding_dir_image(dir, id, "light", exists),
                dark: branding_dir_image(dir, id, "dark", exists),
            };
            if art.light.is_some() || art.dark.is_some() {
                return Some(art);
            }
        }
    }
    let first = |paths: &[(&str, bool)]| {
        paths
            .iter()
            .map(|(p, n)| ArtImage {
                path: PathBuf::from(p),
                has_name: *n,
            })
            .find(|a| exists(&a.path))
    };
    for (id, light, dark) in KNOWN_ART {
        if ids.contains(id) {
            let art = DistroArt {
                light: first(light),
                dark: first(dark),
            };
            if art.light.is_some() || art.dark.is_some() {
                return Some(art);
            }
        }
    }
    if !os.logo.is_empty() {
        if let Some(p) = logo_icon_candidates(&os.logo)
            .into_iter()
            .find(|p| exists(p))
        {
            return Some(DistroArt {
                light: Some(ArtImage {
                    path: p,
                    has_name: false,
                }),
                dark: None,
            });
        }
    }
    None
}

/// Resolved branding for this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brand {
    pub logo: Logo,
    /// Text shown next to or instead of the logo.
    pub name: String,
    /// Icon-theme name from os-release `LOGO`, preferred on the Start button
    /// when `logo = auto` and the machine is not Taoci.
    pub os_icon: Option<String>,
    /// The distribution's own small mark on disk (automatic logo, not Taoci).
    pub own_mark: Option<PathBuf>,
    pub is_taoci: bool,
}

impl Brand {
    /// Resolve from os-release data and the `[branding]` section, without
    /// looking for distribution artwork on disk.
    pub fn resolve(os: &OsRelease, cfg: &BrandingConfig) -> Brand {
        Brand::resolve_with(os, cfg, &|_| false)
    }

    /// As [`Brand::resolve`], checking files with `exists`.
    pub fn resolve_with(
        os: &OsRelease,
        cfg: &BrandingConfig,
        exists: &dyn Fn(&std::path::Path) -> bool,
    ) -> Brand {
        let is_taoci = os.is_taoci();
        let choice = cfg.logo.trim();
        let auto = choice.is_empty() || choice.eq_ignore_ascii_case("auto");
        let logo = if auto {
            if is_taoci {
                Logo::Taoci
            } else if let Some(art) = find_distro_art(os, exists) {
                Logo::Distro(art)
            } else {
                Logo::Glaze
            }
        } else if choice.eq_ignore_ascii_case("taoci") {
            Logo::Taoci
        } else if choice.eq_ignore_ascii_case("glaze") {
            Logo::Glaze
        } else {
            Logo::File(PathBuf::from(choice))
        };
        let cname = cfg.name.trim();
        let name = if !cname.is_empty() && !cname.eq_ignore_ascii_case("auto") {
            cname.to_string()
        } else if is_taoci {
            "Taoci GNU/Linux".to_string()
        } else if !os.display_name().is_empty() {
            os.display_name().to_string()
        } else {
            "Linux".to_string()
        };
        let os_icon = (auto && !is_taoci && !os.logo.is_empty()).then(|| os.logo.clone());
        let own_mark = (auto && !is_taoci)
            .then(|| os.mark_path_with(exists))
            .flatten();
        Brand {
            logo,
            name,
            os_icon,
            own_mark,
            is_taoci,
        }
    }

    /// Resolve from the live system.
    pub fn detect(cfg: &BrandingConfig) -> Brand {
        Brand::resolve_with(&OsRelease::load(), cfg, &|p| p.is_file())
    }

    /// Short name for headers: "Taoci GNU/Linux" -> "Taoci",
    /// "Debian GNU/Linux 13 (trixie)" -> "Debian".
    pub fn short_name(&self) -> String {
        let n = self.name.trim();
        let n = n.split(" GNU/Linux").next().unwrap_or(n);
        n.split_whitespace().next().unwrap_or(n).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAOCI: &str = "PRETTY_NAME=\"Taoci GNU/Linux 13 (trixie)\"\nNAME=\"Taoci GNU/Linux\"\nID=taoci\nID_LIKE=debian\nVERSION_ID=\"13\"\n";
    const VOID: &str = "NAME=\"Void\"\nID=\"void\"\nPRETTY_NAME=\"Void Linux\"\nLOGO=void-logo\n";
    const DEBIAN: &str = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nNAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"\nID=debian\n";
    const FEDORA: &str = "NAME='Fedora Linux'\nVERSION_ID=41\nID=fedora\nPRETTY_NAME=\"Fedora Linux 41 (Workstation Edition)\"\nLOGO=fedora-logo-icon\n# comment\n";
    const DERIVED: &str = "NAME=\"Spin\"\nID=spin\nID_LIKE=\"debian taoci\"\n";

    fn auto() -> BrandingConfig {
        BrandingConfig::default()
    }

    #[test]
    fn a_distro_mark_is_found_by_logo_then_id() {
        let os = OsRelease::parse("ID=kedi\nLOGO=kedi-cat\n");
        let cat = "/usr/share/icons/hicolor/48x48/apps/kedi-cat.png";
        let menu = "/usr/share/pixmaps/kedi-menu-icon.png";
        let find = |have: &[&str]| {
            os.mark_path_with(&|p| have.iter().any(|h| p == std::path::Path::new(h)))
        };
        assert_eq!(find(&[menu, cat]), Some(cat.into()));
        assert_eq!(find(&[menu]), Some(menu.into()));
        assert_eq!(find(&[]), None);
        assert_eq!(OsRelease::default().mark_path_with(&|_| true), None);
    }

    #[test]
    fn taoci_uses_taoci_brand() {
        let os = OsRelease::parse(TAOCI);
        assert!(os.is_taoci());
        assert_eq!(os.version_id, "13");
        let b = Brand::resolve(&os, &auto());
        assert_eq!(b.logo, Logo::Taoci);
        assert_eq!(b.name, "Taoci GNU/Linux");
        assert_eq!(b.short_name(), "Taoci");
        assert!(b.os_icon.is_none());
    }

    #[test]
    fn id_like_taoci_counts() {
        let os = OsRelease::parse(DERIVED);
        assert_eq!(os.id_like, ["debian", "taoci"]);
        assert_eq!(Brand::resolve(&os, &auto()).logo, Logo::Taoci);
    }

    #[test]
    fn void_is_neutral_with_logo_icon() {
        let os = OsRelease::parse(VOID);
        assert!(!os.is_taoci());
        let b = Brand::resolve(&os, &auto());
        assert_eq!(b.logo, Logo::Glaze);
        assert_eq!(b.name, "Void Linux");
        assert_eq!(b.os_icon.as_deref(), Some("void-logo"));
    }

    #[test]
    fn debian_is_neutral() {
        let b = Brand::resolve(&OsRelease::parse(DEBIAN), &auto());
        assert_eq!(b.logo, Logo::Glaze);
        assert_eq!(b.name, "Debian GNU/Linux 13 (trixie)");
        assert_eq!(b.short_name(), "Debian");
        assert!(b.os_icon.is_none());
    }

    #[test]
    fn fedora_single_quotes_and_comments() {
        let os = OsRelease::parse(FEDORA);
        assert_eq!(os.name, "Fedora Linux");
        assert_eq!(os.version_id, "41");
        let b = Brand::resolve(&os, &auto());
        assert_eq!(b.name, "Fedora Linux 41 (Workstation Edition)");
        assert_eq!(b.os_icon.as_deref(), Some("fedora-logo-icon"));
    }

    #[test]
    fn missing_file_is_neutral() {
        let os = OsRelease::parse("");
        assert_eq!(os, OsRelease::default());
        let b = Brand::resolve(&os, &auto());
        assert_eq!(b.logo, Logo::Glaze);
        assert_eq!(b.name, "Linux");
    }

    #[test]
    fn overrides_win() {
        let os = OsRelease::parse(DEBIAN);
        let cfg = BrandingConfig {
            logo: "taoci".into(),
            name: "My Box".into(),
        };
        let b = Brand::resolve(&os, &cfg);
        assert_eq!(b.logo, Logo::Taoci);
        assert_eq!(b.name, "My Box");
        assert!(b.os_icon.is_none());
        let cfg = BrandingConfig {
            logo: "/opt/x.svg".into(),
            name: "AUTO".into(),
        };
        let b = Brand::resolve(&OsRelease::parse(TAOCI), &cfg);
        assert_eq!(b.logo, Logo::File("/opt/x.svg".into()));
        assert_eq!(b.name, "Taoci GNU/Linux");
        let k = BrandingConfig {
            logo: "glaze".into(),
            name: "auto".into(),
        };
        assert_eq!(
            Brand::resolve(&OsRelease::parse(TAOCI), &k).logo,
            Logo::Glaze
        );
    }

    const KEDI: &str = "NAME=\"Kedi GNU/Linux\"\nVERSION_ID=\"1.0.0\"\nID=kedi\nID_LIKE=pisilinux\nPRETTY_NAME=\"Kedi GNU/Linux\"\n";

    fn art(b: &Brand) -> &DistroArt {
        match &b.logo {
            Logo::Distro(a) => a,
            other => panic!("expected distro art, got {other:?}"),
        }
    }

    #[test]
    fn kedi_prefers_the_glaze_branding_dir() {
        let os = OsRelease::parse(KEDI);
        let b = Brand::resolve_with(&os, &auto(), &|_| true);
        let a = art(&b);
        // Joined paths use `\` on Windows: compare as paths, not strings.
        let dir = std::path::Path::new("/usr/share/glaze/branding").join("kedi");
        assert_eq!(
            a.pick(false).map(|i| (i.path.clone(), i.has_name)),
            Some((dir.join("lockup-light.svg"), true))
        );
        assert_eq!(
            a.pick(true).map(|i| i.path.clone()),
            Some(dir.join("lockup-dark.svg"))
        );
        assert_eq!(b.name, "Kedi GNU/Linux");
    }

    #[test]
    fn kedi_falls_back_to_installed_packages_art() {
        let os = OsRelease::parse(KEDI);
        let pkgs = |p: &std::path::Path| {
            p.starts_with("/etc/calamares") || p.starts_with("/usr/share/pixmaps")
        };
        let b = Brand::resolve_with(&os, &auto(), &pkgs);
        let a = art(&b);
        assert_eq!(
            a.pick(false)
                .map(|i| (i.path.to_str().unwrap(), i.has_name)),
            Some(("/etc/calamares/branding/kedi/kedi-logo-black.png", true))
        );
        assert_eq!(
            a.pick(true).map(|i| (i.path.to_str().unwrap(), i.has_name)),
            Some(("/usr/share/pixmaps/kedi-menu-icon.png", false))
        );
    }

    #[test]
    fn kedi_finds_packaged_lockups_in_an_xdg_data_dir() {
        let os = OsRelease::parse(KEDI);
        let root = PathBuf::from("/opt/kedi/share");
        let art = find_distro_art_in(&os, std::slice::from_ref(&root), &|p| {
            p.starts_with(&root) && p.extension().is_some_and(|ext| ext == "png")
        })
        .unwrap();
        let dir = root.join("glaze/branding/kedi");
        assert_eq!(art.pick(false).unwrap().path, dir.join("lockup-light.png"));
        assert_eq!(art.pick(true).unwrap().path, dir.join("lockup-dark.png"));
    }

    #[test]
    fn kedi_without_artwork_falls_back_to_glaze() {
        let os = OsRelease::parse(KEDI);
        assert_eq!(
            Brand::resolve_with(&os, &auto(), &|_| false).logo,
            Logo::Glaze
        );
    }

    #[test]
    fn os_release_logo_icon_is_found_in_hicolor() {
        let os = OsRelease::parse(FEDORA);
        let hit = |p: &std::path::Path| {
            p == std::path::Path::new("/usr/share/icons/hicolor/scalable/apps/fedora-logo-icon.svg")
        };
        let b = Brand::resolve_with(&os, &auto(), &hit);
        let i = art(&b).pick(false).unwrap();
        assert!(!i.has_name);
    }

    #[test]
    fn hostile_id_is_not_used_as_a_path() {
        let os = OsRelease::parse("ID=../../etc\n");
        assert_eq!(
            Brand::resolve_with(&os, &auto(), &|_| true).logo,
            Logo::Glaze
        );
    }

    #[test]
    fn explicit_glaze_choice_ignores_distro_art() {
        let os = OsRelease::parse(KEDI);
        let cfg = BrandingConfig {
            logo: "glaze".into(),
            name: "auto".into(),
        };
        assert_eq!(Brand::resolve_with(&os, &cfg, &|_| true).logo, Logo::Glaze);
    }

    #[test]
    fn escapes_in_double_quotes() {
        let os = OsRelease::parse("NAME=\"A \\\"B\\\" C\"\n");
        assert_eq!(os.name, "A \"B\" C");
    }
}
