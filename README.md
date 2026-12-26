# Housekeeper

<img src="assets/housekeeper.png" width="128" alt="A small cleaning robot">

Housekeeper is a fast, native app written in Rust that updates and uninstalls the apps on a Linux machine. It is a terminal command and a window, built for Bazzite (Fedora atomic).

![The Updates page, dark theme: five updates ready to install with old and new version numbers, one firmware update held back as a boot risk, and an "Update all 5" button](docs/screenshots/updates.png)

The screenshots show sample data.

## Why it is fast

Measured on 26 December 2026 on a Ryzen 5 5600, with 52 entries (Flatpaks, AppImages, RPMs, containers, firmware and the system image). Times are how long `housekeeper --json` took from start to finish.

| Measure | Result |
| --- | --- |
| Usual check (five runs) | 1.5 to 1.9 seconds |
| Check with no saved lookups, or empty cache (three runs) | 3.3 to 4.1 seconds |
| Program size | One file of 41 MB |
| Animations on a 60 Hz screen | About 60 frames a second |

Checks ask servers for new versions, so your network speed changes these times.

| What it does | What that means for you |
| --- | --- |
| Runs checks in parallel | One slow source doesn't hold up the start of the others |
| Shows results as each part finishes | The window fills in before the whole check is done |
| Draws the last list at once | After the first run, the window opens with the previous results while a fresh check runs |
| Saves what it has looked up | Unchanged AppImages aren't read again, and unchanged version files aren't downloaded again where the server supports it |
| Runs updates side by side | Updates take turns only when they share a package manager or need your password |
| Draws on the graphics card with GPUI | A native window, with no web page or Electron inside |
| Optimises the release build | Link-time optimisation and a single code generation unit, so the compiler can tune the whole program together |

![Updates running: the system image, Firefox and LocalSend update at the same time, while OBS Studio and VLC are queued with Cancel buttons](docs/screenshots/updating.png)

## Contents

