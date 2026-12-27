#!/usr/bin/env sh
# Install Diascope for the current user: no root, no packages.
#
# Usage:  packaging/linux/install-local.sh
# Remove: rm ~/.local/bin/diascope \
#            ~/.local/share/applications/io.github.novakr12.Diascope.desktop \
#            ~/.local/share/icons/hicolor/scalable/apps/io.github.novakr12.Diascope.svg

set -eu

APP_ID="io.github.novakr12.Diascope"
DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}"
BIN_DIR="${HOME}/.local/bin"
APP_DIR="${DATA_DIR}/applications"
ICON_THEME_DIR="${DATA_DIR}/icons/hicolor"
ICON_DIR="${ICON_THEME_DIR}/scalable/apps"
SOURCE_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

cd "${SOURCE_DIR}/../.."

echo "==> Building Diascope (release)"
cargo build --release --locked

echo "==> Installing into ${HOME}/.local"
mkdir -p "${BIN_DIR}" "${APP_DIR}" "${ICON_DIR}"
install -m 0755 target/release/diascope "${BIN_DIR}/diascope"
install -m 0644 web/icon.svg "${ICON_DIR}/${APP_ID}.svg"
install -m 0644 "${SOURCE_DIR}/${APP_ID}.desktop" "${APP_DIR}/${APP_ID}.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${APP_DIR}" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache --force --ignore-theme-index "${ICON_THEME_DIR}" >/dev/null 2>&1 || true
fi

echo
echo "Diascope is installed. Start it from your app launcher, or run: diascope"
echo "Without a window: diascope --serve ~/Pictures"

case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *)
        echo
        echo "note: ${BIN_DIR} is not on your PATH. Add this line to ~/.profile and log in again:"
        echo "      export PATH=\"${BIN_DIR}:\${PATH}\""
        ;;
esac
