# Account Desk 团队同步：目标、架构与交付结果

更新日期：2026-12-12

> 下文保留早期方案的设计背景。新版本的登录标记、角色权限、密钥轮换与增量同步以[现行设计](TEAM_SYNC.md)和[服务端协议](../server/docs/API.md)为准。验证结果和待实现功能见[团队协作路线图](TEAM_ROADMAP.md)。

## 一、希望这个系统实现的功能

### 1.1 背景

Account Desk 原本是本地优先的 Windows 账号管理工具：账号、密码、TOTP 只保存在本机加密 vault，不依赖服务器。团队协作时需要在不放弃本地加密的前提下，解决三个问题：

1. 成员之间无法实时知道某个账号现在是否可用、额度还剩多少；
2. 新账号加入后，其他人只能线下等待账号密码，无法及时使用；
3. 如果为了共享而把凭据上传到服务器，会破坏“服务器不可见明文”的安全边界。

因此目标不是把 Account Desk 改成云端账号库，而是增加一个**可选的、默认关闭的团队同步层**：状态/额度可以近实时共享，完整凭据只在团队成员之间端到端加密传输，服务器只保存密文和元数据。

### 1.2 核心功能需求

| 需求 | 期望行为 | 验收标准 |
| --- | --- | --- |
| 实时状态/额度 | 成员打开团队页即可看到其他人共享账号的连接状态、套餐、额度窗口、重置卡、观测时间和来源成员 | 5 秒级刷新；新观测在团队页可见 |
| 新账号发现 | 团队新增账号后，其他成员在团队页看到动态 | 不需要手动刷新；事件流/轮询可恢复 |
| 完整账号自动导入 | 开启后，新共享账号连同密码、TOTP、备注、标签等自动进入本地 vault | 导入后可直接在本地详情中查看密码/TOTP；不导入 Codex profile/link |
| 端到端凭据加密 | 服务器始终看不到明文凭据 | 抓包/数据库只能看到 AES-GCM 密文、nonce、revision、keyVersion |
| 全局共享 + 排除列表 | 默认共享全部账号，可按账号排除 | 排除后停止上传/导入，不覆盖该账号 |
| 冲突安全 | 本地和团队凭据不一致时不能静默覆盖 | 冲突在团队页展示，由用户选择“采用团队版本”或“保留本地并上传” |
| 默认关闭与明确同意 | 不启用时完全保持本地-only；启用和自动导入分别有同意文案 | 首次启用需勾选；关闭后停止网络同步 |
| 低资源可部署 | 能跑在 2GB 内存的 Debian 主机 | 服务器不在 VPS 上编译；systemd 内存上限；Caddy TLS |
| 轮换与移除 | 可撤销成员 token；可升级 key version 重新加密；更换团队密钥有明确影响说明 | 撤销后 401；key version 升级自动 rekey；密钥字节更换需清理旧记录 |

### 1.3 非目标

- 不做公网 SaaS、Web 管理后台、账号交易平台。
- 不共享 Codex profile/link、会话日志、本地用量目录、本地路径。
- 不在服务器保存明文密码/TOTP/备注/完整邮箱。
- 不实现系统级推送通知；先做应用内团队页与 toast。
- 不自动删除团队成员名下的账号；删除仍由 owner 或服务器管理员执行。

---

## 二、架构设计

### 2.1 总体拓扑

```text
┌─────────────────────────────┐        ┌─────────────────────────────┐
│ Client A: Account Desk      │        │ Client B: Account Desk      │
│ Tauri 2 + React + Rust      │        │ Tauri 2 + React + Rust      │
│                             │        │                             │
│ vault (AES-256-GCM+Argon2)  │        │ vault                       │
│ team-config.json            │        │ team sidecars               │
│ team-secrets.cache (sealed) │        │                             │
│ team-state.cache (sealed)   │        │                             │
└──────────────┬──────────────┘        └──────────────┬──────────────┘
               │ HTTPS REST + SSE                      │
               │ Authorization: Bearer <token>         │
               └───────────────┬───────────────────────┘
                               │
                      Caddy (TLS, SSE flush)
                               │ 127.0.0.1:8787
                 ┌─────────────▼─────────────┐
                 │ account-desk-server        │
                 │ Rust + Axum + Tokio        │
                 │ SQLite (WAL) + broadcast   │
                 └─────────────┬─────────────┘
                               │
                 ┌─────────────▼─────────────┐
                 │ SQLite                     │
                 │ teams/users/accounts       │
                 │ observations/events        │
                 │ accounts: opaque ciphertext│
                 └───────────────────────────┘
```

