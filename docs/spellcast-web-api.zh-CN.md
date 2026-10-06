# 受控 Spellcast Web API

Canvas batch 上游传输固定为 `POST /api/canvas/batch?response=receipt`，请求体保持原有 `request_id/reads/operations`。成功 HTTP 响应必须是裸 `{request_id,status,targets}`，不是 `{result,board}`；只有匹配请求和完整目标集合的 `applied` 且全部目标为 `ready` 才确认应用，`proposed/dismissed` 保持未应用结果。旧上游返回包裹格式时为 `invalid_response`／未知，超过 2 MiB 时为 `response_too_large`／未知；保留回执占位，只查状态，不自动回退到另一种模式重新 POST。此变更不新增网页命令、访问权限或产品 UI。

网页沿 `transport.invoke` → 现有已认证 WS → `web/dispatch.rs`；桌面使用同名 Tauri 命令。没有新增独立 HTTP 路由。数据范围/启用条件见 [接入说明](./spellcast-web-integration.zh-CN.md)。

| 命令 | args | 行为 |
| --- | --- | --- |
| `spellcast_workbench_status` | `{}` | `{enabled,connected,environmentDisabled,connectionError?,recordWriteAvailable,sigilWriteAvailable}`；启用时只以固定项目 GET 探测现有服务，离线为 connected=false |
| `spellcast_workbench_set_enabled` | `{enabled:boolean}` | 仅保存本机持久连接开关并返回同一状态；网页必须为已批准设备，不接收 URL、凭据或启动选项 |
| `spellcast_workbench_read` | `{request:Read}` | 固定、有界查询 |
| `spellcast_workbench_mutate` | `{request:Mutation}` | 一次显式新建/编辑，持久防重 |

成功 `{ok:true,data:...}`；失败 `{ok:false,error:{code,retryable,outcomeUnknown,requestId?}}`。网页将未知/非法参数转为 invalid_request；原生参数反序列化属于外层 IPC 错误。客户端仅本地化已知码，不展示上游错误/凭据/raw request。retryable 不授权自动重发写入。

## Read 白名单

`spellcast_status/query` 保留旧返回形状，生产读取使用相同的全项目批准范围和动态连接门禁。每次调用与释放内容、状态和回执前都检查当前设备批准与开关；关闭不停止已发出的 HTTP 请求，不回滚已提交写入。已发写入在关闭/撤销后不释放内容，仍保留持久回执及客户端未知结果；重新启用/批准后只查原回执。共享 `update_app_settings` 只有连接字段的实际变更增加同一批准设备检查，无关设置权限不变。

| op | 参数 | data |
| --- | --- | --- |
| projects | 无 | `{projects:[{id,name,revision,archived}]}` |
| records | projectId/query?/status?/includeArchived? | `{view:'records',records}` |
| objects | projectId | `{view:'objects',objects}` |
| record / history | projectId/id | `{view,record/history}` |
| canvas | 无 | `{canvas:{revision,objects,items,compositions,annotations},nodes,replies}`，仅固定可见 DTO；此 GET 独立固定 8 MiB 传输预算 |
| sigils | 无 | `{sigils:[{id,title,state,revision,steps}]}` |
| sigil | id | `{sigil:{id,plan,state,revision},lights}` |
| bubble_events | since? | `{events:[{seq,kind,at_ms,bubble_id}],last_seq}`，不是存活气泡目录 |
| mutation_status | requestId | 返回缓存原 ApiReply；不能核对时仍 outcomeUnknown:true |

记录/对象/历史核对项目、ID、revision 与重复项；剥离 updated_by、actor、planning 等元数据。Canvas 剥离 messages、origin/source/context、host、提案请求和作品资源；法阵不返回 run/executor/delivery/private output。引用只作为文字返回，不抓取 URI。

protected.29 的 Canvas 读取兼容 Spellcast 0.4.28 `CanvasLayout::sync` 契约：legacy node/reply 对象的 `content_revision` 直接沿用关联节点/回复的实际版本，合法旧数据可为 0。只在相同 ID 的关联 node/reply 存在且实际版本也为 0 时接受对象版本 0；保留全部对象与原版本，不重编号、不补造 project_id。其他原生对象仍要求正数版本；关联缺失/版本不一致、重复/无效 ID、缺失/null/负数/错误类型仍拒绝整次读取，不返回部分内容。全局 Canvas 的 node/reply 不要求项目 ID，canonical 项目记录的归属验证保持原样。批注写入既有正数 anchor 约束未改，UI 对第 0 版旧内容禁用添加批注并说明原因；placement CAS 保持独立。

## Mutation 白名单

所有操作必须带调用方稳定的 requestId。浏览器先持久保留 ID，再发送。

