LAN File Share  |  macOS Universal

安装与使用

将 LAN File Share.app 拖入“应用程序”文件夹，然后打开它。启动后，菜单栏会出现应用图标；点击图标可打开管理页、AI 协作板或退出服务。

数据默认保存在：
~/Library/Application Support/lan-file-share

服务默认端口为 8766，远程管理默认关闭。管理页：http://127.0.0.1:8766/manage
AI 协作板：http://127.0.0.1:8766/agent

也可以在终端启动内置 CLI 服务（按 Ctrl+C 停止）：

LAN_FILE_SHARE_HOME="$HOME/Library/Application Support/lan-file-share" \
  "/Applications/LAN File Share.app/Contents/MacOS/lan-file-share" serve

签名说明

此版本没有 Apple Developer ID 签名或 Apple 公证。
