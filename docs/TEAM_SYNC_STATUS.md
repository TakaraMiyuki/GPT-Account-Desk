# Account Desk 团队同步：目标、架构与交付结果

更新日期：2026-12-12

状态：Phase 1–3 已实现并通过本地/端到端验证；Phase 4 已通过 Tailscale Funnel 完成公网接入，真实 Windows 客户端到 VPS 的加密自动导入已通过。Cloudflare Tunnel 仍是无域名/token 时的备选。

- 客户端：`D:\acb\acb`，分支 `feat/team-sync`
- 服务器：`D:\acb\acb\server`，独立 git 仓库，分支 `main`
- 两个仓库的提交都只在本地，尚未 push；服务器仓库尚未创建 GitHub 远端

---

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
| 低资源可部署 | 能跑在 2GB 内存的 Debian 13 腾讯云 VPS | 服务器不在 VPS 上编译；systemd 内存上限；Caddy TLS |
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
| `sync.rs` | 后台 supervisor：上传、轮询、自动导入、冲突检测、SSE 预留 |
| `mod.rs` | 配置/状态/命令：读取团队视图、保存配置、测试连接、排除、冲突处理 |

持久化采用独立 sidecar，不改 vault schema：

| 文件 | 内容 | 保护方式 |
| --- | --- | --- |
| `team-config.json` | enabled、serverUrl、teamId、deviceLabel、shareAll、autoImport、excluded 本地 UUID | 非敏感配置，原子写 |
| `team-secrets.cache` | bearer token、团队密钥、keyVersion | vault key + HKDF + AES-256-GCM |
| `team-state.cache` | lastEventId、lastSyncAt、本地 UUID ↔ remote/revision/keyVersion/identity/fingerprint | vault key + HKDF + AES-256-GCM |

后台 supervisor 只在 vault 解锁时运行：

1. 每秒检查 generation/解锁状态；锁定立即 `stop()` 并清空 token、团队密钥、状态缓存。
2. 每 20 秒或收到 `request_sync` 时上传变化；每 5 秒轮询事件/账号。
3. 上传完成后把 `AccountView` 写入内存缓存（剥离 secret）；轮询后同样剥离 secret 再进 `TeamView`。
4. 锁定时不清除磁盘 sidecar，解锁后按 generation 重新加载。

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
  → 若服务器 keyVersion 较旧：PATCH 重新加密
  → 成功：记录 link（remote/revision/keyVersion/identity/fingerprint）
  → 409：不覆盖，等待下一次轮询/冲突处理
  → 批量 POST observations（只对已存在/已创建的账号）
```

轮询与自动导入：

```text
GET /v1/events?since → 有事件或缓存为空/自动导入开启
  → GET /v1/accounts?include=secret（仅自动导入 + 团队密钥）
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
- **保留本地并上传**：把本地账号标记为 forced，下一次上传携带 `baseRevision = 服务器当前 revision`；成功后清除冲突并记录新 link；409 时清除 forced，重新进入冲突。

删除与轮换：

- 本地删除账号不会删除远端共享记录（远端由 owner/管理员删除）；link 保留用于阻止自动复活。
- 只递增 keyVersion：保留账号快照、清空 link，下一次上传按服务器 revision 重新加密。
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

### 2.7 部署架构（Phase 4）

```text
GitHub Actions (x86_64-unknown-linux-musl)   [CI 待推送]
  → scp 到 /opt/account-desk-server
  → systemd (accountdesk, MemoryMax=256M, ProtectSystem=strict)
  → 127.0.0.1:8787
  → Tailscale Funnel（出站连接，Tailscale 边缘 TLS）
  → SQLite WAL + VACUUM INTO 备份 + age 加密 + 本地异机副本
```

当前入口是 Tailscale Funnel `https://acb-vps.tail0ec9ac.ts.net`，VPS 不需要开放入站 80/443；应用层 Bearer token 是唯一鉴权。Cloudflare Tunnel 是未来有域名/token 时的备选。详见 [../server/deploy/tailscale-funnel.md](../server/deploy/tailscale-funnel.md)。

VPS 现状（2026-12-12 只读审计）：Debian 13、2 vCPU、1.9GB RAM、37GB 可用、无 swap、无防火墙、无 TLS、root-only SSH、25 个待升级包、Asia/Shanghai。

当前已用 Tailscale Funnel 绕过域名/ICP 和入站 443；后续仍需确认安全组 22、SSH 加固、110 个待升级包/unattended-upgrades 策略、备份异机轮转和恢复演练。安全组、重启、大版本升级、数据库变更必须先获得用户确认。

---

## 三、取得成果

### 3.1 阶段状态