关键边界：

- 所有网络请求在 Rust 侧发出；WebView 只 `invoke`/`listen`，CSP 不需要放开外部 `connect-src`。
- 服务器只监听 `127.0.0.1:8787`，TLS 由 Caddy 终止。
- 团队功能默认关闭；没有配置时客户端完全不发网络请求。
- 服务器不保存 token 明文，只保存 HMAC(pepper, token)。

### 2.2 客户端设计

代码位置：`src-tauri/src/team/`

| 模块 | 职责 |
| --- | --- |
| `protocol.rs` | v2 wire 类型：TeamInfo、AccountView、Observation、SecretEnvelope、Event 等 |
| `crypto.rs` | TeamKey、HKDF 子密钥、身份 HMAC、UUIDv5 remoteId、AES-GCM 凭据包、指纹 |
| `secrets.rs` | 加密 sidecar（token/team key/state links）、掩码邮箱、remoteId 辅助 |
| `sync.rs` | 后台调度、上传、轮询、自动导入、冲突检测 |
| `stream.rs` | SSE 订阅、合并通知、锁库时取消订阅 |
| `mod.rs` | 配置/状态/命令：读取团队视图、保存配置、测试连接、排除、冲突处理 |

持久化采用独立 sidecar，不改 vault schema：

| 文件 | 内容 | 保护方式 |
| --- | --- | --- |
| `team-config.json` | enabled、serverUrl、teamId、deviceLabel、shareAll、autoImport、excluded 本地 UUID | 非敏感配置，原子写 |
| `team-secrets.cache` | bearer token、团队密钥、keyVersion、保存时的服务器地址和团队 ID | vault key + HKDF + AES-256-GCM |
| `team-state.cache` | lastEventId、lastSyncAt、本地 UUID ↔ remote/revision/keyVersion/identity/fingerprint | vault key + HKDF + AES-256-GCM |

后台 supervisor 只在 vault 解锁时运行：

1. 请求之间及写入结果前检查账号库和团队设置是否仍有效。锁定时清空缓存，旧请求的返回值不写入新会话。
2. 支持 `teamStreamV1` 时按 SSE 通知拉取，每 60 秒核对一次。旧服务端或断流时每 5 秒轮询，每 20 秒检查上传。普通编辑约 1–2 秒合并，网络恢复和手动刷新立即请求同步。每轮先核对团队 ID 和协议版本，再按需拉取，上传前核对完整账号列表。
3. 上传完成后把 `AccountView` 写入内存缓存（剥离 secret）；轮询后同样剥离 secret 再进 `TeamView`。
4. 锁定时保留磁盘 sidecar，解锁后按 generation 重新加载。旧格式可继续读取，重新保存团队设置后将凭据绑定到服务器地址和团队 ID。

前端：

- `TeamPage`：连接状态、共享账号列表、额度条、新账号动态、待解决冲突。
- `TeamSettingsCard`：服务器地址、团队 ID、token、团队密钥（生成/复制/确认）、keyVersion、共享全部、自动导入、排除列表。
- 账号详情/列表：团队 badge、“加密凭据”“已在本机”标识。

### 2.3 服务器设计

技术栈：Rust 1.100+、Axum 0.8、Tokio、SQLite（sqlx）、SSE；不引入 Redis/Postgres/Docker。

数据模型：

| 表 | 关键字段 | 说明 |
| --- | --- | --- |
| `teams` | id、name、created_at | 团队 |
| `users` | team_id、name、token_hash、token_prefix、disabled | 成员 token 只存 HMAC |
| `accounts` | remote_id、team_id、label、plan、owner_user_id、revision、key_version、identity_key、secret_nonce、secret_ciphertext、deleted_at | 元数据 + 不透明密文；`(team_id, identity_key)` 对 live 行唯一 |
| `observations` | account_id、observed_at、plan、availability、state、quota_json、online_verified_at | latest-wins；保留最新 + 7 天历史 |
| `events` | team_id、kind、account_id、payload_json、created_at | `account.created/updated/deleted`、`observation.updated`；保留 30 天 |

