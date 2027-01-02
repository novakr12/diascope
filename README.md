<p align="center">
  <img src="web/icon.svg" width="96" alt="Diascope logo">
</p>

<h1 align="center">Diascope</h1>

**A single-binary, zero-lock-in, folder-native photo and video gallery.**

Point Diascope at a folder of photos and videos and get a fast, Google-Photos-style timeline,
a folder tree and a full-screen lightbox — from one binary and one bundled SQLite file.

![Diascope showing photos by day next to the folder tree](screenshots/timeline.png)

## Highlights

- **Strictly read-only.** Diascope never imports, moves, renames or deletes anything in your
  library folder. The index and thumbnails it derives live in a private cache directory, so
  deleting Diascope leaves your library exactly as it was.
- **One binary, no stack.** Rust + bundled SQLite: no Docker Compose, no Postgres, no Redis,
  no ML service. See [Resource use](#resource-use) for measured numbers.
- **Native desktop window.** Diascope draws its own window on the CPU with `iced` and `tiny-skia`,
  like Fletch and Dropline: no web view, no browser tab and little memory.
- **Live filesystem watcher.** New files appear on their own — pairs cleanly with Dropline's
  photo backup folder, so the gallery fills in as backups land (`--no-watch` to disable).
- **Fast thumbnails.** EXIF-orientation-corrected JPEG thumbnails generated on demand with
  bounded concurrency, cached by file id + mtime. Videos get a real frame when `ffmpeg` is on
  `PATH` and a placeholder card when it is not.
- **Timeline + folder tree.** Justified Google-Photos-style rows, date grouped, with a folder
  browser for the directory structure underneath.
- **Photo viewer.** Zoom up to 6x with the wheel, a double-click or the keyboard, and by pinching the
  touchpad on Windows. Camera details and copy path.
- **1-click LAN / Tailscale sharing.** Flip one switch and Diascope shows a QR code plus the
  addresses the gallery is reachable at. A phone on the same Wi-Fi or tailnet opens it as a web
  page and can add it to its home screen — no cloud, no account, no sync service.
- **Android app.** [Diascope for Android](https://github.com/novakr12/diascope-android) shows the
  photos of the phone and, while sharing is on, the ones of this computer.
- **Two modes, one binary.** Desktop window by default; `--serve` runs a headless server with the
  gallery as a web page, which is also what the Docker image ships.

## Install

- **Debian 12 / Ubuntu 22.04+ / Mint / Pop!_OS (APT)**:
  ```bash
  curl -fsSL https://novakr12.github.io/packages/pubkey.gpg | sudo gpg --dearmor -o /usr/share/keyrings/novakr12.gpg
  echo "deb [signed-by=/usr/share/keyrings/novakr12.gpg] https://novakr12.github.io/packages/apt stable main" | sudo tee /etc/apt/sources.list.d/novakr12.list
  sudo apt update && sudo apt install diascope
  ```
- **Arch / CachyOS / EndeavourOS / Manjaro (pacman)**:
  ```bash
  curl -fsSL https://novakr12.github.io/packages/pubkey.gpg | sudo pacman-key --add -
  sudo pacman-key --lsign-key "$(curl -fsSL https://novakr12.github.io/packages/pubkey.gpg | gpg --show-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')"
  printf '\n[novakr12]\nServer = https://novakr12.github.io/packages/arch/$arch\n' | sudo tee -a /etc/pacman.conf
  sudo pacman -Syu diascope
  ```
- **NixOS / Nix (Flake)**: `nix run github:novakr12/diascope` (or add `github:novakr12/diascope` as a flake input)
- **Fedora (COPR)**: `sudo dnf copr enable novakr12/diascope && sudo dnf install diascope` (see [`packaging/README.md`](packaging/README.md))
- **Direct downloads**: `.deb`, Linux `.tar.gz`, and Windows installer/portable `.zip` on [Releases](https://github.com/novakr12/diascope/releases)
- **From source**: see [Build from source](#build-from-source)

Install `ffmpeg` (with `ffplay` for the sound) too to see and play videos, and `heif-dec` from libheif
for HEIC and AVIF photos. The Linux packages suggest or install them for you.

## Desktop app

Start Diascope with no arguments and it opens its window:

```sh
diascope                     # the folder picked last, else your Pictures folder
diascope ~/Photos            # a specific library folder
```

Close an open Diascope window before you start it with another folder.

- **Change folder…** opens the folder picker of your system and switches the library at once. Each
  folder keeps its own index and thumbnails.
- **Share** starts a read-only web page on your LAN or Tailscale address and shows a QR code to
  scan with a phone. The page has no controls for the window, the folder or the share switch.
  The link opens the library in the Android app or in a browser, both encrypted. It carries a
  random key, the address alone does not open the library.
  The key stays the same after a restart. Turning Share off revokes it.
- **Videos** play inline inside the viewer when `ffmpeg` is on `PATH` — `Space` plays or pauses,
  `m` mutes and a scrub bar seeks. `Enter` or the button in the top bar still opens the video in
  the video player of your system. The web page plays them itself.
- To use your browser instead of the window, run `diascope --serve --open`.

| Keys | Action |
| --- | --- |
| `/` | Search |
| Arrow keys, `Enter` | Choose and open a photo or video |
| `Page Up` / `Page Down`, `Home` / `End` | Scroll by a page, to the newest or the oldest |
| `←` / `→` | Previous / next photo in the viewer |
| `i` | Details |
| `z`, `+` / `-`, `0` | Zoom in or fit, zoom in steps, fit to the window |
| `Space` | Play or pause the open video inline |
| `m` | Mute or unmute the open video |
| `Enter` | Open the video in your video player |
| `Esc` | Close the viewer or the share panel |
| `F11` | Full screen |

### Installing the launcher (Linux)

```sh
packaging/linux/install-local.sh
```

The script builds the release binary, installs it to `~/.local/bin/diascope`, installs
`web/icon.svg` into the hicolor icon theme and the `.desktop` launcher into
`~/.local/share/applications`, then refreshes the desktop and icon caches. Diascope then shows
up in Fletch, GNOME and KDE by name — icon, categories and window grouping included. The script
needs no root; `~/.local/bin` just needs to be on your `PATH`.

## Headless server

`--serve` (or `DIASCOPE_SERVE=1`) runs Diascope without a window and serves the gallery as a web
page:

```sh
# Serve your Pictures folder on http://127.0.0.1:8420
diascope --serve ~/Pictures

# Be explicit, and make it reachable over your LAN / Tailscale
diascope --serve --dir /srv/photos --host 0.0.0.0 --port 8420
```

On Windows the terminal does not wait for the desktop build: the prompt returns while the server
runs, and closing the terminal stops it. The headless build below waits as usual.

Builds without the desktop window are the smallest option:

```sh
cargo build --release --locked --no-default-features
```

Configuration can also come from the environment:

| Variable | Description | Default |
| --- | --- | --- |
| `DIASCOPE_DIR` | Library folder to serve (read-only) | the folder last picked in the app, else your Pictures folder |
| `DIASCOPE_HOST` | Bind address | `127.0.0.1` |
| `DIASCOPE_PORT` | Bind port | `8420` |
| `DIASCOPE_CACHE_DIR` | Where the SQLite index and thumbnails live | per-library dir under your cache dir |
| `DIASCOPE_SERVE` | Run headless when set to `1`/`true` | unset |
| `DIASCOPE_SHARE_PORT` | Preferred port for the LAN share listener | `8420` |

Other flags: `--serve`, `--share`, `--share-port <P>`, `--no-watch`, `--open` (open the gallery in
your default browser), `-h/--help`, `-V/--version`.

## Who can see your photos

Diascope has no accounts. Whoever can reach the address can look at the library, and nobody can
change it.

- The **desktop window** reads the library directly and opens no port.
- The **share switch** opens a read-only web page to your network. It answers to IP
  addresses, plain computer names, Tailscale names (`*.ts.net`) and home network names such as
  `*.local` and `*.lan`. Turning it on protects the listener with a random key that is embedded in the
  QR code and the copied link, so only a device given that link can get in. Switching it off also
  disconnects every device that is still connected and revokes the old links. The key is not
  sent when the link is opened, only with the button you press there:
  - The **Android app** connects encrypted and accepts only the certificate named in the link, so
    nobody in the network can read along or pretend to be your computer.
  - **Open in this browser** is encrypted too. The browser warns, because Diascope made the
    certificate itself, and cannot tell whether it is the right one.
  - **Open without encryption** gives no warning, but others in the network could read along, get
    the key and open the library until you turn Share off. Use it only in a network you trust.

  The page with these buttons is itself not encrypted, so somebody who can change the traffic in
  the network could change it. In a network you do not trust, copy the link from the computer into
  the app instead of scanning it, or use the Tailscale address.
- A **headless server** answers to any host name, so that it works behind a reverse proxy. Put
  the access control there when others can reach it. Without one, web sites you visit in a browser
  that can reach the server may read the library too. It only opens the extra share listener when
  you pass `--share`. Its key stays the same after a restart: to end old links, remove `share_key`
  from `~/.config/diascope/config.json` and start it again.

## Docker

```sh
docker build -t diascope .

docker run --rm \
  -p 8420:8420 \
  -v ~/Pictures:/photos:ro \
  -v diascope-cache:/cache \
  diascope
```

The image is a multi-stage build (Rust builder → `debian:trixie-slim`) that runs as a non-root
user. Most of its size, about 750 MB unpacked, is the `ffmpeg` it ships for video thumbnails.

The binary inside is compiled with `--no-default-features`, so the desktop window stays out of the
image and it always serves headless. The image sets `DIASCOPE_HOST=0.0.0.0`, `DIASCOPE_DIR=/photos` and `DIASCOPE_CACHE_DIR=/cache`; mount
your library read-only (`:ro`) and leave `/cache` as the only writable path. Files without a camera
date show their file time in the time zone of the container: pass yours with
`-e TZ=Europe/Zagreb`.

## Build from source

```sh
cargo build --release --locked          # desktop window + headless server
./target/release/diascope ~/Pictures

cargo build --release --locked --no-default-features   # headless only
```

Requires Rust 1.92 or newer and a C compiler for the bundled SQLite. The page in `web/` is embedded
into the binary at compile time with `include_str!`, so the resulting binary is self-contained.

Neither build needs development packages of GTK, WebKit, X11 or Wayland. The window loads the X11 or
Wayland and `xkbcommon` libraries of your desktop when it starts.

## Resource use

Measured on Linux with a library of 20,000 photos:

- **Headless server:** about 50 MB of memory, and back to about 50 MB after making 3,000
  thumbnails. Memory rises for a moment while large photos are being decoded.
- **Desktop window:** about 35 MB after opening and about 40 MB after scrolling through thousands
  of photos, in a window of 1280×820 pixels on X11. Larger windows need more, and so does Wayland,
  where the window keeps its own copies of the picture: about 80 MB at 2880×1800 pixels.
- **Start:** the first request is answered within 0.1 s. Scanning and watching the folder go on in
  the background.

## Supported formats

- Photos: JPEG, PNG, WebP, GIF, BMP, TIFF, and with `heif-dec` (libheif) or ffmpeg 8.1 or newer also
  AVIF, HEIC and HEIF
- Video: MP4, M4V, MOV, WebM, MKV

## How it works

- `src/config.rs` — command line, environment and persisted desktop settings.
- `src/db` — SQLite metadata index.
- `src/scanner` — read-only library scan plus the filesystem watcher.
- `src/thumbs` — JPEG thumbnail cache with bounded concurrency.
- `src/share.rs` — LAN / Tailscale address detection, QR codes, the share key and certificate.
- `src/server/` — the HTTP server, one file per concern:
  - `mod.rs` builds the two routers: headless and shared. `guard.rs` keeps foreign host names and
    web sites away from the shared one.
  - `media.rs`, `thumbnails.rs`, `originals.rs` (byte ranges, downloads) and `static_files.rs`
    (the files of `web/` listed in `assets.rs`) answer the requests.
  - `events.rs` tells every open page about scans, `library.rs` and `state.rs` hold the folder
    being served, `listener.rs` and `run.rs` open the ports. `listener.rs`
    takes encrypted and plain connections on the same port.
- `src/app/` — the desktop window. It uses the modules above directly, without HTTP.
- `vendor/iced_tiny_skia` — the renderer of the window with the changes in its `PATCH.md`.
- `src/main.rs` — picks the mode: desktop window or headless server.
- `web/` — the web page, plain HTML, CSS and JavaScript without a build step. It is deliberately
  kept small and feature-frozen: a lightweight, read-only browser fallback for QR sharing and the
  headless Docker image (`--serve`). New UI features go to the native desktop window and the
  Android app instead.
- `packaging/` — the packages, `install-local.sh` and the checks CI runs on the window, the packages
  and the Docker image. See [`packaging/README.md`](packaging/README.md).

The cache directory holds `library.sqlite` and a `thumbs/` subfolder; both are safe to delete at
any time and are rebuilt on the next start. Favorites are stored separately in `favorites.sqlite`
under your user data directory so clearing the cache never loses them.

A file counts as changed when its size or modification time changes. An edit that keeps both, such as
`exiftool -P` rewriting an existing orientation in place, is not noticed until you `touch` the file.

## Tests

```sh
cargo test --locked                          # server, index, thumbnails and memory limits
cargo test --locked --no-default-features    # the same for the headless build
packaging/linux/check-window.sh target/release/diascope    # the real window, invisibly
```

The last one opens 3,000 generated photos, scrolls through them and fails when the window uses more
than 120 MB of private memory or keeps the processor busy. It needs `xvfb`, `xauth`, `dbus-run-session`,
`openbox`, `wmctrl`, `xdotool` and `ffmpeg`.

The browser tests of the web page live in `tests/ui` and use the release binary:

```sh
cargo build --release --locked --no-default-features
cd tests/ui && npm ci && npx playwright install chromium && npm test
```

CI runs all of this on Ubuntu 24.04 for every branch, builds the packages and starts the installed
`.deb` on a clean system. On Windows it runs the `cargo` tests and builds the installer.

## License

AGPL-3.0-or-later
