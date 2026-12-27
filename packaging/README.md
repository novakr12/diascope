# Packages

| Package | Files |
| --- | --- |
| Debian / Ubuntu `.deb` | [`deb/build-deb.sh`](deb/build-deb.sh) |
| Linux `.tar.gz` | [`linux/build-tarball.sh`](linux/build-tarball.sh) |
| Fedora COPR | [`rpm/`](rpm/) and [`.copr/Makefile`](../.copr/Makefile) |
| Arch AUR | [`aur/`](aur/) |
| Windows installer (Inno Setup) | [`windows/diascope.iss`](windows/diascope.iss) |

`ffmpeg` (with `ffplay`) and `heif-dec` from libheif are optional everywhere. Without ffmpeg videos
have no thumbnails and do not play in the window, without libheif HEIC and AVIF photos need ffmpeg 8.1
or newer. The folder dialog uses the desktop portal, `kdialog` or `zenity`, whichever is there.

## Release

1. Set the new version in `Cargo.toml` (then run `cargo check` to update `Cargo.lock`),
   `packaging/rpm/diascope.spec`, `packaging/windows/diascope.iss`, a new `<release>` in
   `packaging/linux/io.github.novakr12.Diascope.metainfo.xml` and `pkgver` in
   `packaging/aur/diascope/PKGBUILD`, then update its `.SRCINFO`:

   ```bash
   python3 packaging/aur/render_srcinfo.py packaging/aur/diascope/PKGBUILD > packaging/aur/diascope/.SRCINFO
   ```

   CI fails when one of them is forgotten.
2. Push the tag `v<version>`. The release workflow runs every CI check and publishes the packages
   that passed them, with a `SHA256SUMS` file.

To try the packages without publishing, start the release workflow by hand and leave **Create GitHub
release** off. The packages are then attached to that run.

## Debian / Ubuntu and tarball

`build-deb.sh` reads from the program which C library it needs. Built on Ubuntu 24.04, as CI does, the
`.deb` runs on Ubuntu 22.04, Debian 12 and newer.

```bash
cargo build --release --locked
packaging/deb/build-deb.sh 0.1.0
packaging/linux/build-tarball.sh 0.1.0
packaging/deb/check-start.sh dist/linux/diascope_0.1.0_amd64.deb Diascope diascope
```

The last command needs Docker. It installs the `.deb` on a clean Ubuntu and checks that the window
opens on an invisible screen.

## Fedora COPR

Set up once:

1. Create a project on <https://copr.fedorainfracloud.org>, for example `novakr12/diascope`.
2. Add the package `diascope` with **Source Type: SCM**:
   - Clone URL: `https://github.com/novakr12/diascope`
   - Spec File: `packaging/rpm/diascope.spec`
   - SRPM Build Method: **make_srpm**
3. To build on every release, add these to the GitHub repository:
   - Secret `COPR_CONFIG`: the contents of `~/.config/copr`
   - Variable `COPR_PROJECT`: `novakr12/diascope`

Install with:

```bash
sudo dnf copr enable novakr12/diascope
sudo dnf install diascope
```

Build the source package locally:

```bash
packaging/rpm/build-srpm.sh packaging/rpm/diascope.spec dist/rpm
```

## Arch AUR

Set up once:

1. Add an SSH key on <https://aur.archlinux.org>.
2. After the first GitHub release, push the first version:

   ```bash
   packaging/aur/update-aur.sh 0.1.0 --push
   ```

3. To update it on every release, add these to the GitHub repository:
   - Secret `AUR_SSH_PRIVATE_KEY`: the private key
   - Variable `AUR_PUBLISH`: `true`

## Windows

CI builds `diascope-<version>-x86_64-portable.zip` and `diascope-<version>-x86_64-setup.exe`. The
installer needs no administrator rights. The files are not signed, so Windows shows a SmartScreen
warning on the first start.

`windows/diascope.ico` is made from `web/icon.svg`:

```bash
magick -background none -density 192 web/icon.svg -define icon:auto-resize=256,64,48,32,16 packaging/windows/diascope.ico
```