API（`/v1`，camelCase）：

| 方法 | 路径 | 用途 |
| --- | --- | --- |
| GET | `/v1/team` | 测试连接，返回 team/user/protocol v2 |
| PATCH | `/v1/me` | 成员自助修改团队显示名（仅展示） |
| POST | `/v1/accounts` | 创建共享账号（可带 identityKey/keyVersion/密文） |
| PATCH | `/v1/accounts/{id}` | 更新元数据/身份/密文；密文必须带 baseRevision |
| GET | `/v1/accounts?include=secret` | 快照；include=secret 才返回密文 |
| DELETE | `/v1/accounts/{id}` | owner tombstone |
| POST | `/v1/observations` | 批量状态/额度，latest-wins |
| GET | `/v1/events?since=` | 轮询 fallback |
| GET | `/v1/stream` | SSE，按团队过滤，Last-Event-ID，15s heartbeat |
| GET | `/healthz` | DB/version 健康检查 |

认证与并发：

- Bearer token；HMAC-SHA256(pepper) 存储；每 token 120 req/min。
- 同一团队任意成员可更新共享账号（凭据更新受 revision CAS 保护）；只有创建者可删除。
- 写事务使用 `BEGIN IMMEDIATE`；密文更新带 `baseRevision`，不符返回 409，不静默覆盖。
- 创建时如果 remoteId 命中同团队 tombstone，返回 409；不会自动复活，避免成员侧重新上传承已删除账号。
- 迁移在 `BEGIN IMMEDIATE` 中执行，并校验 5 个 Phase 3 列；不完整时拒绝启动而不是带病运行。

### 2.4 身份与凭据加密

密钥层次：

```text
32-byte team key (base64, user generated, never sent to server)
        │
        ├── HKDF-SHA256(salt="account-desk-team", info="account-desk-aead-v1")  → AES-256-GCM key
        └── HKDF-SHA256(salt="account-desk-team", info="account-desk-alias-v1") → HMAC identity key
```

身份与 remoteId：

```text
identity_key = HMAC-SHA256(alias_key, "email\0" + lowercase(trim(email)))   # 64 hex
remote_id    = UUIDv5(NAMESPACE_URL, "account-desk:" + team_id + ":" + identity_key)
```

- 规范身份使用邮箱，因为每个客户端都有邮箱，即使从未连接过 Codex 也能匹配。
- `previousEmail` 和 Codex `userId` 作为匹配候选，兼容改绑/旧记录。
- 客户端一旦建立 link，就沿用 link 中的 identity/remoteId，避免账号连接后身份漂移。
- 服务器只保存 HMAC，不保存邮箱明文。

凭据包 `SecretBundle`（JSON，camelCase）：

```text
schema, number, email, previousEmail, plan, availability, rebind, rebindDate,
subscriptionPurchaseDate, subscriptionPurchaseTime, twoFactor, notes, tags,
verifiedAt, updatedAt, password, totp
```

加密：

```text
AES-256-GCM(
  key   = aead_key,
  nonce = 12 random bytes,
  aad   = "account-desk-secret-v1\0" + team_id + "\0" + remote_id + "\0" + revision + "\0" + key_version
)
```

服务器只收到 `{ nonce, ciphertext }`（base64）、`keyVersion`、`revision`。AAD 绑定团队/账号/修订/密钥版本，任何一项被篡改都会导致解密失败。

版本与冲突：

- 带密文创建：`revision = 1`；无密文：`revision = 0`。
- 更新密文：必须提供 `baseRevision == 当前 revision`；成功则 revision+1。
- 客户端用 `SecretBundle` 的 SHA-256 指纹判断“本地是否修改”。
- 远端 revision 更新且本地指纹仍等于 link 基线：自动应用远端；
- 本地指纹与 link 基线不同：记录冲突，不覆盖；
- 本地没有 link 且与远端指纹不同：记录冲突，不覆盖。

### 2.5 同步流程

上传：