| op | 参数 | 限定操作 |
| --- | --- | --- |
| put_record | projectId/id/expectedRevision/fields | 创建 revision=0；编辑带当前版本，窗口凭据必要 |
| canvas_batch | reads/operations | 最多 64 个操作，原子版本检查 |
| sigil_create | plan | 新建草稿，窗口凭据必要 |
| sigil_put_plan | sigilId/expectedRevision/plan | 仅草稿编辑，窗口凭据必要 |
| bubble_create | fields:{tease,title?,body?,kind?,shape?,size?,node_id?} | wait固定0，无source_id；显式在本机显示气泡 |

RecordFields 为 snake_case：title/goal/scope/status/result/boundaries/next_step/object_id?/references:[{label,uri,version}]。

Canvas operations 的字段沿用上游 snake_case：

- create `{id,content,placement?}`：仅 text/image/shape/work_record/sigil；图片只准受限 inline PNG/JPEG/WebP。
- patch_content `{id,expected_revision,fields}`：title/text/src/alt/fill。
- place `{id,expected_revision,fields}`：x/y/width/height/content_scale/z/appearance/removed。
- compose `{id,expected_revision,title?,description?,arrangement?,members}`；ungroup `{id,expected_revision}`。
- annotate `{id,expected_revision,anchor:{object_id,content_revision},text}`；remove_annotation `{id,expected_revision,removed}`。
- reads `[{kind:'content'|'presentation'|'composition'|'annotation',id,revision}]` 是原子版本读取集合。

创建记录关联卡的合成示例：

```json
{"request":{"op":"canvas_batch","requestId":"stable-call-1","reads":[],"operations":[{"op":"create","id":"record-card-1","content":{"type":"work_record","project_id":"00000000-0000-4000-8000-000000000001","record_id":"record-1"},"placement":{"x":0,"y":0}}]}}
```

SigilPlan：title/goal/repository/base_ref/location/worktree_path/materials:[{object_id,content_revision}]/open_questions/steps。步骤包含 id/title/instructions/inputs/scope/checks/depends_on/stop_when；checks 是 manual 描述或 command 的 label/argv/timeout_s。argv 仅保存为草稿数据，API 不提供运行入口。

## 冲突、防重与失败

未知 op/字段直接拒绝，不接受 url/path/headers/method/source_id/origin/bindings 等任意传输输入。固定 loopback，无代理/重定向/自动重试，请求≤1 MiB、超时5秒。只有 `WorkbenchRead::Canvas` GET 响应使用固定 8 MiB（8,388,608 字节）；其他读取、所有 POST/compact receipt 响应仍≤2 MiB，错误正文仍≤4 KiB。预算仅由私有 helper 的内部调用方选择，客户端不能指定。Content-Length 预检及流式累计均超过才拒绝，精确等于预算可继续做完整 JSON/schema/版本验证；拒绝不返回部分内容。不新增文件、HTML、shell 或模型转发。

Canvas 的较大传输预算不改变字段投影及单图片限制（仅安全 inline PNG/JPEG/WebP，base64 数据字段≤2 MiB），也不自动展开 source_table/source_skeleton/block、交互作品或私有来源/宿主字段。它不是对象数量或图片像素限制，真实浏览器渲染仍需安装后只读验收；本轮使用合成/mock，没有重新读取真实整板。记录/法阵窗口写权保持现状。

写入串行且锁后重查设备。先持久 reserve pending，随后最多一次 HTTP；同 ID/同内容返缓存，异内容冲突，pending/unknown 不重发。超时/断开/无效成功响应/取消/回执 commit 失败都保留未知；回执读取错误或缺失不能解除 pending。固定应用目录 SQLite 10,000 项后拒绝，不淘汰旧 ID。关闭页面、重开或刷新不会重放。Canvas proposed/dismissed 映射 conflict，不当作应用成功；记录/法阵沿用上游 CAS/request_id。成功响应必须满足 ID/revision/目标集合预期。

稳定码包括 disabled、invalid_request、device_unauthorized、credential_required、forbidden、not_found、conflict、idempotency_conflict、request_id_conflict、outcome_unknown、ledger_unavailable、ledger_full、upstream、invalid_response、response_too_large、unavailable、timeout。已核实的记录/法阵 CAS 与 request_id 错误虽为上游400，也做4KiB有界、完整句式及预期版本比对分类；其它写入400/422继续视为未知，不保存或透传错误正文。

两个异步 Tauri 命令使用 `Result<ApiReply,String>` 作为 IPC 外层返回，满足 State 借用参数的宏要求；内层 ApiReply 的业务错误协议不变。不能因源码修正就声称编译已通过，实际验收见接入说明。

法阵 freeze/start/dispatch/check/rerun/control、任务发送、Observer、Memory、任意 artifact/文件资源、自动外链抓取均未提供。存活泡全量目录/原位修改和桌面安全写凭据交接仍欠接口。
