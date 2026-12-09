# upcheck

One command that checks every app on this machine for updates.

    upcheck gui              # window with one-click update buttons
    upcheck                  # what needs updating
    upcheck --all            # plus every up-to-date app with its version
    upcheck --distrobox      # also check inside Distrobox containers (starts them)
    upcheck --json           # machine-readable
    upcheck get <name>       # download + install the latest release (apps with github + asset)
    upcheck mark <name> <v>  # record a version upcheck can't read
    upcheck config           # path of sources.toml

Checked automatically: Flatpak (user + system), the rpm-ostree system image,
Homebrew, and AppImages in `~/Applications` (electron-updater info, version
from the .desktop file, app.asar or file name).

Niche apps live in `~/.config/upcheck/sources.toml` (default: `sources.toml`
in this repo). Sources: GitHub releases, any JSON manifest, or an RPM repo.

Build: `cargo build --release && install -m755 target/release/upcheck ~/.local/bin/`
Needs `curl`, `7z`, `gzip`/`zstd` at run time.