```text
vault accounts
  → 过滤 excluded
  → 计算 identity / remoteId / SecretBundle / fingerprint
  → 若服务器无记录：POST（带密文）
  → 若服务器有记录且 revision 与 link 一致、本地指纹变化：PATCH（baseRevision）
  → 若服务器 keyVersion 较旧且同步修订匹配，PATCH 重新加密
  → 成功：记录 link（remote/revision/keyVersion/identity/fingerprint）
  → 409：不覆盖，等待下一次轮询/冲突处理
  → 批量 POST observations（仅上传与本地账号邮箱匹配的实际观测）
```

接收通知或轮询后的自动导入流程

```text
GET /v1/team → 校验团队与协议版本
  → 仅登录标记变化 → 刷新团队信息后结束
  → GET /v1/events?since → 有事件、游标过期、缓存为空或需要核对快照时拉取账号列表
  → 有权限且开启自动导入并配置团队密钥 → 按修订批量取密文，旧版回退到 include=secret
  → 缓存剥离 secret
  → auto_import:
      新身份 + 有密文 → 解密 → 新建本地账号（编号取下一个空闲值，link 为空）
      本地已有 + link 且远端更新 + 本地干净 → 更新本地
      本地已有 + 无 link + 指纹相同 → 只建立 link
      指纹不同/本地脏 → 记录冲突（保留远端密文供用户选择）
      已删除本地账号（link 仍在）→ 不复活
      排除账号 → 完全跳过
```

冲突处理（团队页）：

- **采用团队版本**：用当前团队密钥解密远端密文，保留本地编号，覆盖本地凭据并记录 link。
- **保留本地并上传** 使用用户确认的远端修订号作为 `baseRevision`。修订号变化或服务器返回 409 时取消本次选择，等待用户重新确认。

删除与轮换：

- 本地删除账号不会删除远端共享记录（远端由 owner/管理员删除）；link 保留用于阻止自动复活。
- 只递增 keyVersion 时保留 link 和本地删除记录，用原版本的 AAD 验证旧密文，确认无冲突后再重新加密。
- 更换团队密钥字节：身份别名改变，客户端会重建共享账号；旧记录用服务器管理 CLI `account-delete` 清理。
- 撤销成员：`token-revoke`；已下载的旧密文无法撤回，文档明确。

### 2.6 安全边界与信任模型

| 数据 | 服务器可见 | 说明 |
| --- | --- | --- |
| 掩码 label、plan、owner 名称 | 是 | 用于团队列表 |
| 连接状态、额度、观测时间 | 是 | latest-wins |
| identity_key（HMAC） | 是 | 不含邮箱明文 |
| 凭据密文、nonce、revision、keyVersion | 是 | 服务器无法解密 |
| 密码、TOTP、备注、完整邮箱、previousEmail | 否 | 只在加密凭据包内 |
| token 明文 | 否 | 只存 HMAC |
| 团队密钥 | 否 | 只存在客户端 sealed sidecar |

信任模型：

- 持有团队 token 的成员可以读取团队内所有共享账号元数据和密文；这是“全局共享 + 排除列表”的产品选择。
- 持有团队密钥的成员可以解密所有共享凭据；因此团队密钥只应线下分发给可信成员。
- 服务器管理员可以删除/停用数据、读取密文和元数据，但不能解密凭据。
- 团队密钥丢失不可恢复；泄露则所有共享凭据暴露，需要立即轮换并清理旧记录。

## 三、交付与验证

| 内容 | 位置 |
| --- | --- |
| 客户端同步、加密、配置与标记 | [src-tauri/src/team](../src-tauri/src/team/) |
| 团队视图和登录提醒 | [团队视图](../src/team-view.tsx)、[标记组件](../src/team-usage.tsx) |
| 服务端、API 和迁移 | [Rust 工作区](../server/README.md)、[协议](../server/docs/API.md)、[迁移脚本](../server/migrations/) |
| 双端回归 | [运行说明](DEVELOPMENT.md#双客户端回归)、[模拟联调脚本](../tools/team-pair-smoke.mjs) |
| 部署、升级和备份 | [部署手册](../server/docs/DEPLOY.md) |

旧版试点已验证 HTTPS 接入和加密凭据自动导入。本次新增的设备、角色、登录标记和增量拉取在隔离的本地环境验证。上线前还需完成异机加密恢复、跨机器联调与长时间运行测试。
