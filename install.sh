#!/usr/bin/env bash
# Instala a Aurora só para o seu usuário, sem sudo.
#   ./install.sh            compila (ou usa o programa pronto do pacote) e instala
#   ./install.sh --padrao   também abre código e texto com ela
#   ./install.sh --remove   desinstala e mantém as suas configurações
set -euo pipefail
cd "$(dirname "$0")"

bin="$HOME/.local/bin/aurora"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
desktop="$data/applications/aurora.desktop"
sizes=(16 24 32 48 64 128 256 512)
# O HTML e as imagens ficam com o navegador e o visualizador que você já usa.
types=(
  text/plain text/markdown text/css text/x-log text/x-patch text/xml text/javascript text/rust text/csv
  text/x-python text/x-python3 text/x-csrc text/x-chdr text/x-c++src text/x-c++hdr text/x-csharp text/x-go text/x-java
  text/x-cmake text/x-makefile text/x-scss text/x-sass text/x-lua text/vnd.trolltech.linguist
  application/x-php application/javascript application/json application/toml application/yaml application/x-yaml
  application/xml application/sql application/x-shellscript application/typescript
)

refresh() {
  # Avisa os menus e a barra já abertos.
  touch "$data/icons/hicolor" 2>/dev/null || true
  if command -v update-desktop-database >/dev/null; then update-desktop-database -q "$data/applications" || true; fi
  if command -v kbuildsycoca6 >/dev/null; then kbuildsycoca6 >/dev/null 2>&1 || true; fi
  if command -v dbus-send >/dev/null; then
    dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 2>/dev/null || true
  fi
}

if [[ "${1:-}" == "--remove" ]]; then
  rm -f "$bin" "$desktop"
  for size in "${sizes[@]}"; do rm -f "$data/icons/hicolor/${size}x$size/apps/aurora.png"; done
  refresh
  echo "Aurora removida. As configurações continuam em ${XDG_CONFIG_HOME:-$HOME/.config}/aurora."
  exit
fi

if [[ -f Cargo.toml ]]; then
  cargo build --release --locked
  program=target/release/aurora
else
  program=aurora
fi

# Pelo nome provisório, uma Aurora aberta continua funcionando durante a troca.
install -Dm755 "$program" "$bin.nova"
mv -f "$bin.nova" "$bin"
for size in "${sizes[@]}"; do
  install -Dm644 "assets/icons/aurora-$size.png" "$data/icons/hicolor/${size}x$size/apps/aurora.png"
done
mkdir -p "$(dirname "$desktop")"
list=$(printf '%s;' "${types[@]}")
sed -e "s|@BIN@|$bin|g" -e "s|@TYPES@|${list}inode/directory;|" aurora.desktop > "$desktop"
if [[ "${1:-}" == "--padrao" ]]; then
  # No Arch, o xdg-mime precisa do qtpaths, que fica fora do PATH.
  PATH="$PATH:/usr/lib/qt6/bin" xdg-mime default aurora.desktop "${types[@]}"
  echo "Código e texto agora abrem com a Aurora."
fi
refresh
echo 'Instalada. Procure por "Aurora" no menu, ou use "aurora pasta" no terminal.'
