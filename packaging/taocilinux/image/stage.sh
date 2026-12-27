#!/usr/bin/env bash
# Stage the NON-apt parts of Taoci GNU/Linux (built Glaze session, Taoci apps, Plymouth theme) into
# config/includes.chroot, so `lb build` bakes in exactly what runs on the dev VM.
# Run ON THE VM, after `scripts/vm/sync-build.sh --install` (Glaze in ~/.local) and `taoci-apps/build-all.sh` (apps in /usr/local).
# Everything staged here is gitignored (binary build output). Safe to re-run.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INC="$HERE/config/includes.chroot"
LOCAL_SRC="${TAOCI_LOCAL:-/usr/local}"          # Taoci apps (build-all.sh installs here)
GLAZE_SRC="${GLAZE_PREFIX:-$HOME/.local}"       # deployed Glaze binaries (sync-build.sh --install)
GLAZE_REPO="${GLAZE_REPO:-$HOME/glaze}"         # synced repo checkout (themes, assets, sway.conf)
mkdir -p "$INC/usr/local" "$INC/usr/share/plymouth/themes" "$INC/etc/skel/.config/glaze"

echo "== Taoci base defaults"
mkdir -p "$INC/usr/share/taoci"
dpkg-deb --root-owner-group --build "$HERE/../deb/taoci-base" "$INC/usr/share/taoci/taoci-base.deb"

echo "== Taoci apps: all of $LOCAL_SRC (build-all.sh installs only Taoci apps there; ~26 MB)"
rsync -a --exclude 'bin/fede-*' --exclude 'include' --exclude '*.la' --exclude 'share/man' "$LOCAL_SRC/" "$INC/usr/local/"

echo "== Glaze session: binaries from $GLAZE_SRC/bin, data from the repo checkout $GLAZE_REPO"
mkdir -p "$INC/usr/local/bin" "$INC/usr/local/share/wayland-sessions" "$INC/usr/local/share/xsessions" "$INC/usr/local/share/applications" "$INC/usr/local/share/glaze"
for b in glaze glaze-service glaze-session glaze-compositor glaze-lock-ui glaze-x11 glaze-shell glaze-settings glaze-files taoci-care; do
  found=""
  for d in "$GLAZE_SRC/bin" "$GLAZE_REPO/target/release" "$GLAZE_REPO/apps/$b/target/release"; do
    [ -x "$d/$b" ] && { found="$d/$b"; break; }
  done
  [ -n "$found" ] || { echo "binary $b not found (looked in $GLAZE_SRC/bin and the release target dirs of $GLAZE_REPO)" >&2; exit 1; }
  install -m 0755 "$found" "$INC/usr/local/bin/$b"
done
[ -x "$GLAZE_REPO/target/release/glaze-toplevel-ctl" ] && install -m 0755 "$GLAZE_REPO/target/release/glaze-toplevel-ctl" "$INC/usr/local/bin/" || true
cp -a "$GLAZE_REPO/themes" "$INC/usr/local/share/glaze/themes"
cp -a "$GLAZE_REPO/assets" "$INC/usr/local/share/glaze/assets"
# The lock screen's picture and avatar.
install -Dm 0644 -t "$INC/usr/local/share/glaze/login" "$GLAZE_REPO/data/login/background.png" "$GLAZE_REPO/data/login/avatar.svg"
cat > "$INC/usr/local/share/wayland-sessions/glaze.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Glaze
Comment=Glaze Desktop
Exec=/usr/local/bin/glaze-session run
TryExec=/usr/local/bin/glaze-session
DesktopNames=Glaze
EOF
cat > "$INC/usr/local/share/xsessions/glaze-x11.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Glaze (X11)
Comment=Glaze Desktop on Xorg
Exec=/usr/local/bin/glaze-session run --x11
TryExec=/usr/local/bin/glaze-x11
DesktopNames=Glaze
EOF
install -Dm0644 "$GLAZE_REPO/apps/glaze-files/org.glaze.Files.desktop" "$INC/usr/local/share/applications/org.glaze.Files.desktop"
cat > "$INC/usr/local/share/applications/glaze-settings.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Glaze Settings
Comment=Configure Glaze Desktop
Exec=/usr/local/bin/glaze-settings
TryExec=/usr/local/bin/glaze-settings
Icon=glaze-settings
Terminal=false
Categories=Settings;DesktopSettings;
Keywords=glaze;settings;appearance;panel;
EOF
install -Dm0644 "$GLAZE_REPO/assets/icons/glaze-settings.svg" "$INC/usr/local/share/icons/hicolor/scalable/apps/glaze-settings.svg"
install -m 0644 "$GLAZE_REPO/packaging/sway/sway.conf" "$INC/etc/skel/.config/glaze/sway.conf"
# fastfetch/mime/theme env etc. already live in config/includes.chroot (tracked)

echo "== Plymouth theme"
cp -a "$HERE/../plymouth/taoci" "$INC/usr/share/plymouth/themes/"

echo "== staged size"; du -sh "$INC/usr/local" "$INC/usr/share/plymouth" "$INC/etc/skel"
