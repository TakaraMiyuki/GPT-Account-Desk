# 团队同步设计说明（协议 v2）

客户端和[配套服务端](../server/README.md)分别构建。功能范围、验证结果和限制见[团队协作路线图](TEAM_ROADMAP.md)。早期设计记录见[阶段交付说明](TEAM_SYNC_STATUS.md)。

## 目标

在本地优先的 Account Desk 上增加一个默认关闭的团队同步层：

- 近实时共享账号状态、套餐、额度窗口、重置卡、观测时间和来源成员。
- 可选地把新账号连同完整凭据自动导入团队成员的本地 vault。
- 凭据在离开客户端前用团队密钥做 AES-256-GCM 加密；服务器只保存密文和元数据。
- 状态、登录标记、加密凭据上传与自动导入可以分别设置。旧设置仍沿用原先的凭据共享范围。
- 托管绑定成功或桌面邮箱核对完成后，只上报团队账号 ID。每位成员保留最后上报的选择，允许同号多人。旧客户端可能提前上报，标记不代表实时登录或任务状态。
- 冲突不静默覆盖；用户可选择团队版本或本地版本。

不共享：Codex profile/link、会话日志、本地用量目录、本地路径。服务器不保存明文密码/TOTP/备注/完整邮箱。

## 邀请新成员

1. 服务器升级至数据库版本 5，支持 `teamInvitesV1`。所有者或管理员在「团队 → 邀请成员」选择权限、有效期和人数，生成并私下发送邀请码。默认普通成员、24 小时、限 1 人。邀请码只在生成时显示，关闭后可查看使用次数或撤销。
2. 新成员在尚未配置团队的客户端打开「团队 → 加入团队」，粘贴邀请码，核对服务器地址与团队 ID，填写显示名，选择是否同步登录标记，然后确认加入。团队地址、团队 ID 和新设备令牌会自动配置。服务端在同一事务内扣减名额并创建成员与设备。
3. 「高级设置」默认折叠。新配置默认勾选同步登录标记、共享全部账号、发送加密凭据和自动导入完整账号。排除列表默认为空，登录标记自动关联。已保存的选择保持不变。加入时可调整共享范围，邀请码不含团队密钥。未配置密钥时只同步状态和标记。收发完整账号需要另行配置团队密钥并确认共享范围。观察者和状态协作员不能读取完整凭据。
4. 邀请新成员会创建新的身份。已有成员在另一台电脑使用时，请管理员为原身份添加设备。撤销邀请不会移除已经加入的成员。禁用或降级邀请人至非管理角色后，其余邀请自动失效。

## 架构

```text
Account Desk (Tauri/Rust)
  ├─ vault：AES-256-GCM + Argon2id
  ├─ team-config.json：非敏感配置
  ├─ team-secrets.cache：token + team key（vault key + HKDF 加密）
  ├─ team-state.cache：远端关联、同步基线和登录标记对应关系
  └─ team-save.pending：加密的未完成保存批次，下次解锁时自动恢复
        │
        │ HTTPS REST + SSE（Bearer token）
        ▼
Caddy/TLS → account-desk-server (Axum + SQLite + SSE)
```

- 网络全部在 Rust 侧；WebView 只 invoke/listen。
- 客户端 supervisor 只在解锁时运行，锁定立即停止并清空 token/团队密钥。
- 每轮同步先请求 `GET /v1/team` 核对团队 ID 和协议版本，再拉取变更。修改显示名和删除共享记录前也会核对身份。
- 解锁后，支持 `teamStreamV1` 的服务端通过 SSE 通知变化。登录标记通知只刷新团队信息，账号与额度事件按游标追赶。建立连接或重连后重新读取快照，空闲时约每 60 秒核对一次。团队页显示当前接收方式。
- 旧服务端或长连接不可用时，约每 5 秒检查团队信息、标记和事件，每 20 秒核对快照和待上传变更。长连接恢复后自动切回实时通知。连续相同的额度观测会跳过。未连接 Codex 的导入副本不会覆盖团队额度。
- 导入、编辑、状态变更、连接或断开 Codex、写入新额度后，约 1–2 秒合并一轮上传检查。解锁、联网恢复、保存团队配置、修改共享排除项、修改显示名、删除团队记录、选择“保留本地并上传”和点击“立即同步”会请求提前执行一轮。调度器每 200 毫秒检查本地信号。连续失败后按 5、10、20、40、60 秒退避，主动请求可提前重试。
- 本人标记单独异步上报，不等待下一次上传。上报失败不拦截登录，也不重放旧选择。只打开详情、取消确认、取消授权、绑定失败或刷新额度都不会改标记。后台检查由本机账号选择和间隔控制。
- Codex 额度采集默认每 5 分钟一次，也可选择每 10 分钟或关闭自动刷新。开启时，客户端每 15 秒和回到前台、网络恢复时检查是否到期。缺少额度或额度重置不会提前触发采集，检查失败后至少间隔 15 分钟才自动重试。关闭后仍可手动刷新。团队刷新只同步已有观测。
- 客户端分别判断 `memberUsageV1`、`secretBatchV1` 和 `teamStreamV1`。缺少对应能力时，分别停用标记、沿用 v2 全量凭据请求或回退到轮询。支持批量读取时，只按修订获取所需密文。
- 保存设置时，令牌和团队密钥绑定到服务器地址与团队 ID。更换任一项需重新填写令牌，启用自动导入还需填写新团队的密钥。
- 服务器写事务 `BEGIN IMMEDIATE`，密文更新用 `baseRevision` 做 CAS，冲突返回 409。

