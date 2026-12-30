#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "用法：bash scripts/test-unix-release.sh <path-to-extracted-binary> <version-without-v>" >&2
  exit 2
fi

binary="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
version="$2"
[[ -f "$binary" && -x "$binary" ]] || { echo "目标文件不存在或不可执行：$1" >&2; exit 1; }
[[ "$version" =~ ^[0-9A-Za-z][0-9A-Za-z.+_-]*$ ]] || { echo "版本号格式无效：$version" >&2; exit 1; }

python3 - "$binary" "$version" <<'PY'
import json
import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

binary = pathlib.Path(sys.argv[1]).resolve()
version = sys.argv[2]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

def check(condition, message):
    if not condition:
        raise RuntimeError(message)

def request(base, path, method="GET", body=None, headers=None, expected=200):
    req = urllib.request.Request(base + path, data=body, headers=headers or {}, method=method)
    try:
        with opener.open(req, timeout=3) as response:
            status, data = response.status, response.read()
    except urllib.error.HTTPError as error:
        status, data = error.code, error.read()
    check(status == expected, f"{method} {path}: 预期 HTTP {expected}，实际 {status}")
    return data

try:
    version_result = subprocess.run([str(binary), "--version"], capture_output=True, text=True, timeout=10)
except Exception as error:
    raise SystemExit(f"运行 --version 失败：{error}")
check(version_result.returncode == 0, "binary --version 返回失败")
check(version_result.stdout.strip() == f"lan-file-share {version}", "binary --version 与指定版本不一致")

with tempfile.TemporaryDirectory(prefix="lan-file-share 冒烟 ") as temp_name:
    temp = pathlib.Path(temp_name)
    home = temp / "应用数据 隔离目录"
    home.mkdir()
    log_path = temp / "service.log"
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    base = f"http://127.0.0.1:{port}"
    env = os.environ.copy()
    for name in ("AGENT_ADMIN_KEY", "AGENT_DOWNLOAD_KEY", "PUBLIC_DIR", "ALLOW_REMOTE_ADMIN",
                 "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"):
        env.pop(name, None)
    env["LAN_FILE_SHARE_HOME"] = str(home)
    env["HOST"] = "127.0.0.1"
    env["PORT"] = str(port)
    process = None
    try:
        with log_path.open("w", encoding="utf-8") as log:
            process = subprocess.Popen([str(binary)], cwd=temp, env=env, stdin=subprocess.DEVNULL,
                                       stdout=log, stderr=subprocess.STDOUT)
        ready = False
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if process.poll() is not None:
                raise RuntimeError("服务进程提前退出")
            try:
                request(base, "/manage")
                ready = True
                break
            except (urllib.error.URLError, TimeoutError, OSError):
                time.sleep(0.15)
        check(ready, "服务未能在限时内启动")
        data_dir = home / "data"
        check((data_dir / "state.db").is_file(), "服务未在临时目录创建 data/state.db")
        check((data_dir / "agent-admin.key").is_file(), "服务未在临时目录创建管理密钥")
        check((data_dir / "agent-download.key").is_file(), "服务未在临时目录创建下载密钥")

        request(base, "/agent")
        doc = request(base, "/agent/doc")
        check(b"/api/agent/" in doc, "AI 接入文档内容不完整")

        chinese_name = "中文 文件 测试.txt"
        payload = "你好，局域网文件共享。\n".encode("utf-8")
        duplicate_payload = "这是第二个同名文件的不同内容。\n".encode("utf-8")
        encoded = urllib.parse.quote(chinese_name, safe="")
        upload_headers = {"Content-Type": "application/octet-stream"}
        created = json.loads(request(base, "/api/files?name=" + encoded, "PUT", payload, upload_headers, expected=201))
        check(created.get("name") == chinese_name, "中文文件上传名称不匹配")
        duplicate = json.loads(request(base, "/api/files?name=" + encoded, "PUT", duplicate_payload, upload_headers, expected=201))
        check(duplicate.get("name") == "中文 文件 测试 (2).txt", "同名文件未自动改名")
        downloaded = request(base, "/download/" + encoded)
        check(downloaded == payload, "共享文件下载内容不匹配")
        duplicate_encoded = urllib.parse.quote(duplicate["name"], safe="")
        check(request(base, "/download/" + duplicate_encoded) == duplicate_payload, "重名文件下载内容不匹配")

        inbox_name = "收件箱 文件.txt"
        inbox_encoded = urllib.parse.quote(inbox_name, safe="")
        inbox_data = "收件箱内容".encode("utf-8")
        inbox_created = json.loads(request(base, "/api/inbox?name=" + inbox_encoded, "PUT", inbox_data, upload_headers, expected=201))
        check(inbox_created.get("name") == inbox_name, "收件箱中文上传名称不匹配")
        inbox_listing = json.loads(request(base, "/api/inbox"))
        check(any(item.get("name") == inbox_name for item in inbox_listing.get("files", [])), "收件箱列表未包含上传文件")
        check(request(base, "/received/" + inbox_encoded) == inbox_data, "收件箱下载内容不匹配")

        spoofed = {"Host": "external.example", "Origin": "http://external.example"}
        request(base, "/manage", headers=spoofed, expected=403)
        request(base, "/api/local/admin-key", headers=spoofed, expected=403)
        request(base, "/api/inbox", headers=spoofed, expected=403)
        request(base, "/api/files?name=" + encoded, "PUT", payload,
                {**upload_headers, **spoofed}, expected=403)
    finally:
        if process is not None and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)

print("Unix 发布包冒烟测试通过（版本、页面、上传下载、收件箱、重名和 Host 权限）。")
PY
