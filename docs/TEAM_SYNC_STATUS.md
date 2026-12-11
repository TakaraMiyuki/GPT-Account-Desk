# 团队同步项目状态与下一阶段规划

更新日期：2026-12-12
适用仓库：`D:\acb\acb`（Account Desk 客户端） + `D:\acb\acb\server`（独立团队服务器）

## 一、当前状态一览

| 阶段 | 状态 | 说明 |
| --- | --- | --- |
| Phase 0 设计/评审 | 已完成（待 owner 正式回复） | `docs/TEAM_SYNC.md` 设计评审稿；VPS 只读审计基线 |
| Phase 1 服务器核心 | 已完成 | 独立 `account-desk-server`：Axum + SQLite + SSE + token 认证 + CLI |
| Phase 2 客户端状态/额度同步 | 已完成 | 团队页、设置、sidecar、后台轮询、排除列表、Team 冒烟 |
| Phase 3 凭据 E2E / 自动导入 | 未开始（下一阶段） | 团队密钥、凭据密文、完整账号自动导入、冲突/轮换 |
| Phase 4 VPS 部署 | 未开始 | 域名/ICP/443 未确认；未改安全组、未重启、未部署 |

### 代码位置与分支

- 客户端：`D:\acb\acb`，分支 `feat/team-sync`
  - `7adbf09` Document Phase 1 team sync design
  - `43614b4` Add Phase 2 team status and quota sync
  - 基于 `main` @ `2a8cfc9`（v2.0.0）；未推送、未开 PR
- 服务器：`D:\acb\acb\server`，分支 `main`，提交 `989c7b4`（独立 git 仓库）
  - 客户端仓库通过本地 `.git/info/exclude` 忽略 `/server/`，不会把服务器代码混进客户端提交
- 目录约定：项目全部位于 `D:\acb\acb`；工作区根 `D:\acb` 不放项目文件（`ops`、`zcode2pc.pem` 为用户原有内容，未动）

## 二、Phase 1 服务器已交付

### 技术栈

Rust 1.100 + Axum 0.8 + Tokio + SQLite（sqlx）+ SSE；无 Redis/Postgres/Docker。约 4,500 行，26 个文件。

### 已有能力

- Bearer token 认证；token 只存 HMAC(pepper)；管理 CLI 创建团队/令牌/撤销/列账号/备份
- 账号元数据：`remoteId`、掩码 label、plan、owner
- 观测：状态、套餐、额度窗口、重置卡、`observedAt`，latest-wins
- 事件与 SSE：`Last-Event-ID`、15s heartbeat；轮询 `/v1/events?since=`
- 保留：观测最新 + 7 天历史；事件 30 天；tombstone 30 天
- 限制：单团队 ≤500 账号、≤10 客户端；body 64KB（观测批次 256KB）；每 token 120 req/min
- 部署资产：`deploy/account-desk-server.service`、`Caddyfile`、`backup.sh`、`deploy.sh`；GitHub Actions fmt/clippy/test + musl release
- 文档：`README.md`、`docs/API.md`、`docs/DEPLOY.md`

### 服务器验证

- `cargo test`：3 个 protocol 测试 + 5 个集成测试全部通过
- `cargo clippy --all-targets -- -D warnings` 通过；`cargo fmt --check` 通过
- 本地 curl/SSE 冒烟：health、team/token、创建账号、上传观测、读取最新额度、SSE 收到 `observation.updated`、`db-backup` 成功
- Windows GNU 本地测试为 `socket2` 固定 `0.6.5`（0.6.6 在 `x86_64-pc-windows-gnu` 上会错误编译 IUCV cfg；Linux 生产构建不受影响）

## 三、Phase 2 客户端已交付

### 数据共享范围

只共享：掩码标签、套餐、Codex 连接状态、额度窗口/重置卡/重置时间、观测时间、来源成员。

不上传：密码、TOTP、备注、完整邮箱、`user_id`、本地 Codex profile/link、会话日志、用量目录。功能默认关闭。

### 客户端能力