| 阶段 | 状态 | 说明 |
| --- | --- | --- |
| Phase 0 设计/评审 | 完成 | `docs/TEAM_SYNC.md` 设计稿；VPS 只读审计 |
| Phase 1 服务器核心 | 完成 | Axum + SQLite + SSE + token 认证 + CLI |
| Phase 2 客户端状态/额度 | 完成 | 团队页、设置、sidecar、轮询、排除列表、Team 冒烟 |
| Phase 3 凭据 E2E / 自动导入 | 完成 | 团队密钥、密文、身份去重、revision 冲突、自动导入、冲突处理 UI |
| Phase 4 VPS 部署 | 进行中 | Funnel 已上线；静态二进制/systemd/备份完成；未改安全组、未重启 |

### 3.2 已交付能力

**服务器**

- 团队/成员/token 管理 CLI：`team-create`、`token-create`、`token-revoke`、`account-list`、`account-delete`、`db-backup`。
- 账号元数据、最新观测/额度、事件、SSE、`include=secret`。
- identity 唯一约束、revision CAS、tombstone 拒绝重建、客户端 deleted 集合、按团队隔离 SSE。
- 请求体/字段校验、密文大小限制、每 token 限流、观测/事件保留策略。
- 部署资产：systemd、Caddyfile、deploy/backup 脚本、CI。

**客户端**

- 独立 sidecar，不改 vault schema；token/团队密钥 sealed。
- 成员可自助修改团队显示名；权限仍按不可变用户 UUID，显示名不参与鉴权/加密。
- 默认关闭；启用/自动导入分别同意；全局共享 + 排除。
- 5 秒轮询；20 秒上传；锁定立即停止并清空敏感内存。
- 团队页：状态、额度、来源、新账号动态、待解决冲突。
- 设置页：团队密钥生成/复制/确认、keyVersion、自动导入、排除列表。
- 冲突处理：采用团队版本 / 保留本地并上传。
- 团队页支持创建者从团队删除共享记录（本地账号和成员已导入的副本不会被远程删除）。
- 账号详情/列表：团队、加密凭据、已在本机标识。

**测试工具**

- `tools/team-mock.mjs`：有状态 mock（team/accounts/secret/revision/events/observation）。
- `tools/desktop-smoke.ps1 -Scenario Team`：合成 vault → 密文上传 → 自动导入 → 冲突解决 → 密码明文断言。

### 3.3 验证结果

| 检查 | 结果 |
| --- | --- |
| 客户端 `dev.ps1 -Task Check` | **41 passed / 1 ignored**（前端 build + fmt + Rust tests） |
| 客户端团队模块 | **16 个测试**：密文/AAD、上传无明文、自动导入、冲突不覆盖、删除不复活、key version rekey、强制本地上传 |
| 客户端 `dev.ps1 -Task Build` | 成功（Windows x64 release） |
| Team E2E 冒烟 | **PASS**：密文上传、自动导入、冲突“采用团队版本”、密码解密断言、请求无明文泄漏 |
| TeamLive 冒烟 | **PASS**：真实 Windows 客户端 → Funnel → VPS → 解密自动导入 → 团队删除 |
| 显示名 UI 验证 | **PASS**：客户端改名 → 团队页显示新名字 → 恢复原名 |
| 服务器 `cargo test` | **3 protocol + 9 API**：密文/identity/revision、tombstone 拒绝重建、SSE 跨团队隔离、显示名权限 |
| 服务器 fmt / clippy | `cargo fmt --check`、`cargo clippy -D warnings` 通过 |

冒烟证据：`.qa/desktop-*` 下的 `team-sync.png` 和 `team-mock-requests.jsonl`（断言请求中不含 password/TOTP/完整邮箱/备注）。

部署侧已验证：VPS 静态 musl 二进制启动、`/healthz` 返回 v2、账号创建/观测/SSE 事件、加密备份 `PRAGMA integrity_check=ok`、备份私钥异机保存、服务重启后健康；公网 Funnel 的 health/ready/账号/观测/SSE/删除全部通过。

### 3.7 Phase 4 当前进度（2026-12-12）

| 项目 | 状态 |
| --- | --- |
| `/etc` 与包状态备份 | 完成（`/root/predeploy-20261212-102726`） |
| 2GB swap + swappiness | 完成 |
| `accountdesk` 系统用户/目录权限 | 完成 |
| Rust 1.100 + musl 构建 | 完成（2 分 06 秒，8.5MB static-pie） |
| systemd 服务 | 已启用并运行，MemoryMax=256M |
| `/healthz` / 账号 / 观测 / SSE | 通过 |
| journald 200M 限额 | 完成 |
| age 加密备份 + 每日 03:30 cron | 完成，已做完整性校验 |
| 备份私钥 | 已复制到本机并删除 VPS 副本 |
| 当前备份异机副本 | `C:/Users/boing/account-desk-backups` |
| cloudflared 2026.12.0 | 已安装，未配置；作为未来备选 |
| Tailscale Funnel | 已开启，`https://acb-vps.tail0ec9ac.ts.net` |
| 公网 health/ready/API/SSE | 通过 |
| 真实客户端 TeamLive | 通过（加密自动导入） |
| 安全组 / 重启 / 110 个待升级包 | 未改，等待维护窗口确认 |

