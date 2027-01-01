#!/usr/bin/env bash
# Gera o pacote das Releases: dist/aurora-linux-x86_64.tar.gz
set -euo pipefail
cd "$(dirname "$0")"
# O programa publicado não leva os caminhos do computador que o compilou.
RUSTFLAGS="--remap-path-prefix=$HOME=/build ${RUSTFLAGS:-}" cargo build --release --locked --target-dir target/pacote
rm -rf dist
folder=dist/aurora
mkdir -p "$folder/licencas"
install -m755 target/pacote/release/aurora install.sh "$folder"
install -m644 aurora.desktop LICENSE "$folder"
install -Dm644 -t "$folder/assets/icons" assets/icons/*.png
cp assets/fonts/OFL-* assets/snippets/LICENSE-* assets/file-icons/LICENSE-* "$folder/licencas"
tar -czf dist/aurora-linux-x86_64.tar.gz --owner=0 --group=0 -C dist aurora
ls -lh dist/aurora-linux-x86_64.tar.gz
