# Installation & Launching

Cometty ships as a prebuilt universal application bundle (`Cometty.app`) for **macOS 13+** (Apple Silicon and Intel) and builds from source with Cargo on **Linux** and macOS.

## macOS installation

### Recommended: one-line installer

Run the official install script in your terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/jjunac/cometty/main/install.sh | sh
```

This downloads the latest release archive from GitHub Releases, verifies its SHA-256 checksum against the published digest, and installs `Cometty.app` into `/Applications` (or `~/Applications` if `/Applications` is not writable). Because the archive is downloaded and verified directly rather than quarantined by a browser, Cometty opens immediately without a Gatekeeper prompt.

#### Installer options

You can pass flags to `install.sh` via `sh -s --`:

```sh
curl -fsSL https://raw.githubusercontent.com/jjunac/cometty/main/install.sh | sh -s -- --version 0.3.0 --dir ~/Applications
```

| Flag / Environment Variable | Description |
| --- | --- |
| `--version X.Y.Z` (or `COMETTY_VERSION`) | Install a specific release version instead of the latest published release |
| `--dir PATH` (or `COMETTY_INSTALL_DIR`) | Destination directory (defaults to `/Applications`, falling back to `~/Applications` if not writable) |
| `--force` | Replace the bundle even if Cometty is currently running from the destination |
| `-h` / `--help` | Print installer usage and exit |

### Manual download

1. Download `Cometty-<version>-macos-universal.zip` from the [GitHub Releases page](https://github.com/jjunac/cometty/releases/latest).
2. Unzip the archive and drag `Cometty.app` to `/Applications`.
3. Release builds are ad-hoc signed and not notarized yet, so macOS quarantines browser-downloaded copies on first launch. Either clear the quarantine attribute in a terminal:

   ```sh
   xattr -dr com.apple.quarantine /Applications/Cometty.app
   ```

   or try opening Cometty once, then open **System Settings → Privacy & Security** and click **Open Anyway** next to Cometty.

## Linux and building from source

Cometty is a single-binary Rust crate (edition 2024, MSRV **1.89**).

1. Install a current stable [Rust toolchain](https://rustup.rs/).
2. On **Debian / Ubuntu**, install the X11, keyboard, and OpenGL development headers:

   ```sh
   sudo apt-get install -y libx11-dev libxkbcommon-dev libgl1-mesa-dev
   ```

3. Build and install from a checkout of the repository:

   ```sh
   cargo install --path . --locked
   cometty
   ```

> **Note:** Launching Cometty requires a graphical desktop environment and a working GPU. See [CONTRIBUTING.md](../../CONTRIBUTING.md#building-from-source) for contributor build and verification commands.

## Launching and login shells

- **Launching from `Cometty.app` (macOS):** When `[shell] shell` is left at its default (empty), Cometty starts your default shell (`$SHELL`, falling back to `/bin/bash`) as a **login shell** (`-l`). This ensures launches from Finder, Spotlight, or the Dock load your login profile (`~/.zprofile`, `~/.bash_profile`, `/etc/paths`, `path_helper`) and full `PATH` rather than launchd's minimal environment.
- **Custom shell:** If you set `[shell] shell` explicitly in `~/.config/cometty/config.toml` (for example `shell = "/bin/zsh"`), Cometty runs that command verbatim without adding `-l`.
- **Launching from a terminal / CLI:** Unbundled runs (`cometty` from `~/.cargo/bin`) start `$SHELL` in your home directory (or `[shell] cwd` when configured) without adding `-l`.

## Command-line flags

```sh
cometty --theme tokyo-night
cometty --list-themes
cometty --config ~/.config/cometty/config.toml
cometty --help
```

| Flag | Description |
| --- | --- |
| `--theme <NAME>` | Override `[theme] name` for the current session only (does not overwrite your saved theme preference) |
| `--list-themes` | Print all built-in theme names (`tokyo-night`, `vscode`, `tomorrow-night`, `neovim`, `iterm`) and exit |
| `--config <PATH>` | Read **and save** settings using `<PATH>` instead of `~/.config/cometty/config.toml` |
| `-h`, `--help` | Print command-line help and exit |
| `-V`, `--version` | Print the Cometty version and exit |
