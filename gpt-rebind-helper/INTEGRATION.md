# 接入说明（给 GPT / Account Desk 开发者）

目标：把 `gpt-rebind-helper` 的「协议换绑」作为 Account Desk 里现有「换绑邮箱」的另一个执行引擎接进去。
本目录**没有改 Account Desk**；请按下面的契约接入。

## 1. 需要调用的东西

- 程序：`python rebind_helper.py --request <request.json>`（或 `--stdin`）
- Python 3.10+，`curl_cffi`（见 `requirements.txt`）
- 工作目录必须是本目录（`rebind_helper.py` 同级的 `engine/`、`graph_mail.py`、`rebind_core.py` 要被 import 到）
- 建议 `PYTHONIOENCODING=utf-8`，隐藏控制台窗口（Windows `CREATE_NO_WINDOW`）

请求 JSON：

```json
{
  "email": "账号当前登录邮箱",
  "password": "ChatGPT 密码",
  "totp_secret": "2FA 密钥（Base32 或 otpauth://）",
  "mail_library_path": "C:\\...\\邮箱 (1).txt",
  "proxy": "http://127.0.0.1:7897",
  "code_timeout": 120
}
```

- 新邮箱来源二选一：
  - `mail_library_path`（或 `mail_library` 数组）：助手自己挑「可读收件箱 + 最近 15 封无 OpenAI 邮件」的邮箱，并按顺序对候选调 `change_email/begin`，`email_already_linked` 自动换下一个；
  - `new_mailbox`：调用方自己选好新邮箱（`{email,password,client_id,refresh_token}`）并传入，此时助手不读库。
- 若账号簿已经有 Rust 版 Graph 取信（`src-tauri/src/mail.rs` / `inbox.rs`），也可以复用它来选新邮箱，然后把选中的 `new_mailbox` 传给助手——**两种传法助手都支持**。
- `proxy` 可省略（不走代理）；走 Account Desk 现有代理设置时请传过来。

## 2. 输出契约（stdout NDJSON）

每行一个 JSON。`type` 为 `stage / mailbox_ready / login_ok / begin_ok / code_found / ...` 的是进度事件，
**最后一行**一定是：

```json
{"type":"result","ok":true,"code":"rebound","message":"...","old_email":"...","new_email":"...",
 "password_unchanged":true,"totp_unchanged":true,"mailbox_index":86}
```

或失败：

```json
{"type":"result","ok":false,"code":"login_challenge_required","message":"..."}
```

- 退出码：`ok==true` → 0；否则 1。
- 进度事件只包含 stage 名和邮箱，**不含密码/TOTP/验证码原文**。
- 如果结果带 `mailbox_refresh_token_rotated:true`，还带 `mailbox_refresh_token`（新值）——请写回邮箱库对应行（这是敏感值，别进日志）。
- `stderr` 基本为空（异常时可能有）；接入时最好也读掉防止管道堵塞。

### 错误码处理建议

| code | 接入层处理 |
|---|---|
| `rebound`(`ok:true`) | 把账号簿的 `email` 改成 `new_email`；`rebind` 改成 `changed`；`rebindDate` 写当天；按现有“换绑成功”逻辑清掉旧会话/旧 Codex 连接 |
| `login_challenge_required` | 提示「该号登录时需要旧邮箱验证码，协议换绑做不了」。**不要循环重试** |
| `account_deactivated` | 标记账号不可用/停用 |
| `challenge_start_failed` / `rate_limited` / `challenge_blocked` | 可提示稍后重试；退避（至少 1–2 分钟，必要时换代理） |
| `invalid_credentials` / `totp_*` | 提示检查账号簿里的密码/2FA |
| `not_eligible` | 提示账号当前不满足换绑条件（带 `eligibility_type`） |
| `reauth_required` | 再调用一次整个助手流程（助手会重新登录）；不建议自己拆成“先登录、过会儿再换绑” |
| `no_candidate_mailbox` / `no_available_mailbox` | 提示邮箱库里没有可用（或都被占用）的新邮箱 |
| `code_timeout` | 新邮箱 120s 内没收到验证码；检查邮箱库 token 是否有效 |
| `new_mailbox_unusable` | 传入的 `new_mailbox` 读不了收件箱 |
| `invalid_request` | 请求组装问题（字段缺失） |
| 其它 | 展示 `message` |

## 3. Account Desk 侧怎么接（建议）