### 3.4 代码位置

- 客户端：`D:\acb\acb`，分支 `feat/team-sync`
  - Phase 3 提交：`Add Phase 3 encrypted team credential sync`
  - 基于 `main` @ `2a8cfc9`（v2.0.0）；未推送、未开 PR
- 服务器：`D:\acb\acb\server`，分支 `main`
  - Phase 3 提交：`Add end-to-end encrypted credential sync`
  - 独立 git 仓库；客户端 `.git/info/exclude` 忽略 `/server/`

### 3.5 已知限制

- Phase 4 公网入口为 Tailscale Funnel；Cloudflare Tunnel/自有域名尚未配置。
- 服务器 GitHub 远端未创建、未 push；客户端也未 push/PR。
- 客户端仍是 5 秒轮询；服务器 SSE 已就绪并按团队隔离，但客户端 SSE 连接尚未接入。
- Phase 2 旧共享记录使用本机 UUID remoteId 且没有 identityKey；Phase 2 未部署，因此没有做自动迁移。
- 更换团队密钥字节会改变身份别名，旧共享记录需要管理员 `account-delete` 清理；只递增 keyVersion 会自动 rekey。
- 冲突处理是账号级的“团队版/本地版”二选一；没有字段级合并。
- 从团队删除只删除服务器共享记录；其他成员已经自动导入的本地副本需要各自删除。
- 团队密钥丢失不可恢复；成员泄露密钥需要轮换并清理旧记录。
- 任意持有 token 的成员可读取全部密文（设计如此）；当前没有只读/管理员角色区分。

### 3.6 剩余工作与阻塞

| 事项 | 状态 | 阻塞/下一步 |
| --- | --- | --- |
| Cloudflare Tunnel（可选） | 未做 | 需要完整子域名 + Tunnel token；Funnel 已可先用 |
| 两客户端真实试点 | 部分 | 单客户端 TeamLive 已通过；第二个客户端需加入同一团队 |
| 安全组/重启/110 个待升级包 | 未动 | 需要单独维护窗口确认 |
| GitHub 服务器仓库/CI 推送 | 未做 | 需要用户确认远端与推送授权 |
| 客户端 SSE | 未做 | 可用现有 5 秒轮询；SSE 作为优化 |
| Phase 2 旧数据迁移 | 未做 | Phase 2 未部署，暂不需要 |
| 团队密钥字节轮换自动清理 | 部分 | 已提供 admin `account-delete`，客户端不自动删除 |


---

## 四、复现与验证命令

```powershell
# 客户端
cd D:\acb\acb
./tools/dev.ps1 -Task Check
./tools/dev.ps1 -Task Build
./tools/desktop-smoke.ps1 -Scenario Team -Port 19755

# 服务器（使用客户端仓库内的便携工具链）
cd D:\acb\acb\server
powershell -NoProfile -ExecutionPolicy Bypass -Command ". ..\tools\rust-env.ps1; cargo test"
powershell -NoProfile -ExecutionPolicy Bypass -Command ". ..\tools\rust-env.ps1; cargo clippy --all-targets -- -D warnings"
```

服务器快速启动：

```powershell
Copy-Item deploy\server.toml.example server.toml
# 编辑 server.toml：database 路径 + token_pepper（openssl rand -hex 32）
cargo run -- --config server.toml admin team-create --name "My Team"
cargo run -- --config server.toml admin token-create --team <team-id> --name "Alice"
cargo run -- --config server.toml serve
```

---

## 五、风险与决策记录

1. **团队密钥是单点**：丢失不可恢复；泄露则全部共享凭据暴露；成员移除后旧副本无法撤回。
2. **全局共享误操作**：新账号会在用户注意前共享；首次同意、常驻标识、排除列表必须保留。
3. **ICP/域名**：大陆腾讯云公网 TLS 可能卡在备案；Tailscale/Cloudflare Tunnel 是备选。
4. **VPS 加固**：当前无防火墙/备份/TLS，root-only SSH；生产前必须加固，安全组/重启先问用户。
5. **2GB 内存**：server/Caddy/SQLite 足够；禁止在 VPS 上编译，使用 CI musl；systemd MemoryMax 防拖垮主机。
6. **协议版本**：已升级到 v2；新客户端拒绝 v1 服务器，避免把凭据发给不理解密文的旧后端。
7. **写权限**：同团队任意成员可更新共享账号，revision CAS 防覆盖；只有 owner 可删除。
8. **隐私/合规**：服务器存储掩码/HMAC/额度/密文属于个人信息；确认 PIPL 告知/同意/保留/删除策略，不做公网 SaaS。
