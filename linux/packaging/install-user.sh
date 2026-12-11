#!/usr/bin/env bash
# Install continuityd, continuity-cli and continuity-viewer for the current user (no root).
# Usage: ./install-user.sh <dir containing the three binaries>
set -euo pipefail
SRC="${1:-.}"
BIN="$HOME/.local/bin"
UNIT_DIR="$HOME/.config/systemd/user"
mkdir -p "$BIN" "$UNIT_DIR"
for b in continuityd continuity-cli continuity-viewer; do
  install -m 0755 "$SRC/$b" "$BIN/$b"
done
install -m 0644 "$(dirname "$0")/continuityd.service" "$UNIT_DIR/continuityd.service"
# Pick the right VA-API driver for older Intel GPUs (Haswell/Broadwell use i965, newer use iHD).
if LIBVA_DRIVER_NAME=iHD vainfo >/dev/null 2>&1; then :; elif LIBVA_DRIVER_NAME=i965 vainfo >/dev/null 2>&1; then
  mkdir -p "$HOME/.config/environment.d"
  echo "LIBVA_DRIVER_NAME=i965" > "$HOME/.config/environment.d/50-continuity-vaapi.conf"
  systemctl --user set-environment LIBVA_DRIVER_NAME=i965
fi
systemctl --user daemon-reload
systemctl --user enable --now continuityd.service
systemctl --user --no-pager status continuityd.service | head -5
echo "Installed to $BIN. Pair with: continuity-cli pair"
