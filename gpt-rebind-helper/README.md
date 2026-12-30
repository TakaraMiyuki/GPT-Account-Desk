# gpt-rebind-helper

ChatGPT 登录邮箱「协议换绑」独立程序。给 **Account Desk（账号簿）** 接入用；本目录不改动账号簿，只提供可调用的命令行程序和接入说明。

## 它做什么

一次完整换绑（单个账号）：

1. 从 Hotmail 邮箱库（`邮箱----密码----clientId----refreshToken`）挑一个能读收件箱、近期没有 OpenAI 邮件记录的新邮箱（也可由调用方直接指定 `new_mailbox`）。
2. **协议登录**旧账号：`邮箱 + 密码 + TOTP`（curl_cffi 浏览器指纹 + OpenAI Sentinel，无浏览器）。
3. 立刻调用 ChatGPT 后台接口：
   - `GET  /backend-api/accounts/change_email/eligibility`
   - `POST /backend-api/accounts/change_email/begin`   `{"email": 新邮箱}`
4. 通过 Microsoft Graph 读新 Hotmail 收件箱里的 6 位验证码（`noreply@tm.openai.com`）。
5. `POST /backend-api/accounts/change_email/verify`   `{"email": 新邮箱, "code": ...}`

换绑成功后：**登录邮箱变成新邮箱，密码与 2FA 不变**；旧邮箱失效，所有设备会话被登出（官方行为）。

## 目录

```
gpt-rebind-helper/
  rebind_helper.py          CLI 入口（NDJSON 输出）
  rebind_core.py            核心流程（rebind_account()）
  graph_mail.py             Hotmail Graph 取信 / 验证码提取（纯标准库）
  engine/                   协议引擎（来自 maile456/gpt-2fa-porter，MIT）
  requirements.txt          curl_cffi
  samples/request.example.json
  tests/test_helper.py
  README.md
  INTEGRATION.md            ← 给接入方（GPT / 开发者）的 Account Desk 接入说明
```

## 运行环境

- Windows，Python 3.10+
- `python -m pip install -r requirements.txt`（唯一依赖 `curl_cffi`）
- 能访问 `chatgpt.com / auth.openai.com / sentinel.openai.com` 和 `login.microsoftonline.com / graph.microsoft.com`；需要走代理时在请求里给 `proxy`（例如 `http://127.0.0.1:7897`）。

## 用法

```powershell
python rebind_helper.py --request request.json
# 或从 stdin 读：
'{"email":"...","password":"...","totp_secret":"...","mail_library_path":"D:\\下载\\邮箱 (1).txt"}' | python rebind_helper.py --stdin
```

`request.json` 字段（示例见 `samples/request.example.json`）：

| 字段 | 必需 | 说明 |
|---|---|---|
| `email` | 是 | 账号当前登录邮箱（旧邮箱） |
| `password` | 是 | ChatGPT 密码 |
| `totp_secret` | 是 | 2FA TOTP 密钥（Base32 或 `otpauth://`） |
| `mail_library_path` | 二选一 | 邮箱库 txt 路径（Account Desk 的 `mail-library-path.txt` 指向的文件） |
| `mail_library` | 二选一 | 邮箱库行数组（字符串 `邮箱----密码----clientId----refreshToken` 或等义 dict） |
| `new_mailbox` | 可选 | 直接指定新邮箱（dict：email/password/client_id/refresh_token，或一行邮箱库字符串）；给了就不再从库挑 |
| `mail_library_max_try` | 否 | 从库里最多挑几个候选去试 `begin`，默认 12 |
| `allow_mailbox_with_openai_history` | 否 | 默认 false；true 则不按“最近 15 封无 OpenAI 邮件”过滤 |
| `proxy` | 否 | 如 `http://127.0.0.1:7897` |
| `locale` | 否 | 默认 `en-US` |
| `timeout` | 否 | 单请求超时秒，默认 40 |
| `code_timeout` | 否 | 等新邮箱验证码秒，默认 120 |

### 输出（stdout，一行一个 JSON）

过程事件（便于接入方做进度条）：

