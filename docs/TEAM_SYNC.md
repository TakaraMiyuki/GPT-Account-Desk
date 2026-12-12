# 团队同步设计说明（协议 v2）

状态：Phase 1–3 已实现；完整的目标、架构、结果和限制见 [TEAM_SYNC_STATUS.md](TEAM_SYNC_STATUS.md)。本文件保留核心设计决策，便于快速评审。

## 目标

在本地优先的 Account Desk 上增加一个默认关闭的团队同步层：

- 近实时共享账号状态、套餐、额度窗口、重置卡、观测时间和来源成员。
- 可选地把新账号连同完整凭据自动导入团队成员的本地 vault。
- 凭据在离开客户端前用团队密钥做 AES-256-GCM 加密；服务器只保存密文和元数据。
- 全局共享 + 排除列表；启用同步和自动导入分别需要明确同意。
- 冲突不静默覆盖；用户可选择团队版本或本地版本。

不共享：Codex profile/link、会话日志、本地用量目录、本地路径。服务器不保存明文密码/TOTP/备注/完整邮箱。

## 架构

```text
Account Desk (Tauri/Rust)
  ├─ vault：AES-256-GCM + Argon2id
  ├─ team-config.json：非敏感配置
  ├─ team-secrets.cache：token + team key（vault key + HKDF 加密）
  └─ team-state.cache：remote/revision/keyVersion/identity/fingerprint link
        │
        │ HTTPS REST + SSE（Bearer token）
        ▼
Caddy/TLS → account-desk-server (Axum + SQLite + SSE)
```

- 网络全部在 Rust 侧；WebView 只 invoke/listen。
- 客户端 supervisor 只在解锁时运行，锁定立即停止并清空 token/团队密钥。
- 状态/额度批量上传，latest-wins；5 秒轮询，SSE 已就绪但客户端暂未接入。
- 服务器写事务 `BEGIN IMMEDIATE`，密文更新用 `baseRevision` 做 CAS，冲突返回 409。

## 数据与身份

- 服务器表：`teams`、`users`、`accounts`、`observations`、`events`。
- `accounts` 保存掩码 label、plan、owner、identityKey(HMAC)、revision、keyVersion、secret nonce/ciphertext；`(team_id, identity_key)` 对 live 行唯一。
- 身份：`HMAC(alias_key, "email\0" + normalized email)`；`remoteId = UUIDv5(team_id + identity)`。previousEmail/userId 作为匹配候选。
- 观测保留最新 + 7 天历史；事件 30 天；删除用 30 天 tombstone；创建命中 tombstone 返回 409，不会自动复活。
- 同一团队任意成员可更新共享账号；只有创建者可删除。

## 凭据加密

```text
team key (32 bytes, base64, client-only)
  ├─ HKDF(info="account-desk-aead-v1")  → AES-256-GCM key
  └─ HKDF(info="account-desk-alias-v1") → HMAC identity key

AAD = "account-desk-secret-v1\0" + team_id + "\0" + remote_id + "\0" + revision + "\0" + key_version
```

- 凭据包包含 email/previousEmail/plan/availability/rebind/notes/tags/password/TOTP 等字段。
- 服务器只收到 `{ nonce, ciphertext }`；AAD 绑定团队/账号/revision/keyVersion。
- 带密文创建 revision=1；更新必须匹配 baseRevision 后 revision+1。
- 客户端用凭据包 SHA-256 指纹判断本地是否修改；远端更新时只覆盖“本地干净”的账号。
- 冲突在团队页提供“采用团队版本 / 保留本地并上传”；后者以服务器当前 revision 为 base 上传。
- 共享账号创建者可以在团队页删除服务器记录；`canDelete` 由服务端按请求者 owner 计算。
- 团队显示名可自助修改；显示名只影响展示，权限/加密身份仍使用不可变用户 UUID。
- keyVersion 升级自动重新加密；更换团队密钥字节会改变身份别名，旧记录用 admin `account-delete` 清理。

## API

| 方法 | 路径 | 用途 |
| --- | --- | --- |
| GET | `/v1/team` | 连接测试，协议 v2 |
| PATCH | `/v1/me` | 修改自己的团队显示名 |
| POST | `/v1/accounts` | 创建账号（可带 identityKey/keyVersion/密文） |
| PATCH | `/v1/accounts/{id}` | 更新元数据/身份/密文（CAS） |
| GET | `/v1/accounts?include=secret` | 快照；include=secret 才返回密文 |
| DELETE | `/v1/accounts/{id}` | owner tombstone |
| POST | `/v1/observations` | 批量状态/额度 |
| GET | `/v1/events?since=` | 轮询 fallback |
| GET | `/v1/stream` | SSE，按团队过滤 |
| GET | `/healthz` | 健康检查 |

认证：Bearer token；服务端只存 HMAC(pepper)；每 token 120 req/min。详细字段见 [API.md](../server/docs/API.md)。

## 部署

独立服务器仓库 `server/`；静态 `x86_64-unknown-linux-musl` 二进制 + systemd 非 root、`MemoryMax=256M`，SQLite WAL + `VACUUM INTO` 备份 + age 加密。当前公网入口为 Tailscale Funnel `https://acb-vps.tail0ec9ac.ts.net`（无入站 80/443，应用层 Bearer token），详见 [tailscale-funnel.md](../server/deploy/tailscale-funnel.md)。Cloudflare Tunnel 是未来有域名/token 时的备选。VPS 为腾讯云 Debian 13（2 vCPU / 1.9GB / 2GB swap / 40GB），安全组/重启/110 个待升级包仍需维护窗口确认；详见 [DEPLOY.md](../server/docs/DEPLOY.md)。

## 验证

- server：`cargo fmt --check`、`cargo clippy -- -D warnings`、`cargo test`（3 protocol + 9 API）。
- client：`./tools/dev.ps1 -Task Check`（43 passed / 1 ignored）、`-Task Build`、`desktop-smoke.ps1 -Scenario Team`。
- Team 冒烟断言：密文上传、自动导入、冲突解决、密码明文断言、请求不含密码/TOTP/完整邮箱/备注。
- TeamLive 冒烟：真实 Windows 客户端 → Funnel → VPS → 解密自动导入，`live@example.com` 密码断言通过。

## 阶段

| 阶段 | 状态 |
| --- | --- |
| Phase 0 设计/审计 | 完成 |
| Phase 1 服务器核心 | 完成 |
| Phase 2 状态/额度同步 | 完成 |
| Phase 3 凭据 E2E / 自动导入 / 冲突处理 | 完成 |
| Phase 4 VPS 部署 | 进行中（Funnel 试点已上线；安全组/重启/升级待维护窗口） |
