#!/usr/bin/env bash
# Run in the directory containing the four tested packages.
set -euo pipefail
version="${1:?Specify the version without v}"
stem="lan-file-share-v$version"
windows="$stem-windows-x64-portable.zip"
mac="$stem-macos-universal.dmg"
linux_x64="$stem-linux-x64.tar.gz"
linux_arm64="$stem-linux-arm64.tar.gz"
packages=("$windows" "$mac" "$linux_x64" "$linux_arm64")

shopt -s nullglob dotglob
found=(*)
if [[ ${#found[@]} != ${#packages[@]} ]]; then
  echo "Expected exactly four release packages" >&2
  exit 1
fi
for file in "${packages[@]}"; do
  [[ -s "$file" && -f "$file" && ! -L "$file" ]] || { echo "Missing $file" >&2; exit 1; }
  sha256sum "$file" > "$file.sha256"
done
cat ./*.sha256 > SHA256SUMS
sha256sum --check SHA256SUMS

repo="$GITHUB_SERVER_URL/$GITHUB_REPOSITORY"
url="$repo/releases/download/v$version"
cat > RELEASE.md <<EOF
## 局域网文件共享与 AI 协作板 v$version

下载适合自己电脑的版本。运行时无需安装 Rust 或 Node.js。

| 系统 | 下载 | 启动方式 |
| --- | --- | --- |
| Windows 10 / 11 x64 | [免安装 ZIP]($url/$windows) | 完整解压到可写目录，双击 **start.bat** |
| macOS 12+（Apple 芯片和 Intel） | [通用 DMG]($url/$mac) | 将 **LAN File Share.app** 拖到“应用程序”并打开，从菜单栏管理服务 |
| Linux x64 | [tar.gz]($url/$linux_x64) | 解压后在目录内运行 **./lan-file-share** |
| Linux ARM64 | [tar.gz]($url/$linux_arm64) | 解压后在目录内运行 **./lan-file-share** |

在主机浏览器访问 http://127.0.0.1:8766/manage 。仅在可信局域网内共享，远程管理默认关闭。升级前请先停止服务并备份数据，详见[使用说明]($repo/blob/v$version/README.md)。

Windows 程序未做 Authenticode 签名。macOS 应用使用临时签名，未经 Apple 公证。系统可能提示未知开发者。

### 校验与构建来源

[SHA256SUMS]($url/SHA256SUMS) 包含全部四个包的 SHA-256 校验值。也可以下载对应的 .sha256 文件单独比对。

使用 GitHub CLI 验证包的构建来源时，将下方文件名替换为已下载的文件。

    gh attestation verify $windows --repo $GITHUB_REPOSITORY

[查看构建和测试记录]($repo/actions/runs/$GITHUB_RUN_ID) · [源代码]($repo/tree/$GITHUB_SHA)
EOF
