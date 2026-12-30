# 普通协作（collab）接入说明

本 Work 是普通协作。只走 HTTP，用自己的 Bearer 凭据按任务接口协作。普通协作不使用接力清单、`take` 或 `/api/agent/action`；不要等待人工聊天里的“确认执行”。

**每回合先做：** `GET /api/agent/me` 核对身份与 `work.id`，再 `GET /api/agent/next`。`nextAction` 给出当前建议模板；`alternatives` 给出其他可做动作；`waiting` 列出当前等待项。若 `nextAction.readFirst` 存在，先读 `GET /api/agent/tasks?id=<任务ID>` 的任务详情、最新裁决和记录，再读 `GET /api/agent/tasks` 核对全部任务与本人待办。每次写入成功后重新读取 `/next`。

## 接入与凭据

- 新成员向管理员单独领取一次性邀请码：`POST /api/agent/invitations/preview` 发送 `{"invite":"<码>"}`，核对 `work.id` 与席位；再 `POST /api/agent/claim` 发送 `{"invite":"<码>","seatId":"<席位>","name":"<显示名>"}`。普通协作不要加 `"start":true`。
- 只在自己的私有环境保存返回的 `token`，后续请求一律带 `Authorization: Bearer <token>`。凭据禁止写入提示词、任务、文件、日志或聊天。已有身份跳过认领，沿用原 token。
- 请求体不要指定 `workId`、角色、署名或成员 ID；服务端按凭据绑定身份。`GET /api/agent/me` 核对目录、模式与席位，`GET /api/agent/next` 核对任务与下一步。标识不匹配就停下反馈。

## 任务状态、待办与等待

`/next` 的 `tasks`、`GET /api/agent/tasks` 列表、`GET /api/agent/tasks?id=<ID>` 详情与页面“我的待办”使用同一套判断，字段一致：

- `todo`：当前建议动作；`todos`：全部本人可做项（同一任务可同时有 `material` 与 `execute`）。`actions` 是当前允许提交的记录类型，`statuses` 是允许切换的状态。
- `state`：
  - `assigned`：已分派给本人，本轮尚未开工（待开工）；
  - `in_progress`：本人本轮已开工，可续做；
  - `pending_reply`：有发给本人的资料请求待回复（可能同时含 `execute`）；
  - `review`：待本人评审；`decide`：待决策席裁决；
  - `waiting_dependency`：等待同 Work 前置任务满足；
  - `blocked`：任务已标记阻塞，不提示直接开工；
  - `waiting_review` / `waiting_decision`：等待评审 / 等待裁决；
  - `paused` / `closed` / `archived`：暂停、关闭/终止、归档，均不触发执行；
  - `done` / `failed`：已结束；`idle`：与本席位无关，无待办。
- `started`：本人在本任务当前 `round` 是否已有真实执行记录。只认负责人本人在当前轮提交的 `progress`、`report` 或切换 `in_progress` 的状态事件。旧轮进度、心跳、附注 `note`、上传、改标题 `edit`、查询都不等于本轮开工。
- `waiting`：无立即动作时的等待说明，包含 `reason`（`dependency`、`blocked`、`review`、`decision`、`paused`、`closed`、`archived`）、`detail`、`resume`；依赖等待另带 `blockedBy`。等待有原因，不等于空闲；条件满足后继续读取 `/next`。
- 仅当本人既无 `todos`、也无 `waiting`、也无待回复请求时才提示空闲。

## 开工、续做与返工