## 数据与身份

- 服务器表：`teams`、`users`、`devices`、`accounts`、`member_usage`、`observations`、`events`。
- `accounts` 保存掩码 label、plan、owner、identityKey(HMAC)、revision、keyVersion、secret nonce/ciphertext；`(team_id, identity_key)` 对 live 行唯一。
- 身份：`HMAC(alias_key, "email\0" + normalized email)`；`remoteId = UUIDv5(team_id + identity)`。previousEmail/userId 作为匹配候选。
- 观测保留最新 + 7 天历史；事件 30 天；删除用 30 天 tombstone；创建命中 tombstone 返回 409，不会自动复活。
- 观察者可查看状态。状态协作员还可写自己的标记和额度观测。普通成员可以维护账号与密文并删除自己创建的记录。管理员与所有者可删除同队记录。CLI 支持按设备发放和撤销令牌。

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
- 恢复旧账号库前，把与上次同步基线不一致的已关联凭据标记为待核对，持久化后再替换账号库。即使修订号没变也重新比对，存在差异时暂停上传。只发送凭据的客户端只获取版本信息，可选择保留本地，采用团队内容前需启用自动导入。
- 编辑器保留打开时的账号版本。保存前在同一把锁内校验，状态或凭据已改变时保留表单并提示重新核对。额度观测变化不会阻止编辑。
- 新凭据包保留停用起点和人工复核结果。旧包缺少停用起点时优先沿用已有停用时间，再回退到发送端核验或更新时间。缺少复核字段时沿用本机原有规则。
- 冲突处理绑定用户确认的账号和修订号。“保留本地并上传”用该修订号作为 `baseRevision`。团队版本再变更时需要重新确认。
- `canDelete` 由服务端按角色与创建者 ID 计算。
- 团队显示名可自助修改；显示名只影响展示，权限/加密身份仍使用不可变用户 UUID。
- 仅提高 keyVersion 时保留同步记录，先核对修订和冲突，再重新加密。更换已有同步记录的密钥字节时提高版本。保留已关联 ID 和修订号，使用新密钥重新生成别名，按修订校验后更新密文。未完成迁移的记录仍需保留旧密钥。

## API

| 方法 | 路径 | 用途 |
| --- | --- | --- |
| GET | `/v1/team` | 连接测试、能力、角色、当前登录标记和事件保留水位 |
| PUT | `/v1/me/usage` | 替换本人标记，空 ID 只清除旧标记 |
| POST | `/v1/accounts/secrets` | 按远端 ID 批量读取发生变化的密文 |
| PATCH | `/v1/me` | 修改自己的团队显示名 |
| POST | `/v1/accounts` | 创建账号（可带 identityKey/keyVersion/密文） |
| PATCH | `/v1/accounts/{id}` | 更新元数据/身份/密文（CAS） |
| GET | `/v1/accounts?include=secret` | 快照；include=secret 才返回密文 |
| DELETE | `/v1/accounts/{id}` | 创建者或管理员软删除 |
| POST | `/v1/observations` | 批量状态/额度 |
| GET | `/v1/events?since=` | 轮询 fallback |
| GET | `/v1/stream` | SSE，按团队过滤 |
| GET | `/healthz` | 健康检查 |

认证：Bearer token；服务端只存 HMAC(pepper)；每 token 120 req/min。详细字段见 [API.md](../server/docs/API.md)。

## 部署

服务端位于 `server/`。Linux 部署支持静态 musl 二进制、非 root 的 systemd 服务和 SQLite WAL。备份使用 `VACUUM INTO` 和 age 加密。先备份旧库与配置，再升级服务端，最后更新客户端。参阅[部署及恢复手册](../server/docs/DEPLOY.md)和 [Tailscale Funnel 示例](../server/deploy/tailscale-funnel.md)。

## 验证

- server：`cargo fmt --check`、`cargo clippy -- -D warnings`、`cargo test`（3 protocol + 16 API）。
- client：`./tools/dev.ps1 -Task Check`（57 passed / 2 ignored）、`-Task Build`、`desktop-smoke.ps1 -Scenario Team`。
- `node tools/team-pair-smoke.mjs` 使用调试版服务端和两个发布版桌面进程进行本地联调，具体步骤见[开发手册](DEVELOPMENT.md)。
- Team 冒烟覆盖团队校验、密文上传、自动导入、冲突解决、修改显示名、仅删除共享记录和关闭同步。测试检查请求中没有明文密码、TOTP、完整邮箱或备注。
- TeamLive 场景需要专用测试服务和模拟账号。当前版本的双端验证在本机完成，公网多机试点待验证。
