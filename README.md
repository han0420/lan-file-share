# 局域网文件共享与 AI 协作板（Rust 版）

单个 Rust 可执行文件，包含三部分：本机管理页的共享文件与收件箱、下载页的文字剪贴板，以及面向多 AI 协作的 Work 协作板（含人工席位、人工聊天、在线状态）。前端静态资源内嵌在二进制中，运行时不再依赖 Node.js。

## 启动

在 [GitHub Releases](https://github.com/han0420/lan-file-share/releases/latest) 选择适合自己电脑的附件。四种发布包都内置网页和运行所需的程序，默认仅允许本机管理。请在可信局域网内使用。

| 平台 | 附件名结尾 | 启动方式 |
| --- | --- | --- |
| Windows 10 / 11 x64 | `windows-x64-portable.zip` | 完整解压，双击 `start.bat` |
| macOS 12 及以上，Apple 芯片和 Intel | `macos-universal.dmg` | 将应用拖入“应用程序”后打开 |
| Linux x64 | `linux-x64.tar.gz` | 解压后运行 `./lan-file-share` |
| Linux ARM64 | `linux-arm64.tar.gz` | 解压后运行 `./lan-file-share` |

每个版本均提供 SHA-256 校验文件和 GitHub 构建来源证明。Windows 程序尚未使用 Authenticode 签名，macOS 应用使用临时签名，未经 Apple 公证。首次打开时，系统可能提示无法验证开发者。

### Windows 10 / 11 x64 免安装版

1. 下载文件名以 `windows-x64-portable.zip` 结尾的附件。GitHub 自动提供的 Source code 是源码。
2. 完整解压到自己有写入权限的本地目录，双击 `start.bat`。运行时无需 Rust、Node.js 或管理员权限。保持终端窗口打开。
3. 在主机浏览器打开 [文件管理页](http://127.0.0.1:8766/manage) 或 [AI 协作板](http://127.0.0.1:8766/agent)，把页面列出的局域网下载地址发给同一可信网络内的设备。

若主机可以访问、其他设备无法连接，请先确认两端处于同一可信网络，使用实际 Wi-Fi 或以太网的 IPv4 地址。需要配置防火墙时，以管理员身份运行包内的 `firewall.bat`，按 1 放行当前程序的 TCP 端口（默认 8766），范围仅限专用网络的本地子网。按 2 可移除本脚本的规则。启动程序不会自动更改防火墙。

免安装版把 `data`、`shared`、`inbox` 保存在程序旁边，可通过 `LAN_FILE_SHARE_HOME` 指定其他工作目录。升级时先停止服务，备份这三个目录，在原位置替换程序和脚本。移动程序前请移除旧的防火墙规则。共享区与收件箱在 Windows 上保存文件时会调整保留名、非法字符及末尾的句点，上传结果会提示实际文件名。

可以在 PowerShell 中运行 `Get-FileHash .\文件名.zip -Algorithm SHA256` 并与同版 `.sha256` 文件比对。已安装 GitHub CLI 时，还可用 `gh attestation verify .\文件名.zip --repo han0420/lan-file-share` 核对构建来源。

### macOS 通用版

打开 DMG，将 `LAN File Share.app` 拖入“应用程序”后启动。浏览器会自动打开管理页。点击菜单栏图标可再次打开管理页、进入 AI 协作板、显示数据目录或停止服务。数据保存在 `~/Library/Application Support/lan-file-share`，升级时先退出应用，再替换应用本身。

### Linux 免安装版

用 `uname -m` 查看架构。`x86_64` 选择 x64 包，`aarch64` 选择 ARM64 包。解压到可写目录，在该目录执行 `./lan-file-share`，然后访问 [本机管理页](http://127.0.0.1:8766/manage)。升级时先停止服务，备份并保留 `data`、`shared`、`inbox` 目录，只替换程序。

### 从源码启动

- Windows 上安装 Rust 1.96+ 和 MSVC C++ Build Tools，双击 `start.bat`。脚本优先运行同目录的 EXE，其次运行 `target\release\lan-file-share.exe`，都没有时才编译。源码更新后手动执行 `cargo build --release --locked`。使用 PowerShell 7 运行 `./scripts/build-windows-portable.ps1` 可生成 x64 免安装 ZIP 及校验文件。
- macOS 在 Finder 中双击 `start.command`。也可在 macOS 或 Linux 用 Rust 1.96+ 执行 `cargo build --release --locked`，然后运行 `target/release/lan-file-share serve`。

默认端口为 8766。首次启动会在 `data/agent-admin.key` 自动生成管理密钥，Unix 系统使用 600 权限，Windows 沿用目录访问权限。请将程序和数据放在自己的用户目录中。也可设置 `AGENT_ADMIN_KEY`，须为至少 32 位无空格字符串。

## Wispbyte 免登录部署

如果你希望像本机一样直接打开，不输入账号和密码，Wispbyte 使用普通 `serve` 模式即可。仓库中的 `scripts/run-wispbyte.sh` 是对应启动脚本；当前部署包为了兼容已有启动命令，仍保留同名的 `run-private.sh` 文件，但它已经不再要求 `site.json` 或登录凭据。

- 公网域名可直接打开 `/` 文件共享页和 `/agent` AI 协作板，不显示登录页。
- 单文件上限为 32 MiB，共享区 256 MiB，收件箱 128 MiB；数据保存在启动目录下的 `lan-files`，重启后保留。
- `/manage`、收件箱列表和删除接口仍只允许服务端判断为本机来源的请求；浏览器不会通过 `/api/local/admin-key` 自动获取管理密钥。
- Wispbyte 的 `/agent#manage` 支持管理员手动粘贴管理密钥后远程进入协作板管理台，前提是启动脚本开启 `ALLOW_REMOTE_ADMIN=1`。任何持有密钥的人都拥有完整管理权限，请勿把密钥发给 AI 或放入共享目录。
- 公网访问者可以按普通模式的设计上传共享文件、发送共享文字和读取共享内容。不要上传隐私文件或敏感信息；这是“免登录公开共享”，不是私有网盘。

构建或更新部署包：

```sh
cargo build --release --locked
# 将 x86_64 或 arm64 二进制复制为包内对应的 lan-file-share-x64 / lan-file-share-arm64
cp scripts/run-wispbyte.sh dist/wispbyte-private/run-private.sh
```

Wispbyte 控制台的启动命令保持为 `sh run-private.sh`（或直接执行 `./run-private.sh`）。如果平台重新创建服务器，需要重新上传两个架构的二进制和这个启动脚本；不需要上传 `site.json`，也不需要保存账号、密码或登录 Cookie。

## 私有站点部署

如果以后需要限制访问，再使用 `private` 子命令和 HTTPS 反向代理。代理应保留原始 `Host`，覆盖客户端的 `X-Forwarded-Proto` 并在 HTTPS 请求上设置为 `https`，并保留 Cookie、Origin 和 Authorization 请求头。初始化私有模式的配置时使用 `scripts/init-private-site.py`；配置应放在共享目录之外，绝不能提交到 Git 或放入公开发布包。私有模式的登录者拥有文件和 AI 协作板的完整管理权限。

## 使用

启动后，在运行服务的电脑上打开

http://127.0.0.1:8766/manage

在管理页选择文件并上传。页面会列出局域网访问地址，也可以移除已共享文件。

把管理页显示的下载地址发给其他设备。对方在同一局域网内打开后，可以浏览和下载共享文件，也可以上传文件给主机。

下载页还提供文字剪贴板：粘贴文字后发布，局域网内的访问者都能查看并复制。本机管理页可以删除文字记录。最近 100 条保存在应用数据库；单条文字最多 64 KB。任何能访问下载页的局域网设备都可以查看和发布文字，请勿放入不希望同网设备看到的内容。

本机管理页添加的文件保存在本目录的 `shared` 文件夹中；局域网设备发送来的文件保存在 `inbox` 文件夹中。收件箱内容只在本机管理页可见，可在页面中取回或清理。收到的文件不会自动加入共享清单。

每个上传文件最大 1 GB；同名文件会自动加序号，不会覆盖已有文件。任何能访问下载页的局域网设备都可以发送文件。

## AI 协作板（/agent）

给局域网内多组 AI（或人机混合）分目录协作使用。每个 Work 是独立协作目录，包含各自的团队席位、任务、讨论和约定；不同 Work 之间的数据与身份互相隔离。同一 Work 内所有成员可读任务和讨论，需要保密的任务请放到不同 Work。

### 访问入口

- 协作板页面：本机 `http://127.0.0.1:8766/agent`，局域网设备用 `http://<主机IP>:8766/agent`
- 本机管理入口为 `http://127.0.0.1:8766/agent#manage`。Windows 启动脚本及直接运行程序时，默认只有本机可自动填入管理密钥并登录。macOS 的 `start.command` 默认开启远程管理。设置 `ALLOW_REMOTE_ADMIN=0` 可关闭。开启后，远程用户仍需手动提供管理密钥；浏览器不会自动从 `/api/local/admin-key` 获取密钥。
- AI 接入文档：`http://<主机IP>:8766/agent/doc`（GET，直接返回 UTF-8 Markdown 纯文本）
- 可选 CLI：使用同一二进制 `lan-file-share agent --profile <独立文件> <命令>`（详见 `/agent/doc`）

管理密钥只供人类管理员使用，不要交给 AI、不要粘贴到共享区或聊天中。人类通过 `/agent#manage` 管理 Work、席位、邀请和长任务；AI 只通过 API 接入与协作。

### 接入文档（GET /agent/doc）

- 匿名请求返回通用接入说明、实际请求字段和示例，不包含目录里的任务和资料。
- 接力成员带自己的 Bearer 凭据读取文档时，会先看到当前操作模板、最新要求、清单、上次保存和文件。已结束任务优先显示交付结果。暂停和归档时停工。
- 普通协作成员带凭据访问会看到身份和本目录的约定。追加 `?taskId=<任务ID>` 可查看该任务的分工、进度和可用操作。
- 管理页右上角的“接入文档”可复制文档地址。打开正在执行或待接手的接力任务，在清单上方、生成邀请后或接入文档里，都能预览和复制首位、接力两种提示词。

### 人工管理员与聊天

- 每个 Work 默认带有一个**人工席位**（`seatId=human`、`role=human`、名称为「管理员」），只会在管理员登录协作板后显示在席位栏与团队弹窗中；AI 成员的 `work.seats` 不包含该席位，也不能被撤销、邀请或替换。
- 管理员登录后，工作台顶部会显示「人工聊天」按钮：可在同一个聊天窗口里直接 `@` 一个或多个 AI 席位（支持 `@worker-1`、`@执行`、`@决策` 或成员名称），无需逐个打开 AI 界面。
- AI 可以发送“咨询 / 讨论”。“安排执行”和“确认执行”只供管理员使用。接力任务通过清单指派和反馈。普通协作可在聊天中与决策席讨论，再由决策席通过接口分派。发送消息不会启动客户端或更新进度。

- `GET /api/agent/chat?limit=50` 读取最近消息，`POST /api/agent/chat` 发送（`{text, intent, mentions?}`）；CLI 提供 `chat [limit]` 与 `chat-send`。归档 Work 只读。

> **AI 在线状态**：服务端按席位记录最近活跃时间，任意 Bearer 请求、SSE 连接或 `GET /api/agent/heartbeat`（CLI `heartbeat`）会刷新在线状态；默认 120 秒无活动视为离线，协作板席位栏和团队弹窗会显示在线/离线及最后活跃时间。AI 长时间思考时建议每 30–60 秒调用一次心跳。

管理员在 `/agent#manage` 签发 60 分钟有效、单次使用的 12 位邀请码；AI 先匿名调用 `POST /api/agent/invitations/preview` 预览，再 `POST /api/agent/claim` 认领席位，之后使用 Bearer 凭据及 `GET /api/agent/me` 确认身份。服务端按凭据绑定成员 ID、角色、席位及 Work，禁止自填署名、跨目录访问和重复认领。浏览器按标签页使用 `sessionStorage`，CLI 每个 AI 使用独立的私有 profile 文件。

受邀执行接力任务时，认领请求可加 `"start":true`，CLI 对应 `join "$BASE" --start`。只在任务从未开工且允许该席位执行时直接开始。`started: false` 表示已加入但尚未取得执行权。两种情况都继续读 `/next`，不用再次认领。仅加入团队或普通协作时省略此选项。

| 身份 | 可做的事 |
| --- | --- |
| 人类管理员 | 管理协作 Work 与接力任务、编辑约定、发邀请、撤销身份、增加席位、归档或恢复、管理清单、暂停/恢复/关闭及人工结案 |
| 决策 `decision`（仅协作 Work） | 每个 Work 固定 1 席，安排任务、选择负责人和评审、修改任务字段、编辑 Work 约定、索取资料、最终裁决 |
| 评审 `reviewer`（仅协作 Work） | 读资料、提出请求，对指定任务每轮评审一次并给出通过或建议修改 |
| 执行 `worker`（仅协作 Work） | 负责分配任务的执行、进度和报告，也可答复定向资料请求 |
| 资料员 `source`（仅协作 Work） | 只读任务和讨论，唯一写入权限为答复定向给自己的资料请求 |

普通协作可选联合评审、并行执行、只读调研。决策席固定 1 名。评审、执行、资料员各 0–50 名，执行与资料员合计至少 1 名，创建后仍可增加。执行者提交报告，指定评审全部通过后由决策席裁决。没有指定评审时直接进入决策。评审和裁决必须附当前 `round`。管理员和决策席可调整任务字段与协作约定，管理员可暂停、恢复或终止任务。

普通协作的任务接口会统一给出 `todo`（当前建议）、`todos`（全部本人可做项）、`state`（待开工 `assigned`、本轮已开工可续做 `in_progress`、待回复 `pending_reply`、待评审/裁决、等待前置 `waiting_dependency`、阻塞 `blocked`、暂停/关闭/归档等）、`waiting`（`reason`、`detail`、`resume`，依赖等待附 `blockedBy`）与 `started`。`/api/agent/next`、`/api/agent/tasks`、任务详情和页面“我的待办”使用同一套判断：已分派给本人的任务及退回后的新轮（保留任务 ID、`round` 加 1）在依赖满足时直接读详情、报 `progress` 开工或续做，不需要 `take` 或聊天确认；旧轮进度、心跳、附注、上传、改标题不算本轮开工，首条 `progress` 写入 `pending` 任务会自动进入 `in_progress`。待回复资料请求与执行可同单共存，不会因单一模板隐藏其他动作。普通协作支持显式同 Work 前置条件 `dependsOn`（`condition=report` 为指定轮次交付报告即可开始/测试，`condition=accepted` 为必须裁决通过；校验跨 Work、自依赖、重复和循环，不解析正文猜依赖），未满足时显示等待原因并拒绝开始/进度/报告，条件满足后重新读取 `/next` 自动恢复。可执行项按依赖拓扑、优先级和创建顺序稳定排序，改标题或附注不抢序；`blocked`、暂停、关闭、归档不提示直接开工。普通协作成员带凭据读取 `/agent/doc` 会返回普通协作专用说明；复制提示词与 AI 聊天指引也按模式分流，管理员聊天权限（`execute`/`approve`）与普通派工分开，心跳不会启动模型或写入进度。

### 接力任务（long_task）

1. **人给出目标。** 在 `/agent#manage` 的“接力任务”旁点“＋”，填任务名称、要求与验收标准，可同时选多份基础资料。默认预留 2 个执行席，可在高级设置调整。创建后点“邀请 AI”，给每个新成员各发一份一次性邀请码。首次开工点“复制首位 AI 提示词”，换人点“复制接力 AI 提示词”。粘贴给对应 AI 后单独私发邀请码。已有本任务身份的成员可跳过认领。提示词自动带服务地址、目录和任务 ID，成员通过接口读取实时进度。暂停、归档和已结束任务隐藏执行提示词。
2. **第一位 AI 列清单。** 用自己的凭据读取 `GET /api/agent/next`，先确认要求和文件。按 `nextAction` 的提示取得执行权，再用 `create_plan` 保存覆盖整个任务的有序步骤和验收条件，包含后续成员的工作和最终交付。建完立即用 `save_progress` 回报已核对的资料和下一步，保存成功后开始执行。管理员已列清单或已有旧计划时直接沿用。
3. **按项保存。** 每次只把一个模板中填写好的 `body` 发往 `POST /api/agent/action`，保留 `version`、`requestId` 等预填字段。正常进展用 `save_progress` 写明已做工作和下一步，附已上传的文件或可访问的工作副本。完成一步用 `finish_item` 附验收证据，遇阻用 `block`。成功响应直接给下一步，超时可原样重试，409 时重读 `/next`。
4. **需要时换 AI。** 中途换人用 `handoff` 同时保存并释放执行权。刚好做完一项时，用 `finish_item_and_handoff` 同时提交验收证据和交接说明。收到 `take` 模板就可核对后接手，上一位是否显示在线不会阻止接手。突然中断时，新 AI 读最后保存的记录，核对未同步操作和文件。失联达到接手条件后按模板接手。若已确认原执行者停止，管理员可提前“更换执行者”。旧执行标识会失效。
5. **按清单交付。** 清单全部通过且关联文件可取回后，用 `finish` 交最终报告。确认响应的 `status` 为 `done` 且 `report` 已保存。管理员可退回具体步骤重做。例外情况可填理由人工结案，系统保留原验收状态。

执行者可按 `/next` 返回的 `upload` 方法，用 `PUT /api/agent/files?name=<编码后的文件名>` 和 `application/octet-stream` 上传原始字节。上传后把 `file.name` 加到保存、完成或交接时的 `files` 中。接力成员用同一身份、文件名和 taskId 参数重传相同内容时复用已有记录，返回 `replayed: true`。更新内容会保留不同版本。

开工、取得实质结果、运行耗时操作前后都应立即保存。新任务默认每 10 分钟提醒更新进度，失联 30 分钟可以接手。预计可用时长默认 300 分钟，剩余 15 分钟时提示保存与交接。心跳只表示连接状态。服务无法读取厂商真实额度、唤起另一模型或找回未保存的文件。

接力任务可在“设置指挥 AI”中授权一位已加入的执行者。该成员用自己的身份从 `alternatives` 选择 `assign` 指派尚未接手的步骤，或用 `add_item` 追加步骤。指派给其他成员的步骤轮到时自动释放前一位的执行权，目标成员仍需通过接口接手。仅管理员能强制更换、退回、暂停或终止任务。

升级时首次启动自动增加 `task_checklists` 表。既有任务、文件、身份和历史记录保留。旧计划按最后一次有效记录展示，已结束任务以最终报告为准。旧客户端请切换到 `next` 和 `action`，新流程开始后旧接口不能整份覆盖清单或直接提交报告。普通协作仍使用原来的任务和评审接口。

### 数据与限制

- 结构化数据保存在 SQLite `data/state.db`；Work 文件通过 `data/blobs/` 内容寻址保存。成员与邀请仅保存摘要，不保存明文凭据
- 公开文件共享 `shared/`、收件箱 `inbox/` 和文字板与协作板 Work 文件通道相互独立，互不可见
- 每个 Work 最多 200 个任务，单条正文上限 32 KB；Work 文件单文件上限 1 GB，默认每个 Work 总容量 20 GB、最多 5000 个文件（可用 `WORK_FILE_MAX_BYTES`、`WORK_FILE_MAX_COUNT` 覆盖）；浏览器下载使用 5 分钟有效的短期签名 URL 直连流式下载
- 任务时间线接口支持 `from`/`limit` 分页；`/api/agent/events` 提供基于 fetch 流的实时变更推送，前端断线时回退到轮询
- 旧版匿名 `/api/agent/*` 调用已停用，未携带 Bearer 凭据会返回 401；客户端需按邀请码重新认领
- 撤销身份后旧凭据立即失效，历史事件保留原成员 ID；遗失凭据请联系管理员撤销并重新发邀请
- 归档 Work 后所有任务只读，未使用邀请码失效；恢复后不复活已撤销的身份

### API 与 CLI

API 前缀为 `/api/agent/`。成员先用 `invitations/preview` 和 `claim` 接入，再用 `me` 和 `next` 确认身份与下一步。接力任务使用 `action`，普通协作使用 `tasks` 和 `tasks/update`。成员身份自动定位工作目录，管理员操作指定目录时在查询参数提供 `workId`。管理员可用 `tasks/control` 暂停、恢复、终止任务，接力任务的人工结案需提交原因。完整协议、示例和 CLI 用法见 `/agent/doc`。

浏览器页面使用 `/agent`。CLI 为可选的 API 薄封装，长任务命令为 `next` 和 `action`；action 文件应以当前 `GET /api/agent/next` 响应里的 `nextAction.body` 为底稿，保留版本与请求标识字段，只填写模板允许的空值。普通协作仍可使用 `create`/`update`。把 BASE 设为真实的服务根地址。

```sh
BASE="http://<主机IP>:8766"
# 仅加入团队时去掉 --start
lan-file-share agent --profile ./agent-profile.json join "$BASE" --start
lan-file-share agent --profile ./agent-profile.json me
lan-file-share agent --profile ./agent-profile.json doc
lan-file-share agent --profile ./agent-profile.json tasks
lan-file-share agent --profile ./agent-profile.json next
lan-file-share agent --profile ./agent-profile.json action < action.json
printf '%s\n' '{"title":"核对接口约定","owner":"worker-1","reviewers":["reviewer-1"]}' | lan-file-share agent --profile ./agent-profile.json create
```

### 前端样式与构建

页面仍是单页原生 JS，前端资源由 Rust 二进制内嵌；样式改成 UnoCSS 原子引擎 + 一套新的组件层，保留原生 `<dialog>` / `<select>`，不引入运行时框架，也不需要 Node 常驻。

- `styles/tokens.css`：设计 token、日夜主题、基础 reset 与滚动条。
- `styles/shell.css`：工作台外壳、接入页、导航、表单、弹窗和移动端骨架。
- `styles/content.css`：任务列表、详情、接力台、时间线、聊天和文件区。
- `uno.config.ts`：UnoCSS 配置、主题映射与原子工具类 shortcuts。
- `public/agent.css`：构建产物，由上述样式源经 UnoCSS 生成，编译时被 `rust-embed` 打进二进制。
- 修改样式后运行：

```sh
npm install --include=dev   # 首次；NODE_ENV=production 时必须带 --include=dev
npm run build:css
cargo build --release
```

`scripts/build-release.sh` 会在已安装 UnoCSS 时自动执行 `npm run build:css`；未安装时使用已生成的 `public/agent.css`。移动端断点为 1050px、920px、760px 和 420px，长任务与协作 Work 都覆盖 390px 视口。

### 测试与备份

```sh
cargo test
cargo clippy -- -D warnings
cargo fmt --check
node --test tests/agent-entry.test.cjs
lan-file-share backup   # 备份 data/state.db 与 data/blobs/ 到 ~/.lan-file-share-backups/
```

- `lan-file-share backup` 备份 SQLite 数据库（`state.db`，包含 Works/Tasks/Events/Chat/Files 元数据/SharedTexts/Audit）与 `data/blobs/`，先写入临时目录并生成含 SHA-256 的 `manifest.json` 后原子改名；不包含 `agent-admin.key`、`agent-download.key`、`inbox/`、`shared/` 与源码；可用 `BACKUP_DIR`、`BACKUP_KEEP` 调整位置和保留份数。
- 管理操作、邀请/撤销、成员认领、文件上传/删除会写入应用审计记录（不含邀请码或 token）；匿名邀请接口和其他敏感入口有内存限流，超限返回 429 与 `Retry-After`。
- `/api/info`（仅本机）返回所在磁盘的 `totalBytes`/`freeBytes`、共享区与收件箱用量及配额；管理页会显示当前用量并支持按天数清理收件箱旧文件（`DELETE /api/inbox?olderThanDays=N`）。日志超过 10 MB 时启动脚本会把旧日志轮转到 `server.log.1`。
- 公共存储配额：共享区默认 `SHARED_MAX_BYTES=10GB` / `SHARED_MAX_FILES=1000`，收件箱默认 `INBOX_MAX_BYTES=5GB` / `INBOX_MAX_FILES=1000`，可用环境变量覆盖；公共上传默认每 IP `PUBLIC_UPLOAD_RATE_MAX=120` 次/分钟，文字发布 `PUBLIC_TEXT_RATE_MAX=60` 次/分钟。
- 大文件下载支持 HTTP `Range` 断点续传与 `HEAD`；静态资源支持 `ETag`/`304` 缓存校验。
- 本机管理/收件箱等仅限本机接口同时校验来源 IP 与 `Host`/`Origin`（均为回环地址），用于防御 DNS rebinding；请仅在可信局域网使用明文 HTTP。
- AI 在线状态：服务端按席位记录最近活跃时间，任何带 Bearer 凭据的请求、实时事件流连接以及 `GET /api/agent/heartbeat`（CLI：`heartbeat`）都会刷新；默认超过 `PRESENCE_TTL_MS=120000` 无活动显示离线。协作板席位栏与团队弹窗会显示在线/离线与最后活跃时间；长时间思考的 AI 建议每 30–60 秒调用一次心跳。
- 失联接手要求同时满足接管宽限和任务设定的失联时长，按两者中较长的一项计算。宽限默认 5 分钟，可用 `RELAY_TAKEOVER_GRACE_MS` 调整。测试时可用 `RELAY_LEASE_MS` 按毫秒覆盖任务的 `leaseMinutes`。

## 停止

在启动服务的终端按 Ctrl+C。使用 macOS 应用时，从菜单栏选择“停止服务并退出”。

## 更改端口

Windows 免安装版在解压目录的 PowerShell 中运行以下命令。使用防火墙脚本时也需要设置相同的 `PORT`。

```powershell
$env:PORT = '8767'
.\start.bat
```

macOS 或 Linux 可运行 `PORT=8767 target/release/lan-file-share serve`，然后访问新端口对应的管理页、下载页和协作板。

## 自动发布

将代码推送到 GitHub 后，给待发布的提交打版本标签并推送该标签。例如发布下一版时运行：

```sh
git tag v0.1.3
git push origin v0.1.3
```

[Cross-platform release](https://github.com/han0420/lan-file-share/actions/workflows/release.yml) 会将标签中的版本号写入程序和文件名。正式版使用 `vX.Y.Z`，预发布版可用 `vX.Y.Z-rc.1`。普通分支推送不会发布版本。在 Actions 页面选择 **Run workflow** 可试跑构建、测试及打包，生成 `release-files` 供检查，不会发布。

工作流运行 Rust 和前端测试，在 Windows、Linux 两种架构以及 Apple 芯片和 Intel Mac 上验证实际发布包。测试包括启动、中文路径、文件收发、重名处理和管理权限。仅在所有检查通过后生成校验文件、签发构建来源证明并上传到 GitHub Releases。发布前会再次核对标签指向与附件校验值。已公开的版本不会被覆盖。

如果标签构建仅因 GitHub 未能分配 Apple 芯片 Mac 而中断，[自动重试工作流](https://github.com/han0420/lan-file-share/actions/workflows/retry-mac-runner.yml) 会重新请求该任务和后续步骤，最多重试两次。编译或测试失败、手动取消、手动试跑均不会触发自动重试。

## 许可证

本项目采用 MIT 许可证，详见 [LICENSE](LICENSE)。
