#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "用法：bash scripts/package-linux.sh <x64|arm64> <path-to-prebuilt-binary> <version-without-v>" >&2
  exit 2
}

[[ $# -eq 3 ]] || usage
arch="$1"
binary="$2"
version="$3"
case "$arch" in
  x64|arm64) ;;
  *) usage ;;
esac
[[ -f "$binary" && -x "$binary" ]] || { echo "预编译文件不存在或不可执行：$binary" >&2; exit 1; }
[[ "$version" =~ ^[0-9A-Za-z][0-9A-Za-z.+_-]*$ ]] || { echo "版本号格式无效：$version" >&2; exit 1; }

root="$(cd "$(dirname "$0")/.." && pwd)"
dist="$root/dist"
top="lan-file-share-v${version}-linux-${arch}"
archive="$dist/${top}.tar.gz"
mkdir -p "$dist"
stage="$(mktemp -d "$dist/.${top}.XXXXXX")"
cleanup() { rm -rf "$stage"; }
trap cleanup EXIT HUP INT TERM

mkdir -p "$stage/$top"
install -m 755 "$binary" "$stage/$top/lan-file-share"
install -m 644 "$root/LICENSE" "$stage/$top/LICENSE"
install -m 644 "$root/scripts/linux/README.txt" "$stage/$top/README.txt"
tar -czf "$stage/${top}.tar.gz" -C "$stage" "$top"
mv -f "$stage/${top}.tar.gz" "$archive"
printf '已生成：%s\n' "$archive"