- 独立 sidecar，不改 vault 结构：
  - `team-config.json`：安全配置（enabled、server URL、team ID、device label、share all、auto import、排除的本地 UUID）
  - `team-secrets.cache`：bearer token，vault key + HKDF + AES-256-GCM 加密
  - `team-state.cache`：最后事件 ID、最后同步时间，vault key + HKDF 加密
- Rust 后台 supervisor：解锁后运行，锁定立即停止并清空 token；5 秒轮询团队事件/账号，20 秒上传变化观测
- 首次启用有明确同意提示；全局共享 + 排除列表；排除账号立即停止上传
- 团队页：连接状态、共享账号列表（掩码/套餐/状态/额度条/owner/来源）、新账号动态、立即同步
- 设置页「团队同步」：服务器地址、团队 ID、设备标识、访问令牌（写入后不回显）、共享全部、排除列表、测试连接、保存
- 账号列表/详情：团队 badge、owner/掩码标签、从团队同步排除/恢复
- `state.view` 只增加安全投影 `team`/`teamLinks`，token 永不进入 IPC、备份或日志

### 客户端验证

- `./tools/dev.ps1 -Task Check`：**31 passed / 1 ignored**
- `./tools/dev.ps1 -Task Build`：成功
- `./tools/desktop-smoke.ps1 -Scenario Team -Port 19755`：**PASS**
  - 团队页显示 `QA Team`、`a***@example.com`、`Codex 可用`、额度条
  - 上传请求断言不含 `mock-login-password`、TOTP seed、完整邮箱、备注
  - 截图：`.qa/desktop-4ee2d9616aa0438c9ed4c4524ee4296f/team-sync.png`
- 新增 `tools/team-mock.mjs`（本地 HTTP 模拟团队服务器）和 `-Scenario Team` 冒烟场景

### 已知限制

- 客户端目前用 5 秒轮询；服务端 SSE 已实现并测试，客户端 SSE 连接尚未接入（下一步小改）
- 账号同一性目前按本机 UUID 生成 remoteId；同一邮箱在不同客户端可能产生重复共享账号——Phase 3 会改为团队密钥 HMAC 身份别名
- 功能默认关闭；没有 owner 正式合并/发布，未推送 GitHub
- **没有共享凭据**；自动导入完整账号属于 Phase 3

## 四、下一阶段规划

### Phase 3：端到端凭据共享与完整账号自动导入（下一项）

目标：新账号连同凭据自动导入团队成员的本地 vault，服务器全程看不到明文。

建议安全模型（默认方案）：

1. **团队密钥**：32 字节随机，由第一位成员在客户端生成；out-of-band 分发给成员；只存 `team-secrets.cache`，绝不发送给服务器。
2. **子密钥派生**：HKDF-SHA256(team_key) 派生 `aead_key` 与 `alias_key`；`key_version` 随轮换递增。
3. **身份别名**：HMAC(alias_key, `user\0`+user_id) 优先，否则 `email\0`+规范化邮箱；服务器只存 HMAC；`remote_id` 由 `team_id + identity_key` 确定性生成，跨客户端去重。
4. **凭据密文**：AES-256-GCM；AAD 绑定 `team_id | remote_id | revision | key_version`；服务器只存 nonce + ciphertext（base64）与 `key_version`、`revision`。
5. **版本/冲突**：创建 revision=1；更新带 `base_revision`，服务器 409 冲突；客户端提示合并，不静默覆盖。
6. **自动导入**：拉取 `GET /v1/accounts?include=secret` → 解密 → 校验 → 新建/更新本地账号；`link` 永远为空，收件人自行连接 Codex；本地已有同 email/user_id 时进入合并/冲突提示。
7. **轮换/移除成员**：revoke token + 轮换 team key + 重新加密所有共享账号；已下载的旧密文无法撤回，文档明确。
8. **同意与护栏**：首次启用必须明确同意“凭据会被团队密钥加密后上传，并自动导入其他成员的新账号”；常驻共享标识；全局共享 + 排除列表；团队密钥丢失不可恢复。

需要同步修改：

