@echo off
chcp 65001 >nul
setlocal DisableDelayedExpansion
set "LFS_EXE=%~dp0lan-file-share.exe"
echo 局域网文件共享 - 可选防火墙设置
echo 仅修改本程序的专用网络入站规则，来源限定为本地子网。
echo 请右键此文件，选择“以管理员身份运行”。
echo [1] 允许局域网访问  [2] 移除本程序的规则  [0] 退出
"%SystemRoot%\System32\choice.exe" /c 120 /n
if errorlevel 3 exit /b 0
if not errorlevel 1 exit /b 1
set "LFS_CHOICE=%ERRORLEVEL%"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command ^
  "$ErrorActionPreference='Stop'; $exe=$env:LFS_EXE; $id='LanFileShare-Portable-Private-TCP';" ^
  "$admin=[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent());" ^
  "if (!$admin.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {throw '请以管理员身份运行 firewall.bat。'};" ^
  "$rule=Get-NetFirewallRule -Name $id -ErrorAction SilentlyContinue;" ^
  "if ($rule -and (($rule | Get-NetFirewallApplicationFilter).Program -ne $exe)) {throw '规则属于另一目录，请先在原目录移除规则。'};" ^
  "if ($env:LFS_CHOICE -eq '2') {if ($rule) {$rule | Remove-NetFirewallRule}; Write-Host '已移除本程序的规则。'; exit 0};" ^
  "if (!(Test-Path -LiteralPath $exe -PathType Leaf)) {throw '请先完整解压 ZIP。'};" ^
  "$port=if ($env:PORT) {[int]$env:PORT} else {8766}; if ($port -lt 1 -or $port -gt 65535) {throw 'PORT 无效。'};" ^
  "$options=@{Program=$exe; Profile='Private'; RemoteAddress='LocalSubnet'; Protocol='TCP'; LocalPort=$port; Direction='Inbound'; Action='Allow'; Enabled='True'};" ^
  "if ($rule) {Set-NetFirewallRule -Name $id @options} else {New-NetFirewallRule -Name $id -DisplayName 'LAN File Share (Private)' @options | Out-Null};" ^
  "Write-Host '已允许专用网络本地子网访问 TCP 端口' $port"
set "RESULT=%ERRORLEVEL%"
pause
exit /b %RESULT%