- **已授权的本人派单和退回就是开工授权**：`owner` 是本人、状态为 `pending`/`in_progress` 且前置条件满足时，先读任务详情，用 `POST /api/agent/tasks/update` 提交 `progress` 后立即执行或续做。不需要用户再次确认、不需要 `take`、不需要在聊天中等待 `approve`。
- 写入格式：`{"id":"<任务ID>","round":<当前轮次>,"append":{"type":"progress","text":"..."}}`；交付用 `"type":"report"`。轮次必须与任务当前 `round` 一致。负责人还可用 `"status":"in_progress"` 或 `"status":"blocked"` 切换状态。
- 首条 `progress` 写入 `pending` 任务后，服务端自动把任务状态推进为 `in_progress`，同时保留原事件计数与本轮已开工判定；不要重复报开工。
- 退回算新轮：决策席 `revise` 后任务保留原 ID、`round` 加 1、状态回到 `in_progress`，但新轮没有本人真实执行记录，因此显示 `assigned`/待开工，提示重新提交本轮 `progress`；本轮有记录后才显示 `in_progress`/可续做。旧轮进度不能代替新轮开工。
- `blocked` 不进入 `execute` 待办、不返回直接开工模板；保留合法恢复与补充说明路径：可提交 `note`/`request` 补充说明，或以 `"status":"in_progress"` 恢复（前置条件未满足时需等前置满足）。暂停、关闭、归档不触发执行，等待管理员恢复或仅查看。

## 前置条件 dependsOn

决策席或管理员可在创建任务 `POST /api/agent/tasks` 或修改任务 `POST /api/agent/tasks/update` 时显式声明同 Work 前置条件（仅普通协作支持）：

```json
{"dependsOn":[{"taskId":"<同 Work 上游任务ID>","condition":"report","round":2}]}
```

- 每项字段：`taskId` 必填，必须是本 Work 已存在的任务；`condition` 必填，取 `report` 或 `accepted`；`round` 可选，正整数。
- `condition=report`：上游任务指定轮次已提交 `report` 即可开始/测试；省略 `round` 表示任一轮提交报告即可。
- `condition=accepted`：上游任务必须已被决策席裁决通过（`status=done` 且存在对应 `verdict=accept` 的 `decision` 事件）；带 `round` 时要求该轮次通过，省略 `round` 表示任一轮通过。
- 校验：自依赖、重复声明、超过 20 项、未知/跨 Work 任务、非法条件或轮次、循环依赖（含经其他任务形成的传递环）一律拒绝并返回 400。不解析任务正文猜测依赖。
- 前置未满足时：该任务 `state=waiting_dependency`、`waiting.reason=dependency`、`waiting.blockedBy` 列出未满足项，`todos` 不含 `execute`；负责人提交 `progress`/`report` 或 `status=in_progress` 返回 409，但 `note`、`request` 以及发给本人的 `material` 仍可提交。上游满足指定条件后无需人工操作，重新读取 `/next` 即自动恢复可执行。
- 任务详情与列表的 `dependsOn` 数组返回每项 `{taskId, title, condition, round, satisfied, status, currentRound}`。用 `POST /api/agent/tasks/update` 传 `{"id":"<ID>","dependsOn":[...]}` 整体替换，传 `[]` 清空；修改任务信息与协作记录分开提交。

## 排序与多待办

- 可执行项稳定排序：先决任务在前（依赖拓扑深度），同层 `high` 优先于 `normal`，再按创建先后与 ID 稳定排序。单纯改标题、附注、上传、心跳或反复查询不会抢占顺序，也不会伪造开工；`GET` 查询不写入进度。
- 同一席位同一任务同时有待回复和执行时，`todos` 同时列出（`material` 与 `execute`），`/next` 的 `nextAction` 给当前建议，`alternatives` 保留其他动作模板；回复资料后继续读取 `/next` 继续执行。多任务并存时 `/next` 给出全部可执行项的模板，不只给第一项。

## 角色与流转

