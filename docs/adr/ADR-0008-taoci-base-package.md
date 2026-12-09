# ADR-0008 — Taoci base package

## Decision

Taoci GNU/Linux 26.11 is a Debian 13 derivative. The image keeps Debian's kernel,
APT packages and security sources. Taoci owns its release identity and Glaze
desktop defaults through the architecture-independent `taoci-base` package.
The live-image builder installs the same package for arm64 and amd64. The
installer copies it as part of the image's installed package set.

The package supplies `ID=taoci`, `VERSION_ID=26.11` and `ID_LIKE=debian` in
`/usr/lib/os-release`, which Debian's `/etc/os-release` symlink points at.
Taoci sets its own release number. `dpkg-divert` keeps Debian's file as
`/usr/lib/os-release.debian` and restores it when `taoci-base` is removed.
Up to 26.11-7 the package diverted `/etc/os-release` itself; that clashed with
live-build's own diversion of the same path, so 26.11-8 moved to `/usr/lib`.
live-build still restores a saved Debian copy of `/etc/os-release` at the end
of the build, so the tmpfiles rule `taoci-os-release.conf` (26.11-9) relinks it
at every boot. APT's Debian suite remains `trixie`.

### Boot time (26.11-9)

Measured on the arm64 live ISO in QEMU (HVF, 4 GB): 9.3 s to the desktop
(2.4 s kernel, 6.9 s userspace), 767 MiB used. The image hook
`0900-taoci-boot-stamps` builds the linker cache and stamps `/etc/.updated` and
`/var/.updated`, so `ldconfig.service` (3.3 s) and the other
`ConditionNeedsUpdate=` units no longer run at boot. `blueman-mechanism` (1.2 s)
is disabled by preset; D-Bus starts it on first use.

Glaze publishes the display to systemd and D-Bus before requesting the desktop
portal. Taoci skips early systemd portal requests until a graphical display has
been exported. Both Glaze sessions use the GTK settings and file chooser
portals. The Sway profile also supplies screen capture through the wlroots
portal.

## Scope

The package ships on the image and can be installed on the Debian 13
development VM. APT continues to use Debian's signed upstream repositories
for base and security updates. Taoci packages are also published in the signed
APT repository `https://repo.taocilinux.org/apt` (source: `taocilinux/taoci-apt`, suite `trixie`, component `main`).
From 26.11-7, `taoci-base` ships that source (`/etc/apt/sources.list.d/taoci.sources`) and the archive key
(`/usr/share/keyrings/taoci-archive-keyring.gpg`), so installed systems receive `taoci-base` updates through APT.

## Base defaults (26.11-2)

`taoci-base` also carries the system defaults that make Taoci more than relabelled Debian. Each is a plain
config file, so removing the package or overriding the file in `/etc` restores Debian's behaviour.

- Compressed swap in RAM: `zram-generator.conf.d/50-taoci.conf` (half of memory, at most 8 GiB, zstd) and
  zram-tuned sysctls in `sysctl.d/60-taoci-zram.conf`. Requires `systemd-zram-generator`.
- Automatic Debian security updates: `apt.conf.d/20taoci-auto-upgrades` enables `unattended-upgrades`,
  which by default installs from the security origin only.
- Flathub as a system Flatpak remote: `/etc/flatpak/remotes.d/flathub.flatpakrepo` (the official file),
  added offline at first use with no network needed during the image build.
- Desktop responsiveness: `earlyoom` kills the biggest process before the system thrashes; the journal is capped at
  300 MB / 1 month (`journald.conf.d/50-taoci.conf`); stuck services get 15 s at shutdown and logout instead of 90 s
  (`system.conf.d` and `user.conf.d`).
- Plain-text logs: `rsyslog` receives everything journald forwards (Debian's default `ForwardToSyslog=yes`) and
  writes `/var/log/syslog`, `auth.log`, `kern.log` and others, rotated weekly for 4 weeks. `taoci logs [n]` shows them.
- Wi-Fi privacy: NetworkManager uses a stable random MAC per network (`NetworkManager/conf.d/50-taoci-privacy.conf`).
  Scan-time randomisation stays off as in Debian, because some drivers break with it.
- Daily Flatpak app updates: `taoci-flatpak-update.timer` (15 min after boot, then daily, randomised, idle I/O),
  enabled on first install only so an admin's `systemctl disable` survives upgrades.
- Faster boot: `NetworkManager-wait-online` is disabled (systemd preset and first-install postinst) so boot does
  not wait for the network; missed `apt-daily` and `apt-daily-upgrade` runs wait 20 minutes after boot instead of
  firing at login. `fstrim.timer` is enabled for weekly SSD trim.
- Smaller system: `dpkg.cfg.d/50-taoci-nodoc` stops man pages, info pages and package docs from being installed
  (copyright files stay). The image hook `0210-taoci-nodoc` removes the docs installed before `taoci-base`.
  Translations are kept.
- Firmware updates (`fwupd`, `taoci firmware`), package hints for unknown commands (`command-not-found`) and fast `locate` (`plocate`).
- `taoci` command: `taoci info` (fastfetch with the Taoci logo), `taoci version`, `taoci update` (APT and Flatpak),
  `taoci swap`, `taoci logs`, `taoci firmware`, `taoci clean` (unused packages, caches, old logs) and `taoci doctor` (disk, failed services, earlyoom,
  zram, pending updates, Flathub; exits non-zero when something needs attention). Bash completion included.

The image also installs CUPS with `cups-browsed` for driverless (IPP Everywhere) printing. The added packages are `Recommends`, so a minimal install can leave them out. The image lists them explicitly.
Verified in a Debian 13 arm64 container: install, `taoci` subcommands, the Flathub remote, the APT periodic
settings, zram unit generation, the merged journald and stop-timeout config, `taoci doctor` and clean removal. Not yet verified: zram active at boot, and an unattended
upgrade run, on a booted image.
