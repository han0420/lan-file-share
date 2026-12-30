@echo off
chcp 65001 >nul
setlocal DisableDelayedExpansion
pushd "%~dp0"
if errorlevel 1 goto directory_failed
if not defined ALLOW_REMOTE_ADMIN set "ALLOW_REMOTE_ADMIN=0"
set "BIN=.\lan-file-share.exe"
if exist "%BIN%" goto launch
set "BIN=target\release\lan-file-share.exe"
if exist "%BIN%" goto launch
if not exist "Cargo.toml" goto portable_missing
where cargo >nul 2>&1
if errorlevel 1 goto cargo_missing
echo 正在构建 lan-file-share...
cargo build --release --locked
if errorlevel 1 goto build_failed
if exist "target\release\lan-file-share.exe" goto launch
goto build_output_missing
:launch
echo 正在启动 lan-file-share...
"%BIN%" serve
set "EXIT_CODE=%ERRORLEVEL%"
if not "%EXIT_CODE%"=="0" goto failed
goto finish
:portable_missing
echo 未找到 lan-file-share.exe。
echo 请解压完整的官方 ZIP，并确保 EXE 与 start.bat 位于同一目录。
set "EXIT_CODE=1"
goto failed
:cargo_missing
echo 未找到 Cargo。请安装 Rust 和 Cargo 后重试源码构建。
set "EXIT_CODE=1"
goto failed
:build_failed
set "EXIT_CODE=%ERRORLEVEL%"
echo Cargo 构建失败，退出码：%EXIT_CODE%。
goto failed
:build_output_missing
echo 构建结束，但未找到 target\release\lan-file-share.exe。
set "EXIT_CODE=1"
goto failed
:directory_failed
echo 无法打开脚本所在目录。
set "EXIT_CODE=1"
pause
exit /b %EXIT_CODE%
:failed
pause
:finish
popd
exit /b %EXIT_CODE%
