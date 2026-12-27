#!/usr/bin/python
# -*- coding: utf-8 -*-
#
# Licensed under the GNU General Public License, version 2.
# See the file https://www.gnu.org/licenses/old-licenses/gpl-2.0.txt

import glob
import os

from pisi.actionsapi import get
from pisi.actionsapi import pisitools
from pisi.actionsapi import shelltools

CORE_BINS = ("glaze-session", "glaze-service", "glaze-compositor", "glaze-lock-ui", "glaze")
APPS = ("glaze-files", "glaze-shell", "glaze-settings")

# Top directory of the GitHub tag tarball (GlazeDE-<tag without the v>).
WorkDir = "GlazeDE-%s" % get.srcVERSION()


def build():
    # Portable workspace: session, service, compositor and the glaze CLI.
    shelltools.system("cargo build --release --locked --workspace --features glaze-service/dbus")
    # The GTK4 apps are separate workspaces (system GTK4 + gtk4-layer-shell).
    for app in APPS:
        shelltools.cd("apps/%s" % app)
        shelltools.system("cargo build --release --locked")
        shelltools.cd("../..")
    shelltools.system("dconf compile target/glaze-dconf-defaults packaging/kedilinux/glazede/files/dconf/defaults")


def install():
    for b in CORE_BINS:
        pisitools.dobin("target/release/%s" % b)
    for app in APPS:
        pisitools.dobin("apps/%s/target/release/%s" % (app, app))
    # Shell helpers (colour scheme, AMOLED, window snapping); the shell calls them by name.
    for helper in ("glaze-colour-scheme", "glaze-amoled", "glaze-lock", "glaze-snap"):
        pisitools.dobin("packaging/taocilinux/bin/%s" % helper)
    pisitools.insinto("/etc/pam.d", "packaging/pam/glaze-lock")
    # Session launcher: starts a session D-Bus when the system has none (OpenRC).
    pisitools.dobin("packaging/kedilinux/glazede/files/glaze-start")
    pisitools.insinto("/usr/share/glaze/dconf", "packaging/kedilinux/glazede/files/dconf/profile")
    pisitools.insinto("/usr/share/glaze/dconf", "target/glaze-dconf-defaults", "defaults.db")

    pisitools.insinto("/usr/share/applications", "apps/glaze-files/org.glaze.Files.desktop")

    # Session entry: added to wayland-sessions, never replaces the default session.
    pisitools.insinto("/usr/share/wayland-sessions", "packaging/kedilinux/glazede/files/glaze-session.desktop", "glaze.desktop")
    pisitools.insinto("/usr/share/applications", "packaging/kedilinux/glazede/files/glaze-settings.desktop", "org.glaze.Settings.desktop")

    pisitools.insinto("/usr/share/icons/hicolor/scalable/apps", "assets/icons/glaze-settings.svg")

    # Login themes for supported display managers. Nothing is active until
    # the user picks it in Settings > Login screen (glaze-login-theme via pkexec).
    pisitools.insinto("/usr/share/themes", "data/login/GlazeDE")
    for f in ("greeter.conf", "background.png", "preview.png", "avatar.svg"):
        pisitools.insinto("/usr/share/glaze/login", "data/login/%s" % f)
    pisitools.insinto("/usr/libexec/glaze", "data/login/glaze-login-theme")
    shelltools.chmod("%s/usr/libexec/glaze/glaze-login-theme" % get.installDIR(), 0o755)
    pisitools.insinto("/usr/share/polkit-1/actions", "data/login/io.github.taocilinux.glaze.login-theme.policy")
    pisitools.insinto("/usr/share/glaze", "themes")
    # Icons and textures stay under assets/; wallpapers go where Glaze looks
    # for them (glaze_common::wallpaper::search_dirs): /usr/share/glaze/wallpapers.
    pisitools.insinto("/usr/share/glaze/assets", "assets/icons")
    pisitools.insinto("/usr/share/glaze/assets", "assets/textures")
    pisitools.insinto("/usr/share/glaze", "assets/wallpapers")
    # Design-time files, not wallpapers.
    pisitools.removeDir("/usr/share/glaze/wallpapers/tools")
    pisitools.remove("/usr/share/glaze/wallpapers/contact-sheet*.png")
    # Kedi logo lockups (binary archives land next to WorkDir): Glaze looks in
    # /usr/share/glaze/branding/<os-release ID>/ for lockup-light/-dark.
    pisitools.insinto("/usr/share/glaze/branding/kedi", "../kedi-logo-black.png", "lockup-light.png")
    pisitools.insinto("/usr/share/glaze/branding/kedi", "../kedi-logo-white.png", "lockup-dark.png")
    pisitools.insinto("/usr/share/doc/glazede", "../LICENSE", "Kedi-LICENSE")
    # Page icons in Settings.
    pisitools.insinto("/usr/share/doc/glazede", "apps/glaze-settings/resources/icons/material/LICENSE", "Material-Icons-LICENSE")

    for page in glob.glob("docs/man/*.1"):
        pisitools.doman(page)
    for c in glob.glob("packaging/completions/*.bash"):
        pisitools.insinto("/usr/share/bash-completion/completions", c, os.path.basename(c)[:-5])
    for c in glob.glob("packaging/completions/*.zsh"):
        pisitools.insinto("/usr/share/zsh/site-functions", c, "_" + os.path.basename(c)[:-4])

    pisitools.dodoc("LICENSE-MIT", "vendor/smithay/LICENSE.txt", "README.md", "packaging/kedilinux/README.md")