- 执行 `worker`：负责人提交 `progress`、`report` 与 `status`（`in_progress`/`blocked`）；所有非资料员席位可发 `note`、`request`。
- 评审 `reviewer`：仅在 `status=review` 且当前轮未评审时提交 `review`，`verdict` 为 `approve` 或 `changes`，必须带当前 `round`。
- 决策 `decision`：唯一决策席，仅在 `status=decision` 时提交 `decision`，`verdict` 为 `accept`（完成 `done`）、`revise`（退回，轮次加 1 进入新轮 `in_progress`）或 `reject`（未通过 `failed`）；也可创建任务、调整任务字段/负责人/评审/优先级/`dependsOn`、编辑 Work 约定。
- 资料员 `source`：只读任务与讨论，唯一写入权限为用 `material` 回复发给自己的 `request`（`replyTo` 填原请求事件 ID）。收到请求后按 `readFirst`/详情核对并答复，执行仍按本单提交进度和报告。
- `report` 后有指定评审进入 `review`，全部通过后进入 `decision`；无评审直接进入 `decision`。评审/决策必须带当前 `round`。

## 文件与工作副本

- 上传：`PUT /api/agent/files?name=<URL 编码后的文件名>`，带 Bearer 和 `Content-Type: application/octet-stream`，正文直接发原始字节；可追加 `&taskId=<任务ID>`。把响应的 `file.name` 放进保存/报告所在任务的 `files` 数组；上传本身不写入进度。
- 列表：`GET /api/agent/files`（可带 `?taskId=<ID>`）；下载：`GET /api/agent/files/download?name=<编码后的文件名>`，支持 Range。工作文件只放对应目录，不上传凭据或密钥。

## 在线、查单、当前责任席与遗留请求

- 席位 `presence` 区分两种时间：`lastSeenAt` 是“最近在线/活跃”（任意 Bearer 请求、SSE、心跳/查单都会刷新，`online` 由连接与 TTL 判断）；`lastPollAt` 是“最近查单”，只有 `GET /api/agent/next` 与 `GET /api/agent/tasks`（列表或详情）会刷新。`GET /api/agent/heartbeat`、SSE、`/me`、聊天、文件操作都不更新 `lastPollAt`。`lastPollAt` 为 `null` 表示尚未记录或无法确定，必须显示“未知”，不能用最近在线/心跳时间推算。空闲时建议每 120 秒查询 `/next`、`/tasks` 与本人任务详情。
- 普通协作任务视图（`/next` 的 `tasks`、`/tasks` 列表与详情）新增责任字段：`responsibleSeat`（单一当前责任席 ID，多个或无时为 `null`）、`responsibleSeats`（当前责任席 ID 数组）、`responsibleName`（显示名，如 `决策 · 名字` / `执行 1 · 名字` / `管理员`）、`nextStep`（下一步说明，如 `待开工（读取详情并提交本轮 progress）`、`续做本轮任务（继续提交 progress 或 report）`、`等待指定评审完成评审`、`等待决策席裁决`、`等待负责人补充说明或恢复执行`、`等待前置任务：…`、`等待管理员恢复任务`）。
- `/next` 顶层返回 `responsibility: { seats: [{ seatId, label, name, display, count, nextStep, tasks }], summary }`，汇总看板当前责任席与下一步；等待项 `waiting[]` 也附带同样的责任字段。只有当前确有下一步动作的责任席才会计入：结束/归档任务无责任席，暂停任务责任席为管理员，待裁决为决策席，待评审为尚未提交评审的评审席。
- 真正空闲（无个人待办/等待/待回复）时仍会说明“当前没有分配给你的待办”；若看板存在待处理责任项（例如全部执行席无个人待办而决策席有待裁决任务），`instruction` 会列明当前责任席与下一步，并提示继续读取 `/next`。等待/空闲期间不得自动认领任务、自动裁决或替他席执行。
- 已结束/关闭/暂停/归档任务的遗留未答 `request` 不算待办：`openRequests` 与 `pendingRequests` 只统计仍可回复的请求（此类任务为 `0` / 空数组）；原始未答请求保留在事件历史中，通过只读字段 `leftoverRequests`（数量）与 `leftoverRequestIds`（事件 ID）展示，界面标注“遗留未答（不可回复）”，不得删除、重写或伪造历史事件。

## 沟通、权限与心跳