- 服务器：migration 增加 `revision / key_version / identity_key / secret_nonce / secret_ciphertext`；创建/更新 API 支持密文与 `base_revision`；`GET /accounts?include=secret`；identity_key 唯一约束；冲突响应；测试。
- 客户端：`TeamSecrets` 增加 team key/key version；凭据 bundle 加解密；身份别名/remoteId；`TeamState` 增加本地↔远程版本映射；上传创建/更新密文；自动导入/合并/冲突；团队密钥设置 UI；自动导入开关；两客户端 E2E 与安全断言。
- 前端：团队密钥生成/粘贴、key version 显示、自动导入开关、已导入/冲突状态、凭据共享同意文案。

### 客户端 SSE 升级

- 用 `GET /v1/stream` + `Last-Event-ID` 替代/补充 5 秒轮询；保留轮询作为代理缓冲/断网 fallback；心跳 15s；401 停止并要求重配。

### Phase 4：VPS 部署

现状（2026-12-12 只读审计）：Debian 13、2 vCPU、1.9GB RAM、37GB 可用、无 swap、无防火墙、无 TLS、root-only SSH、25 个待升级包、Asia/Shanghai。

部署前必须确认：

- 域名 + DNS A 记录到 `43.142.124.100`
- 大陆实例绑域名很可能需要 ICP 备案；若无，推荐 Tailscale + `tailscale cert` 私有网络，或 Cloudflare Tunnel
- 腾讯云安全组 80/443/22；修改前需用户确认
- swap、非 root 用户、SSH 加固、unattended-upgrades 重启策略
- 备份目的地/密钥/恢复演练；监控与 journald 限额

部署方式：GitHub Actions 构建 `x86_64-unknown-linux-musl` 静态二进制 → `scp` 到 `/opt/account-desk-server` → systemd 非 root 运行 → Caddy 自动 TLS → `/healthz` + 备份 cron。不在 2GB VPS 上编译 Rust。

### Owner / 上游协作

- 将 `docs/TEAM_SYNC.md` 与 Phase 2 结果发给 owner 评审；功能默认关闭，不改变本地-only 模式
- 客户端改动走 fork + PR（当前 GitHub 账号对上游只读）
- 服务器独立仓库需要创建 GitHub 仓库/远端后才能推送 CI 与 Release；本次未推送
- 发布前确认 `README`/`DEVELOPMENT` 文档、版本号与更新器流程

## 五、复现与验证命令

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

## 六、风险与待确认

1. **团队密钥是单点**：丢失则共享凭据不可恢复；泄露则全部共享凭据暴露；成员移除后旧副本无法撤回。
2. **全局共享误操作**：新账号会在用户注意前共享；首次同意、常驻标识、排除列表必须保留。
3. **ICP/域名**：大陆腾讯云公网 TLS 可能卡在备案；Tailscale 是最稳的私有网络备选。
4. **VPS 加固**：当前无防火墙/备份/TLS，root-only SSH；生产前必须加固，但安全组/重启/大版本升级先问用户。
5. **2GB 内存**：server/Caddy/SQLite 足够；禁止在 VPS 上编译，使用 CI musl；systemd `MemoryMax` 防拖垮主机。
6. **旧客户端长期存在**：API `/v1` 必须版本化；Team 功能默认关闭，不能影响本地-only 流程。
7. **隐私/合规**：服务器存储掩码/HMAC/额度属于个人信息；确认 PIPL 告知/同意/保留/删除策略，不做公网 SaaS。

## 七、下一步顺序

1. 将本文件与 `docs/TEAM_SYNC.md` 发给 owner 评审（Phase 0 收尾）。
2. 锁定 Phase 3 安全模型（团队密钥分发/轮换、冲突策略）；开始服务器 migration/API + 客户端加解密/自动导入。
3. 客户端 SSE 升级（可与 Phase 3 并行）。
4. 创建服务器 GitHub 仓库、推送 CI；准备 Phase 4 域名/ICP/安全组确认。
5. 两客户端真实 E2E + 备份恢复 + 试点，再进入正式发布。
