# AGENTS.md

Diascope is a local-first photo/video browser: a Rust core (index + thumbnails + server)
and an `iced` desktop UI. This map is the fastest way to orient yourself.

## Layout

- `src/db/` — private SQLite index owned by Diascope. Favorites live in a
  separate `favorites.sqlite` in the user data directory, keyed by library; the `starred`
  table is the fallback when that file cannot be opened and is migrated from older versions.
  Covering indexes keep list/timeline queries index-only. No table here ever mirrors or
  mutates user library metadata.
- `src/scanner/` — filesystem walk, EXIF and video metadata extraction, and the
  filesystem watcher that feeds incremental rescans into the index.
- `src/thumbs/` — thumbnail generation (backend): plain photos, HEIF/HEIC decoding, and
  video frame extraction. Output goes to the private cache dir only.
- `src/server/` — Axum HTTP server: headless mode and LAN share, gated by a session guard.
- `src/app/` — `iced` desktop application:
  - `mod.rs` — app state and the message dispatcher.
  - `actions.rs` — viewer, favorites, multi-select, slideshow, Dropline.
  - `keys.rs` — keyboard shortcut bindings.
  - `grid.rs` — virtualized canvas for large grids.
  - `timeline.rs` — date-grouped timeline view.
  - `view/` — rendering helpers/widgets.

## Invariants

- **Zero writes to the user's photo library.** No creates, renames, deletes, chmods, or
  sidecar files in the scanned tree. The index and thumbnails live only in Diascope's
  private cache directory, favorites in `favorites.sqlite` in the user data directory.
  Treat any write path into library roots as a bug.
- **Both build flavors must be clean.** Default (desktop) and `--no-default-features`
  (headless) builds must both pass clippy and tests. Guard desktop-only code behind the
  relevant feature/cfg rather than letting it leak into headless.
- **Versions stay in sync.** `Cargo.lock`, `Cargo.toml`, and everything under
  `packaging/*` must agree on the version when bumping a release.
- **Run `make check` before commits.** It runs `fmt`, `lint` (both flavors), and `test`
  (both flavors) with `--locked`, matching CI expectations.

## Conventions

- Prefer `--locked` cargo invocations; dependency drift should be an explicit decision.
- Keep database migrations additive and covered by indexes used by the grid/timeline
  queries.
- Thumbnail work must be abortable/cacheable — the UI never blocks on decode.