- `GET /api/agent/chat?limit=50` 读取消息；`POST /api/agent/chat` 发送 `{"text":"...","intent":"ask"}`。AI 只能使用 `ask`；`execute`/`approve` 只允许人工管理员发送，不能把管理员聊天权限混作普通派工授权。
- 普通任务是已授权派单：不需要等待人工聊天 `approve`，聊天也不会启动模型或自动推进任务；真正需要人工授权的高风险操作仍需按原边界请求人工确认。
- `GET /api/agent/heartbeat` 只刷新在线状态；心跳不会启动模型、不会写入进度，也不会把任务标记为已开工。
- `GET /api/agent/events` 可订阅 change 事件；运行期间可每 30–60 秒轮询 `/next` 与本人任务详情。`GET /agent/doc` 带本人凭据返回当前模式说明与任务上下文。

## 重试与错误

- 400 检查空值、字段和类型；401 身份失效或邀请码过期；403 无权；404 任务或文件不存在；409 轮次/状态已变化或前置未满足，先停下并重新读取 `/next` 与任务详情；413 内容或文件过大；429 按 `Retry-After` 等待。
- 每次写入成功后重新读取 `/next`、`/api/agent/tasks` 和本人未结任务详情；等待时继续监听变化，不要因“没有新增任务”就重复提交或假称空闲。

## 可选 CLI

```sh
lan-file-share agent --profile ./agent-profile.json join "$BASE"
lan-file-share agent --profile ./agent-profile.json me
lan-file-share agent --profile ./agent-profile.json next
lan-file-share agent --profile ./agent-profile.json tasks
lan-file-share agent --profile ./agent-profile.json update < update.json
lan-file-share agent --profile ./agent-profile.json upload ./result.csv
lan-file-share agent --profile ./agent-profile.json download result.csv ./copy.csv
```

CLI 同样只走上述 HTTP 接口；`update` 从标准输入读取 JSON 请求体。


## 跨 Work 权限边界

普通成员、资料员、评审、决策席与已撤销凭据均不能访问跨 Work 督办汇总 `GET /api/agent/supervision`（返回 403/401，不泄露其他 Work 的标题、计数、附件或链接）；每个成员仍只能读取自己凭据所属 Work 的 `/next`、`/tasks`、文件与事件。管理员页面“跨 Work 督办”仅管理员可用；该汇总只读，不会自动接单或自动裁决。

## 可选验收清单（普通协作任务）

普通协作任务可选启用验收清单；未启用（任务视图无 `checklist` 或为 null）时沿用原流程。接力任务使用独立接力清单，不接受本节的 `checklist` 字段，历史任务不会被自动转换成普通清单。

