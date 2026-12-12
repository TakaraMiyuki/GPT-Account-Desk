# 团队同步（第一阶段：状态/额度）

状态：Phase 0 设计评审稿。Phase 1/2 已实现；Phase 3 的端到端凭据共享与自动导入已在 `docs/TEAM_SYNC_STATUS.md` 记录，默认关闭、需单独同意。本文件保留最初的状态/额度共享范围。

本轮只做**状态/额度实时共享**；不共享密码、TOTP、备注、完整邮箱，也不自动导入凭据。

## 范围

共享：掩码标签、套餐、Codex 连接状态、额度窗口/重置卡/重置时间、观测时间、来源成员。

不上传：`password`、`totp`、`notes`、完整 `email`、`user_id`、`previousEmail`、`number`、标签、本地 Codex profile/link、会话日志、用量目录。

新账号：团队页显示 + 应用内通知；凭据仍线下传递。端到端凭据共享/完整账号自动导入属于 Phase 3，需单独设计与安全评审。

## 架构

```
Account Desk (Rust) ─ HTTPS REST + SSE ─ Caddy/TLS ─ account-desk-server (Axum) ─ SQLite
```

- 所有网络在 Rust 侧；WebView 只 `invoke`/`listen`，现有 CSP 不变。
- 状态/额度用 REST 批量上传，SSE 下发；断线用 `Last-Event-ID` 补拉，再退化为轮询。
- 服务器保存账号元数据、最新观测、7 天额度历史、30 天事件。

## 服务器（独立仓库 `account-desk-server`）

- Rust 1.100 + Axum + Tokio + SQLite（sqlx）+ SSE；不引入 Redis/Postgres/Docker。
- `crates/protocol` 定义 v1 wire 类型；`crates/server` 实现 API/认证/SSE/CLI；`deploy/` 放 systemd、Caddy、备份脚本。
- 认证：`Authorization: Bearer <token>`；token 只存 HMAC(pepper)；管理 CLI 只在本机运行。
- 主要接口：
  - `GET /v1/team` 测试连接
  - `POST /v1/accounts` 创建共享账号元数据
  - `PATCH /v1/accounts/{id}` 更新掩码/套餐
  - `GET /v1/accounts` 快照 + 最新观测
  - `DELETE /v1/accounts/{id}` owner/admin tombstone
  - `POST /v1/observations` 批量状态/额度，latest-wins
  - `GET /v1/events?since=`、`GET /v1/stream`（SSE）、`GET /healthz`
- 限制：单团队 ≤500 账号、≤10 客户端；body 64KB（观测批次 256KB）；每 token 120 req/min。
- 保留：观测最新 + 7 天历史；事件 30 天；tombstone 30 天。

## 客户端

不改 vault 结构；团队状态放独立 sidecar：

| 文件 | 内容 | 加密 |
| --- | --- | --- |
| `team-config.json` | enabled、server URL、team ID、device label、share all、excluded 本地 UUID | 非敏感 |
| `team-secrets.cache` | bearer token | vault key + HKDF + AES-256-GCM |
| `team-state.cache` | local UUID ↔ remote ID、last event ID、指纹、last sync | vault key + HKDF + AES-256-GCM |

- `state.view` 增加安全投影 `team`/`teamLinks`，token 永不出现；备份/恢复不含团队密文 sidecar，恢复后重新配对。
- 后台 supervisor 只在解锁时运行；锁定时取消并 zeroize。上传按指纹增量，不做 append-only outbox。
- 前端新增「团队」页与设置卡片；功能默认关闭，首次启用需明确同意“全局共享（除排除列表）”。

## 安全/隐私

- 服务器只看到掩码标签、套餐、状态/额度；没有明文身份或凭据。
- token 只存加密 sidecar；服务端 token 哈希存储；所有请求 HTTPS（本地测试允许 loopback HTTP）。
- 服务端输入不可信：校验长度/数值/时间戳；永不覆盖本地密码/TOTP/link。
- 全局共享有首次同意、常驻标识、排除列表；删除走 tombstone。

## 阶段

| 阶段 | 内容 |
| --- | --- |
| Phase 0 | 本文档、owner 评审、VPS 域名/ICP/443 确认、server 骨架 |
| Phase 1 | 服务器元数据/认证/观测/SSE/SQLite + 测试 |
| Phase 2 | 客户端同步 + Team 页/设置 + sidecar + mock smoke（默认关闭） |
| Phase 3 | 端到端凭据共享/自动导入（另行评审） |
| Phase 4 | VPS 部署、TLS、备份、监控、试点 |

## 部署前置

VPS 为腾讯云 Debian 13（2 vCPU / 1.9GB / 37GB），当前无 swap、无防火墙、无 TLS、无应用备份、root-only SSH。Phase 4 前确认：域名/ICP/443、swap、非 root、SSH 加固、unattended-upgrades 策略、备份目的地。大陆实例绑域名很可能需要 ICP；若无，回退 Tailscale 私有网络或 Cloudflare Tunnel。

## 验证

- server：`cargo fmt --check`、`cargo clippy -- -D warnings`、`cargo test`。
- client：`./tools/dev.ps1 -Task Check/Build/Smoke`；新增 Team smoke + mock server。
- 安全断言：请求不含 password/TOTP/notes/完整 email；`snapshot`/备份不含 token；锁定/401/409 分支。