- [Why it is fast](#why-it-is-fast)
- [What it does](#what-it-does)
- [Install](#install)
- [Using the window](#using-the-window)
- [Terminal commands](#terminal-commands)
- [What it can update](#what-it-can-update)
- [What it can uninstall](#what-it-can-uninstall)
- [Add an app](#add-an-app)
- [Where files are kept](#where-files-are-kept)
- [Limits and exit status](#limits-and-exit-status)
- [Moving from upcheck](#moving-from-upcheck)
- [License](#license)

## What it does

- **Checks** your apps, system image, firmware and developer tools in one go.
- **Updates** them from a window, or tells you the command or page to use.
- **Uninstalls** Flatpaks, AppImages and RPMs you added to the system.
- **Flags** what it can't check, such as a failed check or a program with no update source.

## Install

### 1. Get the build tools

The window uses GPUI, so building needs Rust, a C toolchain and some headers. On an atomic system, build inside a Toolbox or Distrobox container, not on the host. On Fedora:

```sh
sudo dnf install gcc gcc-c++ clang cmake make pkgconf-pkg-config \
  libxkbcommon-devel libxkbcommon-x11-devel wayland-devel vulkan-loader-devel \
  fontconfig-devel freetype-devel libxcb-devel libX11-devel libXi-devel \
  openssl-devel alsa-lib-devel zstd perl
```

### 2. Build and install

From the repository folder:

```sh
cargo build --release
install -Dm755 target/release/housekeeper ~/.local/bin/housekeeper
```

### 3. Add it to the app menu

```sh
install -Dm644 assets/housekeeper.png ~/.local/share/icons/hicolor/512x512/apps/housekeeper.png
install -Dm644 assets/housekeeper.desktop ~/.local/share/applications/housekeeper.desktop
```

### What it needs to run

Some tools are only needed for some jobs.

| Tool | Needed for |
| --- | --- |
| A Vulkan driver | The window |
| `7z` | Looking inside AppImages and checking downloads |
| `gio` | Moving uninstalled files to the trash |
| `pkexec` | Updates that need your password |
| `zstd`, `xz`, `bzip2` | RPM repositories compressed that way |
| `ar`, `tar` | Updates that come as a `.deb` |
| `curl`, `unzip` | Updating Android platform tools (OpenCode updates use `curl` too) |
| `kdialog` or `zenity` | The "Browse..." button when adding an app |

## Using the window

Start it from the app menu, or run `housekeeper gui`. It fits narrow windows too.

<img src="docs/screenshots/narrow.png" width="320" alt="The Updates page in a narrow window: the sidebar becomes a row of tabs, and the updates and held back lists stack in one column">

### Pages

| Page | What you see |
| --- | --- |
| **Updates** (opens first) | What is ready to install, what needs a restart, what is held back, failed checks and what was done today |
| **All apps** and categories | A table you can search, sort and filter |
| **Activity** | What was updated or uninstalled in the last 30 days, and the output of failures |
| **Manage apps** | Which apps are checked, and a way to add one |

### Updating

- **Update all** runs every ready update on the page. They run side by side. Those that share a package manager or need your password take turns.
- **One password prompt** covers the updates that need `sudo`. System updates through `rpm-ostree` need no password on Bazzite.
- **A terminal opens** for `ujust` recipes and firmware updates, because they can ask questions.
- **Held back** means a newer version is out but "Update all" leaves it alone. The row says why.
- **The update count** includes only what Housekeeper can install itself.
- **Restart computer** asks first.

### App details

Click an app to see:

- the command it runs
- what's new, where the source has a page for it
- its category, which you can change
- **Skip this version**, which hides it until the next one (the terminal still shows it)
- **Stop**, while Housekeeper is downloading an update. Once installing starts, it runs to the end.
- **Uninstall...**, where that is possible

![The All apps page, light theme: a table of updates, held back and up to date apps, with Firefox selected and its details on the right, including the command, What's new, Skip this version and Uninstall](docs/screenshots/all-apps-light.png)

### Manage apps

- Untick an app to stop checking it. Tick it to check it again.
- **Add app** tracks an AppImage, Flatpak or RPM that updates from GitHub releases or a JSON file.
- **Edit raw...** opens `sources.toml` in your editor and checks again when you save.
- A switch includes stopped Distrobox containers in the check. This starts them.

Changes made here keep the comments and layout of `sources.toml`.

### Keyboard shortcuts

Single-letter keys do nothing while you type in a text field.

| Key | Action |
| --- | --- |
| `Up` `Down` | Move between apps, or scroll |
| `Enter` | Open or close details |
| `Space` | Select an app (tables only) |
| `U` | Update the highlighted app, or the selected ones |
| `A` | Update all |
| `/` | Search |
| `Esc` | Go back one step |
| `F5` or `Ctrl+R` | Check again |
| `Page Up` `Page Down` | Scroll a page |
| `Home` `End` | Jump to the top or bottom |
| `Ctrl` `+` | Zoom in |
| `Ctrl` `-` | Zoom out |
| `Ctrl` `0` | Normal size |
| `Ctrl+Q` | Quit |

Zoom goes from 75% to 250%, limited by the window's width. The window also follows the desktop's light or dark setting and its reduced-motion setting.

App icons come from the app itself or your icon theme. An app with no icon shows its first letter.

## Terminal commands

| Command | What it does |
| --- | --- |
| `housekeeper` | Show what needs updating |
| `housekeeper gui` | Open the window |
| `housekeeper --all` | Also list up-to-date apps with their versions |
| `housekeeper --distrobox` | Also check stopped Distrobox containers (starts them) |
| `housekeeper --json` | Print the results as JSON |
| `housekeeper get <name>` | Download and install the latest release of a tracked app |
| `housekeeper get <file.AppImage>` | Replace an AppImage with its newest GitHub release |
| `housekeeper uninstall <name or file>` | Uninstall an app; asks first |
| `housekeeper mark <name> <version>` | Record a version Housekeeper can't read |
| `housekeeper config` | Show where `sources.toml` is |
| `housekeeper --version` | Show the version |
| `housekeeper --help` | Show help |

Put quotes around names with spaces: `housekeeper mark 'My App' 1.2.3`.

For `uninstall`, `--yes` skips the question and `--data` also trashes a Flatpak's settings.

### How `get` stays safe

- **It does nothing if the app is up to date.** A damaged AppImage does not count as up to date, so `get` can repair it.
- **It checks the download.** It compares SHA-256 when the release lists one. An AppImage must also match your processor and read back whole.
- **It keeps the old AppImage** next to the new one, with `.old` on the end.

`get` works for apps with a `github` or `gitea` source and an `asset`, and for `.deb` apps from an apt repository. It installs AppImages, Flatpaks and those `.deb` files. Other files are only downloaded, for you to install.

`mark` records a version for a tracked app. For an AppImage, the record is ignored once the file changes. A version the app states itself wins over your record.

## What it can update

### Found automatically

| Source | What is checked |
| --- | --- |
| Flatpak | Apps and runtimes, user and system |
| System image | `rpm-ostree`, including an update already waiting for a restart |
| Homebrew | Formulae and casks |
| AppImages | Those in the usual folders or with a menu entry |
| Distrobox | Packages in running containers (`dnf`, `apt`, `pacman`) |
| Podman | Images of containers that start by themselves |
| Firmware | Through `fwupd` |
| Rust | Through `rustup` |
| npm | Global programs |
| Proton | ProtonPlus builds set to "latest" |

- **Usual AppImage folders:** `~/Applications`, `~/AppImages`, `~/Downloads`, `~/Desktop`, `~/bin` and `~/.local/bin`.
- **AppImage updates:** Housekeeper needs a GitHub repository named inside the file (as Electron apps have). Without one, add the app yourself.
- **Containers that "start by themselves"** have a restart policy of `always` or `unless-stopped`, or a systemd unit.

### Known apps

These are checked when installed where [`catalog.toml`](catalog.toml) expects them: Claude Code, Claude Desktop, Codex, OpenCode, OpenRGB and Android platform tools.

### Everything else

Other programs in your home folder, with a menu entry or in `~/.local/bin`, are listed as having no update source. Scripts are left out.

## What it can uninstall

Use **Uninstall...** in the window, or `housekeeper uninstall`. Both ask first.

![A question asking to uninstall OBS Studio, with an unticked box to move its settings and saved data to the trash too, and Cancel and Uninstall buttons](docs/screenshots/uninstall.png)

| Type | What happens |
| --- | --- |
| Flatpak | Flatpak removes it. Its settings stay unless you also move them to the trash. |
| AppImage | The file, its menu and startup entries, their icons, its program links and the `.old` copy go to the trash. Settings stay. |
| Layered RPM | Only for apps listed in `sources.toml` with `installed_rpm`. It is gone after a restart. |

Housekeeper **can't** uninstall:

- the system image, or RPMs that came with it
- Flatpak runtimes, firmware and containers
- Homebrew packages, npm programs, Rust and Proton builds
- apps that came with their own installer

## Add an app

Use this for an app Housekeeper can't work out alone. Use **Add app** in the window, or edit `sources.toml` (`housekeeper config` shows where it is).

```toml
[[app]]
name = "Neovim"
installed_appimage = "~/Applications/nvim.appimage"
github = "neovim/neovim"
asset = "linux-x86_64.appimage"  # lets `housekeeper get` install it
```

Each entry needs three things.

**1. A name**

**2. Where it is installed**, at least one of:

- `installed_flatpak`, `installed_appimage`, `installed_rpm`
- `installed_file` (add `version_after` if the file holds more than the version)
- `installed_link` (a link whose target path has the version)
- `installed_cmd` (a command that prints the version)
- `installed_version` (a fixed value)

**3. Where new versions come from**, one of:

- `github = "owner/repo"`
- `gitea = "host/owner/repo"` (Codeberg and similar)
- `json_url` with `json_pointer`
- `text_url` (a page that holds only the version)
- `apt_repo` with `apt_name`
- `rpm_repo` (add `rpm_name` if `installed_rpm` is not set)
- `android_sdk`

Optional settings:

| Setting | Use |
| --- | --- |
| `asset` | The end of the release file name to download |
| `version_in` | A file inside an AppImage to search for the version |
| `fix` | The command that updates the app |
| `note` | Text shown with the app |
| `icon` | An icon name, or a PNG or SVG file |
| `exact = true` | Any difference counts as an update (for build IDs) |
| `ahead_json_url`, `ahead_json_pointer`, `ahead_note` | Flag a newer version you should not install yet |

Two settings go at the top of the file: `appimage_dirs` (more folders to scan) and `ignore` (names or Flatpak IDs to leave out).

An entry with the same name or install path as a known app replaces the known one.

## Where files are kept

| File or folder | Holds |
| --- | --- |
| `~/.config/housekeeper/sources.toml` | Your apps and ignore list |
| `~/.local/state/housekeeper/installed.json` | Versions recorded by `get` and `mark` |
| `~/.local/state/housekeeper/window.json` | Skipped versions, categories, zoom and today's updates |
| `~/.local/state/housekeeper/activity.json` | The last 30 days of activity |
| `~/.cache/housekeeper/` | Icons, downloads and saved lookups |

Housekeeper follows `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `XDG_CACHE_HOME`. On first run it creates `sources.toml` from the [starter file in this repository](sources.toml). That file tracks no apps, but has examples you can switch on.

## Limits and exit status

### Left to you

- **Secure Boot's blocked list** (`UEFI dbx`). It can stop a custom boot loader from starting, so there is no button.
- **Recreating a container** after its new image is downloaded.
- **Restarting**, to finish a system update.
- **Some apps** only offer a download page or written steps.

### GitHub limits

GitHub allows 60 API calls an hour without a token. Checks read the public release page, and use the API only if that gives no answer. `get` uses the API for file checksums, and falls back to the release page. Set `GITHUB_TOKEN` to raise the limit.

### Exit status

| Code | Meaning |
| --- | --- |
| `0` | Success. For a check, every app was fully checked. |
| `2` | Some apps weren't fully checked: a failed or partial check, an unknown version, or no update source. |
| `1` | A usage, config or command error |

## Moving from upcheck

Housekeeper used to be called upcheck. On first start it copies your settings and history from the old `upcheck` folders. It does this only if the `housekeeper` folder does not exist yet. The old files are left as they are.

## License

Housekeeper is free to use, change and share under the [MIT License](LICENSE).

The Linux program also contains other people's work. [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) lists each part with its copyright and licence. The release download includes both files, and its `install.sh` keeps a copy in `~/.local/share/licenses/housekeeper`.

After changing `Cargo.lock` or the Rust version, build once, then run `python3 licenses/generate.py` to update the list.