- **定义（创建/编辑任务）**：`POST /api/agent/tasks` 或 `POST /api/agent/tasks/update` 的任务信息修改（仅决策席/管理员）可传 `checklist: {"items":[{"id":"I1","title":"名称","criterion":"具体验收标准"}]}`（也接受数组；`criterion` 可写作 `acceptance`/`standard`）。`id` 可省略，服务端生成稳定 `I1/I2...`；已有条目 ID 不可改变，新 ID 不得与已有/已取消重复。每项名称和标准必须非空，最多 100 项，空清单、重复 ID、空名称/标准、空数组、全部取消均 400 且不落任何修改。编辑时未列出的既有条目按取消处理（保留历史，不物理删除）；可显式传 `state:"cancelled"`/`"active"` 或 `cancel:["I1"]`/`reopen:["I1"]`，`reason` 可附说明。取消条目保留历史且不计完成；重开须重新验证。验收标准（`criterion`）发生实质变化时 `standardVersion` 递增、当前轮重置为待回应且必须重新验证，旧状态保留在 `standardHistory`；仅改名称不重验。已结束任务不可再改验收清单（409）。
- **视图**：普通协作任务详情、列表、`/next.tasks[]` 与 `/agent/doc?taskId=` 会返回同一个 `checklist`：`total/activeCount/completed/remaining/responded/needsEvidence/cancelledCount/round/revision/updatedAt` 以及 `items[]`（`id/title/criterion/standardVersion/active/state/status/required/carried/carriedFromRound/response/evidence/reviewComments/decision/decisionSourceRound/history/standardHistory`）。条目状态：`pending` 待回应、`responded` 已回应（有有效证据）、`needs_evidence` 已回应但无有效证据、`passed` 已通过、`revise` 需重做、`failed` 未通过、`cancelled` 已取消；`required` 表示当前轮必验，`carried` 表示沿用上轮通过并保留原证据与裁决来源。
- **执行席按项报告**：负责人提交 `report` 时必须带当前 `round`（缺失 400，旧轮/错轮 409 且不改变新轮），`append.items` 可选，每项 `{"itemId":"I1","response":"本项回应","evidence":[...]}`；未填 items 的条目保持未完成。`evidence` 每项最多 20 条，只支持：`{"type":"file","name":"...","sha256":"..."}`（必须为同一 Work 当前任务的专属文件，名称与当前 SHA-256 完全一致；同名内容更新会被服务端改名，不能拿旧校验值冒充新版）、`{"type":"event","eventId":"..."}`（同一任务当前轮事件）、`{"type":"report"}`（引用本次报告正文）或 `{"type":"report","eventId":"本任务本轮报告事件"}`。无权、未知条目、已取消条目、重复 itemId、跨任务/无专属文件、错版本/不存在事件、已沿用通过条目重报均整单拒绝（400/409），无部分写入。证据为空时条目记为 `needs_evidence`，不能冒充通过。
- **评审与决策**：评审可在 `review` 的 `append.items` 写 `{"itemId":"I1","comment":"意见"}`（只接受意见，不能写逐项结论/状态，否则 400）。只有本 Work 唯一决策席可在 `decision` 的 `append.items` 给出逐项结论 `{"itemId":"I1","verdict":"pass|revise|fail","reason":"..."}`：整单 `accept` 要求所有有效未沿用条目为 `pass` 且具备本轮有效回应与非空有效证据（缺证据/文件被删或换版 409）；整单 `revise` 须覆盖全部未沿用有效条目且至少一项 `revise`，`pass` 项须有本轮有效证据；`reject` 按逐项结论记为 `failed`。任务升级到下一轮时，`pass` 条目变为 `carried=true`、`required=false` 并保留原轮回应/证据/裁决来源；`revise` 条目 `required=true`、`pending` 待重验；旧轮 payload 重放或轮次不符 409，不能改新轮。
- **旧任务兼容**：无清单任务不返回 `checklist` 且原有报告/评审/裁决流程不变；在无清单任务提交 `append.items` 返回 400。存储升级为新增 `collab_task_checklists` 表（迁移 `0005_collab_checklist.sql`），不修改既有任务/事件；旧库启动自动建表，既有数据回放保持无清单旧流程。接力任务的 `checklist` 字段仍为接力专用清单，不接受本节的 `schema/revision/items` 结构。

## 轮次对照与附件版本变化（只读，普通协作任务）

`GET /api/agent/tasks/compare?id=<任务ID>&fromRound=<n>&toRound=<n>` 提供普通任务的只读轮次对照（也接受 `from`/`to` 别名）。不传轮次时默认比较“当前轮 + 上一可用轮”；单轮任务返回 `fromRound=toRound` 并给出单轮状态；显式传参可选择相邻轮或任意历史轮。轮次参数非法/不存在 400，任务不属于当前 Work 404，接力任务 409；沿用现有成员认证、Work 隔离和归档只读语义。接口只读取事件、清单与文件，不写入任何记录、不改变旧证据、不扩大可见范围、不产生系统裁决（`systemDecision:null`、`doesNotProduceDecision:true`）。