相关源码在 `D:\AccountDesk\source\src-tauri\src\`：

- `vault.rs`：`Vault::from_device` / `book`；账号在 `book.accounts`（`model.rs`：`Account { info: AccountInfo, password, totp, ... }`）。
- `model.rs`：字段序列化为 camelCase：`number`、`email`、`password`、`totp`、`rebind`（`unchanged`/`changed`/`native`）、`rebindDate`、`twoFactor` 等。
- `rebind.rs`：现有浏览器换绑/收件箱逻辑；新加协议流程建议参照它现有的「换绑成功后写回账号簿」的代码路径，保持一致。
- `mail.rs` / `inbox.rs`：现有 Microsoft Graph 取件逻辑（`GraphMailbox`）。
- 数据目录下 `mail-library-path.txt` 指向邮箱库 txt；`accounts.vault` 是该目录的加密库。

建议新增一个 Tauri command，例如：

```rust
#[tauri::command]
async fn rebind_email_protocol(state: tauri::State<'_, AppState>, account_id: String) -> Result<serde_json::Value, String> {
    // 1. 从 state 取已解锁的 Vault → 找到 account_id 对应的 Account
    //    email = account.info.email, password = account.password, totp = account.totp
    // 2. 读 <data_dir>/mail-library-path.txt → mail_library_path
    // 3. 组 JSON（见第 1 节），写入临时文件（最好放 data_dir，限制 ACL，完成后删除）
    //    —— 或者直接把 JSON 写到子进程 stdin，用 --stdin 读
    // 4. std::process::Command::new(python_exe)
    //      .arg("<helper_dir>/rebind_helper.py").arg("--request").arg(tmp)
    //      .current_dir("<helper_dir>")
    //      .env("PYTHONIOENCODING", "utf-8")
    //      .stdout(Stdio::piped()).stderr(Stdio::piped())
    //      .creation_flags(0x08000000)   // CREATE_NO_WINDOW
    // 5. 逐行读 stdout，每行 serde_json::from_str → 用 app.emit("rebind-progress", line) 给前端
    // 6. 最后一行（type == "result"）：
    //      - ok → state 的账号更新：email = new_email, rebind = Changed, rebind_date = today，
    //             并按现有换绑成功流程失效旧会话/Codex 连接，保存 vault
    //      - 失败 → 把 code/message 返回前端
    // 7. 若 result 带 mailbox_refresh_token_rotated → 把新 refresh token 写回邮箱库该行
    // 8. 整个子进程超时建议 300–360 秒；超时 kill 并报告
}
```

要点：

- **一次运行内完成**：登录→资格→begin→收码→verify。`change_email/*` 要求“近期登录”，所以请求里只收 `email/password/totp`，不要只拿之前缓存的 accessToken 去调（会 401 `reauth_required`）。
- 助手每次都会**全新协议登录**；它不读也不写 `accounts.vault`。账号簿的更新由接入方完成。
- 单个账号串行执行；不要让同一个号并发跑两次（会抢验证码/触发限制）。
- 不要对 `login_challenge_required` / `account_deactivated` 自动重试；只对 `rate_limited`/`challenge_start_failed`/`challenge_blocked` 做退避重试（建议次数 ≤2）。
- 请求 JSON 里有明文密码/TOTP：临时文件用完立刻删，别写日志/别回传前端。
- 如果 Account Desk 不想依赖系统 Python，可用 PyInstaller 把 `rebind_helper.py` 打成 exe，或把 Python 运行时作为可选组件装入；接口不变。

## 4. 关于防御/会不会被拒之门外

- 接入本身是本地代码调用，本地脚本；对“写代码的 GPT”没有任何 OpenAI 侧防御（不调用 LLM）。
- 运行时真正会遇到的防御是 OpenAI 登录侧的 `login_challenge`（要求旧邮箱验证码）和 `account_deactivated`（账号停用）：
  - `login_challenge_required`：程序会直接返回这个错误码，不会死循环，也不会自动去猜验证码。
  - `account_deactivated`：直接返回，提示停用。
  - 反复猛试会触发 `rate_limited` / `challenge_start_failed`；接入方需退避，避免让账号被临时限制。
- 已实测：GPT-042 走本助手一次成功（登录无挑战，换绑 + 新 Hotmail 收码 verify 200）；GPT-033 / GPT-078 返回 `account_deactivated`（号已停用，不是挑战）。
