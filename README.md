# upcheck

One command that checks every app on this machine for updates.

    upcheck gui              # window with one-click update buttons
    upcheck                  # what needs updating
    upcheck --all            # plus every up-to-date app with its version
    upcheck --distrobox      # also check inside stopped Distrobox containers (starts them)
    upcheck --json           # machine-readable
    upcheck get <name>       # download + install the latest release (apps with github + asset)
    upcheck mark <name> <v>  # record a version upcheck can't read
    upcheck config           # path of sources.toml

Checked automatically: Flatpak apps and runtimes (user + system), the
rpm-ostree system image (including an update already staged for the next
restart), Homebrew, and AppImages in the usual folders or with a menu entry
(electron-updater info, version from the .desktop file, app.asar or file name).

Also checked, when present: packages in running Distrobox containers, Podman
container images, firmware (fwupd), Rust, global npm programs, Proton builds
kept by ProtonPlus, and the apps in `catalog.toml` (Claude Code, Claude
Desktop, Codex, OpenCode, OpenRGB, Android platform tools). An entry in
sources.toml with the same name or path replaces the catalog's. Any other
program in the home folder with a menu entry, or in `~/.local/bin`, is listed
as having no update source, so nothing goes unnoticed. Scripts are left out.

Two things get no one-click button: Secure Boot's blocked list (it can stop a
custom boot loader from starting), and recreating a container after its new
image is downloaded.

The window opens on "Updates", which sorts them by next step: Ready, Updating,
Restart, Done today. "Held back" lists what "Update all" leaves alone, and
why. "All apps" and the categories show a table you can search, sort, filter
and use from the keyboard; the keys are listed under it. Click an app for its
details, where you can move it to another category or skip a version until the
next one. A skipped version still shows in the terminal. "Restart" asks
first. These choices are kept in `~/.local/state/upcheck/window.json`.

The window shows each app's own icon: read out of the AppImage without
running it (cached in `~/.cache/upcheck/icons`), Flatpak's exported icon,
or the icon named by the app's .desktop file in your icon theme. Set `icon`
on an `[[app]]` entry (an icon name or a PNG or SVG file) if none of those
finds it. Apps with no icon get their first letter.

"Manage apps" in the window lists every app upcheck knows about. Untick one
to add it to `ignore` in sources.toml; tick it to check it again. "Add app"
appends an `[[app]]` entry (AppImage, Flatpak or RPM, updated from GitHub
releases or a JSON file), checked by the same rules as a hand-written one.
"Edit raw…" opens sources.toml in your editor and checks again when you
save. Changes keep the file's comments and layout.

In the window, updates run in place. "Update all" runs every one it can,
side by side unless they share a package manager. System updates (`rpm-ostree`) need no password on
Bazzite; other `sudo` fixes run together after a single password prompt.
Only `ujust` recipes open a terminal, since they can ask questions.

GitHub versions come from the public `releases/latest` page, so checks don't
use up GitHub's 60-calls-an-hour API limit. `get` uses the API (for file
checksums) and falls back to the release page when the API refuses.

`get` only downloads when the check would not call the app up to date, so it
also repairs a damaged AppImage. It checks the download (SHA-256 when GitHub
lists one; an AppImage must have a runnable AppImage header, and every file
inside it must read back whole), swaps the file in
atomically, keeps the old one as `.old` (restored if anything fails), and
records the version tied to that exact file. `mark` does the same for apps
whose version upcheck can't read. If the file changes later, the record is
ignored.

Exit status: 0 when every app was fully checked, 2 when some weren't (a check
failed, or an app has an unknown version or no update source), 1 on usage or
config errors.

Niche apps live in `~/.config/upcheck/sources.toml` (default: `sources.toml`
in this repo). Sources: GitHub releases, any JSON manifest, or an RPM repo.

Build: `cargo build --release && install -m755 target/release/upcheck ~/.local/bin/`
The window uses GPUI, so building needs a C toolchain and the Wayland, X11,
xkbcommon, Vulkan and fontconfig headers. On Fedora (in a toolbox or
distrobox, not on an atomic host): `dnf install gcc gcc-c++ clang cmake make
pkgconf-pkg-config libxkbcommon-devel libxkbcommon-x11-devel wayland-devel
vulkan-loader-devel fontconfig-devel freetype-devel libxcb-devel libX11-devel
libXi-devel openssl-devel alsa-lib-devel zstd perl`. The window needs a Vulkan
driver at run time.
Needs `curl`, `7z`, `timeout` and `sha256sum` (coreutils), and
`gzip`/`zstd`/`xz` for RPM repos, at run time.
