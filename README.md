# Housekeeper

<img src="assets/housekeeper.png" width="128" alt="A small cleaning robot">

One app that updates and uninstalls the apps on this machine.

    housekeeper gui              # window with one-click update buttons
    housekeeper                  # what needs updating
    housekeeper --all            # plus every up-to-date app with its version
    housekeeper --distrobox      # also check inside stopped Distrobox containers (starts them)
    housekeeper --json           # machine-readable
    housekeeper get <name>       # download + install the latest release (apps with github + asset)
    housekeeper uninstall <name> # uninstall a Flatpak, AppImage or layered RPM (asks first)
    housekeeper mark <name> <v>  # record a version Housekeeper can't read
    housekeeper config           # path of sources.toml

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
Podman containers count only when they start by themselves (a restart policy of
`always` or `unless-stopped`, or a systemd unit); others are tests or parts of a
project.

Two things get no one-click button: Secure Boot's blocked list (it can stop a
custom boot loader from starting), and recreating a container after its new
image is downloaded.

The window opens on "Updates". Ctrl + and Ctrl - zoom, and Ctrl 0 goes back to
the usual size. Movement follows the desktop's reduced-motion setting. Each app updates in place. Beside them are apps
that need a restart, then "Held back": newer versions that "Update all" leaves
alone, and why. Only what Housekeeper can install is counted as an update. Apps it
can't check are counted at the bottom and listed under "Not checked" in "All apps". That page
and the categories show a table you can search, sort and filter. Every page
lists its keys at the bottom: A runs "Update all", U updates one app. Click an
app for its details: the command it runs, what's new where the source has a
page for it, its category, and a button to skip a version until the
next one. While Housekeeper downloads an update, its details show the progress
and a "Stop" button; once it installs, or when another tool does the work,
it runs to its end. A skipped version still shows in the terminal. "Restart" asks
first. These choices are kept in `~/.local/state/housekeeper/window.json`.

"Uninstall…" in an app's details lists what goes and asks first. It covers
Flatpaks, AppImages and RPMs layered on the system image. An AppImage goes to
the trash with its menu entries, their icon and the `.old` copy, so it can be
put back; its settings stay where they are. For a Flatpak you can tick a box to
move its settings and saved data to the trash too. A layered RPM is gone after a
restart. The system image, runtimes, firmware, containers, Homebrew packages and
apps with their own installer have no such button. `housekeeper uninstall <name>`
does the same in a terminal.

"Activity" lists what Housekeeper updated or uninstalled in the last 30 days, from
which version to which, and what a failed one printed. It is kept in
`~/.local/state/housekeeper/activity.json`.

The window shows each app's own icon: read out of the AppImage without
running it (cached in `~/.cache/housekeeper/icons`), Flatpak's exported icon,
or the icon named by the app's .desktop file in your icon theme. Set `icon`
on an `[[app]]` entry (an icon name or a PNG or SVG file) if none of those
finds it. Apps with no icon get their first letter.

"Manage apps" in the window lists every app Housekeeper knows about. Untick one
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
whose version Housekeeper can't read. If the file changes later, the record is
ignored.

Exit status: 0 when every app was fully checked, 2 when some weren't (a check
failed, or an app has an unknown version or no update source), 1 on usage or
config errors.

Housekeeper was called upcheck. On its first start it copies the settings and
history from the old `upcheck` folders, and leaves those as they are.

Niche apps live in `~/.config/housekeeper/sources.toml` (default: `sources.toml`
in this repo). Sources: GitHub releases, any JSON manifest, or an RPM repo.

Build: `cargo build --release && install -m755 target/release/housekeeper ~/.local/bin/`
For the app menu, copy `assets/housekeeper.png` to
`~/.local/share/icons/hicolor/512x512/apps/` and `assets/housekeeper.desktop` to
`~/.local/share/applications/`.
The window uses GPUI, so building needs a C toolchain and the Wayland, X11,
xkbcommon, Vulkan and fontconfig headers. On Fedora (in a toolbox or
distrobox, not on an atomic host): `dnf install gcc gcc-c++ clang cmake make
pkgconf-pkg-config libxkbcommon-devel libxkbcommon-x11-devel wayland-devel
vulkan-loader-devel fontconfig-devel freetype-devel libxcb-devel libX11-devel
libXi-devel openssl-devel alsa-lib-devel zstd perl`. The window needs a Vulkan
driver at run time.
Needs `curl`, `7z`, `timeout` and `sha256sum` (coreutils), and
`gzip`/`zstd`/`xz` for RPM repos, at run time.
