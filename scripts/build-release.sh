#!/bin/zsh
set -euo pipefail
APP_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$APP_DIR"
DIST="$APP_DIR/dist"
mkdir -p "$DIST"
publish() {
  local src="$1" name="$2"
  local tmp="$DIST/.${name}.tmp"
  cp "$src" "$tmp"
  mv -f "$tmp" "$DIST/$name"
  shasum -a 256 "$DIST/$name" | awk '{print $1}' > "$DIST/$name.sha256"
}
echo "== building frontend css"
if [[ -x "$APP_DIR/node_modules/.bin/unocss" ]]; then
  (cd "$APP_DIR" && npm run build:css)
else
  echo "UnoCSS 未安装，使用已生成的 public/agent.css；如需改样式先运行 npm install --include=dev"
fi

echo "== building aarch64-apple-darwin (native)"
cargo build --release
publish "$APP_DIR/target/release/lan-file-share" lan-file-share-aarch64-apple-darwin
for target in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
  echo "== building $target"
  cargo zigbuild --release --target "$target"
  name="lan-file-share-${target#x86_64-}-"
  case "$target" in
    x86_64-unknown-linux-musl) publish "$APP_DIR/target/$target/release/lan-file-share" lan-file-share-x86_64-linux-musl ;;
    aarch64-unknown-linux-musl) publish "$APP_DIR/target/$target/release/lan-file-share" lan-file-share-aarch64-linux-musl ;;
  esac
done
ls -lh "$DIST"
