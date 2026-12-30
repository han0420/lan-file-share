#!/bin/bash
set -euo pipefail

APP_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MACOS_DIR="$APP_ROOT/scripts/macos"

usage() {
  echo "用法：bash scripts/package-macos.sh <arm64-binary> <x86_64-binary> <version-without-v>" >&2
  exit 2
}

if [ "$#" -ne 3 ]; then
  usage
fi

ARM64_BINARY="$1"
X86_64_BINARY="$2"
VERSION="$3"
if [ ! -f "$ARM64_BINARY" ] || [ ! -x "$ARM64_BINARY" ]; then
  echo "arm64 文件不存在或不可执行：$ARM64_BINARY" >&2
  exit 1
fi
if [ ! -f "$X86_64_BINARY" ] || [ ! -x "$X86_64_BINARY" ]; then
  echo "x86_64 文件不存在或不可执行：$X86_64_BINARY" >&2
  exit 1
fi
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "版本号格式无效，应为 X.Y.Z 或 X.Y.Z-预发布标签：$VERSION" >&2
  exit 1
fi
PLIST_VERSION="${VERSION%%-*}"

for tool in xcrun lipo codesign hdiutil plutil; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "缺少 macOS 工具：$tool" >&2
    exit 1
  fi
done

LAUNCHER_SOURCE="$MACOS_DIR/Launcher.swift"
INFO_TEMPLATE="$MACOS_DIR/Info.plist"
README_SOURCE="$MACOS_DIR/README.txt"
LICENSE_SOURCE="$APP_ROOT/LICENSE"
if [ ! -f "$LAUNCHER_SOURCE" ] || [ ! -f "$INFO_TEMPLATE" ] || [ ! -f "$README_SOURCE" ] || [ ! -f "$LICENSE_SOURCE" ]; then
  echo "打包所需文件缺失（Launcher.swift、Info.plist、README.txt 或 LICENSE）。" >&2
  exit 1
fi

DIST_DIR="$APP_ROOT/dist"
mkdir -p "$DIST_DIR"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/lan-file-share-macos.XXXXXX")"
DMG_TMP="$WORK_DIR/lan-file-share-v${VERSION}-macos-universal.dmg"
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

echo "验证输入架构……"
lipo "$ARM64_BINARY" -verify_arch arm64
lipo "$X86_64_BINARY" -verify_arch x86_64

APP_DIR="$WORK_DIR/LAN File Share.app"
CONTENTS_DIR="$APP_DIR/Contents"
MACOS_APP_DIR="$CONTENTS_DIR/MacOS"
mkdir -p "$MACOS_APP_DIR"

echo "编译 Universal 菜单栏启动器……"
xcrun swiftc -parse-as-library -O -target arm64-apple-macosx12.0 "$LAUNCHER_SOURCE" -o "$WORK_DIR/Launcher-arm64"
xcrun swiftc -parse-as-library -O -target x86_64-apple-macosx12.0 "$LAUNCHER_SOURCE" -o "$WORK_DIR/Launcher-x86_64"
lipo -create "$WORK_DIR/Launcher-arm64" "$WORK_DIR/Launcher-x86_64" -output "$MACOS_APP_DIR/Launcher"
lipo "$MACOS_APP_DIR/Launcher" -verify_arch arm64 x86_64

echo "合并 Universal CLI……"
lipo -create "$ARM64_BINARY" "$X86_64_BINARY" -output "$MACOS_APP_DIR/lan-file-share"
lipo "$MACOS_APP_DIR/lan-file-share" -verify_arch arm64 x86_64

sed "s/@VERSION@/$PLIST_VERSION/g" "$INFO_TEMPLATE" > "$CONTENTS_DIR/Info.plist"
plutil -lint "$CONTENTS_DIR/Info.plist"
chmod 755 "$MACOS_APP_DIR/Launcher" "$MACOS_APP_DIR/lan-file-share"

echo "签名并验证 App……"
codesign --force --sign - --timestamp=none "$MACOS_APP_DIR/Launcher"
codesign --force --sign - --timestamp=none "$MACOS_APP_DIR/lan-file-share"
codesign --force --sign - --timestamp=none "$APP_DIR"
codesign --verify --deep --strict --verbose=2 "$APP_DIR"

STAGE_DIR="$WORK_DIR/dmg-root"
mkdir -p "$STAGE_DIR"
cp -R "$APP_DIR" "$STAGE_DIR/LAN File Share.app"
ln -s /Applications "$STAGE_DIR/Applications"
cp "$README_SOURCE" "$STAGE_DIR/README.txt"
cp "$LICENSE_SOURCE" "$STAGE_DIR/LICENSE"

DMG_NAME="lan-file-share-v${VERSION}-macos-universal.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
echo "创建 $DMG_NAME……"
hdiutil create -volname "LAN File Share" -srcfolder "$STAGE_DIR" -ov -format UDZO "$DMG_TMP"
mv -f "$DMG_TMP" "$DMG_PATH"
echo "完成：$DMG_PATH"
