#!/usr/bin/env bash
set -euo pipefail

cargo build --release

install -Dm755 target/release/eigen "$HOME/.local/bin/eigen"
install -Dm644 assets/eigen.desktop "$HOME/.local/share/applications/eigen.desktop"
install -Dm644 assets/icon.png "$HOME/.local/share/icons/hicolor/256x256/apps/eigen.png"

echo "Eigen instalado en $HOME/.local/bin/eigen"
