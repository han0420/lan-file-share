@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
set "BIN=%~dp0target\release\lan-file-share.exe"
if not exist "%BIN%" (
  echo 未找到 Rust 二进制，正在构建...
  cargo build --release
)
if not exist "%BIN%" (
  echo 未找到 Rust 二进制，请先安装 Rust 并确认 cargo build --release 成功。
  pause
  exit /b 1
)
set "ALLOW_REMOTE_ADMIN=1"
"%BIN%" serve
pause
