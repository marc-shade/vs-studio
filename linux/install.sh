#!/bin/bash
# Builds VS Studio and installs it for the current user. "--uninstall" removes it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin
files=(
  "$bin/vs-studio" "$bin/vsctl"
  "$data/applications/vs-studio.desktop"
  "$data/icons/hicolor/scalable/apps/vs-studio.svg"
)
if [[ ${1:-} == --uninstall ]]; then
  rm -f -- "${files[@]}"
  echo "Removed VS Studio."
  exit
fi
(cd "$here" && cargo build --release --locked)
install -Dm755 "$here/target/release/vs-studio" "${files[0]}"
install -Dm755 "$here/target/release/vsctl" "${files[1]}"
install -Dm644 "$here/desktop/vs-studio.desktop" "${files[2]}"
# The launcher may not have ~/.local/bin on its path.
sed -i "s|^Exec=.*|Exec=\"$bin/vs-studio\"|" "${files[2]}"
install -Dm644 "$here/desktop/vs-studio.svg" "${files[3]}"
printf 'Installed %s\n' "${files[@]}"
