#!/bin/zsh
set -e

APP_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$APP_DIR"
LOG="$APP_DIR/server.log"
BIN="$APP_DIR/target/release/lan-file-share"
if [[ ! -x "$BIN" ]]; then
  BIN="$APP_DIR/dist/lan-file-share-aarch64-apple-darwin"
fi
if [[ ! -x "$BIN" ]]; then
  echo "未找到 Rust 二进制，正在构建…"
  cargo build --release
  BIN="$APP_DIR/target/release/lan-file-share"
fi
if [[ -f "$LOG" ]] && [[ "$(stat -f%z "$LOG")" -gt 10485760 ]]; then
  mv -f "$LOG" "$LOG.1"
fi
# 允许手机/其他可信局域网设备访问管理台并自动填入管理密钥。
# 只应在可信局域网开启；设为 0 可恢复仅本机管理。
export ALLOW_REMOTE_ADMIN="${ALLOW_REMOTE_ADMIN:-1}"
"$BIN" serve 2>&1 | tee -a "$LOG"