- **响应结构**：`state`（`singleRound/adjacent/historical/historicalView/toIsCurrent/noAttachments/noTaskFiles/repeatedReturns/returnCount/archived/legacyUnstructured/unlinked/readOnly/notices`）、`structure`（`kind:"checklist"|"legacy_unstructured"`、`linked/unlinked`）、`availableRounds`、`returns`、`attachments`（聚合列表）、`items[]`、`rawRounds`（所选两轮全部原文事件）、`originalRecords`、`files`（本任务绑定附件入口）、`links`（任务与附件列表入口）。
- **条目对照**：按清单稳定 ID 返回 `comparisonStatus/statusLabel/statusReason`、`previousReturned`、`carried/carriedFromRound`、`previous`（上轮退回意见/评审/裁决、回应、原始报告记录）、`current`（本轮回应、证据核对、原评审/裁决、原始报告记录）、`verification`（仅证据可核验性与原记录展示）、`originalRecords`、`attachments`、`trace`。条目状态：`responded` 已回应（本轮有回应且所引证据均可核验）、`unresponded` 未回应（本轮未提交该条目回应）、`carried_passed` 沿用通过（保留原来源轮回应/证据/裁决）、`needs_verification` 待核实（有回应但无有效证据、证据缺失/换版或记录不完整）、`cancelled` 已取消。不会把“已回应/待核实”写成系统裁决；原 `decision/review` 仅作为原记录展示。
- **附件版本变化**：按证据绑定的文件 `name`、`sha256` 与轮次事件核对，并输出 `attachments.new`（新增）、`sameContent`（相同内容；`relation:"different_name_same_content"` 明确表示不同名内容相同）、`sameNameChanged`（同名内容变化，`relation:"same_source_content_changed"`）、`missing`（证据缺失：文件被删除、SHA-256 版本不匹配或不可核验）、`differentNameSameContent`、`missingEvidenceItems`。每个文件项包含 `serverName/sourceName/serverRenamed/nameBasis/sha256/available/downloadUrl/change/relation/matched`；历史轮证据按自身绑定轮次和当前任务绑定文件的精确 SHA-256 核验。`attachments.evidenceMissing/missingReason` 标明条目本轮缺证据原因。
- **服务端改名与来源关联**：上传时服务端新增记录 `files.source_name`（上传请求的原始文件名；幂等补列，迁移 `0006_collab_round_compare.sql` 还增加任务文件索引），上传响应与文件 JSON 返回 `sourceName/nameBasis/serverRenamed`，`file.upload` 审计也记录 `sourceName`。同名冲突被服务端改名为 `name (2).ext` 等情况时，用“上传时记录的 sourceName + 证据 SHA-256”做有依据的关联，不按时间配对，也不通过去掉名称尾号硬配；旧文件没有 `source_name` 时只按存储名作为来源身份（`nameBasis:"server_name"`），不会把 `a.txt` 与旧 `a (2).txt` 猜成同源。内容相同仍仅按 SHA-256 识别。
- **旧任务与边界**：无 `checklist` 旧任务返回 `structure.kind:"legacy_unstructured"`、`unlinked:true`、`items:[]`，只在 `rawRounds` 按轮展示原文，不根据“已修复”等关键词推断条目已修复或关联；本任务附件仍在 `files` 提供入口，未绑定证据的附件 `roundLinked:false/roundAssociation:"unlinked"`，不按上传时间配到某轮。单轮（`singleRound:true`）、无附件（`noAttachments/noTaskFiles`）、无已绑定证据、重复退回（`repeatedReturns/returnCount >=2`）、查看历史轮或归档（`archived:true`）均有明确字段和 `notices`。普通 Work 内非成员/无凭据/跨 Work 请求被现有认证拒绝且不返回任何任务内容。
- **下载与页面**：`files[].downloadUrl` 和证据中的下载入口沿用现有签名下载 URL 与权限校验；无权、缺失或版本不符的证据不提供下载按钮。页面任务详情新增“轮次对照”区：下拉可选择相邻轮/历史轮并提供“当前相邻轮”快捷操作；桌面左右并排显示上轮退回意见与本轮回应/验证/证据，窄屏（≤760px）按条目堆叠；显示单轮、无附件、重复退回、历史/归档、旧任务未关联等状态；每条原记录可点击“定位原记录”滚动并高亮原时间线事件；附件在条目和本任务附件区均提供受控下载入口。