```json
{"type":"stage","stage":"prepare_mailboxes"}
{"type":"mailbox_ready","email":"xxx@hotmail.com","messages":3}
{"type":"stage","stage":"login"}
{"type":"login_ok","seconds":16.5,"plan":"plus"}
{"type":"stage","stage":"eligibility"}
{"type":"stage","stage":"begin","new_email":"xxx@hotmail.com"}
{"type":"begin_ok","new_email":"xxx@hotmail.com"}
{"type":"stage","stage":"waiting_code","new_email":"xxx@hotmail.com"}
{"type":"code_found","from":"noreply@tm.openai.com","subject":"你的 OpenAI 验证码为 ..."}
{"type":"stage","stage":"verify"}
```

最后一行固定是结果：

```json
{"type":"result","ok":true,"code":"rebound","message":"换绑成功：登录邮箱已更新，密码与 2FA 不变","old_email":"旧邮箱","new_email":"新邮箱","password_unchanged":true,"totp_unchanged":true,"mailbox_index":86}
```

失败时：

```json
{"type":"result","ok":false,"code":"login_challenge_required","message":"登录时服务器要求邮箱验证码（email_otp_verification / login_challenge），未继续"}
```

进程退出码：`result.ok == true` → 0，否则 1。

如果新邮箱用的 refresh token 被 Microsoft 轮换，成功结果里还会多：

```json
"mailbox_refresh_token_rotated": true,
"mailbox_refresh_token": "<新的 refresh token>"
```

（接入方应把它写回邮箱库对应行；这是敏感值，不要写日志。）

### 错误码（result.code）

| code | 含义 / 建议 |
|---|---|
| `invalid_request` | 请求字段缺失或格式错误 |
| `login_challenge_required` | 登录时 OpenAI 仍要求邮箱验证码（登录页面/接口的 `email_otp_verification`）。本程序不猜码、不重试，直接返回 |
| `account_deactivated` | 账号已被停用/删除（API 403 `account_deactivated`） |
| `challenge_start_failed` | 服务器返回 400 `start_login_challenge_failed`（多为短时间多次尝试后的临时限制）；等一会儿再试 |
| `challenge_blocked` | Cloudflare 拦截（403）；换代理/出口 |
| `rate_limited` | 429；退避后再试 |
| `invalid_credentials` | 邮箱或密码错误 |
| `totp_invalid` / `totp_factor_missing` | 2FA 密钥问题 |
| `phone_required` / `password_channel_unavailable` | 需要手机号 / 该号没有密码登录通道 |
| `proxy_error` | 网络/代理错误 |
| `reauth_required` | 不是“近期登录”（401 recent login required）；重跑整个流程（本程序已先登录再换绑，正常不应出现） |
| `not_eligible` | 资格接口 `eligible:false`（如组织账号、近期改动等），会带 `eligibility_type` |
| `no_candidate_mailbox` | 邮箱库里没有可读且近期无 OpenAI 记录的邮箱 |
| `no_available_mailbox` | 候选都被 `email_already_linked` 拒绝 |
| `code_timeout` | `code_timeout` 秒内新邮箱没收到验证码 |
| `verify_failed` | 验证码校验失败 |
| `new_mailbox_unusable` | 指定的新邮箱 Graph 取件失败 |
| `login_failed` / `api_failed` | 其他，message 里有简短原因 |

## 关键约束（实测）

- **一定要“先全新登录，立刻换绑”**：`change_email/*` 要求“近期登录”（我们试过：登录 20 分钟后再调，返回 401 `Recent login required`；重新登录后立刻调，`begin`/`verify` 都 200）。所以本程序把登录和换绑放在同一次运行里。
- **Web 换绑接口只验新邮箱的码**，不需要旧邮箱；但**登录这一步**如果服务器发 `login_challenge`（要求旧邮箱验证码），本程序无法自动完成，会返回 `login_challenge_required`。
- 账号需满足 OpenAI 换邮箱条件（账号创建满 24 小时、滚动 24 小时最多 2 次、全生命周期最多 20 次；Business/Enterprise/Edu/SSO 账号不能自己改）。
- 换绑成功后所有设备都会被登出；旧 session/cookie 立即作废。

## 自测

```powershell
cd gpt-rebind-helper
python -m unittest discover -s tests -v
```
