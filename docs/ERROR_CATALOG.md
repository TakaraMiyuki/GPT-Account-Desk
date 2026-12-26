# 账号簿（GPT-Account-Desk）全仓报错信息目录与防御性编程修复手册

> **审计与对齐基准**：基于 `TakaraMiyuki/GPT-Account-Desk` `upstream/main` @ `1340be5`（账号簿 `v2.4.0-beta.4` / 服务端 `dev.21`），全量覆盖前端 `src/`、桌面端 Rust `src-tauri/src/`（含 PowerShell 运行时脚本）、服务端 Rust `server/crates/` 全部生产源码文件。
> **归类规则**：按 **一、中文源码字面量**、**二、拼接片段**、**三、模板**、**四、必要状态提示（含协议错误码及非中文报错）** 四个维度全局去重归类；相同文案跨模块复用时归并展示全部源码位置。
> **同步维护说明**：本手册同步包含 **五、误报错、过度防御与可自适应错误修复总表（106 项全量闭环）**，标注每条改造的落地状态、保留的上游安全契约测试，以及与主线近期合入（`#36`、`#49/#50`、`#53`、`#54`、`#56`、`#58`、`#62`、`#64/#65`）的继承/互补关系。

## 统计总览

| 分类 | 去重条目数 | 说明 |
| --- | ---: | --- |
| 一、中文源码字面量 | 989 | 源码中精确的静态中文报错、校验拒绝与失败字面量（含 `beta.3`/`beta.4` 新增、本轮细分新增及已自适应消除标注） |
| 二、拼接片段 | 42 | 运行时通过前缀/后缀/连接符拼接生成的错误或异常片段 |
| 三、模板 | 82 | Rust `format!` / TypeScript 模板字符串 / JSX 动态报错模板 |
| 四、必要状态提示 | 199 | 阻断交互、待核对/待确认、降级警告、协议错误码及暴露的非中文错误 |
| **一～四报错条目合计** | **1312** | 由 5 个子域原始 1259 条报错站点 + 主线 `beta.3/beta.4` 及本轮细化文案全局去重归并 |
| **五、误报错/过度防御/自适应修复闭环** | **106** | 97 项全量修复/对齐继承 · 9 项部分修复并保留上游安全契约（含 `#53`、`#54`、`beta.3` 契约） |

## 一、中文源码字面量

| # | 报错信息 / 原文 | 所属层级 | 源码位置 | 实际触发原因 | 处理方法 |
| ---: | --- | --- | --- | --- | --- |
| 1 | `最多保存 100 个预设，每个限 18 个 UTF-8 字节且不能含逗号。` | 客户端核心 Rust | `account_activity.rs:147` | 标签预设 > 100 个、不合法、或含半角/全角逗号 | 控制数量在 100 以内且去掉逗号 |
| 2 | `请在设置中修改开机自启动。` | 客户端核心 Rust | `autostart.rs:14` | 非 `"main"` 窗口调用 `get_autostart` / `set_autostart` | 在主窗口设置中操作 |
| 3 | `仅默认账号库支持开机自启动。` | 客户端核心 Rust | `autostart.rs:51` | 使用 `--data-dir` 非默认目录时调用 `set_autostart` | 仅在默认数据目录实例中开启 |
| 4 | `无法注册剪贴板图片格式。` | 客户端核心 Rust | `clipboard.rs:43` | `RegisterClipboardFormatW("PNG")` 返回 `None` | 重试 |
| 5 | `暂时无法访问系统剪贴板。` | 客户端核心 Rust | `clipboard.rs:45`, `clipboard.rs:58`, `main.rs:363` | 连续 8 次打开 Windows 剪贴板失败（被其他程序短暂占用）或 `clipboard` Mutex 中毒 | 【本轮已增强自适应】打开剪贴板改为 20 次带退避渐进重试，仍持续被其他程序独占时才报错。 原处理：稍后重试复制 |
| 6 | `无法准备系统剪贴板。` | 客户端核心 Rust | `clipboard.rs:46`, `clipboard.rs:59` | `EmptyClipboard()` 失败 | 稍后重试复制 |
| 7 | `无法复制收据图片。` | 客户端核心 Rust | `clipboard.rs:47`, `clipboard.rs:48` | 写入 `PNG` 或 `CF_DIBV5` 格式数据失败 | 重试复制 |
| 8 | `Windows 剪贴板保护不可用。` | 客户端核心 Rust | `clipboard.rs:56` | 注册 `ExcludeClipboardContentFromMonitorProcessing` 格式失败 | 检查系统环境后重试 |
| 9 | `无法读取收据图片。` | 客户端核心 Rust | `clipboard.rs:6`, `main.rs:1158` | IPC Body 非 Raw、图片 > 4 MiB、PNG 解析失败、尺寸超 2048×2048 或色彩类型非 RGBA | 【本轮已增强自适应】已兼容 RGB / Grayscale / GrayscaleAlpha PNG 自动转 RGBA，仅在格式损坏或超 4 MiB / 2048×2048 时报错。 原处理：检查导出的收据 PNG |
| 10 | `无法保护本次剪贴板内容。` | 客户端核心 Rust | `clipboard.rs:60` | 写入剪贴板排除监控标记失败 | 重试 |
| 11 | `无法写入系统剪贴板。` | 客户端核心 Rust | `clipboard.rs:61` | 写入文本到剪贴板失败 | 重试 |
| 12 | `无法读取本次剪贴板编号。` | 客户端核心 Rust | `clipboard.rs:62` | `GetClipboardSequenceNumber()` 返回 0 | 重试 |
| 13 | `无法读取 Windows 用户代理设置，请核对后再试。` | 客户端核心 Rust | `codex_proxy.rs:147` | `Mode::User` 下打开/读取 `HKCU\Environment` 代理键失败 | 核对 Windows 用户环境变量或切换代理模式 |
| 14 | `无法读取 Windows 系统代理设置，请核对后再试。` | 客户端核心 Rust | `codex_proxy.rs:148` | `Source::System` 下系统代理组为 `None`（防御性分支） | 核对系统代理设置 |
| 15 | `无法读取 Windows 用户代理设置。` | 客户端核心 Rust | `codex_proxy.rs:183` | `quota_client` 在 `Mode::User` 下无法读取用户代理环境变量 | 核对用户环境变量 |
| 16 | `无法读取 Windows 系统代理设置。` | 客户端核心 Rust | `codex_proxy.rs:184` | `quota_client` 在 `Source::System` 下系统代理组为 `None` | 核对系统代理设置 |
| 17 | `请检查用户代理设置。` | 客户端核心 Rust | `codex_proxy.rs:195` | `reqwest::Proxy::https(url)` 解析代理 URL 失败（如缺少 `http://` 或含空格） | 修正代理 URL 格式 |
| 18 | `Codex CLI 启动超时，请检查设置中的程序路径。` | 客户端核心 Rust | `codex.rs:235` | `initialize` RPC 超过 10 秒未响应 | 检查 CLI 路径或重试 |
| 19 | `读取 Codex 身份超时，请检查网络和系统代理。` | 客户端核心 Rust | `codex.rs:236` | `account/read` 超过 35 秒未响应 | 检查网络和系统代理 |
| 20 | `身份已确认，读取 Codex 额度超时，请稍后重试。` | 客户端核心 Rust | `codex.rs:237` | `account/rateLimits/read` 超过 25 秒未响应 | 稍后重试 |
| 21 | `Codex 请求超时，请稍后重试。` | 客户端核心 Rust | `codex.rs:238` | 其他 RPC（如 `account/login/start`、`account/logout`）超过 25 秒未响应 | 稍后重试 |
| 22 | `Codex 未能读取账号身份，请检查网络、系统代理和工作区状态。` | 客户端核心 Rust | `codex.rs:251` | `account/read` 映射到 `Failure::Network` | 检查网络、代理和工作区 |
| 23 | `身份已确认，Codex 暂时无法读取额度，请稍后重试。` | 客户端核心 Rust | `codex.rs:254` | `account/rateLimits/read` 映射到 `Failure::Network` | 稍后重试 |
| 24 | `Codex 未返回登录编号。` | 客户端核心 Rust | `codex.rs:311` | `account/login/start` 响应缺少 `loginId` | 检查 Codex CLI 版本 |
| 25 | `Codex 未返回授权链接。` | 客户端核心 Rust | `codex.rs:312` | `account/login/start` 响应缺少 `authUrl` | 检查 Codex CLI 版本 |
| 26 | `授权链接格式无效。` | 客户端核心 Rust | `codex.rs:313` | `authUrl` 无法解析为 URL | 检查 Codex CLI 版本 |
| 27 | `授权链接的来源无法确认。` | 客户端核心 Rust | `codex.rs:320`, `desktop_switch.rs:184` | OAuth URL 非 https、含端口/用户信息或域名不在白名单 | 核对授权链接来源 |
| 28 | `授权已超时，请重新连接。` | 客户端核心 Rust | `codex.rs:347` | 等待浏览器回调超过 180 秒 | 重新发起授权并尽快完成登录 |
| 29 | `Codex 拒绝刷新授权，已暂停检查。请在对应客户端重新登录或重新连接托管账号。` | 客户端核心 Rust | `codex.rs:36` | stderr 或 RPC 返回 `token_revoked`/`invalid_grant`/`refresh_token_*` 或刷新 401 | 重新登录或重新连接该账号 |
| 30 | `浏览器授权未完成。` | 客户端核心 Rust | `codex.rs:367` | `account/login/completed` 通知中 `success != true` | 重新完成浏览器授权 |
| 31 | `当前没有 ChatGPT 登录，请确认后重新连接此账号。` | 客户端核心 Rust | `codex.rs:38` | `account/read` 返回 `account: null` | 重新登录/授权 |
| 32 | `授权刷新服务暂不可用，请稍后手动复核。尚无法判断授权是否失效。` | 客户端核心 Rust | `codex.rs:40` | 刷新失败同时伴随 503/429/`temporarily_unavailable` 等暂态信号 | 稍后手动复核 |
| 33 | `身份可读，但额度请求被拒绝。请核对工作区权限后手动复查。` | 客户端核心 Rust | `codex.rs:42` | `account/rateLimits/read` 返回 401/未授权（但 `account/read` 成功） | 核对工作区权限后复查 |
| 34 | `工作区路由或访问权限暂不可用，请先核对工作区与网络再检查。` | 客户端核心 Rust | `codex.rs:44` | `account/read` 返回路由错误或 401 | 检查工作区状态与网络/代理 |
| 35 | `检测期间 Codex 登录已变化，已丢弃本次额度。请重新核对身份和工作区。` | 客户端核心 Rust | `codex.rs:47` | 前后两次 `account/read` 的邮箱/`user_id`/`workspace_id` 不一致或路由报错账号变化 | 稳定桌面登录后重试检测 |
| 36 | `Codex 工作区查询超时，请检查网络和系统代理后重试。` | 客户端核心 Rust | `codex.rs:50` | RPC 返回 `workspace routing discovery timed out`（托管检测会先重试一次） | 检查网络与代理后重试 |
| 37 | `暂时无法完成 Codex 检查，请稍后重试。` | 客户端核心 Rust | `codex.rs:52` | 其他未细分 RPC/管道网络错误 | 稍后重试 |
| 38 | `无法通过该 Codex CLI 读取账号，请检查版本或重新选择程序。` | 客户端核心 Rust | `codex.rs:53` | CLI 启动/管道失败、JSON-RPC `-32601`、账号类型非 `chatgpt`、子进程异常 EOF、响应结构不识别 | 升级/重选 Codex CLI |
| 39 | `Codex 同一额度周期的两份读数不一致，本次未覆盖上次记录。` | 客户端核心 Rust | `codex.rs:741` | `rateLimitsByLimitId.codex` 全为 0% 而同周期 `rateLimits(codex)` > 0% | 稍后重试 |
| 40 | `当前授权邮箱与台账或绑定邮箱不同，请确认后重新连接。` | 客户端核心 Rust | `codex.rs:817` | 托管 profile 读到的邮箱与台账/绑定邮箱不符 | 核对邮箱后重新连接 |
| 41 | `无法读取窗口状态。` | 客户端核心 Rust | `compact_window.rs:142` | `CompactWindow` Mutex 中毒 | 重启应用 |
| 42 | `请在主窗口切换紧凑模式。` | 客户端核心 Rust | `compact_window.rs:154` | 非 `"main"` 窗口调用 `set_compact_mode` | 在主窗口切换 |
| 43 | `无法切换窗口。` | 客户端核心 Rust | `compact_window.rs:156` | `CompactWindow` Mutex 中毒 | 重启应用 |
| 44 | `无法读取工作台窗口配置。` | 客户端核心 Rust | `compact_window.rs:64` | Tauri 配置中找不到 label 为 `"main"` 的窗口项 | 异常构建配置，重启应用 |
| 45 | `凭据窗口已失效。` | 客户端核心 Rust | `credential_window.rs:54` | 置顶凭据窗口 label 格式不匹配 `pinned-credential-{gen}-{uuid}` | 关闭窗口并从详情重新置顶 |
| 46 | `请在账号详情中打开置顶凭据。` | 客户端核心 Rust | `credential_window.rs:76` | 非 `"main"` 窗口调用 `pin_credential` | 在主窗口账号详情中打开 |
| 47 | `该凭据尚未录入。` | 客户端核心 Rust | `credential_window.rs:8`（用于 `L23, L37`） | 置顶/复制的 `kind` 非法，或账号未录入邮箱/密码/TOTP | 先在账号详情中录入对应凭据 |
| 48 | `未在当前工作区列表中找到授权的工作区。请重新授权并选择仍可访问的空间。` | 客户端核心 Rust | `desktop_monitor.rs:322` | `accounts/check` 列表中不含当前 `account_id` | 重新授权并选择可访问工作区 |
| 49 | `原工作区已停用，请重新授权并选择可用的工作区。` | 客户端核心 Rust | `desktop_monitor.rs:326` | 目标工作区 `is_deactivated == true` 或 `is_active == false` | 重新授权并切换可用工作区 |
| 50 | `工作区的套餐与在线额度不一致，请重新授权并核对工作区。` | 客户端核心 Rust | `desktop_monitor.rs:334` | `wham/usage` 与 `accounts/check` 中一方为 `free` 另一方为 `team` | 重新授权并核对目标工作区 |
| 51 | `未核验到当前工作区套餐，已保留原记录。` | 客户端核心 Rust | `desktop_monitor.rs:341` | 两个接口均未返回非空 `plan_type` | 稍后重试 |
| 52 | `未获取到工作区订阅日期，已保留原记录。` | 客户端核心 Rust | `desktop_monitor.rs:413` | `accounts/check` 与 `subscriptions` 均无可用到期时间且非 `free` | 稍后重试 |
| 53 | `桌面授权被拒绝，请重新授权。` | 客户端核心 Rust | `desktop_monitor.rs:46`（及 `quick_switch.rs:1281`） | `chatgpt.com/backend-api/...` 返回 HTTP 401 | 重新授权或刷新桌面登录 |
| 54 | `本机额度暂时无法核验，已保留原记录。` | 客户端核心 Rust | `desktop_monitor.rs:47` | HTTP 非 2xx、响应超大/非 JSON、或 `measurement()` 字段校验失败 | 检查网络后重试 |
| 55 | `在线核对连接中断，尚未确认登录身份。` | 客户端核心 Rust | `desktop_monitor.rs:48` | 请求连接失败或 12 秒超时（`quick_switch` 会自动重试 1 次） | 检查网络与代理后重试 |
| 56 | `登录身份或工作区变化，已忽略此次额度。` | 客户端核心 Rust | `desktop_monitor.rs:49` | 响应身份与 `auth.json` 不符、请求期间 `auth.json` token 变化或 `desktop_job` 竞争 | 核对桌面登录并重试 |
| 57 | `请在账号详情中发起换号。` | 客户端核心 Rust | `desktop_switch.rs:101` | 非 `"main"` 窗口调用 `switch_desktop_account` | 在主窗口账号详情中操作 |
| 58 | `无法确认全部任务状态。请先检查 Codex 中的任务，再确认换号。` | 客户端核心 Rust / 客户端同步与扩展 Rust | `desktop_switch.rs:113`；`team/desktop.rs:155` | `tasks_confirmed != Some(true)` | 在确认弹窗核对无运行任务后勾选确认；检查 Codex 进行中任务后勾选确认再切换 |
| 59 | `请重新确认目标账号。` | 客户端核心 Rust | `desktop_switch.rs:119` | `edit_version` 缺失（防御性校验） | 重新发起换号 |
| 60 | `账号已停用或更改，自动登录已停止。` | 客户端核心 Rust | `desktop_switch.rs:174` | `Managed` 自动登录期间目标账号被禁用或改邮箱 | 核对账号后重试 |
| 61 | `未能在无痕登录页识别或填写密码框。请在当前页面继续登录。` | 客户端核心 Rust | `desktop_switch.rs:18`（亦用于 `quick_switch.rs:812` 步骤提示） | PowerShell UIA 未找到稳定的密码输入框或 `SetValue` 失败 | 在已打开的无痕页手动输入密码 |
| 62 | `已有一个 Codex 自动登录正在进行。` | 客户端核心 Rust | `desktop_switch.rs:182` | `BROWSER_LOGIN.try_lock()` 冲突 | 等待当前自动登录结束 |
| 63 | `已找到密码框，但未能确认提交。请在无痕登录页检查密码和登录按钮。` | 客户端核心 Rust | `desktop_switch.rs:20`（亦用于 `quick_switch.rs:812`） | 填写密码后未找到/未能点击登录提交按钮 | 在无痕页手动点击登录 |
| 64 | `找不到 Windows PowerShell。` | 客户端核心 Rust | `desktop_switch.rs:202` | `SystemRoot` 环境变量缺失 | 检查系统环境变量 |
| 65 | `未找到所选登录浏览器，或无法使用无痕模式。请检查登录浏览器设置。` | 客户端核心 Rust | `desktop_switch.rs:206` | `browser::private_browser_available(browser)` 返回 `false`（不支持的默认浏览器/组策略禁无痕/未安装） | 在设置中切换支持的浏览器 |
| 66 | `已尝试提交密码，但未进入验证码或完成登录。请检查登录页显示的提示。` | 客户端核心 Rust | `desktop_switch.rs:22`（亦用于 `quick_switch.rs:812`） | 提交密码 15 秒后仍停留在同一密码页（密码错误/验证码拦截等） | 查看登录页错误提示并手动处理 |
| 67 | `无法启动 Codex 桌面换号。` | 客户端核心 Rust | `desktop_switch.rs:240` | 启动 `powershell.exe` 子进程失败 | 检查 PowerShell 是否被策略拦截 |
| 68 | `无法连接换号程序。` | 客户端核心 Rust | `desktop_switch.rs:241`, `242`, `265` | 子进程 stdin/stdout 管道不可用或写入初始请求失败 | 重试 |
| 69 | `无法准备自动登录。` | 客户端核心 Rust | `desktop_switch.rs:259` | 序列化请求 JSON 失败 | 重试 |
| 70 | `无法读取换号状态。` | 客户端核心 Rust | `desktop_switch.rs:275` | 读取 PowerShell stdout 行失败 | 重试 |
| 71 | `当前操作不允许退出桌面账号。` | 客户端核心 Rust | `desktop_switch.rs:285` | 非桌面换号目标收到 `before-logout` 协议消息 | 异常状态，重试 |
| 72 | `换号程序已结束。` | 客户端核心 Rust | `desktop_switch.rs:290` | 写回 `continue` 时 PowerShell 进程已退出 | 查看桌面状态后重试 |
| 73 | `登录程序已结束。` | 客户端核心 Rust | `desktop_switch.rs:311`, `382` | 写回浏览器打开结果或凭据时 PowerShell 进程已退出 | 查看登录页状态后重试 |
| 74 | `尚未打开无痕登录窗口。` | 客户端核心 Rust | `desktop_switch.rs:325` | 未成功打开无痕窗口前脚本请求 `password`/`otp` | 异常协议保护，重试 |
| 75 | `登录页重复请求凭据，自动登录已停止。` | 客户端核心 Rust | `desktop_switch.rs:334` | 同一次自动登录流程中第二次请求 `password` 或 `otp` | 在无痕页手动完成登录 |
| 76 | `账号库已锁定，自动登录已停止。` | 客户端核心 Rust | `desktop_switch.rs:349` | 发送凭据前 `generation` 已变化（库已锁） | 解锁后重试 |
| 77 | `账号邮箱已更改，自动登录已停止。` | 客户端核心 Rust | `desktop_switch.rs:355` | 发送凭据前账号被停用或改邮箱 | 核对目标账号 |
| 78 | `目标账号未保存验证器密钥，请在登录页完成二次验证。` | 客户端核心 Rust | `desktop_switch.rs:365` | 登录页进入 TOTP 页面但账号未保存 `totp` | 在登录页手动输入二次验证码 |
| 79 | `无法准备登录凭据。` | 客户端核心 Rust | `desktop_switch.rs:375` | 序列化凭据 JSON 失败 | 重试 |
| 80 | `检测到 Codex 正在运行任务，已停止换号。请等待任务结束。` | 客户端核心 Rust | `desktop_switch.rs:394` | UIA 检测到 Codex 窗口存在可用的“停止/中断”按钮 | 等待任务结束后再换号 |
| 81 | `请保持一个已打开的 Codex 桌面主窗口，再重试。` | 客户端核心 Rust | `desktop_switch.rs:397` | 浏览器换号时未找到可见的默认 Codex 主窗口 | 打开并显示 Codex 桌面窗口后重试 |
| 82 | `未找到 Microsoft Store 版 Codex。` | 客户端核心 Rust | `desktop_switch.rs:400`, `quick_switch.rs:601` | `Get-AppxPackage OpenAI.Codex` 未找到官方包或缺少 `app\ChatGPT.exe` | 安装/修复 Microsoft Store 版 Codex |
| 83 | `无法打开 Codex 个人资料菜单。请在 Codex 中显示左侧边栏后重试。` | 客户端核心 Rust | `desktop_switch.rs:403` | UIA 未找到/未能展开“打开个人资料菜单”按钮 | 在 Codex 中展开左侧边栏后重试 |
| 84 | `已打开 Codex 个人资料菜单，但未找到退出登录。请检查菜单中是否有该选项。` | 客户端核心 Rust | `desktop_switch.rs:408` | 菜单中未找到或未能点击“退出登录” | 手动检查个人资料菜单 |
| 85 | `未能确认 Codex 已进入登录界面，请检查客户端。` | 客户端核心 Rust | `desktop_switch.rs:413` | 退出后未识别到登录按钮或点击失败 | 检查 Codex 客户端当前界面 |
| 86 | `未在无痕窗口中找到可确认来源的 OpenAI 登录页。` | 客户端核心 Rust | `desktop_switch.rs:415` | 未能在已知无痕浏览器窗口中识别到 `auth.openai.com` 文档 | 在无痕页手动登录 |
| 87 | `无法从 Codex 取得登录链接，请检查 Codex 显示的登录提示。` | 客户端核心 Rust | `desktop_switch.rs:417` | 18 秒内未能通过“复制登录链接”或捕获浏览器页取得 OAuth URL | 检查 Codex 登录弹窗并手动继续 |
| 88 | `无法用所选浏览器打开无痕登录窗口。` | 客户端核心 Rust | `desktop_switch.rs:419` | `open_authorization`/`open_fresh_private_window` 返回 `false` | 检查登录浏览器设置 |
| 89 | `无法确定 Windows 漫游应用数据目录，请检查 APPDATA 后重试。` | 客户端核心 Rust | `desktop_switch.rs:42` | 环境变量 `APPDATA` 缺失、非绝对路径或非合法 UTF-8 | 修复系统 `APPDATA` 环境变量 |
| 90 | `登录页需要额外验证或未识别到输入框，请查看登录页。` | 客户端核心 Rust | `desktop_switch.rs:421` | 页面出现验证码/风控/6 格 OTP 校验异常或结构无法识别 | 切到无痕窗口手动完成验证 |
| 91 | `邮箱输入框未稳定或填写未生效，请在无痕窗口继续登录。` | 客户端核心 Rust | `desktop_switch.rs:424` | 邮箱框在 12 秒/2 次写入内未能稳定填入目标邮箱 | 在无痕窗口手动输入邮箱 |
| 92 | `登录页已有其他邮箱，已停止自动填写。请核对无痕窗口中的账号。` | 客户端核心 Rust | `desktop_switch.rs:428` | 邮箱框当前值非空且不等于目标邮箱（未 trim） | 核对无痕窗口内容 |
| 93 | `邮箱已填写，未找到可用的继续按钮。请在无痕窗口继续登录。` | 客户端核心 Rust | `desktop_switch.rs:432` | 填写邮箱后未找到或未能点击“继续”按钮 | 在无痕窗口手动点击继续 |
| 94 | `已尝试提交邮箱，尚未识别到密码页。请在无痕窗口检查登录提示或完成验证。` | 客户端核心 Rust | `desktop_switch.rs:436` | 提交邮箱 15 秒后仍停留在同一邮箱页 | 在无痕窗口检查提示或人机验证 |
| 95 | `自动换号提前结束，请查看 Codex 当前的登录状态。` | 客户端核心 Rust | `desktop_switch.rs:445` | Helper 返回 `unsupported` 或意外 EOF（含 PowerShell 未捕获异常） | 查看 Codex 状态后重试 |
| 96 | `自动换号已超时，请检查 Codex 或浏览器的登录状态。` | 客户端核心 Rust | `desktop_switch.rs:453` | 整个流程超过总超时（175s / 285s） | 检查 Codex 和浏览器当前登录状态 |
| 97 | `检测到多个匹配的 Codex 进程。请先保存任务，完全退出重复的客户端后再重试。` | 客户端核心 Rust | `desktop_switch.rs:54`, `quick_switch.rs:602` | `desktop_runtime.ps1` 重试一次后仍发现多个同 profile 的 `ChatGPT.exe` 主进程 | 退出重复的 Codex 桌面窗口后重试 |
| 98 | `目标账号已停用。请先确认可用，再切换 Codex。` | 客户端核心 Rust | `desktop_switch.rs:68` | 浏览器桌面换号目标账号处于禁用/冻结状态 | 先恢复账号可用 |
| 99 | `账号已归档，请先恢复。` | 客户端核心 Rust | `desktop_switch.rs:71` | 浏览器桌面换号目标账号已归档 | 先取消归档 |
| 100 | `请先保存目标账号的登录密码。` | 客户端核心 Rust | `desktop_switch.rs:74`, `359`, `main.rs:1445` | 自动登录/浏览器换号目标账号未录入密码 | 先编辑并保存账号密码 |
| 101 | `账号库或目标账号已更改，请重新确认换号。` | 客户端核心 Rust | `desktop_switch.rs:79` | `vault_generation` 或 `edit_version` 校验不通过（含 400ms 轮询期间后台变更） | 重新发起换号 |
| 102 | `无法保存断开结果，已保留待核对状态。请检查账号库的写入权限。` | 客户端核心 Rust | `disconnect.rs:133` | 解锁恢复已完成清理的 `pending_disconnect` 时写回 vault 失败 | 检查 `accounts.vault` 写入权限 |
| 103 | `已有 Codex 操作，请稍候。` | 客户端核心 Rust / 客户端同步与扩展 Rust | `disconnect.rs:196`, `main.rs:1423`, `main.rs:1589`；`fingerprint.rs:495` | `codex_jobs.try_write()` 立即失败（后台自动刷新/其他操作持锁）；`codex_jobs` 写锁被其他 Codex/更新任务占用 | 等待当前操作结束后重试 |
| 104 | `请先在设置中恢复 Codex CLI 路径。` | 客户端核心 Rust | `disconnect.rs:205` | 主动断开非空托管目录的 CLI 连接时 `codex_exe` 缺失或失效 | 恢复 CLI 路径或改用本地恢复清理 |
| 105 | `无法确认断开结果，已暂停此账号的检查。请在详情中核对后清理本地关联。` | 客户端核心 Rust | `disconnect.rs:228` | `codex logout` 或 `clear_local` 删除托管目录失败 | 在账号详情核对并执行本地清理 |
| 106 | `授权已更改，已保留新的连接。` | 客户端核心 Rust | `disconnect.rs:244` | 断开流程收尾时该账号已建立新的 `link`（nonce/profile 不匹配） | 刷新界面核对新连接 |
| 107 | `多个账号指向同一授权目录，已停止清理。` | 客户端核心 Rust | `disconnect.rs:56` | 发现两个不同账号的 `link.profile` 指向同一 UUID | 核对账号库重复记录，避免误清 |
| 108 | `这个账号尚未连接。` | 客户端核心 Rust | `disconnect.rs:71` | 断开连接时账号已无 `link` | 刷新界面状态 |
| 109 | `授权或断开状态已变化，请重新确认。` | 客户端核心 Rust | `disconnect.rs:73` | 传入 `profile` 或 `recovery` nonce 与当前库不一致 | 刷新详情后重新确认 |
| 110 | `记录已过期，请刷新历史记录。` | 客户端核心 Rust | `health.rs:181`（用于 `L184, 197, 207`） | 标注的切换记录（>30天）或事件（>7天）已被修剪或不存在 | 刷新历史记录 |
| 111 | `上次账号已有确认记录。` | 客户端核心 Rust | `health.rs:192` | 尝试给前一条已确认成功/核验/清理的切换记录补标“上次账号” | 无需重复标注，刷新查看 |
| 112 | `此条记录已匹配账号，请刷新查看。` | 客户端核心 Rust | `health.rs:199` | 事件已自动归属到一个有效本地账号，禁止覆盖手工标注 | 刷新查看自动归属结果 |
| 113 | `请选择有效的本地账号。` | 客户端核心 Rust | `health.rs:206` | 按轮次批量标注时未提供有效本地账号 UUID | 选择一个存在的本地账号 |
| 114 | `当前记录已有账号，请刷新后再试。` | 客户端核心 Rust | `health.rs:209` | 轮次锚点事件已存在自动或手工归属 | 刷新后再试 |
| 115 | `本轮未归属记录已变化，请刷新后重新选择。` | 客户端核心 Rust | `health.rs:222` | 预览的事件 ID 集合与当前同轮未归属事件集合不一致 | 刷新后重新选择 |
| 116 | `标注已变化，请刷新后再试。` | 客户端核心 Rust | `health.rs:231` | 乐观锁 `*manual != expected` 不匹配 | 刷新后重新标注 |
| 117 | `所选账号已移除。` | 客户端核心 Rust | `health.rs:234` | 要标注的目标账号已从账号库删除 | 选择其他账号 |
| 118 | `请在主窗口标注历史记录。` | 客户端核心 Rust | `health.rs:251` | 非 `"main"` 窗口调用 `label_history` | 在主窗口操作 |
| 119 | `默认 Codex 日志已停用。` | 客户端核心 Rust | `health.rs:262` | 默认日志停用状态下标注事件/轮次 | 在用量统计中恢复默认目录 |
| 120 | `请在主窗口查看历史记录` | 客户端核心 Rust | `health.rs:288` | 非 `"main"` 窗口调用 `read_history` | 在主窗口操作 |
| 121 | `历史记录暂不可用` | 客户端核心 Rust | `health.rs:302` | `health_scan` Mutex 中毒 | 重启应用 |
| 122 | `账号信息已变化，请重新读取` | 客户端核心 Rust | `health.rs:337` | 扫描日志期间 `default_logs_enabled` 或 `Owners::new` 发生变化（含后台额度刷新！） | 重新读取 |
| 123 | `历史记录读取失败` | 客户端核心 Rust | `health.rs:385` | `read_history` 的 `spawn_blocking` Join 失败 | 重试 |
| 124 | `无法访问历史记录` | 客户端核心 Rust | `health.rs:73` | `health-{salt}.cache` 的 `try_exists()` 失败 | 检查数据目录权限 |
| 125 | `本地历史记录无法读取，已保留原文件` | 客户端核心 Rust | `health.rs:75` | `health-{salt}.cache` 存在但 `key.read` 返回 `None`（含瞬态占用或损坏） | 核对文件占用/完整性 |
| 126 | `请选择本次导入的账号。` | 客户端核心 Rust | `import.rs:133` | `update_batch` 传入空列表或 > 1000 条 | 重新选择有效批次 |
| 127 | `本次导入的账号列表包含重复记录。` | 客户端核心 Rust | `import.rs:141` | `update_batch` 传入重复 UUID | 关闭重开批次弹窗 |
| 128 | `本次导入的账号已变化，请关闭窗口后重试。` | 客户端核心 Rust | `import.rs:147` | `update_batch` 中有账号已被删除 | 关闭弹窗后重试 |
| 129 | `请检查订阅购买日。` | 客户端核心 Rust | `import.rs:166` | 批量选项的 `subscription_purchase_date` 未通过 `valid_date` | 按 `YYYY-MM-DD` 填写 |
| 130 | `2FA 链接的格式无效。` | 客户端核心 Rust | `import.rs:213` | `otpauth://` URL 解析失败 | 检查 URI 完整性 |
| 131 | `只支持 TOTP 验证器链接。` | 客户端核心 Rust | `import.rs:215` | `otpauth://` 主机名不是 `totp`（如 `hotp`） | 使用 TOTP 链接或纯 Base32 密钥 |
| 132 | `2FA 链接包含重复密钥。` | 客户端核心 Rust | `import.rs:221` | `otpauth://` 查询参数含多个 `secret` | 删除重复 `secret` 参数 |
| 133 | `只支持 SHA1 验证器。` | 客户端核心 Rust | `import.rs:223` | `otpauth://` 的 `algorithm` 非 `SHA1` | 核对验证器算法 |
| 134 | `只支持六位验证码。` | 客户端核心 Rust | `import.rs:225` | `otpauth://` 的 `digits` 非 `6` | 核对验证器位数 |
| 135 | `只支持 30 秒更新的验证码。` | 客户端核心 Rust | `import.rs:226` | `otpauth://` 的 `period` 非 `30` | 核对验证器周期 |
| 136 | `2FA 链接缺少密钥。` | 客户端核心 Rust | `import.rs:232` | `otpauth://` 缺少 `secret` 或为空 | 补全 `secret` 参数 |
| 137 | `请同时填写起始编号和结束编号。` | 客户端核心 Rust | `import.rs:30` | 批量导入/改号中起止编号仅填写了一项 | 补全另一项或同时留空 |
| 138 | `编号必须为 1 到 4294967295 之间的整数。` | 客户端核心 Rust | `import.rs:39` | 起始/结束编号非纯 ASCII 正整数或超出 `u32::MAX` | 输入正整数 |
| 139 | `结束编号不能小于起始编号。` | 客户端核心 Rust | `import.rs:44` | `start > end` | 调整起止编号顺序 |
| 140 | `一次最多导入 1000 行，且文本不能超过 512 KB。` | 客户端核心 Rust | `import.rs:56` | 导入文本 > 512 KiB 或 `lines().count() > 1000`（含空行） | 分批导入 |
| 141 | `需要三个字段，使用四个半角连字符分隔。` | 客户端核心 Rust | `import.rs:71` | 导入行不包含 `----` | 调整分隔符为 `邮箱----密码----2FA` |
| 142 | `缺少 2FA 字段，可以保留为空。` | 客户端核心 Rust | `import.rs:74` | 导入行仅有一个 `----`（无尾部 `----`） | 【本轮已自适应消除】批量导入支持 2 列（邮箱 + 密码）与无尾 `----` 格式，缺 2FA 自动视为空。 原处理：补齐尾部 `----` |
| 143 | `邮箱格式无效。` | 客户端核心 Rust | `import.rs:77` | 导入行邮箱未通过 `validate_email`（含行首 UTF-8 BOM 等） | 修正邮箱格式 |
| 144 | `邮箱已存在，已跳过。` | 客户端核心 Rust | `import.rs:80` | 导入行邮箱已存在于账号库或本批前序行中（单行跳过，不中止整批） | 核对重复记录 |
| 145 | `密码字段为空。` | 客户端核心 Rust | `import.rs:83` | 导入行密码为空 | 补填密码 |
| 146 | `无法读写账号集群布局。` | 客户端核心 Rust | `main.rs:1056` | `account_cluster_layout` 的 `spawn_blocking` Join 失败 | 重试 |
| 147 | `账号集群布局无效或过大` | 客户端核心 Rust | `main.rs:1078` | 集群布局 JSON `version != 1`、缺 `groups`/`positions` 或序列化 > 2 MB | 重置或缩减布局数据 |
| 148 | `请在主窗口编辑账号。` | 客户端核心 Rust | `main.rs:1109` | 非 `"main"` 窗口调用 `read_editor_credentials` | 在主窗口编辑 |
| 149 | `这个账号没有保存密码。` | 客户端核心 Rust | `main.rs:1129` | `reveal_password` 时 `password` 为空 | 先编辑并保存密码 |
| 150 | `这个账号没有保存验证器密钥。` | 客户端核心 Rust | `main.rs:1140` | `read_totp` 时 `totp` 为空 | 先录入 2FA 密钥 |
| 151 | `请在账号簿主窗口复制收据。` | 客户端核心 Rust | `main.rs:1155` | 非 `"main"` 窗口调用 `copy_receipt_image` | 在主窗口操作 |
| 152 | `无法访问账号簿窗口。` | 客户端核心 Rust | `main.rs:1160`, `main.rs:1194` | `window.hwnd()` 获取失败 | 确认主窗口正常后重试 |
| 153 | `请在账号簿主窗口复制验证码。` | 客户端核心 Rust | `main.rs:1182` | 非 `"main"` 窗口调用 `copy_mail_code` | 在主窗口操作 |
| 154 | `验证码格式无效。` | 客户端核心 Rust | `main.rs:1186` | `code.trim()` 为空、长度 > 12 或含非 ASCII 数字字符 | 检查验证码内容 |
| 155 | `账号簿窗口已关闭。` | 客户端核心 Rust | `main.rs:1193` | `copy_and_clear` 找不到 `"main"` 窗口 | 重新打开主窗口 |
| 156 | `请选择本机文件。` | 客户端核心 Rust | `main.rs:1204` | 文件对话框返回非本机路径 URI | 选择本机磁盘上的文件 |
| 157 | `未找到 Codex CLI。请安装 Codex CLI，或选择已有的 codex.exe。` | 客户端核心 Rust | `main.rs:1244` | `PATH` 与 `OpenAI.Codex` Store 包均未找到 `codex.exe` | 安装 Codex 或手动选择 `codex.exe` |
| 158 | `请选择可信来源的 codex.exe。` | 客户端核心 Rust | `main.rs:1276` | 所选文件非绝对路径、非普通文件或文件名不是 `codex.exe` | 选择合法的 `codex.exe` |
| 159 | `无法保存 CLI 路径。` | 客户端核心 Rust | `main.rs:1281` | `fs::write(executable_config)` 失败 | 检查数据目录权限与占用 |
| 160 | `无法选择 Codex 程序。` | 客户端核心 Rust | `main.rs:1286` | `choose_codex` 的 `spawn_blocking` Join 失败 | 重试 |
| 161 | `无法锁定消费账本。` | 客户端核心 Rust | `main.rs:1304`, `main.rs:1342` | 导出/恢复备份时 `usage_scan` Mutex 中毒 | 重启应用 |
| 162 | `无法导出加密备份。` | 客户端核心 Rust | `main.rs:1312` | `export_backup` 的 `spawn_blocking` 任务 Join 失败 | 重试 |
| 163 | `设备同步中，请稍后再恢复。` | 客户端核心 Rust | `main.rs:1341` | 恢复备份时 `state.devices.try_lock()` 失败 | 等待团队同步完成后重试 |
| 164 | `无法恢复加密备份。` | 客户端核心 Rust | `main.rs:1381` | `restore_backup` 的 `spawn_blocking` 任务 Join 失败 | 重试 |
| 165 | `授权链接已失效。` | 客户端核心 Rust | `main.rs:1404` | 复制当前登录链接时无匹配 attempt 或已进入收尾/取消阶段 | 重新发起授权 |
| 166 | `无法创建本地数据目录。` | 客户端核心 Rust | `main.rs:144` | 启动时 `fs::create_dir_all(directory)` 失败（权限不足或路径非法） | 检查数据目录权限或 `--data-dir` 路径 |
| 167 | `无法开始 Codex 登录。` | 客户端核心 Rust | `main.rs:1450` | `login_attempt` Mutex 中毒 | 重启应用 |
| 168 | `授权期间账号邮箱发生变化，请重新连接。` | 客户端核心 Rust | `main.rs:1504` | OAuth 授权返回后账号邮箱已被修改 | 用新邮箱重新连接 |
| 169 | `无法打开账号簿。` | 客户端核心 Rust | `main.rs:151` | 打开/创建 `instance.lock` 失败 | 检查数据目录读写权限与杀毒拦截 |
| 170 | `新授权尚未完成身份和额度核验，已保留原连接。请核对工作区和网络后再试。` | 客户端核心 Rust | `main.rs:1511` | 覆盖已有连接时，新登录未拿到 `Connected` 状态或缺少 `user_id` | 检查代理/工作区后重试 |
| 171 | `Codex 检查进程中断。` | 客户端核心 Rust | `main.rs:1707` | 批量刷新 `JoinSet` 中某个子任务 panic/被取消 | 重试刷新 |
| 172 | `数据目录须为完整路径。` | 客户端核心 Rust / 客户端同步与扩展 Rust | `main.rs:1829`；`cli.rs:77` | 命令行 `--data-dir` 缺少参数或传入相对路径 | 传入绝对路径启动；提供完整绝对路径（如 `C:\...`） |
| 173 | `账号库仍在使用中。请从系统托盘打开账号簿，或等上一个进程退出后重试。` | 客户端核心 Rust | `main.rs:1851` | 启动重试 20 次（约 2 秒）后 `instance.lock` 仍被占用且未能通过 `activate_existing` 激活已有窗口 | 从系统托盘打开或待旧进程彻底退出后再启动 |
| 174 | `账号库暂时无法读取。` | 客户端核心 Rust | `main.rs:202` | `AppState.inner` Mutex 中毒（poisoned） | 重启应用 |
| 175 | `本机 Codex 正在检测登录或切换账号，请稍后再试。` | 客户端核心 Rust | `main.rs:331` | `reserve_desktop()` 尝试非阻塞获取 `desktop_job` 失败 | 等待当前桌面检测或换号完成 |
| 176 | `无法读取账号库。` | 客户端核心 Rust | `main.rs:335` | `reserve_desktop()` 获取 `self.inner.lock()` 失败（Mutex 中毒） | 重启应用 |
| 177 | `这条账号记录已不存在。` | 客户端核心 Rust | `main.rs:374`, `main.rs:381` | 根据 UUID 在 `book.accounts` 中找不到记录（已被删除） | 刷新账号列表 |
| 178 | `邮箱匹配多条记录，请核对后再检测。` | 客户端核心 Rust | `main.rs:402` | 台账中存在多条同邮箱记录 | 清理重复邮箱记录后再检测 |
| 179 | `台账中的授权待核对，请先检查账号详情。` | 客户端核心 Rust | `main.rs:420` | 对应账号被手动禁用/冻结、处于 `pending_disconnect`，或关联 CLI 邮箱不一致/状态为 `Reauth`/`IdentityMismatch` | 在账号详情核对授权（部分重叠 PR `#49`/`#50`） |
| 180 | `请先在设置中选择 Codex CLI。` | 客户端核心 Rust / 前端核心 UI | `main.rs:439`, `1432`, `1636`, `quick_switch.rs:772`；`src/main.tsx:710`, `src/main.tsx:1012` | 未配置 `codex_exe` 或其指向文件已不存在（如 Store 更新后旧目录被删）；未配置 `codexPath` 时手动刷新 CLI 额度或发起独立 CLI 连接 | 在设置中自动查找/重新选择 `codex.exe`；前往「设置 → Codex CLI」自动查找或手动选择可执行程序 |
| 181 | `账号库或 Codex 配置已更改。` | 客户端核心 Rust | `main.rs:463` | 桌面身份检测期间锁库、切换代理或修改了 `codex_exe` | 重新发起检测 |
| 182 | `未核验登录身份，未同步。` | 客户端核心 Rust | `main.rs:514` | `desktop_quota` 返回的观测状态非 `Connected` | 检查桌面登录状态并重试 |
| 183 | `账号库已锁定，请先解锁。` | 客户端核心 Rust | `main.rs:59`（供 `Inner::vault` 及 `main.rs`/`health.rs`/`account_activity.rs`/`desktop_switch.rs`/`quick_switch.rs`/`usage_commands.rs`/`credential_window.rs` 多处引用） | 账号库未解锁、空闲超时自动锁定或 `vault_generation` 过期；也被 `quick_switch.rs:384,1516,1663,1711` 复用为非主窗口拒绝提示 | 重新解锁账号库或刷新界面状态后重试 |
| 184 | `账号簿已打开，请切换到已有窗口。` | 客户端核心 Rust | `main.rs:60`（用于 `main.rs:152`） | `instance.lock` 独占锁已被同数据目录的另一实例持有（启动阶段会先尝试唤醒已有窗口） | 切换到已运行的账号簿窗口或等待旧进程退出 |
| 185 | `账号库的状态已变化，请重新打开此窗口。` | 客户端核心 Rust | `main.rs:612` | `unlock` 时 `create` 标志与磁盘 `accounts.vault` 是否存在不匹配 | 刷新/重开解锁界面 |
| 186 | `此账号冻结中，请先解除冻结。` | 客户端核心 Rust | `main.rs:63`（用于 `L1442, L1501`） | 尝试为冻结状态账号连接 Codex | 先解除冻结再连接 |
| 187 | `无法打开加密库。` | 客户端核心 Rust | `main.rs:630` | `unlock` 的 `spawn_blocking` 任务 Join 失败（panic/取消） | 重试或重启应用 |
| 188 | `本机解锁凭据不可用，请输入主密码。` | 客户端核心 Rust | `main.rs:641` | `Vault::from_device` 失败（DPAPI 凭据缺失、损坏、跨用户或密码已变） | 改用主密码解锁并重新信任设备 |
| 189 | `此账号已手动标记为不可用，无法连接 Codex。` | 客户端核心 Rust | `main.rs:65`（用于 `L1442, L1501`） | 尝试为手动标记不可用的账号连接 Codex | 先恢复账号可用状态 |
| 190 | `无法使用本机解锁。` | 客户端核心 Rust | `main.rs:650` | `unlock_device` 的 `spawn_blocking` 任务 Join 失败 | 改用主密码解锁 |
| 191 | `账号列表已变化，请重试。` | 客户端核心 Rust | `main.rs:672` | `reorder_accounts` 传入 ID 数量与当前账号总数不一致 | 刷新列表后重新拖动排序 |
| 192 | `排序列表不完整，请重试。` | 客户端核心 Rust | `main.rs:681` | `reorder_accounts` 传入 ID 重复或包含已不存在的 ID | 刷新列表后重试 |
| 193 | `请先拖动一条账号。` | 客户端核心 Rust | `main.rs:696` | 从未自定义排序时启用 `manual_order` | 先手动拖动至少一条账号 |
| 194 | `账号已加入团队，请在设备工作台修改团队编号。` | 客户端核心 Rust | `main.rs:743` | 批量改号 `update_import_batch` 目标账号已在团队中 | 在设备工作台修改团队编号 |
| 195 | `团队正在同步，请稍后保存个人编号。` | 客户端核心 Rust | `main.rs:790` | 保存个人编号时 `state.devices.try_lock()` 失败 | 等待同步结束再保存 |
| 196 | `请先选择账号。` | 客户端核心 Rust | `main.rs:905` | `mark_accounts` 传入空 `ids` | 至少勾选一条账号 |
| 197 | `Codex 操作正在进行，请稍后再试。` | 客户端核心 Rust | `main.rs:977`, `main.rs:1325` | 删除账号或恢复备份时 `codex_jobs.try_write()` 失败 | 等待当前 Codex 操作结束 |
| 198 | `请先恢复 Codex CLI 路径，以便移除此账号的本地授权。` | 客户端核心 Rust | `main.rs:993` | 删除带有 `link` 的账号时 `codex_exe` 缺失或失效（未判断目录是否已不存在） | 恢复 CLI 路径后再删 |
| 199 | `请先在本机授权中解除该账号的独立实例，保留会话后再删除。` | 客户端核心 Rust | `main.rs:996` | 删除账号时该账号仍存在独立实例 `auth.json` | 先在本机授权中清除独立实例授权 |
| 200 | `请选择未来的冻结提醒时间。` | 客户端核心 Rust / 前端核心 UI | `model.rs:187`；`src/ui.tsx:260` | 冻结状态新设置的 `freeze_until <= now()` 或超出公元 9999 年上限；冻结弹窗或编辑器中填写的 `datetime-local` 无效或 `<= 当前秒` | 选择当前时间之后的提醒时间；选择晚于当前时间的提醒时刻或改选「不设期限」 |
| 201 | `归档原因限 160 字，请勿使用换行符。` | 客户端核心 Rust | `model.rs:444` | 归档原因字符数 > 160 或包含控制字符（如 `\n`/`\r`/`\t`） | 删去换行符并控制在 160 字内 |
| 202 | `此账号的断开操作尚未完成，请先在详情中核对。` | 客户端核心 Rust | `model.rs:461` | `link.pending_disconnect.is_some()` 时尝试换号/删除/重连/保存采样 | 在账号详情中核对并完成断开清理 |
| 203 | `2FA 密钥太长。` | 客户端核心 Rust | `model.rs:673` | 去除空白和 `-` 后 Base32 密钥 > 256 字符 | 检查是否粘贴了多余内容 |
| 204 | `请输入验证器提供的 Base32 密钥。` | 客户端核心 Rust | `model.rs:678` | Base32 解码失败（含直接粘贴 `otpauth://` 到单账号编辑器、全角空格/零宽字符等） | 核对密钥格式 |
| 205 | `2FA 密钥太短，请检查是否完整复制。` | 客户端核心 Rust | `model.rs:681` | Base32 解码后字节数 `< 10`（少于 80 bit） | 确认完整复制了 2FA 密钥 |
| 206 | `2FA 密钥无效。` | 客户端核心 Rust | `model.rs:691`, `model.rs:693` | 已存储 TOTP 密钥解码或 HMAC-SHA1 初始化失败 | 重新录入有效 2FA 密钥 |
| 207 | `账号编号需为 1 到 32 个字符。` | 客户端核心 Rust | `model.rs:768` | `number.trim()` 为空、> 32 字符或含控制字符 | 填写 1~32 字符的有效编号 |
| 208 | `请检查登录邮箱和原邮箱的格式。` | 客户端核心 Rust | `model.rs:773` | 登录邮箱或非空原邮箱未通过 `validate_email`（缺 `@`、含空白/控制字符、>320 字节） | 核对邮箱格式 |
| 209 | `备注最多 2000 字。` | 客户端核心 Rust | `model.rs:776` | `notes`（未 trim 前）字符数 > 2000 | 精简备注至 2000 字内 |
| 210 | `请检查改绑日期和订阅日期。` | 客户端核心 Rust | `model.rs:784` | 日期非严格 `YYYY-MM-DD`、时间非 `HH:MM`、或无订阅日期却有订阅时间 | 按 `YYYY-MM-DD` / `HH:MM` 填写 |
| 211 | `最多添加 10 个标签，每个标签限 18 个 UTF-8 字节（约 6 个汉字）。` | 客户端核心 Rust | `model.rs:799` | 去重后标签 > 10 个，或新增标签字节数 > 18 或含控制字符 | 减少标签数量或缩短新标签长度 |
| 212 | `密码字段太长。` | 客户端核心 Rust | `model.rs:806` | 密码 UTF-8 字节数 > 4096 | 检查是否误粘贴了长文本 |
| 213 | `设置值超出范围。` | 客户端核心 Rust | `model.rs:908` | `lock_minutes`/`review_days`/`auto_refresh_minutes`/`browser` 不在白名单枚举内 | 恢复合法设置值 |
| 214 | `此身份 ID 与其他账号重复，已暂停匹配。请核对账号和工作区。` | 客户端核心 Rust | `ownership.rs:14`（及 `quick_switch.rs:297`, `main.rs:1759`） | 同一 `user_id` 关联到账号库中多条不同记录 | 核对并合并/清理重复账号 |
| 215 | `仅匹配到邮箱，未返回身份 ID。无法核验身份或归属账号范围内的日志。` | 客户端核心 Rust | `ownership.rs:15`（用于 `codex.rs:750`, `main.rs:542`） | CLI 返回有效邮箱但缺少 `userId` | 升级 Codex CLI 或重新授权核验 |
| 216 | `返回的身份或工作区不唯一，请确认当前工作区后再检查。` | 客户端核心 Rust | `ownership.rs:16`（用于 `codex.rs:82,84,102,115`） | `account/read` 返回相互矛盾的 `userId`/`workspaceId` 或多个未选定的 `workspaces` | 确认单一工作区后复检 |
| 217 | `独立 CLI 仍绑定旧工作区。请先在账号详情中重新连接或断开旧 CLI，再授权新工作区。` | 客户端核心 Rust | `ownership.rs:164` | 桌面重新授权切换工作区时，该账号仍存在绑定旧工作区的独立 CLI `link` | 先重连或断开独立 CLI 再授权桌面新工作区 |
| 218 | `本次缺少原身份 ID，已保留旧归属。请核对授权后再检查。` | 客户端核心 Rust | `ownership.rs:26` | 账号已有固定 `user_id`，但本次检测未返回 `user_id` | 核对客户端/授权状态 |
| 219 | `同一邮箱返回了不同身份 ID，已保留旧归属。请核对授权，其他身份请另建记录。` | 客户端核心 Rust | `ownership.rs:28` | 同邮箱返回了与历史归属不同的 `user_id` | 为新身份另建记录或核对登录账号 |
| 220 | `未能核对原工作区，已保留旧归属。请检查工作区后再试。` | 客户端核心 Rust | `ownership.rs:33` | 账号已有固定 `workspace_id`，但本次未返回工作区 | 核对工作区后再试 |
| 221 | `工作区与原绑定不符，已保留旧归属。请切回原工作区再试。` | 客户端核心 Rust | `ownership.rs:35` | 本次返回工作区与历史绑定不一致且未通过 `reconcile_login` | 切回原工作区或重连 |
| 222 | `无法确认桌面进程。` | 客户端核心 Rust | `quick_switch.rs:1049` | `probe` 返回非 `closed`/`active-task`/`open:<pid>` | 重试 |
| 223 | `客户端登录结果待核对，请在窗口中检查邮箱与工作区。` | 客户端核心 Rust | `quick_switch.rs:1071` | 启动复核非 `opened` 或启动后 `auth.json` 身份不符 | 打开 Codex 窗口核对账号与工作区 |
| 224 | `无法确认独立窗口。` | 客户端核心 Rust | `quick_switch.rs:1087` | 独立实例 `probe` 返回非 `running`/`closed` | 重试 |
| 225 | `请先退出该账号的独立窗口。` | 客户端核心 Rust | `quick_switch.rs:1091` | `ForgetInstance` 时独立实例正在运行 | 退出独立窗口后再清除 |
| 226 | `无法创建独立目录。` | 客户端核心 Rust | `quick_switch.rs:1097` | 创建 `desktop-local/instances/{id}/home` 失败 | 检查目录权限与磁盘空间 |
| 227 | `正在运行的实例没有可用授权，请在该窗口登录。` | 客户端核心 Rust | `quick_switch.rs:1104` | 独立实例窗口正在运行但目录下没有 `auth.json` | 在独立窗口内登录，或关闭后由账号簿授权 |
| 228 | `Codex 有任务正在运行。请等任务结束后再解除授权。` | 客户端核心 Rust | `quick_switch.rs:1155` | 解除本机授权时检测到活动任务 | 待任务结束后再解除 |
| 229 | `请退出对应的 Codex 窗口后再解除授权。` | 客户端核心 Rust | `quick_switch.rs:1159` | 被动冻结清理（`RevokeFrozen` + `automatic`）发现目标窗口仍在运行 | 退出对应窗口后自动/手动解除 |
| 230 | `Codex 仍在运行，请先结束任务并退出该窗口。` | 客户端核心 Rust | `quick_switch.rs:1175` | 解除授权尝试退出窗口后未返回 `closed` | 手动退出窗口后重试 |
| 231 | `桌面授权已变化，请重新确认。` | 客户端核心 Rust | `quick_switch.rs:1305` | 停止旧窗口前 `auth.json` 原始字节发生变化（含同账号续期） | 重新确认换号 |
| 232 | `客户端尚未退出，本次未替换授权。` | 客户端核心 Rust | `quick_switch.rs:1316` | 停止旧默认窗口未返回 `closed` | 手动退出默认窗口后重试 |
| 233 | `退出期间桌面身份发生变化，已保留最新登录，未切换。` | 客户端核心 Rust | `quick_switch.rs:1332` | 退出旧窗口期间 `auth.json` 变成了不同身份/工作区或原本就已激活目标账号 | 核对桌面当前登录 |
| 234 | `已成功切换。重复缓存未清除，请在本机授权中核对。` | 客户端核心 Rust | `quick_switch.rs:1400` | 切换并启动验证均已成功，但删除旧 `.dpapi` 缓存失败（见 Cat 4，返回 `outcome: "cleanup"`） | 在本机授权中清理残留缓存 |
| 235 | `无法锁定桌面授权目录。` | 客户端核心 Rust | `quick_switch.rs:1412` | 打开锁文件（`switch.lock` / `.account-desk-switch.lock`）失败 | 检查目录权限 |
| 236 | `其他换号操作尚未结束。` | 客户端核心 Rust | `quick_switch.rs:1413` | `fs2::try_lock_exclusive` 失败（同目录或另一账号簿数据目录正在换号） | 等待另一换号完成 |
| 237 | `授权在切换期间发生变化，已保留较新的登录。` | 客户端核心 Rust | `quick_switch.rs:1425` | `persist_if_unchanged` 写前复核发现文件内容与快照不等 | 重新核对并切换 |
| 238 | `请先授权 Codex，或核验本机当前登录。` | 客户端核心 Rust / 客户端同步与扩展 Rust | `quick_switch.rs:1492`；`fingerprint.rs:557` | 刷新缓存额度/订阅/指纹测试时无已验证桌面、无 `.dpapi` 且无独立实例授权；无独立 profile、无快速切换缓存且非当前已核验桌面登录账号 | 先授权或核验当前桌面登录；先授权 Codex 或核验本机当前登录 |
| 239 | `监控分配已变化，等待下一轮同步。` | 客户端核心 Rust | `quick_switch.rs:1519`, `1666` | 协同监控自动刷新时本设备已不再负责该账号 | 正常轮换，等待下一轮同步 |
| 240 | `请先刷新本机额度以核对账号。` | 客户端核心 Rust | `quick_switch.rs:1543` | 刷新订阅日期前账号尚无与当前本机授权匹配的在线核验桌面观测 | 先刷新一次本机额度 |
| 241 | `冻结状态已变更，已停止清理。` | 客户端核心 Rust | `quick_switch.rs:157` | `RevokeFrozen` 执行时账号已不再处于 `Frozen` 状态 | 无需处理 |
| 242 | `无法创建指纹测试的临时授权目录。` | 客户端核心 Rust | `quick_switch.rs:1611` | 创建指纹测试临时目录、写 `config.toml` 或 `auth.json` 失败 | 检查数据目录权限与空间 |
| 243 | `账号已归档、冻结或停用，不能启动。` | 客户端核心 Rust | `quick_switch.rs:165` | 尝试对归档/冻结/停用账号执行授权、一键切换或独立实例 | 先恢复账号可用状态 |
| 244 | `额度查询被拒绝（HTTP 401），已暂停自动监控。请先手动刷新额度，若仍被拒绝，再核对本机授权。` | 客户端核心 Rust | `quick_switch.rs:1694` | `refresh_saved_desktop` 收到 `REAUTH` 并暂停该账号自动监控 | 手动刷新复核，仍 401 则重新授权 |
| 245 | `另一个桌面操作仍在进行，请稍后再试。` | 客户端核心 Rust | `quick_switch.rs:1715` | `quick_desktop` 等待 `desktop_job` 超过 3 秒仍被占用 | 等待当前桌面操作完成 |
| 246 | `已有 Codex 操作，请稍后再试。` | 客户端核心 Rust | `quick_switch.rs:1725` | `quick_desktop` 时 `codex_jobs.try_write()` 失败 | 等待当前 Codex 操作结束 |
| 247 | `无法打开本机授权目录。` | 客户端核心 Rust | `quick_switch.rs:1728` | 创建 `desktop-local` 目录失败 | 检查数据目录权限 |
| 248 | `尚未检测到目标窗口。` | 客户端核心 Rust | `quick_switch.rs:27` | 启动/就绪检查未检测到目标 Codex 进程或主窗口句柄 | 复核已启动的 Codex 窗口 |
| 249 | `默认 Codex 登录的邮箱对应多条记录，请先核对重复账号。` | 客户端核心 Rust | `quick_switch.rs:274` | `resolve_outgoing` 发现台账中存在多条与当前桌面邮箱相同的记录 | 清理重复账号记录 |
| 250 | `暂时无法确认窗口状态，请打开对应的 Codex 窗口核对。` | 客户端核心 Rust | `quick_switch.rs:28` | Helper 返回 `hidden`/`window`（窗口在托盘无法还原或存在多个标题窗口） | 手动从托盘打开对应 Codex 窗口核对 |
| 251 | `默认 Codex 仍用换绑前的邮箱，缺少可核对的身份和工作区。请核对原账号，无需重复添加目标账号。` | 客户端核心 Rust | `quick_switch.rs:286` | 默认桌面邮箱仅匹配某条记录的 `previous_email`，但未曾锁定 `owner.user_id` | 先核对原账号身份或手动登出默认桌面 |
| 252 | `默认 Codex 的登录与当前账号簿无法匹配。请核对切出账号或打开独立实例，目标账号无需重复添加。` | 客户端核心 Rust | `quick_switch.rs:288` | 默认桌面登录的是未收录在当前账号簿的账号（且非已撤回团队账号） | 将当前桌面账号加入账号簿、手动登出或改开独立实例 |
| 253 | `桌面响应超时，请核对当前窗口。` | 客户端核心 Rust | `quick_switch.rs:29` | Helper 子进程执行超时（`ready` 26s / 其他 16s） | 检查桌面 Codex 响应后重试 |
| 254 | `身份或工作区不匹配，已停止切换。请核对目标账号。` | 客户端核心 Rust | `quick_switch.rs:30` | 多处身份/工作区/版本/缓存归属一致性断言失败 | 核对目标账号和本机授权 |
| 255 | `已找到默认 Codex 对应的账号，但工作区无法核对。请先检查原账号的工作区。` | 客户端核心 Rust | `quick_switch.rs:309` | 换绑后按 `user_id` 找到原账号，但 `owner.workspace_id` 缺失或与当前桌面工作区不一致 | 先核对原账号工作区 |
| 256 | `快速切换需要 Codex 文件授权。当前存储方式不兼容，请使用浏览器登录。` | 客户端核心 Rust | `quick_switch.rs:31` | `config.toml` 非 `file` 存储/解析失败、`auth.json` 为 API Key 或非 `chatgpt` 模式、或文件超 1 MiB/空 | 确认 `config.toml` 使用 `file` 存储或改用浏览器登录 |
| 257 | `默认 Codex 登录的账号已归档、冻结或停用，请先核对原账号。` | 客户端核心 Rust | `quick_switch.rs:315` | 当前登录在默认桌面的切出账号已归档/冻结/停用 | 恢复或解除当前账号后再换号 |
| 258 | `检测到 Codex 正在处理任务。可等待任务结束，或取消换号。` | 客户端核心 Rust | `quick_switch.rs:32` | 检测到活动任务且未选等待或等待 45 秒仍未空闲 | 等待任务完成后再换号 |
| 259 | `已取消，本次没有替换默认桌面授权。` | 客户端核心 Rust | `quick_switch.rs:33` | 用户在提交窗口变更前取消操作 | 无需处理 |
| 260 | `无法读取本机桌面授权。` | 客户端核心 Rust | `quick_switch.rs:39` | 打开或读取 `auth.json` / `.dpapi` 失败 | 检查文件存在性与占用 |
| 261 | `无法使用 ChatGPT 的程序包启动入口。请检查 Windows「应用执行别名」中的 chatgpt-desktop.exe，再重试。` | 客户端核心 Rust | `quick_switch.rs:454` | `%LOCALAPPDATA%\Microsoft\WindowsApps\OpenAI.Codex_2p2nqsd0c76g0\chatgpt-desktop.exe` 不存在或不是 `IO_REPARSE_TAG_APPEXECLINK` | 在 Windows 应用执行别名中启用 `chatgpt-desktop.exe` |
| 262 | `找不到官方客户端。` | 客户端核心 Rust | `quick_switch.rs:521` | Helper 返回的 `start:` 路径不是绝对路径下的 `ChatGPT.exe` 文件 | 修复安装 Microsoft Store 版 Codex |
| 263 | `缺少 Windows 目录。` | 客户端核心 Rust | `quick_switch.rs:569` | `SystemRoot` 环境变量缺失 | 检查系统环境变量 |
| 264 | `无法调用桌面客户端。` | 客户端核心 Rust | `quick_switch.rs:576` | 启动 PowerShell Helper 进程失败 | 检查 PowerShell 执行环境 |
| 265 | `无法发送桌面操作。` | 客户端核心 Rust | `quick_switch.rs:584` | 向 Helper stdin 写入请求失败 | 重试 |
| 266 | `无法确认窗口状态。` | 客户端核心 Rust | `quick_switch.rs:591` | `child.wait_with_output()` 失败 | 重试 |
| 267 | `复查后对应的 Codex 窗口进程仍在运行，未替换授权。请保存任务并正常退出该窗口。` | 客户端核心 Rust | `quick_switch.rs:598` | `stop` 发送 `Ctrl+Q` / `WM_CLOSE` 并轮询 1.2 秒后进程仍在运行 | 手动完全退出该 Codex 窗口后重试 |
| 268 | `无法确认对应的 Codex 进程是否已退出，未替换授权。请核对当前窗口。` | 客户端核心 Rust | `quick_switch.rs:599` | `stop` 轮询中抛异常或第 8 次恰好首次退出未达连续 2 次空扫 | 核对窗口是否已退出后重试 |
| 269 | `客户端已启动，尚未核对窗口邮箱。请打开侧栏并检查账号。` | 客户端核心 Rust | `quick_switch.rs:600` | Helper 返回 `identity` | 在 Codex 侧栏确认当前账号 |
| 270 | `当前 Codex 窗口没有正确的程序包身份，Skydive 无法启动。请先保存任务并从托盘退出该窗口，再用账号簿重新打开。` | 客户端核心 Rust | `quick_switch.rs:603` | `GetPackageFullName` 与 Store 包全名不匹配（直接启动了 exe 而非包别名） | 从托盘退出该窗口，由账号簿重新打开 |
| 271 | `窗口已发生变化，本次未替换授权。` | 客户端核心 Rust | `quick_switch.rs:604` | `stop` 时目标 PID 与实测进程 PID 不一致 | 重新发起切换 |
| 272 | `无法唯一确认 Codex 窗口，请检查客户端和后台进程。` | 客户端核心 Rust | `quick_switch.rs:605` | Helper 返回未知状态/异常输出（如 `unsupported`、客户端更新、非托管 `--user-data-dir`） | 检查 Codex 后台进程后重试 |
| 273 | `登录设置已变更，请重新确认。` | 客户端核心 Rust | `quick_switch.rs:722` | 快速切换/授权期间修改了 `codex_exe`、代理或浏览器设置 | 重新确认并重试 |
| 274 | `无法创建临时登录目录。` | 客户端核心 Rust | `quick_switch.rs:776` | `tempfile::Builder::new().tempdir_in(desktop-local)` 失败 | 检查数据目录权限与空间 |
| 275 | `Codex 拒绝续期，请重新授权。` | 客户端核心 Rust | `quick_switch.rs:853` | 临时 `DesktopStage::Renew` 返回 `Failure::Auth` | 重新走浏览器授权 |
| 276 | `Codex 未检测到登录，请重新授权。` | 客户端核心 Rust | `quick_switch.rs:856` | 临时 `DesktopStage::Renew` 返回 `Failure::SignedOut` | 重新走浏览器授权 |
| 277 | `再次查询额度仍返回 HTTP 401，未切换账号。请核对工作区后重试。` | 客户端核心 Rust | `quick_switch.rs:872` | 续期后再次在线核验仍返回 HTTP 401 | 核对工作区状态或重新授权 |
| 278 | `本机没有可用授权，请先授权 Codex。` | 客户端核心 Rust | `quick_switch.rs:883` | 既无 `.dpapi` 缓存也无独立实例 `auth.json` | 先点击“授权 Codex” |
| 279 | `独立实例仍在运行，请退出后重试。` | 客户端核心 Rust | `quick_switch.rs:901` | 回收独立实例授权时 `stop` 未返回 `closed` | 手动退出独立实例窗口后重试 |
| 280 | `未能清理授权文件，请关闭相关实例后重试。` | 客户端核心 Rust | `quick_switch.rs:99` | `fs::remove_file` 失败且非 `NotFound` | 关闭对应实例后重试 |
| 281 | `正在恢复账号库，请在恢复完成后重试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 备份恢复任务执行期间触发其他 Codex 账号任务（`beta.3` 按账号任务隔离） | 等待恢复完成后重试 |
| 282 | `正在安装应用更新，请稍后再试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 应用更新安装期间触发其他 Codex 账号任务 | 等待应用更新完成后重试 |
| 283 | `仍有账号任务在运行，请在任务结束后恢复备份。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 存在运行中的账号任务时触发备份恢复 | 等待当前账号任务结束或取消后再恢复备份 |
| 284 | `仍有账号任务在运行，请在任务结束后安装更新。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 存在运行中的账号任务时触发应用更新安装 | 等待当前账号任务结束或取消后再安装更新 |
| 285 | `已有额度检查正在进行，请稍后再试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 同时触发多个批量额度检查任务（`RefreshBatch`） | 等待当前批量额度检查完成 |
| 286 | `已有登录或桌面授权操作正在进行，请稍后再试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 并发触发需要浏览器自动化的登录或桌面授权任务（`Connect`/`Desktop`） | 等待或取消当前登录/桌面授权后再试 |
| 287 | `此账号正在检查额度，请在检查完成后重试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 对正在刷新额度的同一账号执行冲突操作（无关账号不受阻塞） | 等待该账号额度检查完成 |
| 288 | `此账号正在运行指纹测试，请等待完成或先取消测试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 对正在运行指纹测试的同一账号执行冲突操作 | 等待或取消该账号的指纹测试 |
| 289 | `此账号正在登录，请等待完成或先取消登录。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 对正在登录的同一账号执行冲突操作 | 等待或取消该账号的登录 |
| 290 | `此账号正在断开 CLI 连接，请稍后再试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 对正在断开 CLI 连接的同一账号执行冲突操作 | 稍候片刻待断开完成 |
| 291 | `此账号正在删除，请稍后再试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 对正在删除的同一账号执行冲突操作 | 等待删除完成 |
| 292 | `此账号正在处理桌面授权或换号，请稍后再试。` | 客户端核心 Rust | `src-tauri/src/codex_jobs.rs` | 对正在处理桌面授权/清理/切出的同一账号执行冲突操作 | 等待该账号桌面授权或换号完成 |
| 293 | `无法调整窗口状态，请重试。` | 客户端核心 Rust | `src-tauri/src/compact_window.rs` | 精简小窗调整尺寸/状态时底层 Tauri/系统窗口调用失败 | 已屏蔽原始英文 `tauri::Error` 并复位小窗状态，重试操作即可 |
| 294 | `无法调整窗口置顶状态，请重试。` | 客户端核心 Rust | `src-tauri/src/compact_window.rs` | 切换精简小窗置顶属性时底层窗口 API 返回错误 | 已屏蔽原始英文错误并回滚状态，重试切换置顶 |
| 295 | `无法读取当前窗口位置，请重试。` | 客户端核心 Rust | `src-tauri/src/compact_window.rs` | 切入精简模式前获取主窗口位置失败 | 已屏蔽原始英文错误，可重新点击切换精简窗口 |
| 296 | `无法恢复窗口位置，请重试。` | 客户端核心 Rust | `src-tauri/src/compact_window.rs` | 退出精简模式恢复主窗口位置或尺寸失败 | 多屏拔出时已自动回退到当前可用显示器，仍失败则重试 |
| 297 | `无法打开置顶登录凭据窗口。` | 客户端核心 Rust | `src-tauri/src/credential_window.rs` | 创建置顶登录凭据独立窗口失败 | 已屏蔽底层英文异常，关闭占用窗口后重试 |
| 298 | `无法显示置顶登录凭据窗口。` | 客户端核心 Rust | `src-tauri/src/credential_window.rs` | 显示或聚焦已有置顶登录凭据窗口失败 | 若窗口句柄失效会自动重建或提示重试 |
| 299 | `无法关闭置顶登录凭据窗口。` | 客户端核心 Rust | `src-tauri/src/credential_window.rs` | 关闭置顶登录凭据窗口失败 | 手动关闭小窗或重试操作 |
| 300 | `检测到 Codex 客户端已更新，请重启正在运行的 Codex 窗口后再试。` | 客户端核心 Rust | `src-tauri/src/quick_switch.rs` | Microsoft Store 版 Codex 后台静默更新导致当前进程二进制路径变更（`client-updated`） | 重启正在运行的 Codex 窗口后重试切换，避免误报「无法确认桌面窗口」 |
| 301 | `默认 Codex 对应的原账号已归档、冻结或停用，且邮箱已变更。请先核对原账号状态。` | 客户端核心 Rust | `src-tauri/src/quick_switch.rs` | 默认桌面当前登录账号通过历史 `user_id` 匹配到已归档/冻结/停用且邮箱已换绑的旧记录 | 先核对原账号状态（精准匹配当前邮箱的受限账号仍可直接切出至健康账号） |
| 302 | `未找到默认 Codex 日志目录，请手动选择。` | 客户端核心 Rust | `usage_commands.rs:184` | `use_default = true` 但 `~/.codex/sessions` 与 `archived_sessions` 均不存在 | 手动选择日志文件夹或先运行 Codex |
| 303 | `请选择本机文件夹。` | 客户端核心 Rust / 客户端同步与扩展 Rust | `usage_commands.rs:193`；`rebind.rs:263` | 文件夹选择器返回非本机路径；目录选择结果无法转为本地文件路径 | 选择本机文件夹；选择本机磁盘文件夹 |
| 304 | `无法访问该日志目录。` | 客户端核心 Rust | `usage_commands.rs:195` | `path.canonicalize()` 失败 | 检查目录存在性与权限 |
| 305 | `该目录和现有日志来源重叠，请先移除原来源。` | 客户端核心 Rust | `usage_commands.rs:211` | 新增日志目录与已有来源相同或存在父子嵌套关系 | 先移除冲突的原来源 |
| 306 | `无法选择 Codex 日志文件夹。` | 客户端核心 Rust | `usage_commands.rs:229` | `add_usage_source` 的 `spawn_blocking` Join 失败 | 重试 |
| 307 | `找不到默认日志目录。` | 客户端核心 Rust | `usage_commands.rs:255` | 归属默认来源（`id.is_nil()`）时默认目录不存在或已被手动接管/禁用 | 刷新用量来源列表 |
| 308 | `找不到该日志来源。` | 客户端核心 Rust | `usage_commands.rs:265` | 归属非 nil ID 的日志来源在 `usage_sources` 中不存在 | 刷新用量来源列表 |
| 309 | `无法启动用量扫描。` | 客户端核心 Rust | `usage_commands.rs:540` | `usage_scan` Mutex 中毒 | 重启应用 |
| 310 | `无法读取用量缓存。` | 客户端核心 Rust | `usage_commands.rs:558` | `usage_cache` Mutex 中毒 | 重启应用 |
| 311 | `日志在扫描期间发生变化，本次未更新统计，请稍后重试。` | 客户端核心 Rust | `usage_commands.rs:618` | `try_scan_with_cache` 返回 `Err` 时映射（注：当前 `usage.rs` 内部已吸收单文件变更并恒返 `Ok`，此分支现为死代码） | — |
| 312 | `日志来源已变更，请刷新。` | 客户端核心 Rust | `usage_commands.rs:650`, `688` | 扫描/写缓存期间 `Sources::for_book` 变化（含后台额度刷新改了 `identities`！） | 刷新用量页 |
| 313 | `无法保存消费账本，已保留上次入账记录。` | 客户端核心 Rust | `usage_commands.rs:656` | `ledger_key.write(&ledger_path, ...)` 写入失败 | 检查数据目录权限与空间后重试 |
| 314 | `无法保存用量缓存。` | 客户端核心 Rust | `usage_commands.rs:660`, `676` | `usage_cache` Mutex 中毒 | 重启应用 |
| 315 | `无法统计 Codex 会话日志。` | 客户端核心 Rust | `usage_commands.rs:693` | `read_usage` 的 `spawn_blocking` Join 失败 | 重试 |
| 316 | `消费账本无法解密或已损坏，已保留原文件。` | 客户端核心 Rust | `usage/ledger.rs:48` | `Ledger::load` 检测到文件存在但 `UsageCacheKey::read` 返回 `None`（含瞬态占用） | 确认未被占用或核对损坏的账本文件 |
| 317 | `无法访问消费账本。` | 客户端核心 Rust | `usage/ledger.rs:49` | `path.try_exists()` 返回 I/O 错误 | 检查目录访问权限 |
| 318 | `无法派生团队子密钥。` | 客户端核心 Rust / 客户端同步与扩展 Rust | `vault.rs:143`；`team/crypto.rs:176` | HKDF `expand` 失败（32 字节固定长度下理论上不触发）；HKDF 展开失败 | 重启应用；检查团队密钥 |
| 319 | `无法生成编辑版本。` | 客户端核心 Rust | `vault.rs:153` | HMAC-SHA256 初始化失败 | 重启应用 |
| 320 | `无法读取账号版本。` | 客户端核心 Rust | `vault.rs:158` | 序列化 `(info, password, totp)` 失败 | 重试 |
| 321 | `编辑期间账号已更新。请保留需要的修改，关闭编辑器后重新打开并核对。` | 客户端核心 Rust | `vault.rs:171` | `check_edit_version` 对比 HMAC 不一致（后台同步/改计划/他处修改触发） | 关闭并重开编辑器或刷新后重试 |
| 322 | `主密码至少需要 12 个字符，且不能超过 1024 字节。` | 客户端核心 Rust | `vault.rs:179` | 新建账号库时密码字符数 `< 12` 或 UTF-8 字节数 `> 1024` | 输入 12 字符以上且不超 1024 字节的主密码 |
| 323 | `文件格式无效，或版本暂不支持。` | 客户端核心 Rust | `vault.rs:194`, `vault.rs:228` | `accounts.vault` 长度不足或魔数不是 `ACCOUNT-DESK\x01` | 确认文件未被截断或选错文件 |
| 324 | `备份格式无效，或版本暂不支持。` | 客户端核心 Rust | `vault.rs:209` | 备份文件长度不足、魔数既非 v2 也非合法大小内的 v1 | 确认选择了正确的 `.vault` 备份文件 |
| 325 | `无法初始化加密库。` | 客户端核心 Rust | `vault.rs:235`, `vault.rs:297` | `Aes256Gcm::new_from_slice` 失败（防御性兜底） | 重启应用 |
| 326 | `主密码不正确，或文件已损坏。` | 客户端核心 Rust | `vault.rs:245` | AES-256-GCM 解密/AAD 认证失败 | 核对主密码，或改用备份恢复 |
| 327 | `备份内的账号或账本无法读取。` | 客户端核心 Rust | `vault.rs:248` | v2 备份明文 JSON 反序列化 `(Book, Ledger)` 失败（含 `model.rs:323` 旧间隔错误） | 核对版本兼容性或使用其他备份 |
| 328 | `加密库内的资料无法读取。` | 客户端核心 Rust | `vault.rs:251` | v1 账号库明文 JSON 反序列化 `Book` 失败（含 `model.rs:323` 旧间隔错误） | 核对版本兼容性或从备份恢复 |
| 329 | `无法编码账号资料。` | 客户端核心 Rust | `vault.rs:286` | `serde_json::to_vec` 序列化 `Book`/备份失败 | 检查异常字段并重试 |
| 330 | `加密文件超过大小上限。` | 客户端核心 Rust | `vault.rs:288`, `vault.rs:490` | 加密库 `> 16 MiB` 或备份 `> 80 MiB` | 清理冗余数据/历史记录 |
| 331 | `无法加密账号资料。` | 客户端核心 Rust | `vault.rs:306` | AES-256-GCM 加密失败 | 重试 |
| 332 | `请选择与当前账号库及消费账本不同的保存位置。` | 客户端核心 Rust | `vault.rs:329` | 导出备份目标路径与当前 `accounts.vault` 或活跃 `.ledger` 相同 | 另选备份保存路径 |
| 333 | `消费账本校验失败，未写入备份文件。` | 客户端核心 Rust | `vault.rs:347` | 导出备份前自检解密出的 `Ledger` 与原 `Ledger` 不相等 | 重试导出 |
| 334 | `账号备份校验失败，未写入备份文件。` | 客户端核心 Rust | `vault.rs:375` | 导出备份前自检发现残留本地授权字段或手工状态字段不一致 | 重试导出 |
| 335 | `合并后的消费账本无法保存，未替换本机账号库。` | 客户端核心 Rust | `vault.rs:401` | 恢复备份写入新 revision `.ledger` 失败 | 检查磁盘权限/空间后重试 |
| 336 | `该备份会覆盖已连接的账号。请先断开这些账号的 Codex 连接。` | 客户端核心 Rust | `vault.rs:445` | 恢复的备份中缺少当前库中已绑定 CLI `link` 的账号（或同 ID 邮箱不一致） | 先断开冲突账号的 Codex 连接再恢复 |
| 337 | `主密码不能超过 1024 字节。` | 客户端核心 Rust | `vault.rs:468` | 解锁/派生密钥时密码 UTF-8 长度 `> 1024` | 检查输入的主密码 |
| 338 | `无法初始化密钥参数。` | 客户端核心 Rust | `vault.rs:470` | Argon2 `Params::new` 失败（理论上不触发） | 重启应用 |
| 339 | `无法派生加密密钥。` | 客户端核心 Rust | `vault.rs:474` | Argon2id `hash_password_into` 失败 | 检查系统内存并重试 |
| 340 | `无法读取加密文件。` | 客户端核心 Rust | `vault.rs:483`, `vault.rs:488` | `File::open` 或 `read_to_end` 读取 `.vault` 失败（含 Windows 共享占用） | 确认文件存在、权限正常且未被占用 |
| 341 | `无法确认保存目录。` | 客户端核心 Rust | `vault.rs:496` | `write_atomic` 传入路径无父目录 | 检查保存路径 |
| 342 | `无法创建保存目录。` | 客户端核心 Rust | `vault.rs:497` | `write_atomic` 创建父目录失败 | 检查磁盘权限与空间 |
| 343 | `无法在目标目录创建文件。` | 客户端核心 Rust | `vault.rs:499` | `NamedTempFile::new_in` 失败 | 检查目录可写权限与空间 |
| 344 | `无法写入加密文件。` | 客户端核心 Rust | `vault.rs:502` | 临时文件 `write_all` 或 `sync_all` 失败 | 检查磁盘空间与杀毒软件 |
| 345 | `无法替换目标文件，请确认文件未被占用。` | 客户端核心 Rust | `vault.rs:517` | 临时文件 `persist` 在 Windows 4 次重试（185ms）后仍被占用或拒绝访问 | 关闭占用文件的程序后重试 |
| 346 | `无法编码用量缓存。` | 客户端核心 Rust | `vault.rs:56` | `UsageCacheKey::write` 序列化失败（复用于用量缓存、消费账本、健康历史、设备缓存） | 重试 |
| 347 | `用量缓存超过大小上限。` | 客户端核心 Rust | `vault.rs:58` | `UsageCacheKey::write` 密文超过 `64 MiB` | 清理历史数据或减小范围 |
| 348 | `无法初始化用量缓存。` | 客户端核心 Rust | `vault.rs:66` | `UsageCacheKey::write` 初始化 AES-GCM 失败 | 重试 |
| 349 | `无法加密用量缓存。` | 客户端核心 Rust | `vault.rs:75` | `UsageCacheKey::write` 加密失败 | 重试 |
| 350 | `无法读取关闭窗口设置。` | 客户端核心 Rust | `window_behavior.rs:133` | `ClosePreference.action` Mutex 中毒 | 重启应用 |
| 351 | `请在设置中修改关闭窗口行为。` | 客户端核心 Rust | `window_behavior.rs:143` | 非 `"main"` 窗口调用 `set_close_action` | 在主窗口设置中操作 |
| 352 | `无法保存关闭窗口设置。` | 客户端核心 Rust | `window_behavior.rs:148`, `149`, `150` | 锁中毒、JSON 序列化或 `write_atomic` 失败 | 检查数据目录写入权限后重试 |
| 353 | `无法读取公告，请检查文件路径及 UTF-8 编码。` | 客户端同步与扩展 Rust | `cli.rs:102` | 打开公告文件失败或读取前 8196 字节非有效 UTF-8 | 确认文件存在、可读且保存为 UTF-8 编码 |
| 354 | `公告文件过大，纯文本正文最多 8192 字节。` | 客户端同步与扩展 Rust | `cli.rs:104` | 公告文件读取达到 8196 字节上限 | 精简公告内容至 8192 UTF-8 字节以内 |
| 355 | `请从交互式 PowerShell 窗口运行，以便安全输入账号簿主密码。` | 客户端同步与扩展 Rust | `cli.rs:38` | CLI 模式 stdin 不是交互式控制台(`GetConsoleMode` 失败) | 在交互式 PowerShell 终端中运行 |
| 356 | `无法关闭控制台密码回显。` | 客户端同步与扩展 Rust | `cli.rs:41` | `SetConsoleMode` 关闭 `ENABLE_ECHO_INPUT` 失败 | 在标准 Windows PowerShell 窗口中运行 |
| 357 | `无法读取账号簿主密码。` | 客户端同步与扩展 Rust | `cli.rs:50` | `stdin().read_line` 失败 | 检查终端输入后重试 |
| 358 | `未输入账号簿主密码。` | 客户端同步与扩展 Rust | `cli.rs:54` | 用户直接回车输入空密码 | 输入有效的主密码 |
| 359 | `无法定位账号簿的数据目录。` | 客户端同步与扩展 Rust | `cli.rs:93` | 未传 `--data-dir` 且环境变量 `LOCALAPPDATA` 缺失 | 显式传入 `--data-dir <绝对路径>` |
| 360 | `该目录没有账号库。` | 客户端同步与扩展 Rust | `cli.rs:95` | 数据目录下不存在 `accounts.vault` | 检查 `--data-dir` 路径是否正确 |
| 361 | `请先完成设备恢复访问或断开操作，再恢复备份。` | 客户端同步与扩展 Rust | `device_book.rs:1065` | 处于冻结(`parked`)、断开中(`leaving`)或退出待确认(`leave_requested`)状态时尝试恢复备份 | 先完成恢复访问或断开团队连接，再恢复备份 |
| 362 | `团队账号编号重复或账号索引无效，请检查团队编号后重新同步。` | 客户端同步与扩展 Rust | `device_book.rs:1208` | 服务端 409 `conflict`：`账号编号重复或索引无效。` | 检查并修正重复的团队编号后重新同步 |
| 363 | `团队中已有同名账号，请在同步管理中先处理认领，再重新同步。` | 客户端同步与扩展 Rust | `device_book.rs:1211` | 服务端 409 `conflict`：`已有同名账号，请先认领。` | 在同步管理中处理同邮箱账号认领后再同步 |
| 364 | `认领状态已变化，请刷新同步管理后重新操作。` | 客户端同步与扩展 Rust | `device_book.rs:1213` | 服务端 409 `conflict`：`认领数据已变化。` | 刷新同步管理列表后重试认领/审批 |
| 365 | `团队中已有同名设备，请更换设备名称。` | 客户端同步与扩展 Rust | `device_book.rs:1214` | 服务端 409 `conflict`：`设备名称已存在。` | 修改为团队内唯一的设备名称 |
| 366 | `该开通码已使用，请使用新的开通码或配对码。` | 客户端同步与扩展 Rust | `device_book.rs:1215` | 服务端 409 `conflict`：`该开通码已使用。` | 改用新的开通码或由主设备签发配对码加入 |
| 367 | `团队记录已存在，请刷新同步管理后重试。` | 客户端同步与扩展 Rust | `device_book.rs:1216` | 服务端 409 `conflict`：`记录已存在。` | 刷新同步管理后重试 |
| 368 | `服务端返回数据冲突（HTTP 409），未提供可识别的具体原因。请刷新后重试。` | 客户端同步与扩展 Rust | `device_book.rs:1217` | 服务端返回 HTTP 409 但响应体缺少或含未识别的 `error.message` | 刷新后重试并核对服务端版本 |
| 369 | `请输入以 https:// 开头的新同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1224` | `ChangeServer` 规范化后的地址不以 `https://` 开头（例如为空或 `http://127.0.0.1`） | 输入完整的 `https://` 新同步服务地址 |
| 370 | `无法连接新地址，请检查地址和网络。仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1236` | `verify_replacement_server` 请求 `{server}/readyz` 网络失败 | 检查新地址拼写、DNS、TLS 证书与网络连接 |
| 371 | `新地址未返回设备同步服务的就绪状态，仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1242` | `{server}/readyz` 非 2xx 或未返回 `{"status":"ok","protocolVersion":2}` | 确认新地址指向正确且已就绪的同步服务 |
| 372 | `新地址无法验证本机配对，请确认它指向原团队空间。仍使用原地址。` | 客户端同步与扩展 Rust | `device_book.rs:1253` | 新地址拉取返回 `REMOVED`（401 unauthorized） | 确认新地址与原服务共享同一数据库/团队空间 |
| 373 | `新地址上的本机访问已冻结，仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1254` | 新地址拉取返回 `SUSPENDED`（423 suspended） | 联系主设备解除本机冻结后再切换地址 |
| 374 | `本机设备合同已到期，仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1255` | 新地址拉取返回 `EXPIRED`（410） | 联系主设备续期设备合同 |
| 375 | `新地址的设备同步协议不兼容，仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1259` | 新地址返回的 `reply.protocol != 2` | 升级新地址上的同步服务至协议 v2 |
| 376 | `新地址的团队、设备或数据版本与本机配对不匹配，仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1263` | 新地址响应未通过 `validate_identity`（book/device/version/primary 不一致） | 核对新地址未指向旧备份或其他团队实例 |
| 377 | `新地址的团队数据校验失败，仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1264` | 新地址返回的加密数据/注册表未通过 `wire_rows` 解密或校验 | 确认新地址指向同一密钥空间且数据完整 |
| 378 | `同步入口本月流量已用尽。请在「同步管理 → 服务器连接」更换可用地址，无需重新配对。` | 客户端同步与扩展 Rust | `device_book.rs:1273` | HTTP 403 且响应头 `ngrok-error-code: ERR_NGROK_725` | 在「同步管理 → 服务器连接」更换备用同步入口地址 |
| 379 | `创建团队被拒绝，请核对开通码和服务地址。` | 客户端同步与扩展 Rust | `device_book.rs:1276` | `op=="create"` 返回 HTTP 403（非 ngrok 流量用尽） | 核对开通码与服务地址是否正确 |
| 380 | `加入团队被拒绝，请核对配对码是否有效及服务地址。` | 客户端同步与扩展 Rust | `device_book.rs:1277` | `op=="join"` 返回 HTTP 403 | 核对配对码是否过期/已被使用及服务地址 |
| 381 | `服务拒绝此操作，请核对设备权限和服务入口（HTTP 403）。` | 客户端同步与扩展 Rust | `device_book.rs:1278` | 其他操作返回 HTTP 403 | 核对当前设备角色权限（K2/K7/K8）及反向代理/入口配置 |
| 382 | `服务端身份校验失败，未更改本机数据。` | 客户端同步与扩展 Rust | `device_book.rs:1392` | HTTP 401 但响应体非结构化 `{"error":{"code":"unauthorized"}}`（如反代鉴权页） | 检查同步入口反代配置，勿将其误判为本机被移除 |
| 383 | `账号簿超过同步容量。` | 客户端同步与扩展 Rust | `device_book.rs:1396` | 服务端返回 HTTP 413 | 精简冗余备注/历史或分批同步 |
| 384 | `服务未开通设备同步或请求无效，请检查地址和输入。` | 客户端同步与扩展 Rust | `device_book.rs:1399` | 未被专门处理的其他非 200 HTTP 状态码（含 400/404/500/非 sync 的 502-504/CF 520-530） | 检查服务地址与服务状态，稍后重试 |
| 385 | `请等待审批或由管理设备先处理旧版重复记录。` | 客户端同步与扩展 Rust | `device_book.rs:1865` | 合同设备在存在多条旧版同邮箱记录或未获审批时尝试 `Resolve` | 等待管理设备审批或先合并旧版重复记录 |
| 386 | `当前设备无权移交该账号，或有认领待处理。` | 客户端同步与扩展 Rust | `device_book.rs:1871` | 非认领场景下单条记录移交时无管理权或存在未处理认领 | 先处理待办认领或由有管理权的设备移交 |
| 387 | `两条记录均关联了本机登录，请先在账号枢纽断开其中一条再合并。` | 客户端同步与扩展 Rust | `device_book.rs:1964` | `fold_local` 合并本地与团队同邮箱账号时两条记录均有 `link` | 在账号枢纽断开其中一条独立 CLI 关联后再合并 |
| 388 | `请先在详情中核对团队换绑。` | 客户端同步与扩展 Rust | `device_book.rs:2228, 2251` | 账号处于 `held`（团队邮箱换绑待核对）时尝试改绑或改号/删号 | 在账号详情中先核对并确认团队邮箱换绑 |
| 389 | `改绑前请确认管理权，并先处理团队中的同名账号。` | 客户端同步与扩展 Rust | `device_book.rs:2243` | 共享账号改绑邮箱时当前设备无管理权、或目标邮箱在团队中已存在 | 确认管理权、处理同名账号或换用其他新邮箱 |
| 390 | `请在设备工作台从团队移除账号，保留各设备的本地记录。` | 客户端同步与扩展 Rust | `device_book.rs:2254` | 对非本机管理的团队账号尝试在本地删除(`number == None`) | 在设备工作台执行“从团队移除”操作 |
| 391 | `请先处理认领或核对管理设备权限。K2 仅可使用已分发的账号。` | 客户端同步与扩展 Rust | `device_book.rs:2262, 2539` | 无 `can_manage` 权限时尝试修改团队编号或执行索引编辑 | 先完成认领或由具备管理权的 K7/K8 设备操作 |
| 392 | `此个人编号已为退出团队后的恢复保留。` | 客户端同步与扩展 Rust | `device_book.rs:2271` | 非共享账号修改编号时与 `s.saved` 中已保留的原个人编号冲突 | 更换其他编号 |
| 393 | `该账号编号已存在。` | 客户端同步与扩展 Rust | `device_book.rs:2289` | `guard_number` 检测到编号与同空间其他账号或已保留个人编号重复 | 更换未占用的账号编号 |
| 394 | `无法清除配对文件，请重试。` | 客户端同步与扩展 Rust | `device_book.rs:2380` | `disconnect` 提交个人库后删除本地配对文件失败 | 检查文件占用/权限后重试断开 |
| 395 | `此编号已被占用。` | 客户端同步与扩展 Rust | `device_book.rs:2570` | `apply_numbers` 批量或单个改号后最终索引存在重复编号 | 更换未被占用的团队编号 |
| 396 | `当前账号库尚未配对团队空间。` | 客户端同步与扩展 Rust | `device_book.rs:2626`; `device_book/announcement.rs:49` | 未配对设备空间时执行 CLI 整理编号或发布团队公告 | 先在客户端创建或加入设备空间 |
| 397 | `当前设备或配对状态不允许整理团队编号。` | 客户端同步与扩展 Rust | `device_book.rs:2633` | 协议 < 2、冻结、断开中、待退出或旧版合同设备执行 `compact_team_numbers` | 在可用 K7/K8 永久设备且同步正常后重试 |
| 398 | `团队账号已变化，请在客户端同步后重新预览编号。` | 客户端同步与扩展 Rust | `device_book.rs:2770` | CLI `--renumber-team --apply` 提交前服务端版本已高于预览版本 | 在客户端同步后重新运行预览与提交 |
| 399 | `请先升级设备同步服务，再同步本地账号或认领。` | 客户端同步与扩展 Rust | `device_book.rs:2794` | 服务端 `protocol < 2` 时尝试发布本地账号或解决认领 | 升级团队同步服务至协议 v2 |
| 400 | `团队中已有同名账号，已暂缓同步。请刷新并发起认领。` | 客户端同步与扩展 Rust | `device_book.rs:2860` | 发布本地账号时发现远端已有同邮箱或同 ID/wire ID 记录 | 刷新同步管理并对同邮箱账号发起认领 |
| 401 | `有待同步的团队资料，请在客户端同步后重新预览编号。` | 客户端同步与扩展 Rust | `device_book.rs:3022` | `IndexEdit::Compact` 提交时本地存在未同步冲突或待合并改动 | 先在客户端完成一次完整同步再重新整理编号 |
| 402 | `设备同步数据校验失败，已保留本地记录。` (`BAD`) | 客户端同步与扩展 Rust | `device_book.rs:31`（多处引用：`749, 850, 853, 881, 883, 890, 1099, 1107, 1111, 1113, 1116, 1125, 1347, 1404, 1408, 1429, 1489, 1578, 1792, 1796, 1923, 1978, 1980, 2131, 2406, 2443, 2781, 2905, 3112, 3133, 3138, 3142, 3154, 3172, 3194, 3199, 3204, 3233, 3531, 3534, 3535, 3737, 3744, 3746, 3909, 3951, 4018, 4103, 4173`）；`device_book/announcement.rs:74`；`device_book/delta.rs:130, 134, 138, 142, 164, 194, 202, 205, 215, 224, 227, 247`；`device_book/distribution.rs:17, 67, 89, 106, 114, 118, 120, 122, 126, 138, 143` | 配对文件/服务端响应/AEAD 密文/Delta 补丁/分发副本/注册表校验/JSON 编解码失败或响应超 5.5MB | 保留本地数据；刷新重试或回退全量拉取；若持续出现则检查服务端/客户端版本与网络篡改 |
| 403 | `账号簿超出同步容量，已保留本机记录。` | 客户端同步与扩展 Rust | `device_book.rs:3114` | 序列化后的明文加密编码预计超过 4 MB 上限 | 清理大体积备注/历史记录后重试 |
| 404 | `另一台设备刚完成同步，团队数据版本已更新。请重新同步。` (`REVISION_CONFLICT`) | 客户端同步与扩展 Rust | `device_book.rs:34, 1205` | 服务端返回 HTTP 409 且 `error.message == "另一台设备刚完成同步，请重试。"` | `sync_round` 会自动退避重试；非 `sync_round` 操作需刷新同步后重试 |
| 405 | `配对前需要合并增量记录。` (`PAIR_CHECKPOINT`) | 客户端同步与扩展 Rust / 服务端 Rust | `device_book.rs:35, 1206`；`device_books.rs:551` | 签发配对码时服务端返回 409 要求先将增量记录合并为检查点；K8 调用 `Pair` 时存在未合并非采样 `book_deltas`（HTTP 409） | `Action::Pair` 已自动执行 `Checkpoint` 后重试；若仍失败则先手动同步再生成配对码；客户端自动上传检查点后重试配对 K2（`external=true`）无需此限制 |
| 406 | `请先创建或加入设备空间。` | 客户端同步与扩展 Rust | `device_book.rs:3674, 3802` | 未配对设备空间时调用 `ChangeServer` 或其他需配对的 `Action` | 先创建团队空间或使用配对码加入 |
| 407 | `当前设备正在断开连接，无法更换同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:3676` | `leaving` 或 `leave_requested` 为 true 时执行 `ChangeServer` | 等待断开完成或修复原连接后再操作 |
| 408 | `当前账号库已经配对。` | 客户端同步与扩展 Rust | `device_book.rs:3701` | 已配对状态下重复执行 `Create` 或 `Join` | 如需更换空间，请先断开当前团队空间 |
| 409 | `请输入有效的 HTTPS 服务地址。` | 客户端同步与扩展 Rust | `device_book.rs:3704` | `Create`/`Join` 地址未通过 `normalize_server_url` | 输入合法的 `https://` 地址（本机测试支持 `http://127.0.0.1`） |
| 410 | `请输入设备同步服务地址。` | 客户端同步与扩展 Rust | `device_book.rs:3706` | `Create`/`Join` 传入空地址 | 填写同步服务地址 |
| 411 | `请检查服务端开通码。` | 客户端同步与扩展 Rust | `device_book.rs:3715` | `Create` 开通码不是 64 位小写十六进制（32 字节） | 核对并重新复制 64 位十六进制开通码 |
| 412 | `请检查配对码。` | 客户端同步与扩展 Rust | `device_book.rs:3720` | `Join` 配对码不是有效的无填充 Base64URL 32 字节 | 核对并重新复制完整配对码 |
| 413 | `排队期间团队数据已更新，本次尚未上传。请同步后重试。` (`PREPARE_STALE`) | 客户端同步与扩展 Rust | `device_book.rs:38, 3201` | `prepareSync` 排队获取写令牌时发现服务端 `version` 或 `deltaCount` 已前移 | `sync_round` 自动重拉并重试；显式操作（Publish/Withdraw/Renumber）需同步后重试 |
| 414 | `请先保留至少一台其他主设备。` | 客户端同步与扩展 Rust | `device_book.rs:3825` | 主设备退出团队时服务端返回 HTTP 403（为唯一主设备） | 先将另一台设备设为 K8 主设备，再断开本机 |
| 415 | `请先断开旧邮箱的独立 CLI，再确认团队换绑。` | 客户端同步与扩展 Rust | `device_book.rs:3895` | `AcceptEmail` 确认团队换绑时账号仍绑定独立 CLI `link` | 先在账号枢纽断开旧邮箱独立 CLI 关联 |
| 416 | `这是团队账号，请在团队账号中修改编号。` | 客户端同步与扩展 Rust | `device_book.rs:3919, 3931` | 对团队共享账号或 `private_collisions` 调用 `LocalNumber` | 改用团队账号编号修改入口 |
| 417 | `请输入 1 至 32 个字符的编号。` | 客户端同步与扩展 Rust | `device_book.rs:3926, 4189` | `LocalNumber`/`Renumber` 编号为空、超 32 字符或含控制字符 | 输入 1–32 个可见字符 |
| 418 | `该编号已被占用，请换一个编号。` | 客户端同步与扩展 Rust | `device_book.rs:3937` | `LocalNumber` 新编号与账本现有其他账号冲突 | 更换其他未占用编号 |
| 419 | `该编号已被保留，请换一个编号。` | 客户端同步与扩展 Rust | `device_book.rs:3944` | `LocalNumber` 新编号与 `s.owned` 保留编号冲突 | 更换其他编号 |
| 420 | `临时设备请走认领审批，换绑待核对时请先确认邮箱。` | 客户端同步与扩展 Rust | `device_book.rs:3967` | 合同设备(`s.end().is_some()`)或账号在 `held` 状态时执行 `AdoptTeam` | 合同设备请提交认领审批；换绑中先确认邮箱 |
| 421 | `只有本机未共享的同邮箱账号可以按团队处理。` | 客户端同步与扩展 Rust | `device_book.rs:3970` | `AdoptTeam` 参数 `account` 已共享或 `team` 未共享 | 刷新同步管理确认目标记录后重试 |
| 422 | `此记录与本机登录关联，请在认领清单中确认合并。` | 客户端同步与扩展 Rust | `device_book.rs:3981` | `AdoptTeam` 本地记录受保护(`protected`)（存在登录/绑定/桌面窗口） | 改走认领清单确认合并，避免丢失本机登录 |
| 423 | `临时设备不能清空认领申请。` | 客户端同步与扩展 Rust | `device_book.rs:4031` | 合同设备调用 `ClearClaims` | 由 K7/K8 永久设备执行清空 |
| 424 | `当前设备同步服务不支持清空认领申请。` | 客户端同步与扩展 Rust | `device_book.rs:4034` | 服务端能力 `clear_claims == false` | 升级设备同步服务端 |
| 425 | `请升级设备同步服务后再认领。` | 客户端同步与扩展 Rust | `device_book.rs:4101` | `protocol < 2` 时调用 `Action::Claim` | 升级设备同步服务至协议 v2 |
| 426 | `该账号已有待办或换绑待核对，请先处理。` | 客户端同步与扩展 Rust | `device_book.rs:4110` | `Claim` 目标账号已在 `held`/`intents`/`submitted` 中 | 先处理已有认领待办或换绑核对 |
| 427 | `请先升级团队同步服务，再设置设备档位。` | 客户端同步与扩展 Rust | `device_book.rs:415` | 服务端不支持 `externalDevices` 能力，但请求设置 `external=true` 或在旧分发模式下为合同设备设档位 | 升级团队同步服务端后再调整 K2/K7 档位 |
| 428 | `颜色格式应为 #RRGGBB。` | 客户端同步与扩展 Rust / 服务端 Rust | `device_book.rs:4214`；`device_books.rs:199` | `Action::Color` 非空值不是 `#` 加 6 位十六进制；`Color` 非空且不满足 `#` + 6 位十六进制（HTTP 400） | 输入 `#RRGGBB` 格式颜色值；使用标准 `#RRGGBB` 颜色值或传空清除 |
| 429 | `只有主设备可以管理配对。` | 客户端同步与扩展 Rust | `device_book.rs:4226` | `Action` 匹配落入兜底分支（非主设备调用配对/管理操作，或前置 guard 条件不满足） | 使用主设备操作或刷新同步状态重试 |
| 430 | `设备名称须为 1 至 12 个 UTF-8 字节。` | 客户端同步与扩展 Rust / 服务端 Rust | `device_book.rs:805`；`device_books.rs:174` | 设备名 `trim()` 后为空、UTF-8 字节数 > 12（如超过 4 个汉字）或含控制字符；`Create`/`Join`/`Rename` 名称为空、超 12 UTF-8 字节或含控制字符（HTTP 400） | 缩短设备名称（≤4 个汉字或 ≤12 个 ASCII 字符）并移除控制字符；缩短设备名（最多 4 个汉字或 12 个 ASCII 字符） |
| 431 | `个人编号需为 1 到 32 个字符。` | 客户端同步与扩展 Rust | `device_book.rs:924` | `save_personal` 中编号为空、超过 32 字符或含控制字符 | 输入 1–32 个可见字符作为个人编号 |
| 432 | `个人编号已变化，请重新打开编辑页。` | 客户端同步与扩展 Rust | `device_book.rs:929` | `save_personal` 校验 `previous` 与本地 `s.owned[id]` 不一致或缺失 | 关闭编辑页刷新后重新修改个人编号 |
| 433 | `个人编号已被占用。` | 客户端同步与扩展 Rust | `device_book.rs:935` | `save_personal` 发现目标个人编号与 `s.owned` 中其他账号冲突（忽略大小写） | 更换未使用的个人编号 |
| 434 | `请使用非空 UTF-8 纯文本公告，最多 8192 字节。` | 客户端同步与扩展 Rust | `device_book/announcement.rs:27` | 公告为空、超 8192 字节或含 `\n\r\t` 以外控制字符 | 缩短公告正文至 ≤8192 UTF-8 字节并去除控制字符 |
| 435 | `仅已配对且可用的 K8 设备可发布公告。` | 客户端同步与扩展 Rust | `device_book/announcement.rs:51` | 非主设备或处于冻结/断开/待退出状态时发布团队公告 | 在可用的 K8 主设备上执行发布 |
| 436 | `未能核实发布结果，请同步后查看最新公告。` | 客户端同步与扩展 Rust | `device_book/announcement.rs:76` | 服务端返回的公告发布者或密文与本次提交不一致 | 在客户端同步后核对最新公告，必要时重试 |
| 437 | `请先升级团队同步服务，K2 已停止接收整本账号。` | 客户端同步与扩展 Rust | `device_book/distribution.rs:222` | K2 同步时服务端响应 `distribution == false` | 升级团队同步服务以启用分发模式 |
| 438 | `K2 仅可使用由 K7 或 K8 分发的团队账号。` (`LIMITED`) | 客户端同步与扩展 Rust | `device_book/distribution.rs:5`（用于 `device_book.rs:2231, 2763, 3865`） | K2 外协设备尝试改绑、发布、撤回、管理操作等越权动作 | K2 仅限使用已分发账号；管理操作须由 K7/K8 执行 |
| 439 | `请确认同步服务支持分发，并选择合同有效的 K2 设备。` | 客户端同步与扩展 Rust | `device_book/distribution.rs:55` | 合同设备调用分发、服务端不支持分发/外协、或目标 K2 不存在/合同已到期 | 升级服务端并选择合同有效期内的 K2 设备 |
| 440 | `Windows 无法使用此设备的解锁凭据。` | 客户端同步与扩展 Rust | `device.rs:103` | DPAPI `CryptProtectData`/`CryptUnprotectData` 失败（换机、重装系统、凭据损坏或熵不匹配） | 回退使用账号簿主密码解锁并重新记住设备 |
| 441 | `本机解锁凭据格式无效。` | 客户端同步与扩展 Rust | `device.rs:122, 127` | `trusted-device.dat` 超过 4096 字节或解密后密钥非 32 字节 | 删除损坏凭据文件，使用主密码解锁 |
| 442 | `无法撤销此设备的解锁凭据。` | 客户端同步与扩展 Rust | `device.rs:137` | 删除 `trusted-device.dat` 返回非 `NotFound` IO 错误 | 检查文件权限/杀软占用后重试 |
| 443 | `无法确认本机 Windows 标识。` | 客户端同步与扩展 Rust | `device.rs:74` | `RegGetValueW` 读取 `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid` 失败或长度 < 10 | 检查系统注册表权限/环境后重试，或改用主密码解锁 |
| 444 | `未找到 Node.js 22+ 和随附的 npm。` | 客户端同步与扩展 Rust | `fingerprint_runtime.rs:103` | 标准目录及 `PATH` 中未找到同时含 `node.exe` 与 `node_modules/npm/bin/npm-cli.js` 的目录 | 安装 Node.js 22+（确保随附 npm）并加入 `PATH` |
| 445 | `无法准备指纹工具的运行环境。` | 客户端同步与扩展 Rust | `fingerprint_runtime.rs:143` | `std::env::join_paths` 拼接子进程 `PATH` 失败 | 检查 Node 安装路径是否含非法字符（如 `;`） |
| 446 | `无法准备指纹工具的临时目录。` | 客户端同步与扩展 Rust | `fingerprint_runtime.rs:40` | 创建系统临时目录失败 | 检查磁盘空间与 TEMP 目录权限 |
| 447 | `无法准备指纹工具的锁定依赖。` | 客户端同步与扩展 Rust | `fingerprint_runtime.rs:48` | 写入 `package.json`/`package-lock.json`/npmrc 失败 | 检查临时目录写入权限 |
| 448 | `下载锁定的指纹工具超时，请检查 npm 代理。` | 客户端同步与扩展 Rust | `fingerprint_runtime.rs:69` | `npm ci` 安装 `lmfpd` 超过 120 秒 | 检查网络连接及代理设置后重试 |
| 449 | `无法启动隔离的 npm 安装。` | 客户端同步与扩展 Rust | `fingerprint_runtime.rs:70` | 启动 Node 执行 `npm-cli.js` 进程失败 | 检查 Node.js 安装是否完整 |
| 450 | `无法安装或校验锁定的指纹工具，请检查 Node.js、npm 和网络。` | 客户端同步与扩展 Rust | `fingerprint_runtime.rs:72` | `npm ci` 返回非零退出码或缺少入口 `lmfpd/bin/fpd.js` | 检查 Node.js 22+、npm 完整性与访问 `registry.npmjs.org` 的网络 |
| 451 | `无法读取 Codex profile 配置。` | 客户端同步与扩展 Rust | `fingerprint.rs:103` | 读取 profile 目录 `config.toml` 返回非 `NotFound` IO 错误 | 检查文件权限/占用后重试 |
| 452 | `无法准备 Codex profile 配置。` | 客户端同步与扩展 Rust | `fingerprint.rs:124` | 写入临时 `cli_auth_credentials_store = "keyring"` 到 `config.toml` 失败 | 检查目录写权限后重试 |
| 453 | `Dubias 未返回可用的分析结果。` | 客户端同步与扩展 Rust | `fingerprint.rs:177` | JSON 输出中无 `analysis` 对象或所有 `rounds` 均无 `analysis` | 稍后重试指纹测试 |
| 454 | `未获得有效的指纹结果。` | 客户端同步与扩展 Rust | `fingerprint.rs:224` | `prediction` 与 `results` 均为空且无具体 `reason` | 重试测试或更换模型/代理 |
| 455 | `Dubias 指纹测试失败。` | 客户端同步与扩展 Rust | `fingerprint.rs:281` | CLI 非零退出且 stderr 为空 | 检查 Codex CLI 与网络后重试 |
| 456 | `无法解析 Dubias 返回结果。` | 客户端同步与扩展 Rust | `fingerprint.rs:293, 297, 299` | stdout 不含合法 JSON 对象 | 检查 Dubias/Node 环境后重试 |
| 457 | `Codex 未能读取本次测试授权。请先刷新账号额度，核对登录状态后重试。` | 客户端同步与扩展 Rust | `fingerprint.rs:305` | stderr/JSON 错误含 `not logged in` 或 `login did not make it` | 先刷新该账号额度确认登录有效后重试 |
| 458 | `Codex 拒绝了测试授权（401）。请检查对应账号的登录状态，必要时重新授权。` | 客户端同步与扩展 Rust | `fingerprint.rs:311` | 错误含 `401 unauthorized` / `token_revoked` / `refresh_token_reused` | 检查账号状态并重新授权 Codex |
| 459 | `指纹测试失败，已隐藏可能包含凭据的错误详情。` | 客户端同步与扩展 Rust | `fingerprint.rs:318` | 原始错误含 `access_token` / `refresh_token` / `bearer ` / `eyj`（防凭据泄露） | 检查授权与网络后重试 |
| 460 | `Dubias 未返回可解析的结果。` | 客户端同步与扩展 Rust | `fingerprint.rs:407` | 进程退出码为 0 但 stdout 无法解析为 JSON | 稍后重试 |
| 461 | `账号或 Codex 连接已变化，未保存本次指纹。` | 客户端同步与扩展 Rust | `fingerprint.rs:435` | 保存结果前账号邮箱、profile 绑定变化或已停用/归档 | 刷新账号状态后按需重新测试 |
| 462 | `请在账号簿主窗口运行指纹测试。` | 客户端同步与扩展 Rust | `fingerprint.rs:488` | 非 `main` 窗口调用 `run_fingerprint_test` | 在主窗口发起测试 |
| 463 | `无法登记指纹测试任务。` | 客户端同步与扩展 Rust | `fingerprint.rs:502` | `fingerprint_jobs` 互斥锁中毒 | 重启客户端 |
| 464 | `此账号正在运行指纹测试，请稍候。` | 客户端同步与扩展 Rust | `fingerprint.rs:504` | 同一账号已有运行中的指纹测试任务 | 等待当前测试完成或先取消 |
| 465 | `请先在设置中选择可用的 Codex CLI。` | 客户端同步与扩展 Rust | `fingerprint.rs:520` | 未配置 `codex_exe` 或文件不存在 | 在设置中选择有效的 Codex CLI 可执行文件 |
| 466 | `账号已归档、冻结或停用，无法运行指纹测试。` | 客户端同步与扩展 Rust | `fingerprint.rs:529` | 目标账号已归档或被手动标记不可用/冻结 | 仅对可用账号执行指纹测试 |
| 467 | `此账号的 Codex profile 不存在，请重新连接后再试。` | 客户端同步与扩展 Rust | `fingerprint.rs:546` | 账号关联的 `profile` 目录在磁盘上缺失 | 重新连接该账号的 Codex CLI |
| 468 | `账号或 Codex 连接已变化，未启动指纹测试。` | 客户端同步与扩展 Rust | `fingerprint.rs:576` | 运行时安装完成后账号邮箱/绑定/状态已变化 | 刷新后重新发起测试 |
| 469 | `无法启动隔离的 Dubias CLI，请检查 Node.js 安装。` | 客户端同步与扩展 Rust | `fingerprint.rs:604` | 启动隔离 Node JobObject / 子进程发生 `io::Error` | 检查 Node.js 安装与安全软件拦截 |
| 470 | `请检查设置中的浏览器。` | 客户端同步与扩展 Rust | `inbox.rs:107` | 外部浏览器打开收件箱 URL 失败 | 检查设置中指定的浏览器路径是否有效 |
| 471 | `请关闭原官方收件箱后重试。` | 客户端同步与扩展 Rust | `inbox.rs:113` | 已存在同 provider 内置收件箱窗口但 `set_focus()` 失败 | 【本轮已自适应消除】复用内置收件箱窗口时自动执行 `unminimize()` + `show()` + `set_focus()`，句柄失效时自动销毁重建。 原处理：手动关闭旧收件箱窗口后重开 |
| 472 | `收件箱无法访问账号库。` | 客户端同步与扩展 Rust | `inbox.rs:13` | `inbox-*` 内置收件箱 WebView 试图调用主程序 Tauri IPC | 隔离边界拦截（安全策略），在主窗口执行账号库操作 |
| 473 | `无法显示收件箱，请选择「浏览器打开」。` | 客户端同步与扩展 Rust | `inbox.rs:151` | 新建内置 WebView2 窗口后 `show()`/`set_focus()` 失败 | 改选「浏览器打开」 |
| 474 | `请从账号簿主窗口打开收件箱。` | 客户端同步与扩展 Rust | `inbox.rs:92` | 非 `main` 窗口调用 `open_inbox` | 从主窗口打开官方收件箱 |
| 475 | `邮箱授权与所选地址不匹配，请检查邮箱库。` (`ADDRESS_MISMATCH`) | 客户端同步与扩展 Rust | `mail.rs:13`（用于 `224, 241`） | OAuth 令牌所属邮箱与邮箱库选定地址不匹配（`/me` 或收件箱 ID 核对不一致） | 核对邮箱库中该行邮箱地址与 `refreshToken` 是否对应 |
| 476 | `没有读取邮件的权限，请检查 Mail.Read 授权或选择手动换绑。` (`MAIL_DENIED`) | 客户端同步与扩展 Rust | `mail.rs:14`（用于 `268, 320`） | Graph API 读取自身收件箱/邮件返回 HTTP 403 | 核对 OAuth 凭证是否包含 `Mail.Read` 权限，或改用手动换绑 |
| 477 | `邮箱授权已失效，请重新获取邮箱库凭证。` (`AUTH_INVALID`) | 客户端同步与扩展 Rust | `mail.rs:15`（用于 `178, 266, 319`） | OAuth 换取 token 返回 400/401 或重试刷新后 Graph 仍返回 401 | 更新邮箱库中该邮箱的 `refreshToken`/`clientId` |
| 478 | `无法连接 Microsoft 登录服务。` | 客户端同步与扩展 Rust | `mail.rs:170` | POST `login.microsoftonline.com/.../token` 网络/超时失败 | 检查网络或代理设置后重试 |
| 479 | `无法读取 Microsoft 登录响应。` | 客户端同步与扩展 Rust | `mail.rs:175` | 读取令牌响应体中断 | 稍后重试 |
| 480 | `Microsoft 登录服务暂时不可用。` | 客户端同步与扩展 Rust | `mail.rs:181` | Microsoft 登录接口返回非 2xx/400/401 状态码（如 5xx/429） | 稍后重试 |
| 481 | `Microsoft 登录返回了无法识别的数据。` | 客户端同步与扩展 Rust | `mail.rs:184` | 令牌接口响应不是合法 JSON | 检查代理劫持或稍后重试 |
| 482 | `Microsoft 登录响应缺少令牌。` | 客户端同步与扩展 Rust | `mail.rs:189` | 令牌响应缺少非空 `access_token` | 检查授权配置或稍后重试 |
| 483 | `无法核对 Microsoft 邮箱归属。` | 客户端同步与扩展 Rust | `mail.rs:213` | GET `/v1.0/me` 网络失败 | 检查网络后重试 |
| 484 | `Microsoft Graph 暂时无法核对邮箱归属。` | 客户端同步与扩展 Rust | `mail.rs:230` | `/v1.0/me` 返回非 2xx/401/403（如 5xx） | 稍后重试 |
| 485 | `无法读取 Microsoft 邮箱资料。` | 客户端同步与扩展 Rust | `mail.rs:237` | 读取 `/v1.0/me` 响应字节失败 | 稍后重试 |
| 486 | `Microsoft 邮箱资料格式无效。` | 客户端同步与扩展 Rust | `mail.rs:239` | `/v1.0/me` 响应 JSON 解析失败 | 稍后重试 |
| 487 | `无法连接 Microsoft Graph。` | 客户端同步与扩展 Rust | `mail.rs:264, 315` | Graph 收件箱/邮件列表请求网络失败 | 检查网络与代理后重试 |
| 488 | `无法通过收件箱核对所选地址，请使用邮箱主地址或选择手动换绑。` | 客户端同步与扩展 Rust | `mail.rs:274` | `GET /users/{email}/mailFolders/inbox` 返回 400/403/404 | 确认使用邮箱主地址或改用手动换绑 |
| 489 | `暂时无法核对收件箱。` | 客户端同步与扩展 Rust | `mail.rs:278` | 查询收件箱 ID 返回其他非 2xx 状态（如 5xx） | 稍后重试 |
| 490 | `无法读取收件箱信息。` | 客户端同步与扩展 Rust | `mail.rs:285` | 读取收件箱响应体失败 | 稍后重试 |
| 491 | `未能获取有效的收件箱标识。` | 客户端同步与扩展 Rust | `mail.rs:294` | 收件箱 JSON 缺少非空 `id` | 稍后重试 |
| 492 | `无法读取 Microsoft Graph 响应。` | 客户端同步与扩展 Rust | `mail.rs:326` | 读取邮件列表响应文本失败 | 稍后重试 |
| 493 | `Microsoft Graph 暂时无法读取邮箱。` | 客户端同步与扩展 Rust | `mail.rs:328, 338`；`src-tauri/src/mail.rs` | 邮件列表接口返回非 2xx 或两次尝试均未成功；收件箱查询返回 404/5xx（`junkemail` 瞬态不可用时自动忽略并仅使用 `inbox`，仅主收件箱失败才报错） | 稍后重试收件或点「浏览器打开」手动查看 |
| 494 | `Microsoft Graph 返回了无法识别的数据。` | 客户端同步与扩展 Rust | `mail.rs:331` | 邮件列表响应 JSON 解析失败 | 稍后重试 |
| 495 | `Microsoft Graph 未返回邮件列表。` | 客户端同步与扩展 Rust | `mail.rs:336` | 响应 JSON 缺少 `value` 数组 | 稍后重试 |
| 496 | `请从账号簿主窗口读取邮箱。` | 客户端同步与扩展 Rust | `mail.rs:546` | 非 `main` 窗口调用 `fetch_mailbox` | 在主窗口执行读取 |
| 497 | `请检查邮箱地址。` | 客户端同步与扩展 Rust | `mail.rs:550, 574` | `fetch_mailbox`/`inspect_mailbox` 传入邮箱未通过 `valid_address` | 核对邮箱格式 |
| 498 | `该地址在邮箱库中没有完整整行凭证，无法本地读取邮件。` | 客户端同步与扩展 Rust | `mail.rs:554` | `library_line` 在已选邮箱库中未找到该地址的四列完整行 | 选择包含四列凭证的邮箱库，或使用官方收件箱手动查看 |
| 499 | `邮箱库中的整行凭证格式无效。` | 客户端同步与扩展 Rust | `mail.rs:557` | `GraphMailbox::from_line` 解析失败（缺列/空字段/客户端构建失败） | 核对邮箱库该行 `邮箱----密码----clientId----refreshToken` 格式 |
| 500 | `邮箱库中的整行凭证格式无效，无法用于收件。` | 客户端同步与扩展 Rust | `mail.rs:586`; `rebind.rs:608` | `inspect_mailbox` 或 `open_chatgpt_page` 解析整行凭证失败 | 修复该行凭证格式或换选其他邮箱 |
| 501 | `请从账号簿主窗口检查邮箱。` | 客户端同步与扩展 Rust | `mail.rs:616` | 非 `main` 窗口调用 `check_rebind_mailbox` | 在主窗口执行邮箱检查 |
| 502 | `无法连接 PriceAI 数据源。` | 客户端同步与扩展 Rust | `prices.rs:112` | GET `https://data.priceai.cc/latest.json` 网络/超时失败 | 检查网络或代理后重试 |
| 503 | `PriceAI 返回了无法识别的快照地址。` | 客户端同步与扩展 Rust | `prices.rs:121` | `schema_version` 不匹配或 `snapshot_url` 不在白名单前缀内 | 稍后重试或升级客户端 |
| 504 | `无法下载 PriceAI 快照。` | 客户端同步与扩展 Rust | `prices.rs:128` | GET 快照 URL 网络失败 | 检查网络后重试 |
| 505 | `PriceAI 快照版本与索引不一致。` | 客户端同步与扩展 Rust | `prices.rs:131` | 快照 JSON 内 `schema_version` 或 `snapshot_id` 与索引不一致 | 稍后重试 |
| 506 | `这份 PriceAI 快照缺少 ChatGPT Plus 报价。` | 客户端同步与扩展 Rust | `prices.rs:137` | 快照 `products` 中缺少 `chatgpt-plus` 项 | 稍后重试 |
| 507 | `无法整理价格历史。` | 客户端同步与扩展 Rust | `prices.rs:150` | 序列化价格缓存失败 | 重试 |
| 508 | `无法保存本地价格历史。` | 客户端同步与扩展 Rust | `prices.rs:151` | 原子写入本地价格缓存失败 | 检查磁盘空间与目录权限 |
| 509 | `PriceAI 快照超过读取上限。` | 客户端同步与扩展 Rust | `prices.rs:170, 179` | 索引超 32KB 或快照超 12MB | 稍后重试或升级客户端 |
| 510 | `读取 PriceAI 快照时连接中断。` | 客户端同步与扩展 Rust | `prices.rs:176` | 流式读取响应分块出错 | 检查网络后重试 |
| 511 | `PriceAI 返回的数据格式无法读取。` | 客户端同步与扩展 Rust | `prices.rs:183` | 响应体 JSON 解析失败 | 稍后重试 |
| 512 | `PriceAI 未提供有效的商品快照时间。` | 客户端同步与扩展 Rust | `prices.rs:459` | `snapshot_generated_at` 缺失、非 RFC3339 或时间戳 ≤ 0 | 稍后重试 |
| 513 | `无法读取本地价格历史。` | 客户端同步与扩展 Rust | `prices.rs:49` | 本地价格缓存 JSON 反序列化失败 | 清理或修复损坏的价格缓存文件后刷新 |
| 514 | `这条报价没有有效的网页链接。` | 客户端同步与扩展 Rust | `prices.rs:527` | 报价链接非合法 http/https 或含凭据 | 直接访问 PriceAI 主页查看 |
| 515 | `无法打开 PriceAI 报价页。` | 客户端同步与扩展 Rust | `prices.rs:528` | 调用系统默认浏览器打开链接失败 | 检查系统默认浏览器设置 |
| 516 | `无法打开本地价格历史。` | 客户端同步与扩展 Rust | `prices.rs:64` | 读取价格缓存发生非 `NotFound` IO 错误 | 检查文件权限/占用 |
| 517 | `无法初始化 HTTPS 连接。` | 客户端同步与扩展 Rust | `prices.rs:99` | 构建 `reqwest::Client` 失败 | 检查系统 TLS/网络环境 |
| 518 | `无法初始化重置雷达连接。` | 客户端同步与扩展 Rust | `radar.rs:110` | 构建 `reqwest::Client` 失败 | 检查系统网络环境 |
| 519 | `无法连接 ProdClub 重置雷达。` | 客户端同步与扩展 Rust | `radar.rs:116` | GET `prodclub.ai/api/v1/radar/codex` 失败或返回 4xx/5xx | 检查网络与代理后重试 |
| 520 | `读取重置雷达数据失败。` | 客户端同步与扩展 Rust | `radar.rs:121` | 读取响应体分块失败 | 稍后重试 |
| 521 | `重置雷达响应超过大小限制。` | 客户端同步与扩展 Rust | `radar.rs:124` | 响应体超过 512 KB | 稍后重试 |
| 522 | `无法识别重置雷达数据。` | 客户端同步与扩展 Rust | `radar.rs:129` | 响应 JSON 与 `Envelope` 结构不符（含未跟随重定向情况） | 稍后重试 |
| 523 | `无法编码重置雷达数据。` | 客户端同步与扩展 Rust | `radar.rs:138` | 序列化雷达快照失败 | 重试 |
| 524 | `无法保存重置雷达缓存。` | 客户端同步与扩展 Rust | `radar.rs:139` | 原子写入雷达缓存失败 | 检查磁盘空间与权限 |
| 525 | `公告原文链接格式不受支持。` | 客户端同步与扩展 Rust | `radar.rs:177` | `open_radar_source` 传入 URL 非 `prodclub.ai/radar` 且非严格 `https://(www.)?(x | twitter).com/{user}/status/{digits}` |
| 526 | `无法打开公告来源。` | 客户端同步与扩展 Rust | `radar.rs:179` | 调用系统默认浏览器打开失败 | 检查系统默认浏览器设置 |
| 527 | `暂无重置雷达缓存。` | 客户端同步与扩展 Rust | `radar.rs:89` | 节流期内上次尝试无错误但磁盘缓存文件缺失或损坏 | 冷却结束后重新刷新 |
| 528 | `请选择本机磁盘上的邮箱库。` | 客户端同步与扩展 Rust | `rebind.rs:114` | 邮箱库路径非绝对路径或非本地盘符（如 UNC 网络路径） | 将邮箱库复制到本机磁盘后再选择 |
| 529 | `找不到邮箱库，请重新选择 TXT 或 CSV 文件。` | 客户端同步与扩展 Rust | `rebind.rs:122` | 文件扩展名非 `txt`/`csv` 或文件不存在 | 重新选择有效的 `.txt` 或 `.csv` 邮箱库 |
| 530 | `无法读取邮箱库，请检查文件权限。` | 客户端同步与扩展 Rust | `rebind.rs:127` | `File::open` 或读取文件失败 | 检查文件权限/是否被其他程序独占打开 |
| 531 | `邮箱库超过 8 MB，请拆分文件。` | 客户端同步与扩展 Rust | `rebind.rs:129` | 邮箱库文件大小 > 8 MB | 将邮箱库拆分为多个 ≤8 MB 的文件 |
| 532 | `无法读取邮箱库，请检查 CSV 格式。` | 客户端同步与扩展 Rust | `rebind.rs:172` | 批量导出读取 CSV 邮箱库记录解析失败 | 修正 CSV 文件格式与 UTF-8 编码 |
| 533 | `邮箱库中的密码或 clientId 包含分隔符，无法无损导出为 TXT。` | 客户端同步与扩展 Rust | `rebind.rs:185` | CSV 邮箱库某行密码或 clientId 含 `----` | 清理异常行或改用不含 `----` 的凭证 |
| 534 | `请使用 UTF-8 邮箱库。` | 客户端同步与扩展 Rust | `rebind.rs:195` | 批量导出读取 TXT 邮箱库包含非 UTF-8 字节 | 将邮箱库另存为 UTF-8 编码 |
| 535 | `请在账号簿主窗口操作。` | 客户端同步与扩展 Rust | `rebind.rs:231`；`src-tauri/src/rebind.rs` | 非 `main` 窗口调用 `export_rebind_batch`；非主窗口调用换绑逐字段复制命令（`copy_rebind_field`） | 在主窗口执行批量换绑导出；在账号簿主窗口中操作 |
| 536 | `请先选择要换绑的账号。` | 客户端同步与扩展 Rust | `rebind.rs:235` | `export_rebind_batch` 传入空 `ids` | 至少勾选 1 个账号 |
| 537 | `选择列表中有重复账号，请重新选择。` | 客户端同步与扩展 Rust | `rebind.rs:239` | `ids` 中存在重复 UUID | 【本轮已自适应消除】批量换绑导出时自动对所选账号 ID 去重。 原处理：重新选择账号后导出 |
| 538 | `请选择有效的本机文件夹。` | 客户端同步与扩展 Rust | `rebind.rs:266` | 目录非绝对本地盘符路径或不存在 | 选择存在的本机磁盘目录 |
| 539 | `请先在邮箱换绑界面选择包含四列凭据的邮箱库。` | 客户端同步与扩展 Rust | `rebind.rs:271` | `mail-library-path.txt` 未配置或无法读取 | 先在邮箱换绑界面选择一次邮箱库文件 |
| 540 | `所选账号已归档，请重新选择。` | 客户端同步与扩展 Rust | `rebind.rs:290` | 批量导出包含已归档账号 | 取消勾选已归档账号后重试 |
| 541 | `账号信息含有无法按行导出的字符，请核对后重试。` | 客户端同步与扩展 Rust | `rebind.rs:303` | 账号密码/TOTP 含 `\0/\r/\n` 或邮箱含 `----` | 修正异常账号字段后重试 |
| 542 | `可用的新邮箱凭据少于所选账号，或其中存在重复/团队权限冲突。` | 客户端同步与扩展 Rust | `rebind.rs:326` | 邮箱库剩余可用四列凭证不足以覆盖全部选中账号（或全部被占用/团队校验拦截） | 补充新邮箱库、减少选中数量或核对团队改绑权限 |
| 543 | `同名文件已存在，请重新导出。` | 客户端同步与扩展 Rust | `rebind.rs:352` | 目标目录已有同毫秒时间戳导出文件 | 重新点击导出 |
| 544 | `批量导出任务失败。` | 客户端同步与扩展 Rust | `rebind.rs:367` | `spawn_blocking` 后台导出任务 panic/中止 | 重试导出 |
| 545 | `请在主窗口选择邮箱库。` | 客户端同步与扩展 Rust | `rebind.rs:425` | 非 `main` 窗口调用 `choose_rebind_file` | 在主窗口选择邮箱库 |
| 546 | `无法读取邮箱库路径，请重新选择。` | 客户端同步与扩展 Rust | `rebind.rs:440` | 读取 `mail-library-path.txt` 发生非 `NotFound` IO 错误 | 重新选择邮箱库文件 |
| 547 | `第一列未找到有效邮箱，请检查文件格式并使用 UTF-8 编码。` | 客户端同步与扩展 Rust | `rebind.rs:459` | 解析邮箱库第一列后有效邮箱数为 0 | 检查文件格式（第一列须为邮箱）及 UTF-8 编码 |
| 548 | `路径编码无效。` | 客户端同步与扩展 Rust | `rebind.rs:473` | 所选文件路径无法转为 UTF-8 字符串 | 将文件移至常规路径后重试 |
| 549 | `这份邮箱库的地址都已使用，请换一份文件。` | 客户端同步与扩展 Rust | `rebind.rs:476` | 所有解析出的邮箱均已被当前账号、历史登录邮箱或退役哈希占用 | 更换包含未使用邮箱的新文件 |
| 550 | `读取邮箱库失败。` | 客户端同步与扩展 Rust | `rebind.rs:481` | `choose_rebind_file` 的 `spawn_blocking` 任务失败 | 重试选择文件 |
| 551 | `请检查新邮箱的格式。` | 客户端同步与扩展 Rust | `rebind.rs:489` | 目标新邮箱未通过 `valid_address`（含格式错误或未去空格） | 核对新邮箱地址格式 |
| 552 | `该地址已用于当前或历史登录邮箱，请重新选择。` | 客户端同步与扩展 Rust | `rebind.rs:497` | 新邮箱与账本现有邮箱、原邮箱、绑定邮箱或退役邮箱哈希冲突 | 换选全新的未使用邮箱 |
| 553 | `请从账号详情取消。` | 客户端同步与扩展 Rust | `rebind.rs:533` | 非 `main` 窗口调用 `cancel_chatgpt_page` | 在主窗口账号详情页取消 |
| 554 | `无法取消自动操作。` | 客户端同步与扩展 Rust | `rebind.rs:535` | `PageJob` 互斥锁中毒 | 重启客户端 |
| 555 | `请从账号详情打开。` | 客户端同步与扩展 Rust | `rebind.rs:557` | 非 `main` 窗口调用 `open_chatgpt_page` | 在主窗口账号详情页发起 |
| 556 | `无法启动自动操作。` | 客户端同步与扩展 Rust | `rebind.rs:561` | `PageJob` 互斥锁中毒 | 重启客户端 |
| 557 | `已有邮箱设置任务正在进行。` | 客户端同步与扩展 Rust | `rebind.rs:563` | 已有未结束的 `open_chatgpt_page` 任务 | 等待当前换绑任务结束或先取消 |
| 558 | `无法清理自动操作。` | 客户端同步与扩展 Rust | `rebind.rs:573` | 结束时 `PageJob` 互斥锁中毒 | 重启客户端 |
| 559 | `无法打开浏览器，请检查登录浏览器和无痕模式设置。` | 客户端同步与扩展 Rust | `rebind.rs:631` | `browser::open_authorization` 启动浏览器失败 | 检查设置中的浏览器路径与无痕模式选项 |
| 560 | `无法连接登录窗口。` | 客户端同步与扩展 Rust | `rebind.rs:691` | PowerShell 自动化子进程未提供 stdout 管道 | 在浏览器中手动操作换绑 |
| 561 | `请在账号页手动点邮箱。` | 客户端同步与扩展 Rust | `rebind.rs:696` | `child.try_wait()` 查询 PowerShell 进程状态失败 | 在已打开的浏览器页面手动点击修改邮箱 |
| 562 | `无法准备登录信息。` | 客户端同步与扩展 Rust | `rebind.rs:754, 772` | 序列化密码或 TOTP 验证码为 JSON 失败 | 重试或手动输入登录信息 |
| 563 | `未能读取邮箱库，请检查文件格式。` | 客户端同步与扩展 Rust | `rebind.rs:76` | `csv::Reader` 解析邮箱库字节记录失败（如未闭合引号） | 修正 TXT/CSV 语法错误后重试 |
| 564 | `无法准备邮箱验证码。` | 客户端同步与扩展 Rust | `rebind.rs:808` | 序列化邮箱验证码为 JSON 失败 | 在浏览器手动输入邮箱验证码 |
| 565 | `请在主窗口操作。` | 客户端同步与扩展 Rust | `rebind.rs:829` | 非 `main` 窗口调用 `prepare_rebind` | 在主窗口操作 |
| 566 | `请在主窗口确认换绑。` | 客户端同步与扩展 Rust | `rebind.rs:874` | 非 `main` 窗口调用 `record_rebind` | 在主窗口确认换绑 |
| 567 | `无法定位默认数据目录。` | 客户端同步与扩展 Rust | `src-tauri/src/cli.rs` | CLI 发布公告时系统未提供本地应用数据目录（`LOCALAPPDATA`） | 通过参数显式指定账号库目录或检查 Windows 用户环境变量 |
| 568 | `仅管理设备可冻结或恢复其他设备访问。` | 客户端同步与扩展 Rust | `src-tauri/src/device_book.rs` | 非管理设备尝试执行 `Suspend` 冻结/恢复操作 | 由主设备（K8）或具备对应权限的管理设备操作 |
| 569 | `账号状态或认领权限已变化，请先刷新同步状态。` | 客户端同步与扩展 Rust | `src-tauri/src/device_book.rs` | 认领、发布、撤回、移交或改号动作执行时本地状态与当前角色/列表不再匹配 | 刷新同步状态后重新确认操作，不再误报「只有主设备可以管理配对」 |
| 570 | `当前设备状态不支持此操作，请刷新后重试。` | 客户端同步与扩展 Rust | `src-tauri/src/device_book.rs` | 当前设备同步状态机不允许所请求动作（兜底分支） | 刷新设备同步状态后查看当前权限与连接状态 |
| 571 | `请先核对该账号的管理权限和团队认领状态。` | 客户端同步与扩展 Rust | `src-tauri/src/device_book.rs` | 非可管理该共享账号的设备尝试复制 2FA 密钥（`guard_rebind_key`） | 先核对设备对该共享账号的管理权限或团队认领状态 |
| 572 | `指纹测试网络请求失败或超时，请检查网络和代理设置后重试。` | 客户端同步与扩展 Rust | `src-tauri/src/fingerprint.rs` | 指纹测试脚本底层网络请求超时、连接重置或 DNS/代理失败 | 检查网络与 Codex 代理配置后重测 |
| 573 | `账号已归档，请重新选择。` | 客户端同步与扩展 Rust | `src-tauri/src/rebind.rs` | 对已归档账号执行换绑逐字段复制 | 先恢复账号或重新选择活跃账号 |
| 574 | `当前账号未保存该字段。` | 客户端同步与扩展 Rust | `src-tauri/src/rebind.rs` | 换绑逐字段复制时当前账号未保存所请求的密码/2FA 字段 | 先补录该字段或改用手动输入 |
| 575 | `连接团队服务器超时，请检查网络后重试。` | 客户端同步与扩展 Rust | `src-tauri/src/team/mod.rs` | 旧版团队连接测试请求超时 | 检查网络连通性与防火墙后重试（已屏蔽原始英文 `reqwest` 错误与完整 URL） |
| 576 | `无法连接团队服务器，请检查地址和网络。` | 客户端同步与扩展 Rust | `src-tauri/src/team/mod.rs` | 旧版团队连接测试建连/DNS/TLS 失败 | 核对服务器地址、端口及本机网络后重试 |
| 577 | `团队服务器连接中断，请稍后重试。` | 客户端同步与扩展 Rust | `src-tauri/src/team/mod.rs` | 旧版团队连接测试读取响应中途断开 | 网络波动后重试连接 |
| 578 | `无法检查团队同步缓存状态。` | 客户端同步与扩展 Rust | `src-tauri/src/team/secrets.rs` | 读取或检测团队本地批量状态缓存路径元数据失败 | 检查数据目录权限或关闭杀毒软件拦截后重试 |
| 579 | `无法编码团队设置。` | 客户端同步与扩展 Rust | `src-tauri/src/team/secrets.rs` | 序列化团队配置 JSON 失败 | 检查输入字段内容后重试保存 |
| 580 | `无法完成团队设置保存，请重试。` | 客户端同步与扩展 Rust | `src-tauri/src/team/secrets.rs` | 清理临时批量文件（已带 Windows 共享锁重试）仍失败 | 稍后重试保存团队设置 |
| 581 | `无法初始化团队密钥。` | 客户端同步与扩展 Rust | `team/crypto.rs:104, 151` | 初始化 `Aes256Gcm` 失败 | 检查密钥配置 |
| 582 | `无法加密团队凭据。` | 客户端同步与扩展 Rust | `team/crypto.rs:113` | AES-GCM 加密失败 | 重试 |
| 583 | `团队凭据 nonce 无效。` | 客户端同步与扩展 Rust | `team/crypto.rs:139, 142` | 密文信封 `nonce` Base64 解码失败或长度 ≠ 12 | 刷新团队数据或联系提供者重传 |
| 584 | `团队凭据密文无效。` | 客户端同步与扩展 Rust | `team/crypto.rs:147` | `ciphertext` Base64 解码失败 | 刷新团队数据或联系提供者重传 |
| 585 | `无法解密团队凭据；团队密钥或数据版本不匹配。` | 客户端同步与扩展 Rust | `team/crypto.rs:161` | AES-GCM 解密/AAD 验签失败 | 核对团队密钥、密钥版本并刷新同步 |
| 586 | `团队凭据格式无法识别。` | 客户端同步与扩展 Rust | `team/crypto.rs:164` | 解密明文 JSON 反序列化 `SecretBundle` 失败 | 核对客户端版本或联系提供者 |
| 587 | `团队凭据版本不受支持，请升级客户端。` | 客户端同步与扩展 Rust | `team/crypto.rs:166` | `bundle.schema != 1` | 升级客户端至最新版本 |
| 588 | `无法计算团队凭据指纹。` | 客户端同步与扩展 Rust | `team/crypto.rs:244` | `SecretBundle` 序列化失败 | 重试 |
| 589 | `团队密钥版本必须大于 0。` | 客户端同步与扩展 Rust | `team/crypto.rs:27` | `TeamKey::parse` 传入 `version == 0` | 使用 ≥ 1 的密钥版本号 |
| 590 | `团队密钥必须是 base64。` | 客户端同步与扩展 Rust | `team/crypto.rs:32` | 团队密钥标准 Base64 解码失败 | 重新复制完整 Base64 团队密钥 |
| 591 | `团队密钥必须是 32 字节。` | 客户端同步与扩展 Rust | `team/crypto.rs:35` | Base64 解码后长度 ≠ 32 字节 | 检查是否复制截断或多余字符 |
| 592 | `无法编码团队凭据。` | 客户端同步与扩展 Rust | `team/crypto.rs:98` | `SecretBundle` JSON 序列化失败 | 检查账号字段后重试 |
| 593 | `团队账号身份已变化，自动登录已停止。` | 客户端同步与扩展 Rust | `team/desktop.rs:105` | 二次核验拉取到的邮箱与本次登录目标邮箱不一致 | 刷新后重新发起登录 |
| 594 | `该账号没有验证器密钥，请在登录页完成二次验证。` | 客户端同步与扩展 Rust | `team/desktop.rs:111` | 团队凭据 `totp` 为空 | 在浏览器登录页手动完成 2FA |
| 595 | `请在账号簿主窗口确认切换。` | 客户端同步与扩展 Rust | `team/desktop.rs:150` | 非 `main` 窗口调用 `switch_team_desktop_account` | 在主窗口执行切换 |
| 596 | `账号库已变化，请重新确认目标账号。` | 客户端同步与扩展 Rust | `team/desktop.rs:158` | `vault_generation` 与当前会话不一致 | 刷新界面后重新确认 |
| 597 | `团队账号或权限已变化，请刷新后重新确认。` | 客户端同步与扩展 Rust | `team/desktop.rs:71` | 团队桌面登录前/中检测到设备、目录权限 `<3`、revision、密钥存在性或可用状态变更 | 刷新团队列表重新确认目标账号 |
| 598 | `团队账号已停用，自动登录已停止。` | 客户端同步与扩展 Rust | `team/desktop.rs:87` | 解密后的 `SecretBundle` 标记为不可用/停用 | 改选其他可用团队账号 |
| 599 | `团队账号缺少有效邮箱或密码，请联系提供者补全。` | 客户端同步与扩展 Rust | `team/desktop.rs:90` | 团队凭据邮箱无效或密码为空 | 联系账号提供者补全凭据 |
| 600 | `未知操作。` | 客户端同步与扩展 Rust | `team/grades.rs:111` | `grade_action` 收到未知 `kind` | 升级客户端或刷新重试 |
| 601 | `未取得额度，未同步团队状态。` | 客户端同步与扩展 Rust | `team/grades.rs:169` | 新版管理下已共享资源提交检查但缺少 `quota` | 先成功刷新账号额度后再提交 |
| 602 | `团队服务不可用，操作尚未确认。` | 客户端同步与扩展 Rust | `team/grades.rs:41`; `team/workspace.rs:51, 238, 269, 329` | POST/PATCH `/v1/grades`、`/v1/workspace`、`/v1/accounts`、`/v1/observations` 网络/超时失败 | 检查网络与服务端状态，刷新确认是否生效后再重试 |
| 603 | `缺少操作` | 客户端同步与扩展 Rust | `team/grades.rs:64` | `grade_action` 缺少 `kind` 字段 | 刷新界面重试 |
| 604 | `团队或设备已变化，请重新确认。` | 客户端同步与扩展 Rust | `team/grades.rs:69` | `action["device"]` 或 `action["team"]` 与服务端最新 `info` 不一致 | 刷新团队视图后重试 |
| 605 | `请先升级服务端，并由组长启用。` | 客户端同步与扩展 Rust | `team/grades.rs:73` | `activate` 时 `gradesAvailable != true` 或非 `owner` | 升级服务端并由团队 owner 启用 |
| 606 | `当前团队尚未启用新版管理。` | 客户端同步与扩展 Rust | `team/grades.rs:76` | 非 `activate` 操作但 `workspace["grades"] != 1` | 先启用新版团队管理 |
| 607 | `请选择个人账号` | 客户端同步与扩展 Rust | `team/grades.rs:85` | `publish` 缺少有效 UUID `local` | 选择要发布的个人账号 |
| 608 | `此账号已排除。` | 客户端同步与扩展 Rust | `team/grades.rs:89` | 目标账号在团队排除列表 `excluded` 中 | 先取消排除后再发布 |
| 609 | `团队服务暂时不可用，请稍后重试。` | 客户端同步与扩展 Rust | `team/invites.rs:100`；`src-tauri/src/team/workspace.rs` | 邀请接口返回其他非 2xx 状态（如 5xx）；按需拉取团队凭据返回 HTTP 5xx（已自动重试 1 次后仍失败） | 服务端短暂异常，稍后重试，不再误报「团队授权已失效」 |
| 610 | `无法读取邀请响应。` | 客户端同步与扩展 Rust | `team/invites.rs:107` | 读取邀请 HTTP 响应文本失败 | 稍后重试 |
| 611 | `无法识别邀请响应。` | 客户端同步与扩展 Rust | `team/invites.rs:141` | 创建邀请响应 JSON 解析失败 | 检查服务端版本后重试 |
| 612 | `无法读取有效邀请。` | 客户端同步与扩展 Rust | `team/invites.rs:155` | 邀请列表 JSON 解析失败 | 刷新重试 |
| 613 | `团队操作进行中，请稍后再试。` | 客户端同步与扩展 Rust | `team/invites.rs:193` | `usage_lock` 已被其他操作持有 | 稍候重试 |
| 614 | `本机已有团队配置，请先在设置中处理原有团队。` | 客户端同步与扩展 Rust | `team/invites.rs:204` | 已启用旧版团队或存有 token/team_key 时尝试用邀请码加入 | 先在团队设置中清除/断开原有团队配置 |
| 615 | `无法读取加入结果。` | 客户端同步与扩展 Rust | `team/invites.rs:218` | `/v1/join` 响应 JSON 解析失败 | 检查服务端状态后重试 |
| 616 | `团队信息不匹配，请联系管理员。` | 客户端同步与扩展 Rust | `team/invites.rs:223` | 加入响应 `team_id` 不符或 `token` 非 `acb_` / 超 256 字节 | 联系管理员检查服务端 |
| 617 | `账号库或团队设置已变化，未覆盖当前配置。` | 客户端同步与扩展 Rust | `team/invites.rs:228` | 加入请求期间账号库锁定/切换或团队 epoch 改变 | 重新解锁确认当前设置 |
| 618 | `邀请码格式不正确，请复制完整邀请码。` | 客户端同步与扩展 Rust | `team/invites.rs:35` | 邀请码超 2048 字节、前缀非 `acbi1`、段数/Base64URL/UUID/`inv_` 格式不对 | 重新完整复制邀请码 |
| 619 | `团队已变更。` | 客户端同步与扩展 Rust | `team/invites.rs:83` | 复制邀请码时目标 server/teamId 与当前配置不一致 | 刷新团队页重新生成/复制 |
| 620 | `无法连接团队服务器，请检查网络后重试。` | 客户端同步与扩展 Rust | `team/invites.rs:92` | 邀请接口网络请求失败 | 检查网络后重试 |
| 621 | `请检查显示名和邀请设置。` | 客户端同步与扩展 Rust | `team/invites.rs:95` | 邀请/加入接口返回 HTTP 400 | 检查显示名长度、角色、有效期与次数设置 |
| 622 | `需要有效的管理员或所有者权限。` | 客户端同步与扩展 Rust | `team/invites.rs:96` | 邀请接口返回 HTTP 401/403 | 确认当前成员为管理员/所有者且令牌有效 |
| 623 | `邀请码无效、已过期、已用完或服务器不支持邀请。` | 客户端同步与扩展 Rust | `team/invites.rs:97` | 邀请/加入接口返回 HTTP 404 | 向管理员索取新的有效邀请码或升级服务端 |
| 624 | `有效邀请已达上限，请先撤销旧邀请。` | 客户端同步与扩展 Rust | `team/invites.rs:98` | 邀请接口返回 HTTP 409 | 撤销不需要的旧邀请后重试 |
| 625 | `操作过于频繁，请稍后重试。` | 客户端同步与扩展 Rust | `team/invites.rs:99`；`src-tauri/src/team/workspace.rs` | 邀请接口返回 HTTP 429；按需拉取团队凭据返回 HTTP 429 | 稍后重试；稍候数秒后重试读取 |
| 626 | `无法读取团队服务器响应。` | 客户端同步与扩展 Rust | `team/mod.rs:1082, 1256` | 读取 `/v1/team` 或 `/v1/me` 响应文本失败 | 检查网络后重试 |
| 627 | `团队服务器返回了无法识别的数据。` | 客户端同步与扩展 Rust | `team/mod.rs:1084` | `/v1/team` JSON 解析失败 | 核对服务器地址是否指向正确服务端 |
| 628 | `访问令牌与团队 ID 不匹配。` | 客户端同步与扩展 Rust | `team/mod.rs:1092, 1260` | 服务端返回的 `team_id` 与本地配置不符（或协议不符） | 核对令牌与团队 ID 是否对应 |
| 629 | `无法初始化团队同步网络。` | 客户端同步与扩展 Rust | `team/mod.rs:1109` | `reqwest::ClientBuilder::build` 失败 | 检查系统网络/TLS 环境 |
| 630 | `团队服务器地址无效。` | 客户端同步与扩展 Rust | `team/mod.rs:1138` | `Url::parse` 解析失败（含未加 `https://`） | 填写以 `https://` 开头的完整地址 |
| 631 | `团队服务器地址不能包含账号、查询参数或片段。` | 客户端同步与扩展 Rust | `team/mod.rs:1144` | URL 包含 userinfo、`?query` 或 `#fragment` | 仅保留协议、域名/端口与基础路径 |
| 632 | `团队服务器必须使用 HTTPS（本机测试可用 http://127.0.0.1）。` | 客户端同步与扩展 Rust | `team/mod.rs:1148` | 非 `https` 且非本机回环地址 | 改用 `https://` 地址 |
| 633 | `无法请求团队同步。` | 客户端同步与扩展 Rust | `team/mod.rs:1204` | `manual_sync` 互斥锁中毒 | 重启客户端 |
| 634 | `等待团队同步超时，请检查团队状态。` | 客户端同步与扩展 Rust | `team/mod.rs:1209` | `sync_team_now(wait=true)` 等待超过 60 秒 | 检查网络与团队状态栏报错 |
| 635 | `团队同步已中止，请检查登录和团队设置。` | 客户端同步与扩展 Rust | `team/mod.rs:1210` | 等待同步期间发生锁定/配置变更导致 channel 关闭 | 确认已解锁且团队同步已启用后重试 |
| 636 | `团队显示名需为 1-40 个字符且不能包含控制字符。` | 客户端同步与扩展 Rust | `team/mod.rs:1223` | `update_team_display_name` 为空、超 40 字或含控制字符 | 输入 1–40 个可见字符 |
| 637 | `无法编码团队显示名请求。` | 客户端同步与扩展 Rust | `team/mod.rs:1236` | 序列化显示名 JSON 失败 | 重试 |
| 638 | `团队访问令牌已失效，请在设置中重新填写。` | 客户端同步与扩展 Rust | `team/mod.rs:1243, 1292`; `team/sync.rs:538` | `/v1/me`、`/v1/accounts/{id}`、`/v1/events` 返回 HTTP 401 | 在设置中更新访问令牌 |
| 639 | `团队服务器不支持修改显示名，请先升级服务器。` | 客户端同步与扩展 Rust | `team/mod.rs:1246` | PATCH `/v1/me` 返回 404/405 | 升级团队服务端 |
| 640 | `显示名不符合服务器要求，请检查长度和字符。` | 客户端同步与扩展 Rust | `team/mod.rs:1249` | PATCH `/v1/me` 返回 400 | 调整显示名长度与字符 |
| 641 | `团队服务器返回了无法识别的成员信息。` | 客户端同步与扩展 Rust | `team/mod.rs:1258` | PATCH `/v1/me` 响应 JSON 解析失败 | 刷新重试 |
| 642 | `共享账号 ID 无效。` | 客户端同步与扩展 Rust | `team/mod.rs:1276` | `delete_team_account` 的 `remote_id` 非 UUID | 刷新列表后重试 |
| 643 | `当前成员没有删除该共享账号的权限。` | 客户端同步与扩展 Rust | `team/mod.rs:1294` | DELETE `/v1/accounts/{id}` 返回 403 | 由账号提供者或管理员删除 |
| 644 | `团队同步文件保存或恢复失败，已暂停同步。请检查磁盘后锁定并重新解锁。` | 客户端同步与扩展 Rust | `team/mod.rs:251` | `storage_failed` 标志置位（此前读写/恢复 sidecar 失败） | 检查磁盘空间与权限后锁定并重新解锁 |
| 645 | `同步基线无法解密，请从备份恢复。` | 客户端同步与扩展 Rust | `team/mod.rs:397` | `team-state.cache` 存在且 `secrets` 可读但 `state` 无法解密 | 从备份恢复或排查同步缓存损坏 |
| 646 | `同步状态不可用。` | 客户端同步与扩展 Rust | `team/mod.rs:481, 842` | `team.state` 互斥锁中毒 | 重启客户端 |
| 647 | `同步状态不可用，已取消恢复。` | 客户端同步与扩展 Rust | `team/mod.rs:499` | `guard_restore` 时 `state_key` 为空 | 锁定后重新解锁再恢复备份 |
| 648 | `团队 ID 必须是 UUID。` | 客户端同步与扩展 Rust | `team/mod.rs:738, 1064` | `team_id` 非合法 UUID | 核对并粘贴标准 UUID 格式的团队 ID |
| 649 | `设备名称最多 80 个字符。` | 客户端同步与扩展 Rust | `team/mod.rs:746` | 旧版团队 `device_label` 超 80 字符或含控制字符 | 缩短至 ≤80 可见字符 |
| 650 | `团队密钥版本必须在 1 到 1000000 之间。` | 客户端同步与扩展 Rust | `team/mod.rs:785` | `key_version` 超出 `1..=1_000_000` | 填入 1 到 1000000 的整数 |
| 651 | `请填写团队服务器地址。` | 客户端同步与扩展 Rust | `team/mod.rs:794` | 启用团队同步时 `server_url` 为空 | 填写团队服务器地址 |
| 652 | `请填写团队 ID。` | 客户端同步与扩展 Rust | `team/mod.rs:797` | 启用团队同步时 `team_id` 为空 | 填写团队 ID |
| 653 | `请填写团队访问令牌。` | 客户端同步与扩展 Rust | `team/mod.rs:800, 1067` | 启用或测试连接时访问令牌为空 | 填写有效的团队访问令牌 |
| 654 | `请先确认本次凭据共享范围。` | 客户端同步与扩展 Rust | `team/mod.rs:813` | 新开启发送凭据或自动导入但 `credential_consent == false` | 勾选确认凭据共享范围后保存 |
| 655 | `更换团队后请填写新团队密钥，或先关闭凭据发送和自动导入。` | 客户端同步与扩展 Rust | `team/mod.rs:821` | 切换团队/服务器后未提供新密钥但仍开启发送/自动导入 | 填写新团队密钥或关闭凭据同步开关 |
| 656 | `更换已同步的团队密钥时，请使用高于原密钥的版本号。` | 客户端同步与扩展 Rust | `team/mod.rs:856` | 替换已同步记录的密钥时未递增 `key_version` | 提高密钥版本号后再保存 |
| 657 | `无法保存团队设置。` | 客户端同步与扩展 Rust | `team/mod.rs:913` | `team-config.json` 序列化失败 | 检查配置后重试 |
| 658 | `无法恢复上次保存的团队设置，请检查账号库和同步文件。` | 客户端同步与扩展 Rust | `team/secrets.rs:100` | `team-save.pending` 存在但无法使用当前账号库解密恢复 | 检查是否切换了账号库或文件损坏 |
| 659 | `团队设置不可用。` | 客户端同步与扩展 Rust | `team/secrets.rs:102` | `team.config` 互斥锁中毒 | 重启客户端 |
| 660 | `无法编码团队同步数据。` | 客户端同步与扩展 Rust | `team/secrets.rs:162` | sidecar JSON 序列化失败 | 重试 |
| 661 | `团队同步数据超过大小上限。` | 客户端同步与扩展 Rust | `team/secrets.rs:165` | sidecar 加密后超 1 MB | 清理多余历史链接 |
| 662 | `无法初始化团队同步密钥。` | 客户端同步与扩展 Rust | `team/secrets.rs:172` | AES-GCM 初始化失败 | 重启客户端 |
| 663 | `无法加密团队同步数据。` | 客户端同步与扩展 Rust | `team/secrets.rs:181` | AES-GCM 加密 sidecar 失败 | 重试 |
| 664 | `团队同步未启用。` | 客户端同步与扩展 Rust | `team/sync.rs:36` | `config.enabled == false` 时启动 `Session` | 在设置中启用团队同步 |
| 665 | `团队服务器地址或团队 ID 无效，请重新保存设置。` | 客户端同步与扩展 Rust | `team/sync.rs:42` | 保存的 `server_url`/`team_id` 为空或未规范化 | 在设置中重新检查并保存团队配置 |
| 666 | `未配置团队访问令牌。` | 客户端同步与扩展 Rust | `team/sync.rs:44` | `state.team.token()` 为空 | 在设置中填写团队访问令牌 |
| 667 | `无法读取团队事件。` | 客户端同步与扩展 Rust | `team/sync.rs:549` | 读取 `/v1/events` 响应文本失败 | 稍后重试 |
| 668 | `团队事件格式无法识别。` | 客户端同步与扩展 Rust | `team/sync.rs:551` | `/v1/events` JSON 反序列化失败 | 核对服务端版本 |
| 669 | `无法读取共享账号。` | 客户端同步与扩展 Rust | `team/sync.rs:596` | 读取 `/v1/accounts` 响应文本失败 | 稍后重试 |
| 670 | `共享账号格式无法识别。` | 客户端同步与扩展 Rust | `team/sync.rs:598` | `/v1/accounts` JSON 反序列化失败 | 核对服务端版本 |
| 671 | `团队设置或账号已变更，本次同步已停止。` | 客户端同步与扩展 Rust | `team/sync.rs:62` | 同步期间 `team.epoch` 变化（如配置/排除项修改） | 下一轮会自动按新配置同步 |
| 672 | `团队账号缺少加密凭据。` | 客户端同步与扩展 Rust | `team/sync.rs:620` | `decrypt_remote` 发现 `secret` 为 `None` | 确认提供者已开启凭据上传 |
| 673 | `团队账号缺少密钥版本。` | 客户端同步与扩展 Rust | `team/sync.rs:623` | `decrypt_remote` 发现 `key_version` 为 `None` | 联系提供者重新发布 |
| 674 | `无法读取团队账号响应。` | 客户端同步与扩展 Rust | `team/sync.rs:637` | 创建/更新共享账号后读取响应体失败 | 刷新确认是否已成功写入 |
| 675 | `团队账号响应格式无法识别。` | 客户端同步与扩展 Rust | `team/sync.rs:638` | 创建/更新响应 JSON 解析失败 | 刷新重试 |
| 676 | `无法编码团队同步请求。` | 客户端同步与扩展 Rust | `team/sync.rs:642` | 序列化上传请求体失败 | 重试 |
| 677 | `发布范围、设备或权限已变化，请重新确认。` | 客户端同步与扩展 Rust | `team/workspace.rs:102` | `ids` 为空、未开 `share_all`、角色无权、设备或 `includeSecrets` 变化 | 刷新发布对话框重新确认 |
| 678 | `账号或共享范围已变化，请重新核对。` | 客户端同步与扩展 Rust | `team/workspace.rs:113` | 账号被排除、`editVersion` 变化或存在身份冲突 | 刷新并重新勾选核对 |
| 679 | `账号关联待核实，无法发布。` | 客户端同步与扩展 Rust | `team/workspace.rs:119` | `shares()` 返回空（如已删除/恢复挂起） | 核对账号关联状态 |
| 680 | `团队记录或权限已变化，请刷新后重新确认。` | 客户端同步与扩展 Rust | `team/workspace.rs:129` | 重复目标、目标 ID 变化、权限 `<4` 或新建时远端已存在 | 刷新团队列表后重新发布 |
| 681 | `无法核实团队凭据版本，请先核对关联。` | 客户端同步与扩展 Rust | `team/workspace.rs:137` | 开启凭据同步但未产生加密载荷且本地缺少 link 记录 | 先同步核对账号关联 |
| 682 | `团队凭据版本已变化，未发布本机资料。` | 客户端同步与扩展 Rust | `team/workspace.rs:147` | 本地凭据相对基线已改或远端 revision/key_version 已前移 | 刷新确认远端版本后重新操作 |
| 683 | `缺少操作类型` | 客户端同步与扩展 Rust | `team/workspace.rs:164` | `workspace_action` 缺 `kind` | 刷新页面重试 |
| 684 | `请使用新版团队管理。` | 客户端同步与扩展 Rust | `team/workspace.rs:178` | 已启用 `grades == 1` 但调用旧 `workspace_action` | 刷新进入新版团队管理界面 |
| 685 | `团队服务端尚未支持目录管理。` | 客户端同步与扩展 Rust | `team/workspace.rs:181` | 服务端返回的 `workspace` 非 JSON 对象 | 升级团队服务端 |
| 686 | `缺少团队账号编号。` | 客户端同步与扩展 Rust | `team/workspace.rs:193, 216, 360` | `tag`/`plan`/`status`/`claim` 等缺少 `accountId` | 刷新页面重新选择账号 |
| 687 | `团队账号编号格式无效。` | 客户端同步与扩展 Rust | `team/workspace.rs:195, 218, 362` | `accountId` 非有效 UUID | 刷新页面重试 |
| 688 | `团队标记最多 5 个字，且不能包含控制字符。` | 客户端同步与扩展 Rust | `team/workspace.rs:199` | 团队标记超 5 字符或含控制字符 | 缩短至 ≤5 个可见字符 |
| 689 | `团队标记需要升级团队服务端后生效。` | 客户端同步与扩展 Rust | `team/workspace.rs:206` | `tag` 提交被旧服务端拒绝（错误含“未接受操作”） | 升级团队服务端 |
| 690 | `缺少目标状态。` | 客户端同步与扩展 Rust | `team/workspace.rs:224` | `plan`/`status` 的 `value` 为空 | 选择有效的目标套餐或状态 |
| 691 | `套餐名称格式无效。` | 客户端同步与扩展 Rust | `team/workspace.rs:228` | `plan` 超 60 字符或含控制字符 | 选择或输入有效套餐名 |
| 692 | `该团队账号不存在或已被删除。` | 客户端同步与扩展 Rust | `team/workspace.rs:249` | PATCH `/v1/accounts/{id}` 返回 404 | 刷新团队列表 |
| 693 | `账号记录已被其他成员更新，请刷新后重试。` | 客户端同步与扩展 Rust | `team/workspace.rs:250` | PATCH `/v1/accounts/{id}` 返回 409 | 刷新列表后重试 |
| 694 | `团队服务未接受套餐变更。` | 客户端同步与扩展 Rust | `team/workspace.rs:251` | PATCH `/v1/accounts/{id}` 返回其他非 2xx | 核对服务端状态后重试 |
| 695 | `缺少记录版本，请刷新后重试。` | 客户端同步与扩展 Rust | `team/workspace.rs:255` | `status` 变更缺少整型 `version` | 刷新团队列表后重试 |
| 696 | `记录已变更，请刷新后重试。` | 客户端同步与扩展 Rust | `team/workspace.rs:276` | `status` 提交返回 409 | 刷新后重试 |
| 697 | `团队服务未接受状态变更。` | 客户端同步与扩展 Rust | `team/workspace.rs:280, 336, 339` | `/v1/workspace` 或回退 `/v1/observations` 拒绝状态变更 | 核对服务端版本或稍后重试 |
| 698 | `不支持的团队状态。` | 客户端同步与扩展 Rust | `team/workspace.rs:308` | 回退路径收到未知状态值（非 `available`/`reauth`/`unavailable`/`unchecked`） | 选择支持的状态值 |
| 699 | `团队配置不可用` | 客户端同步与扩展 Rust | `team/workspace.rs:34` | `detach` 时 `config` 互斥锁中毒 | 重启客户端 |
| 700 | `请通过团队页登录团队账号。` | 客户端同步与扩展 Rust | `team/workspace.rs:374` | 直接通过 `workspace_action` 调用登录类 `kind` | 从团队页发起桌面登录 |
| 701 | `未知的团队操作类型。` | 客户端同步与扩展 Rust | `team/workspace.rs:376` | `workspace_action` 收到未知 `kind` | 升级客户端或刷新重试 |
| 702 | `不支持该操作。` | 客户端同步与扩展 Rust | `team/workspace.rs:441` | `workspace_copy` 的 `field` 非 `email`/`password`/`code` | 使用支持的复制项 |
| 703 | `该字段为空。` | 客户端同步与扩展 Rust | `team/workspace.rs:444` | 要复制的团队凭据字段为空 | 联系提供者补全该字段 |
| 704 | `团队设备已变化，请重新选择账号。` | 客户端同步与扩展 Rust | `team/workspace.rs:462` | `authorized_bundle` 校验当前 `workspace["device"]` 不匹配 | 刷新列表重新选择 |
| 705 | `未授权按需访问团队凭据。` | 客户端同步与扩展 Rust | `team/workspace.rs:471`；`src-tauri/src/team/workspace.rs` | 目录权限 `<3`、未开启 `auto_import` 或角色为 `operator`/`viewer`；按需拉取团队凭据返回 HTTP 403 | 申请权限并在设置开启按需访问；确认当前成员职级/权限是否允许读取该共享账号凭据 |
| 706 | `请先配置团队密钥。` | 客户端同步与扩展 Rust | `team/workspace.rs:473` | 本地未配置 `team_key` | 在团队设置中配置团队密钥 |
| 707 | `无法访问团队凭据。` | 客户端同步与扩展 Rust | `team/workspace.rs:484` | POST `/v1/accounts/secrets` 网络失败 | 检查网络后重试 |
| 708 | `团队授权已失效。` | 客户端同步与扩展 Rust | `team/workspace.rs:486` | POST `/v1/accounts/secrets` 返回任意非 2xx 状态码 | 刷新确认权限/网络状态 |
| 709 | `获取团队凭据失败` | 客户端同步与扩展 Rust | `team/workspace.rs:489` | 读取 `/v1/accounts/secrets` 响应字节失败 | 重试 |
| 710 | `团队响应无效` | 客户端同步与扩展 Rust | `team/workspace.rs:490` | `/v1/accounts/secrets` JSON 反序列化失败 | 检查服务端版本后重试 |
| 711 | `该账号不可用。` | 客户端同步与扩展 Rust | `team/workspace.rs:494` | 返回列表中不含请求的 `remote_id` | 刷新团队列表 |
| 712 | `团队凭据已更新，请刷新后重新确认。` | 客户端同步与扩展 Rust | `team/workspace.rs:496` | 远端 `row.revision` 与确认时的 `revision` 不一致 | 刷新列表后重新确认 |
| 713 | `设备授权已失效。` | 客户端同步与扩展 Rust | `team/workspace.rs:54, 247, 274, 334`；`src-tauri/src/team/workspace.rs` | `/v1/workspace`、`/v1/accounts`、`/v1/observations` 返回 401；按需拉取团队凭据返回 HTTP 401 | 重新登录/重新加入团队；在团队设置中重新验证或更新访问令牌 |
| 714 | `当前成员没有该操作权限。` | 客户端同步与扩展 Rust | `team/workspace.rs:55, 214, 248, 275, 335` | 角色非 owner/admin 或服务端返回 403 | 联系管理员或所有者操作 |
| 715 | `记录已变更或仍需移交所有者权限，请刷新确认。` | 客户端同步与扩展 Rust | `team/workspace.rs:56` | `/v1/workspace` 返回 409 | 刷新团队列表确认记录或先移交所有者 |
| 716 | `团队服务未接受操作，请核对客户端与服务端版本。` | 客户端同步与扩展 Rust | `team/workspace.rs:57` | `/v1/workspace` 返回其他非 2xx（如 400/5xx） | 核对客户端与服务端版本或稍后重试 |
| 717 | `请选择账号` | 客户端同步与扩展 Rust | `team/workspace.rs:93` | `approve` 发布请求 `ids` 非 UUID 数组 | 选择要发布的账号 |
| 718 | `未找到 GitHub CLI。请安装 gh 并运行 gh auth login --hostname github.com，然后重新检查更新。` (`MISSING_CLI`) | 客户端同步与扩展 Rust | `updater.rs:15, 126, 269` | 未找到 `gh.exe`（*注：公开版免 `gh` 检测与 Draft PR #58 重叠*） | 安装 GitHub CLI 并登录，或手动在 GitHub Releases 升级 |
| 719 | `请运行 gh auth login --hostname github.com 登录有仓库访问权限的 GitHub 账号。` (`LOGIN_REQUIRED`) | 客户端同步与扩展 Rust | `updater.rs:17, 175` | `gh` 退出码 4 或 stderr 含 `gh auth login` / `http 401` | 运行 `gh auth login --hostname github.com` |
| 720 | `GitHub 请求次数已达上限，请稍后重试。` | 客户端同步与扩展 Rust | `updater.rs:177` | `gh` stderr 含 `http 429` 或 `rate limit` | 稍后重试 |
| 721 | `无法访问私有发布。请确认已接受仓库邀请，使用 gh auth status 检查当前账号，并确认仓库已有正式版。` (`ACCESS_ERROR`) | 客户端同步与扩展 Rust | `updater.rs:18, 179` | `gh` stderr 含 `http 403` / `http 404` | 核对仓库权限与正式版发布状态 |
| 722 | `连接 GitHub 超时或中断，请检查网络和系统代理后重试。` (`NETWORK_ERROR`) | 客户端同步与扩展 Rust | `updater.rs:19, 194, 300` | `gh` 超时或 stderr 含超时/EOF/连接重置/502-504/DNS 错误 | 检查网络与系统代理后重试 |
| 723 | `GitHub CLI 请求失败。请运行 gh auth status 检查登录状态，或稍后重试。` (`CLI_ERROR`) | 客户端同步与扩展 Rust | `updater.rs:20, 196, 223, 230, 231, 233` | `gh` 其他失败、管道读取失败或 stderr 超过 16KB | 检查 `gh auth status` 与代理后重试 |
| 724 | `下载内容超过预期大小。` (`TOO_LARGE`) | 客户端同步与扩展 Rust | `updater.rs:21, 230` | `gh` stdout 超过设定字节上限 | 从发布页手动下载核验 |
| 725 | `无法启动 GitHub CLI，请检查 gh 安装。` | 客户端同步与扩展 Rust | `updater.rs:213` | `Command::spawn` 启动 `gh.exe` 失败 | 重新安装 `gh` 并核对环境 |
| 726 | `发布包内容不符合 Windows x64 更新格式。` (`INVALID_PACKAGE`) | 客户端同步与扩展 Rust | `updater.rs:27, 434, 436, 439, 442, 446, 449` | ZIP 损坏、条目数 ≠ 2、缺 exe/dll、超 160MB 或非 PE x64 二进制 | 从 GitHub 发布页手动下载升级 |
| 727 | `无法识别 GitHub 发布信息。` | 客户端同步与扩展 Rust | `updater.rs:319, 334` | GitHub Releases JSON 反序列化失败 | 稍后重试 |
| 728 | `更新包 SHA-256 校验失败，现有程序未替换。` | 客户端同步与扩展 Rust | `updater.rs:352` | 下载字节长度或 SHA-256 与 Release asset 摘要不符 | 重新下载或从发布页手动升级 |
| 729 | `无法打开 GitHub 发布页。` | 客户端同步与扩展 Rust | `updater.rs:386` | 默认浏览器打开 GitHub Releases 链接失败 | 手动复制链接在浏览器打开 |
| 730 | `更新已经在进行中。` | 客户端同步与扩展 Rust | `updater.rs:397` | `Updater` 互斥锁已被占用 | 等待当前更新完成 |
| 731 | `无法定位当前程序。` | 客户端同步与扩展 Rust | `updater.rs:398` | `std::env::current_exe()` 失败 | 手动升级 |
| 732 | `无法定位安装目录。` | 客户端同步与扩展 Rust | `updater.rs:399` | 可执行文件无父目录 | 手动升级 |
| 733 | `当前目录缺少程序文件，请从 GitHub 发布页手动升级。` | 客户端同步与扩展 Rust | `updater.rs:401` | 当前程序文件或同目录 `WebView2Loader.dll` 不存在 | 使用完整便携包手动覆盖升级 |
| 734 | `安装目录不可写，请从 GitHub 发布页手动升级。` | 客户端同步与扩展 Rust | `updater.rs:406` | 在安装目录创建临时更新目录失败 | 将程序移至可写目录或手动升级 |
| 735 | `版本信息已变化，请重新检查更新。` | 客户端同步与扩展 Rust | `updater.rs:410` | 安装前复检无可用更新版本 | 重新点击检查更新 |
| 736 | `最新版本已变化，请重新检查更新。` | 客户端同步与扩展 Rust | `updater.rs:413` | 安装前复检出的最新版本与用户确认的版本不一致 | 重新检查更新确认新版本后再安装 |
| 737 | `此版本没有可校验的更新包，请从发布页手动升级。` | 客户端同步与扩展 Rust | `updater.rs:416` | Release 缺少同名 Windows x64 zip 或缺少合法 `sha256:` 摘要 | 前往 GitHub 发布页手动下载 |
| 738 | `更新包准备被中断。` | 客户端同步与扩展 Rust | `updater.rs:421` | `spawn_blocking` 解压校验任务异常终止 | 重试更新 |
| 739 | `Codex 操作尚未完成，请稍后更新。` | 客户端同步与扩展 Rust | `updater.rs:426` | `codex_jobs.try_write()` 冲突（有进行中的 Codex/指纹任务） | 等待 Codex/指纹操作完成后重试更新 |
| 740 | `无法准备更新文件。` | 客户端同步与扩展 Rust | `updater.rs:445, 447` | 创建或刷新解压目标文件失败 | 检查磁盘空间与杀软拦截后重试 |
| 741 | `系统缺少 Windows PowerShell。` | 客户端同步与扩展 Rust | `updater.rs:475` | 缺少 `SystemRoot` 环境变量 | 手动升级 |
| 742 | `无法保留自定义账号库路径，请手动升级。` | 客户端同步与扩展 Rust | `updater.rs:482` | 启动参数 `--data-dir` 后续路径缺失或非有效 UTF-8 | 手动升级后按原参数启动 |
| 743 | `无法保存更新计划。` | 客户端同步与扩展 Rust | `updater.rs:488` | 写入 `job.json` 失败 | 检查临时目录写权限后重试 |
| 744 | `无法启动 Windows 更新程序，请手动升级。` | 客户端同步与扩展 Rust | `updater.rs:506` | 启动 `powershell.exe` 执行 `apply-update.ps1` 失败 | 检查安全软件拦截或手动替换文件 |
| 745 | `客户端内更新适用于 Windows x64。` | 客户端同步与扩展 Rust | `updater.rs:512` | 非 Windows 平台调用 `launch_helper` | 手动下载对应平台版本 |
| 746 | `备份路径不是有效 UTF-8` | 服务端 Rust | `backup.rs:11` | `db-backup --out` 路径包含非法 UTF-8 字节 | 指定有效 UTF-8 路径 |
| 747 | `备份未通过 SQLite 完整性或版本校验。` | 服务端 Rust | `backup.rs:31` | `VACUUM INTO` 产物 `PRAGMA integrity_check != "ok"` 或 `user_version` 不符 | 检查磁盘空间与源库完整性后重新备份 |
| 748 | `无法定位备份目录` | 服务端 Rust | `backup.rs:85`（Unix） | 迁移快照目录无父目录 | 确保数据库文件路径位于正常目录下 |
| 749 | `未找到现有服务端数据库，已停止。` | 服务端 Rust | `cli.rs:106` | 执行 `db-backup`/`diagnostics`/`audit` 时目标 SQLite 文件不存在 | 核对 `--config` 指向的 `database` 路径 |
| 750 | `团队名称不能为空。` | 服务端 Rust | `cli.rs:173` | `admin team-create --name` 去空白后为空 | 提供非空团队名 |
| 751 | `团队不存在。` | 服务端 Rust | `cli.rs:181`、`routes.rs:115` | 指定 `team_id` 在 `teams` 表中不存在（CLI 错误 / HTTP 404） | 核对团队 UUID 或重新初始化团队 |
| 752 | `成员名称不能为空。` | 服务端 Rust | `cli.rs:185` | `admin token-create --name` 去空白后为空 | 提供非空成员名 |
| 753 | `未找到该成员。` | 服务端 Rust | `cli.rs:201` | `admin token-revoke --user` 对应 `users.id` 不存在 | 核对 `user_id` |
| 754 | `成员不存在或已停用。` | 服务端 Rust | `cli.rs:222, 257` | `admin device-create` / `member-role` 目标用户不存在或已 `disabled=1` | 核对 `user_id` 及启用状态 |
| 755 | `设备不存在或已撤销。` | 服务端 Rust | `cli.rs:246` | `admin device-revoke --device` 未命中有效未吊销设备 | 核对 `device_id` 或确认已吊销 |
| 756 | `未找到该共享账号。` | 服务端 Rust | `cli.rs:317` | `admin account-delete` 未找到对应未删除共享账号 | 核对 `team` 与 `remote-id` |
| 757 | `bind 不能为空` | 服务端 Rust | `config.rs:27` | `server.toml` 中 `bind` 为空或纯空白 | 配置合法监听地址如 `127.0.0.1:8787` |
| 758 | `token_pepper 必须是十六进制字符串` | 服务端 Rust | `config.rs:34` | `server.toml` 中 `token_pepper` 非合法十六进制 | 配置至少 32 个十六进制字符的随机密钥 |
| 759 | `token_pepper 至少需要 16 字节` | 服务端 Rust | `config.rs:36` | `token_pepper` 解码后少于 16 字节 | 使用 ≥16 字节（≥32 hex 字符）强随机值 |
| 760 | `成员不存在或已被禁用。` | 服务端 Rust | `db.rs:286` | `PATCH /v1/me` 更新显示名时用户已被禁用或不存在（HTTP 404） | 重新确认成员账号状态 |
| 761 | `团队账号不存在。` | 服务端 Rust | `db.rs:403` | `PUT /v1/me/usage` 指定账号已删除、不存在或无 level≥2 权限（HTTP 404） | 刷新团队目录或清空登录标记 |
| 762 | `remoteId 已存在或已删除。` | 服务端 Rust | `db.rs:577` | `POST /v1/accounts` 提交的 `remoteId` 已有存活记录或删除墓碑（HTTP 409） | 刷新目录；删除墓碑禁止自动复活，等待清理期或换新 ID |
| 763 | `账号不存在。` | 服务端 Rust | `db.rs:665, 804, 845` | `PATCH`/`DELETE /v1/accounts/{id}` 目标账号不存在或已删除（HTTP 404） | 刷新团队账号列表 |
| 764 | `账号凭据已被其他成员更新，请先刷新。` | 服务端 Rust | `db.rs:689` | `PATCH /v1/accounts/{id}` 更新加密凭据时 `baseRevision` 与当前 `revision` 不一致（HTTP 409） | 拉取最新版本后重新比较再提交 |
| 765 | `缺少 keyVersion。` | 服务端 Rust | `db.rs:693` | `db::update_account` 收到 `secret` 但缺 `keyVersion`（HTTP 400） | 提交 `secret` 时附带 `keyVersion` |
| 766 | `密钥版本已更新，请先刷新团队设置。` | 服务端 Rust | `db.rs:695` | `PATCH /v1/accounts/{id}` 的 `keyVersion` 低于数据库现有版本（HTTP 409） | 升级本地团队密钥版本后重新加密上传 |
| 767 | `keyVersion 变更必须同时提供新的加密凭据。` | 服务端 Rust | `db.rs:710`、`routes.rs:333` | `PATCH /v1/accounts/{id}` 只改 `keyVersion` 未附带 `secret`（HTTP 400） | 轮换密钥时同时提交重新加密后的 `secret` |
| 768 | `修改已有 identityKey 必须同时提供新的加密凭据和 baseRevision。` | 服务端 Rust | `db.rs:728` | `PATCH /v1/accounts/{id}` 修改非空 `identityKey` 但未提供 `secret`（HTTP 400） | 随新加密凭据与 `baseRevision` 一同提交 |
| 769 | `账号已被其他成员更新，请先刷新。` | 服务端 Rust | `db.rs:752` | `PATCH /v1/accounts/{id}` CAS 更新 `WHERE revision=?` 影响 0 行（HTTP 409） | 刷新后重试 |
| 770 | `加密包损坏或过大。` | 服务端 Rust | `device_books.rs:181` | `wrapped`/密文/`payload`/`delta`/布局/公告/绩效/分发副本超长或 base64url 解码 `<29` 字节（HTTP 400） | 检查加密实现或减小数据体积 |
| 771 | `重复申请上传。` | 服务端 Rust | `device_books.rs:224` | `PrepareSync` 请求意外携带了 `x-account-desk-turn`（或过大体已入队）（HTTP 400） | `PrepareSync` 不应带写令牌头 |
| 772 | `该开通码已使用。` | 服务端 Rust | `device_books.rs:317` | `Create` 的 `enrollment` 哈希已建库且非原设备重试（HTTP 409） | 使用新的开通码或改用配对码加入 |
| 773 | `设备名称已存在。` | 服务端 Rust | `device_books.rs:347, 606` | `Create`/`Join`/`Rename` 与同账号簿内另一设备重名（HTTP 409） | 更换设备名称修复 `Rename` 被已过期设备幽灵名误拦截 |
| 774 | `设备合同已到期。` | 服务端 Rust | `device_books.rs:371` | 请求设备 `deadline <= now`（HTTP 410 `expired`） | 客户端自动清理配对并保留本地账号，需由 K8 重新配对 |
| 775 | `团队库访问已冻结。` | 服务端 Rust | `device_books.rs:378` | 设备 `suspended == true` 且非 `Leave` 操作（HTTP 423 `suspended`） | 客户端暂存团队账号，待 K7/K8 解冻后恢复 |
| 776 | `请升级客户端并确认 K6 或 K2 权限和合同。` | 服务端 Rust | `device_books.rs:392` | `external=true` 但无合同期限，或带分发能力头却只传 `end` 未显式传 `external`（HTTP 400） | 升级客户端并明确选择 K6/K2 档位与合同期限 |
| 777 | `请升级客户端以接收分发账号。` | 服务端 Rust | `device_books.rs:422` | K2（`external=true`）设备执行 `Sync`/`Join` 时未带 `x-account-desk-distribution: 1` 头（HTTP 423 `suspended`） | 升级客户端版本，防止旧版误以为拿到整本数据 |
| 778 | `请先协商增量同步。` | 服务端 Rust | `device_books.rs:454` | 调用 `PrepareSync` 但未带 `x-account-desk-delta: 1` 头（HTTP 400） | 携带增量协商头或使用旧版直传 |
| 779 | `合同到期时间无效。` | 服务端 Rust | `device_books.rs:58` | `Pair`/`Access` 的 `end` `<= now` 或 `> 253402300799`（HTTP 400） | 选择晚于当前时间的有效到期日期 |
| 780 | `增量参数无效。` | 服务端 Rust | `device_books.rs:725` | `samples=true` 却无 `delta`，或同时传 `delta` 与 `payload`/无增量头/无 `registry`/带 `legacyManagers`（HTTP 400） | 修正 `Sync` 请求字段组合 |
| 781 | `观测更新不能更改账号索引。` | 服务端 Rust | `device_books.rs:739` | `samples=true` 混合模式观测增量附带了 `registry` 或 `resolve`（HTTP 400） | 索引/认领变更必须走完整快照或非采样增量 |
| 782 | `请升级客户端。` | 服务端 Rust | `device_books.rs:788` | 写入 `payload` 时未提供 `registry`（HTTP 400） | 升级到协议 v2 客户端 |
| 783 | `账号编号重复或索引无效。` | 服务端 Rust | `device_books.rs:796` | `registry` 含非法 UUID、非法 64 位 hex 编号/邮箱 tag 或编号重复（HTTP 409） | 检查并修复重复团队编号后重新同步 |
| 784 | `已有同名账号，请先认领。` | 服务端 Rust | `device_books.rs:832` | 新增/改绑记录与团队已有邮箱组 tag 重复（HTTP 409） | 在同步管理发起认领合并流程 |
| 785 | `认领数据已变化。` | 服务端 Rust | `device_books.rs:878`；`server/crates/server/src/device_books.rs` | `resolve` 的 `keep`/`group`/重复集合与服务端当前 `registry` 不一致（HTTP 409）；审批/认领操作并发遇到记录版本或状态已改变（HTTP 409） | 刷新同步管理后重新确认认领；刷新认领列表核对最新状态，不再误返 403 权限不足 |
| 786 | `另一台设备刚完成同步，请重试。` | 服务端 Rust | `device_books/deltas.rs:8`（被 `device_books.rs:464,475,507,519,731,736`、`distribution.rs:64`、`turns.rs:59,61,97` 调用）、`device_books.rs:965, 1006` | 版本号/增量计数/分发 expected/写令牌 CAS 冲突，或非增量旧客户端在存在未合并 delta 时拉取（HTTP 409 `conflict`） | 客户端按 `REVISION_CONFLICT` 自动退避重拉、#4 修复误触发 |
| 787 | `分发账号超出容量。` | 服务端 Rust | `device_books/distribution.rs:107` | 某账号簿 `book_copies` 总密文超 4608 KiB（HTTP 400） | 减少分发账号或精简备注建议改为 HTTP 413 匹配客户端处理 |
| 788 | `分发账号不在团队索引中。` | 服务端 Rust | `device_books/distribution.rs:92` | `Distribute`/`RefreshCopies` 中副本 tag 非法或账号不在 `registry` 中（HTTP 400） | 同步最新索引后重新分发；建议账号已被移除时返回 409 而非 400 |
| 789 | `监控范围无效。` | 服务端 Rust | `device_books/monitors.rs:118` | `monitor.candidates` 超 4096 项、含非 64 位 hex tag、或 `active` 不在 `candidates` 内（HTTP 400） | 监控租约仅为调度提示，不应让 `active`/超长列表回滚整笔同步 |
| 790 | `同步上传超时。` | 服务端 Rust | `device_books/turns.rs:108` | `admit` 持有写令牌期间整个请求处理超过 190 秒（HTTP 504 `timeout`） | 客户端按 `GATEWAY_FAILED` 自动重试并核对版本 |
| 791 | `缺少或无效的访问令牌。` | 服务端 Rust | `error.rs:28`（触发点：`auth.rs:96,101`、`device_books.rs:211,333`、`grades.rs:44,249`） | 缺少 `Bearer` 头、格式无效，或设备/用户令牌已被吊销/停用（HTTP 401 `unauthorized`） | 客户端按已撤权/未授权处理，重新配对或更新访问令牌 |
| 792 | `没有权限执行此操作。` | 服务端 Rust | `error.rs:33`（触发点：`auth.rs:50,114,120`、`db.rs:386,552,667,859,994`、`device_books.rs:305,325,411,446,567,582,593,618,633,662,664,683,685,749,799,814,843,860,894,912,938,971`、`device_books/distribution.rs:56,67`、`grades.rs:136,205,252,274,303,379,387,409,415,421`、`invites.rs:41,68,93,107,121`、`routes.rs:369`、`workspace.rs:183,205,219,277,281,292,339,345,371,537,540,544`） | 角色/职级/ACL 不足、设备无主控权、开通码/配对码错误，或大量“目标已不存在/状态已变化”的分支复用了 `forbidden()`（HTTP 403 `forbidden`） | 真正越权保持拒绝、#7、#11、#13，将非越权的幂等重试与并发过期状态改为幂等成功或 409 |
| 793 | `请求过于频繁，请稍后再试。` | 服务端 Rust | `error.rs:52`（触发点：`auth.rs:103`、`device_books.rs:298,457,488`、`device_books/turns.rs:31`、`invites.rs:157`） | 单设备/全局桶超 120 次/60 秒限流，或 `turns::acquire` 排队超 150 秒（HTTP 429 `rate_limited`） | 稍后重试与 #15，需调整限流阈值/隔离全局桶并将排队超时改为 503 |
| 794 | `服务器内部错误。` | 服务端 Rust | `error.rs:61`（触发点：`error.rs:85`、`auth.rs:100`、`db.rs:637,912`、`device_books.rs:485,486,494,954,1045`、`device_books/monitors.rs:124,126`、`device_books/turns.rs:22,42,57`） | 未归类的 SQLx 错误（含 SQLite `BUSY/LOCKED`）、JSON 编解码失败或锁中毒（HTTP 500 `internal`） | 查看服务端 `tracing::error!`将 SQLite 瞬态锁忙映射为 503 以便客户端自动重试 |
| 795 | `记录已存在。` | 服务端 Rust | `error.rs:82` | SQLite 唯一约束冲突（如重复 `identity_key`、重复 `account_claims` PK 等）（HTTP 409 `conflict`） | 刷新后确认记录状态修复 `workspace.rs` 重复认领触发此报错 |
| 796 | `请使用掩码标签` | 服务端 Rust | `grades.rs:145` | 职级目录 `publish` 提交的 `label` 不含 `***`（HTTP 400） | 使用掩码邮箱（如 `a***@example.com`） |
| 797 | `此来源已共享，请先取消原共享。` | 服务端 Rust | `grades.rs:155` | `grade_sources` 已存在相同 `(provider, source_id)`（HTTP 409） | 同指纹重试应幂等返回 204；不同指纹则先撤回原共享 |
| 798 | `此条记录已经发布。` | 服务端 Rust | `grades.rs:186` | `INSERT OR IGNORE INTO grade_sources` 冲突（HTTP 409） | 刷新目录确认发布状态 |
| 799 | `专员及以上已拥有目录访问权。` | 服务端 Rust | `grades.rs:217` | 对 K6+ 成员执行 `issue` 发放（HTTP 400） | 仅向 K0–K4 成员发放资源 |
| 800 | `成员持有数量已达上限。` | 服务端 Rust | `grades.rs:223` | 目标成员当前持有数已达职级上限（K2=1/K3=3/K4=5）（HTTP 409） | 提高职级或停用旧席位后再发 |
| 801 | `已发放、停用或待认领的记录不能发放。` | 服务端 Rust | `grades.rs:227` | `issue` 目标记录已有 `holder`、`unavailable=1` 或 `pending=1`（HTTP 409） | 刷新目录，先完成认领或选择空闲可用记录 |
| 802 | `缺少参数` | 服务端 Rust | `grades.rs:247` | `grades` 操作缺少必需的 `value` 整数字段（HTTP 400） | 补齐对应操作所需参数 |
| 803 | `请选择更高职级` | 服务端 Rust | `grades.rs:284` | `requestGrade` 申请职级非法或不高于当前职级（非 0）（HTTP 400） | 选择高于当前职级的有效职级或传 0 取消申请 |
| 804 | `职级无效` | 服务端 Rust | `grades.rs:309` | `grade` 设置值不在 `0/2/3/4/6/7`（HTTP 400） | 选择有效职级 |
| 805 | `合同日期无效` | 服务端 Rust | `grades.rs:317` | `contract` 时间戳不在 `0..=253402300799`（HTTP 400） | 输入合法 Unix 秒时间戳或 0（清除期限） |
| 806 | `绩效金额无效` | 服务端 Rust | `grades.rs:367` | `check.micros` 不在 `0..=1_000_000_000_000_000`（HTTP 400） | 检查本地用量汇总逻辑 |
| 807 | `缺少核验额度` | 服务端 Rust | `grades.rs:376` | `check` 传了 `resource` 但缺少 `quota`（HTTP 400） | 附带有效额度数据，或只报 `micros` 时不传 `resource` |
| 808 | `目录已更新，请刷新后重试。` | 服务端 Rust | `grades.rs:390` | `grade_resources` 的 `version` CAS 不匹配或记录已归档（HTTP 409） | 刷新团队目录后重试 |
| 809 | `编号无效` | 服务端 Rust | `grades.rs:395` | `number` 不在 `1..=999999`（HTTP 400） | 输入 1–999999 的正整数 |
| 810 | `该团队编号已占用。` | 服务端 Rust | `grades.rs:396` | `grade_resources` 内同团队已存在该 `number`（含已归档行）（HTTP 409） | 更换未占用编号 |
| 811 | `原持有人的席位已满，暂不能恢复。` | 服务端 Rust | `grades.rs:401` | 将已停用资源恢复可用时，原持有人当前有效持有数已达上限（HTTP 409） | 提升原持有人职级或先停用其另一席位 |
| 812 | `已申请或无需认领。` | 服务端 Rust | `grades.rs:406` | `grade_claims` 重复申请或资源 `pending=0`（HTTP 409） | 刷新确认认领状态 |
| 813 | `邀请不存在或已撤销。` | 服务端 Rust | `invites.rs:135` | `DELETE /v1/invites/{id}` 未命中未撤销邀请（HTTP 404） | 刷新邀请列表同团队重复撤销应幂等返回 204 |
| 814 | `邀请无效、已过期或次数已用完。` | 服务端 Rust | `invites.rs:152`（由 `160,166,177,190,194` 调用） | `POST /v1/join` 参数格式不符、邀请不存在/过期/撤销/创建人失效/次数用尽或重试超过 600s（HTTP 404） | 核对邀请码或向管理员索取新邀请修复重试窗口被过期截断 |
| 815 | `邀请权限、有效期或次数不合法。` | 服务端 Rust | `invites.rs:74` | `POST /v1/invites` 角色非 `viewer/operator/member`、小时不在 `1..=168` 或次数不在 `1..=10`（HTTP 400） | 调整邀请参数至合法范围 |
| 816 | `有效邀请已达上限。` | 服务端 Rust | `invites.rs:82` | 团队未过期且未用完的有效邀请 ≥50 条（HTTP 409） | 先撤销不需要的旧邀请 |
| 817 | `remoteId 必须是 UUID` | 服务端 Rust | `protocol/src/lib.rs:202`（由 `routes.rs:181,213,266,302,349`、`grades.rs:141`、`protocol/src/lib.rs:313` 调用） | 账号 ID / 来源 ID 不是合法 UUID 字符串（HTTP 400） | 客户端确保发送标准 UUID；服务端可在校验时顺带 trim 并规范化为小写连字符 UUID |
| 818 | `identityKey 必须是 16-128 位十六进制字符串` | 服务端 Rust | `protocol/src/lib.rs:207`（由 `routes.rs:268,318`、`grades.rs:140` 调用） | 身份哈希/指纹长度不在 16–128 或含非十六进制字符（HTTP 400） | 检查团队密钥派生或指纹生成逻辑，保证输出合法十六进制摘要 |
| 819 | `keyVersion 超出范围` | 服务端 Rust | `protocol/src/lib.rs:214`（由 `routes.rs:271,321` 调用） | `keyVersion` 不在 `1..=1_000_000`（HTTP 400） | 在团队设置中配置有效密钥版本号（≥1） |
| 820 | `显示名需为 1-40 个字符且不能包含控制字符` | 服务端 Rust | `protocol/src/lib.rs:222`（由 `routes.rs:153`、`invites.rs:159`、`cli.rs:205` 调用） | 成员显示名或 CLI 创建设备标签为空、超过 40 字符或含控制字符（HTTP 400 / CLI 退出） | 修改为 1–40 个非控制字符 |
| 821 | `label 必须为 1-80 个可打印字符` | 服务端 Rust | `protocol/src/lib.rs:233`（由 `routes.rs:283,312`、`db.rs:673`、`grades.rs:142` 调用） | 账号展示标签为空、超过 80 字符或含控制字符（HTTP 400） | 修正账号标签/掩码邮箱格式 |
| 822 | `plan 必须为 1-60 个可打印字符` | 服务端 Rust | `protocol/src/lib.rs:241`（由 `routes.rs:284,315`、`db.rs:680`、`grades.rs:143`、`protocol/src/lib.rs:317` 调用） | 套餐名称为空、超过 60 字符或含控制字符（HTTP 400） | 修正套餐字段为 1–60 个可打印字符 |
| 823 | `availability 无效` | 服务端 Rust | `protocol/src/lib.rs:250`（由 `protocol/src/lib.rs:318` 调用） | 观测 `availability` 不在 `unchecked/available/unavailable`（HTTP 400） | 对齐协议枚举值后重试 |
| 824 | `state 无效` | 服务端 Rust | `protocol/src/lib.rs:261`（由 `protocol/src/lib.rs:319` 调用） | 观测 `state` 不在 `connected/reauth/unreachable/identityMismatch`（HTTP 400） | 对齐协议枚举值后重试 |
| 825 | `额度窗口过多` | 服务端 Rust | `protocol/src/lib.rs:267`（由 `protocol/src/lib.rs:326`、`grades.rs:377` 调用） | `quota.windows.len() > 8`（HTTP 400） | 客户端限制或截断上报的额度窗口数量至 ≤8 |
| 826 | `usedPercent 必须在 0-100 之间` | 服务端 Rust | `protocol/src/lib.rs:271` | 额度窗口 `usedPercent` 为 NaN/Inf 或超出 `[0.0, 100.0]`（HTTP 400） | 拒绝 NaN/Inf对正常超额微溢出（如 `100.5`）建议在入库前钳位到 `[0.0, 100.0]` |
| 827 | `durationMinutes 必须大于 0` | 服务端 Rust | `protocol/src/lib.rs:274` | 额度窗口 `durationMinutes == Some(0)`（HTTP 400） | 入库前可将 `Some(0)` 归一化为 `None` |
| 828 | `resetsAt 超出范围` | 服务端 Rust | `protocol/src/lib.rs:278` | 额度窗口 `resetsAt` 不在 `1..=253402300799`（HTTP 400） | 校验时间戳单位（秒而非毫秒）`Some(0)` 可归一化为 `None` |
| 829 | `resetCards 超出范围` | 服务端 Rust | `protocol/src/lib.rs:286` | `quota.resetCards > 10_000`（HTTP 400） | 检查额度卡计数解析是否异常 |
| 830 | `nextCardExpiry 超出范围` | 服务端 Rust | `protocol/src/lib.rs:290` | `quota.nextCardExpiry` 不在 `1..=253402300799`（HTTP 400） | 校验时间戳（秒）；`Some(0)` 可归一化为 `None` |
| 831 | `cardExpiries 过多` | 服务端 Rust | `protocol/src/lib.rs:294` | `quota.cardExpiries.len() > 100`（HTTP 400） | 上报前限制/去重至 ≤100 项 |
| 832 | `cardExpiries 超出范围` | 服务端 Rust | `protocol/src/lib.rs:301` | `quota.cardExpiries` 含 `<=0` 或 `>253402300799` 的时间戳（HTTP 400） | 过滤无效零值或检查时间戳单位 |
| 833 | `quota.status 无效` | 服务端 Rust | `protocol/src/lib.rs:307` | `quota.status` 不在 `available/limitReached/workspaceLimited/unknown`（HTTP 400） | 升级客户端或回退为 `unknown` |
| 834 | `observedAt 超出允许范围` | 服务端 Rust | `protocol/src/lib.rs:315` | 观测时间 `<=0` 或领先服务端时钟超过 300 秒（HTTP 400） | 校准系统时钟建议对轻度快漂在入库侧钳位至 `now` |
| 835 | `onlineVerifiedAt 超出范围` | 服务端 Rust | `protocol/src/lib.rs:322` | `onlineVerifiedAt` 不在 `1..=253402300799`（HTTP 400） | 校验时间戳单位（秒） |
| 836 | `请升级客户端后按需访问团队凭据。` | 服务端 Rust | `routes.rs:196` | 旧版 `AccountDesk/*` 客户端未带 `x-account-desk-workspace` 头拉取加密凭据（HTTP 400） | 升级桌面客户端 |
| 837 | `请指定 1 至 100 个账号。` | 服务端 Rust | `routes.rs:210` | `POST /v1/accounts/secrets` 请求 ID 列表为空或超过 100 个（HTTP 400） | 分批请求（每批 1–100 个） |
| 838 | `加密凭据缺少 keyVersion。` | 服务端 Rust | `routes.rs:275, 326` | 创建/更新账号带 `secret` 但缺少 `keyVersion`（HTTP 400） | 同时提供 `keyVersion` |
| 839 | `keyVersion 只能随加密凭据一起提交。` | 服务端 Rust | `routes.rs:277` | 创建账号未带 `secret` 却带了 `keyVersion`（HTTP 400） | 去掉 `keyVersion` 或一并提交 `secret` |
| 840 | `至少提供一个要更新的字段。` | 服务端 Rust | `routes.rs:309` | `PATCH /v1/accounts/{id}` 所有可更新字段均为空（HTTP 400） | 至少提交一个变更字段 |
| 841 | `更新加密凭据需要 baseRevision。` | 服务端 Rust | `routes.rs:329` | `PATCH /v1/accounts/{id}` 带 `secret` 但缺少 `baseRevision`（HTTP 400） | 附带基线 `baseRevision` |
| 842 | `observations 不能为空。` | 服务端 Rust | `routes.rs:372` | `POST /v1/observations` 批次为空数组（HTTP 400） | 【本轮已自适应消除】服务端对空观测批次改为幂等返回 HTTP 200（`accepted: 0`），不再报错。 原处理：建议空批次幂等返回 `{"accepted":0}` |
| 843 | `单次观测数量过多。` | 服务端 Rust | `routes.rs:375` | `POST /v1/observations` 超过 `MAX_OBSERVATIONS`（500）（HTTP 400） | 客户端按批拆分上报 |
| 844 | `加密凭据 nonce 不是有效 base64。` | 服务端 Rust | `routes.rs:506` | `secret.nonce` 非合法标准 base64（HTTP 400） | 检查加密封包编码 |
| 845 | `加密凭据 nonce 必须为 12 字节。` | 服务端 Rust | `routes.rs:508` | `secret.nonce` 解码后非 12 字节（AES-GCM IV）（HTTP 400） | 使用标准 96-bit nonce |
| 846 | `加密凭据不是有效 base64。` | 服务端 Rust | `routes.rs:512` | `secret.ciphertext` 非合法标准 base64（HTTP 400） | 检查密文编码 |
| 847 | `加密凭据大小超出范围。` | 服务端 Rust | `routes.rs:514` | `secret.ciphertext` 解码为空或超过 32 KiB（HTTP 400） | 精简凭据备注/字段，控制在 32 KiB 内 |
| 848 | `device_setup_hash 必须是 64 位十六进制 SHA-256 摘要` | 服务端 Rust | `server/crates/server/src/config.rs` | 服务端配置文件中的 `device_setup_hash` 去空白/小写归一化后长度不为 64 或含非十六进制字符 | 检查服务端配置中的 64 位 SHA-256 摘要值（已兼容大小写和前后空白） |
| 849 | `设备列表已变化，请刷新后重试。` | 服务端 Rust | `server/crates/server/src/device_books.rs` | 对已被移除或状态变更的设备执行 `Access` 等管理操作（HTTP 409） | 前端刷新设备列表后核对目标设备状态再操作 |
| 850 | `请先恢复设备访问，再调整为永久权限。` | 服务端 Rust | `server/crates/server/src/device_books.rs` | 试图将已冻结的临时设备直接升级为永久设备（HTTP 409） | 先恢复该设备的访问权限，再修改为永久权限（延长临时合同期限无需解冻） |
| 851 | `其他设备正在同步，请稍后重试。` | 服务端 Rust | `server/crates/server/src/device_books/turns.rs` | 其他设备正持有同步写令牌且等待队列已超时（HTTP 503 `busy`） | 客户端自动按 `BUSY` 退避重试，无需手动操作 |
| 852 | `服务繁忙，请稍后重试。` | 服务端 Rust | `server/crates/server/src/error.rs` | SQLite 瞬态 `SQLITE_BUSY`/`SQLITE_LOCKED` 锁忙或写队列等待超时（HTTP 503） | 客户端自动按 `BUSY` 指数退避重试，不再误判为服务未开通或请求无效 |
| 853 | `登录标记无效` | 服务端 Rust | `workspace.rs:270` | `intent` 缺 `accountId`/`attempt` 或 `login` 缺 `accountId`（HTTP 400） | 补齐必填字段 |
| 854 | `最后一名所有者请先移交权限。` | 服务端 Rust | `workspace.rs:283` | 唯一 `owner` 尝试退出/降级/被移除（HTTP 409） | 先任命另一名 `owner` 再执行 |
| 855 | `缺少 version。` | 服务端 Rust | `workspace.rs:375` | `workspace` 账号控制操作未传 `version`（HTTP 400） | 附带目录当前 `control_version` |
| 856 | `归属或权限已变化，请刷新后重试。` | 服务端 Rust | `workspace.rs:378` | `accounts.control_version` CAS 不匹配或账号已删除（HTTP 409） | 刷新工作区后重试 |
| 857 | `团队标记最多 5 个字。` | 服务端 Rust | `workspace.rs:419` | `tag` 去空白后超 5 个字符或含控制字符（HTTP 400） | 缩短标记至 5 字以内且不含控制字符 |
| 858 | `无效的团队状态。` | 服务端 Rust | `workspace.rs:468` | `status` 值不在 `available/reauth/unavailable/unchecked`（HTTP 400） | 选择合法状态值 |
| 859 | `无效权限` | 服务端 Rust | `workspace.rs:532` | `access.value` 无法解析为整数（HTTP 400） | 传入 0–5 的整数权限等级 |
| 860 | `未知操作` | 服务端 Rust | `workspace.rs:547` | `POST /v1/workspace` 的 `kind` 未被服务端识别（HTTP 400） | 升级服务端（客户端 `status` 明确依赖匹配“未知操作”回退到 `/v1/observations`，不可随意改文案） |
| 861 | `团队已更新，请取消后重新确认。` | 前端核心 UI | `src/account-history.tsx:154` | 团队管理确认改号/移交期间 `space.version` 变更 | 【本轮已收窄替代】改为仅当目标账号自身编号/归属变化时提示「该账号的编号或归属已更新，请取消后重新确认。」 原处理：点「取消操作」后重新发起确认 |
| 862 | `历史记录读取失败，请重新打开编辑页。` | 前端核心 UI | `src/account-history.tsx:38` | `account_history` IPC 抛错 | 重新打开编辑页重试 |
| 863 | `本机换号记录读取失败。` | 前端核心 UI | `src/account-history.tsx:87` | `read_history(includeLogs:false)` IPC 抛错 | 重新打开编辑页或检查本机日志状态 |
| 864 | `每个账号最多 10 个标签，请先取消一个或将旧长标签移入备注。` | 前端核心 UI | `src/account-labels.tsx:138` | 账号已有短标签 + 旧长标签合计达到 10 个上限 | 移除一个已有标签或将旧版长标签移入备注 |
| 865 | `请填写一个不含逗号的标签。` | 前端核心 UI | `src/account-labels.tsx:142` | 新建标签为空或包含半角/全角逗号 `,`/`，` | 去掉逗号后重新输入 |
| 866 | `已有 100 个预设，请先移除不用的预设。` | 前端核心 UI | `src/account-labels.tsx:149` | 自定义预设标签数量已达 100 上限 | 删除闲置预设后再新增 |
| 867 | `标签不能超过 18 字节，长文字请写在账号备注里。` | 前端核心 UI | `src/account-labels.tsx:186` | 新标签 UTF-8 字节数 > 18 | 缩短标签长度（约 6 个汉字以内），长说明写进备注 |
| 868 | `该账号的编号或归属已更新，请取消后重新确认。` | 前端核心 UI | `src/account-labels.tsx` | 改号/移交确认弹窗打开期间，仅当目标账号自身的编号或归属发生变化时提示 | 取消弹窗核对最新编号或归属后再确认（其他无关账号同步不再打断） |
| 869 | `消费账本暂不可用` | 前端核心 UI | `src/account-receipt.tsx:109` | `account_usage_totals` 读取失败且无缓存合计 | 稍后重试或到「用量统计」检查日志配置 |
| 870 | `复制失败，请重试` | 前端核心 UI | `src/account-receipt.tsx:164` | `copyReceiptImage` 渲染 PNG 或写入剪贴板抛错 | 重试点击复制（悬停 `title` 可见详细异常） |
| 871 | `无法保存更新偏好，本次运行中生效。` | 前端核心 UI | `src/app-updates.tsx:134` | `localStorage.setItem(betaKey)` 抛错 | 检查本机 WebView 存储权限；本次运行仍有效 |
| 872 | `未能确认最新版本` | 前端核心 UI | `src/app-updates.tsx:138` | `check_update` 失败且 `info` 为空 | 检查网络或 `gh` 认证后重试 |
| 873 | `请确认已登录 GitHub CLI。登录命令为 gh auth login --hostname github.com` | 前端核心 UI | `src/app-updates.tsx:141` | `update.error` 非空且无 `update.info`（注意：对所有错误均显示重叠标注 `#58`） | 按实际错误排查网络或运行 `gh auth login` |
| 874 | `本次更新检查暂未成功，请检查网络或代理后重试。` | 前端核心 UI | `src/app-updates.tsx` | 检查更新遇到非 GitHub CLI 登录类的网络/代理错误 | 检查网络或代理后重新检查更新（仅在明确为 `gh`/登录错误时才提示执行 `gh auth login`） |
| 875 | `本地集群布局读取失败，已恢复默认布局。` | 前端核心 UI | `src/cluster/ClusterPage.tsx` | 读取可选的本地 3D 集群布局文件失败 | 已降级为默认布局并允许正常查看集群页面，提示条支持点击关闭 |
| 876 | `请先完成当前操作` | 前端核心 UI | `src/cluster/scene.js:1238` | `actions.blocked()` 为真时在集群中触发派发指令 | 等待当前弹窗/任务完成后操作 |
| 877 | `当前设备无权管理这些账号` | 前端核心 UI | `src/cluster/scene.js:1239` | 集群派发非 `detail` 命令时包含 `!allowed(a)` 的账号 | 仅操作本机有权管理的账号 |
| 878 | `请拖到下方对应操作区` | 前端核心 UI | `src/cluster/scene.js:1346` | 账号球拖到批量操作面板空白占位区域 | 拖入具体操作队列（指纹测试 / 账号授权） |
| 879 | `无权管理其他设备的账号` | 前端核心 UI | `src/cluster/scene.js:1347` | 拖拽无管理权限的他人设备账号 | 仅移动本机有权管理的账号 |
| 880 | `已共享的布局由所属设备调整` | 前端核心 UI | `src/cluster/scene.js:1348`, `src/cluster/scene.js:1354` | 试图调整其他设备共享的只读集群布局内球体位置 | 由共享布局的所属设备调整 |
| 881 | `请拖入集群` | 前端核心 UI | `src/cluster/scene.js:1352` | 将不在队列/手动分组中的账号球拖到画布空白处 | 拖入有效设备区、子集群或操作队列 |
| 882 | `账号已在队列中` | 前端核心 UI | `src/cluster/scene.js:1353` | 将账号拖入其当前已在的同一个批量操作队列 | 无需重复加入，点「启动」执行 |
| 883 | `当前集群正在执行` | 前端核心 UI | `src/cluster/scene.js:1356` | 试图往已有 `job` 运行中的操作队列继续拖入账号 | 等待该队列当前任务执行完毕 |
| 884 | `目标设备不可接管` | 前端核心 UI | `src/cluster/scene.js:1361` | 移交目标设备的 `target` 为 `false`（外部/暂停/到期/无空闲开关） | 选择有效且可接管的团队设备 |
| 885 | `请先拖到目标设备的空白处移交` | 前端核心 UI | `src/cluster/scene.js:1362` | 跨设备拖拽账号时直接拖进目标设备的子集群而非设备空白处 | 先拖到目标设备空白区完成移交 |
| 886 | `已有本机授权` | 前端核心 UI | `src/cluster/scene.js:1367` | 将已有本机授权的账号拖入「账号授权」队列 | 无需重复授权，可直接切换 |
| 887 | `目标设备的子集群只读，请移交到设备空白处` | 前端核心 UI | `src/cluster/scene.js:1375` | 拖拽到无写权限的跨设备子集群 | 改为拖到目标设备空白处移交 |
| 888 | `该设备的集群只读` | 前端核心 UI | `src/cluster/scene.js:1582` | 试图拖动无写权限设备的集群边界 | 仅拖动本机可写设备的集群 |
| 889 | `操作执行中` | 前端核心 UI | `src/cluster/scene.js:1661` | 试图拖拽正在运行任务 (`a.job`) 的账号球 | 等待该账号任务完成后再移动 |
| 890 | `当前权限仅可移动本机账号` | 前端核心 UI | `src/cluster/scene.js:1661` | 试图拖拽无管理权限的账号球 | 仅移动有权管理的账号 |
| 891 | `当前设备无权管理这个集群` | 前端核心 UI | `src/cluster/scene.js:2289` | 试图配置无写权限设备的集群 | 在所属设备或高权限设备配置 |
| 892 | `请输入集群名称` | 前端核心 UI | `src/cluster/scene.js:2359` | 新建/配置集群时名称去除空白后为空 | 输入 1–12 字的集群名称 |
| 893 | `这组上下级条件无法同时满足，请更换上级集群。` | 前端核心 UI | `src/cluster/scene.js:2369` | 子集群规则与上级规则互斥（`live`+`empty`/`ice`、`luna`+`astra`、`team`+`free`） | 更换不冲突的规则或上级集群 |
| 894 | `授权信息不匹配，请核对账号或重新授权。` | 前端核心 UI | `src/desktop-access.tsx:52` | 直接切换 (`direct='switch'`) 时 `desktop_authorization` 返回 `valid === false` | 核对目标账号邮箱/工作区或点击「重新授权」 |
| 895 | `未找到可复用的本机授权，请先授权 Codex。` | 前端核心 UI | `src/desktop-access.tsx:54` | 直接切换时本机无 `current`/`saved`/`instance` 授权 | 点击「授权 Codex」完成一次无痕授权 |
| 896 | `只读监控未能核验当前额度，保留上次数据并稍后重试。` | 前端核心 UI | `src/local-login.tsx:77` | 后台 `monitor_desktop` IPC 抛错 | 稍后自动重试或手动点顶栏检测 |
| 897 | `指纹测试未成功，结果已保存。` | 前端核心 UI | `src/main.tsx:1087` | 单账号指纹测试返回 `overloaded`/`timeout`/`failed` 状态并已落盘 | 在账号详情中查看失败原因，避开高峰或检查网络后重测 |
| 898 | `指纹测试失败，请在账号详情中查看原因。` | 前端核心 UI | `src/main.tsx:1089` | `run_fingerprint_test` IPC 抛错（工具准备失败/授权无效等） | 打开账号详情查看 `fingerprintError` 具体错误 |
| 899 | `账号已变化或设备没有管理权限，请重新核对。` | 前端核心 UI | `src/main.tsx:1331` | 账号集群派发写操作时目标账号已失去本机管理权限或已变动 | 检查团队权限与同步状态后重试 |
| 900 | `目标设备不可用或同步正在进行，请稍后再试。` | 前端核心 UI | `src/main.tsx:1339` | 集群拖拽移交账号时目标设备不可接管或 `deviceSync.busy` 为真 | 等待同步完成或选择有效且未暂停/未到期的团队设备 |
| 901 | `集群内没有可测试的账号，请先授权或解除冻结。` | 前端核心 UI | `src/main.tsx:1351` | 集群批量指纹队列启动时全部账号均被 `scanBlock` 拦截 | 为账号完成授权或解除冻结/停用后再加入队列 |
| 902 | `账号已有授权或暂时无法授权。` | 前端核心 UI | `src/main.tsx:1357` | 集群授权队列启动时没有处于未授权且无 `accessBlock` 的账号 | 仅对未授权的可用账号发起授权，或检查阻断原因 |
| 903 | `请在 Windows 桌面应用中打开账号簿。` | 前端核心 UI | `src/main.tsx:346` | 非 Tauri 桌面环境 (`!isTauri()`) 打开前端页面 | 改用 Windows 桌面客户端启动 |
| 904 | `对应账号已不存在。` | 前端核心 UI | `src/main.tsx:433` | 点击指纹结果 Toast 跳转时目标账号已被删除或归档 | 刷新/查看账号列表或归档页 |
| 905 | `上一项操作正在完成，请稍候片刻再试。` | 前端核心 UI | `src/main.tsx` | 全局串行操作互斥锁繁忙时用户触发另一项独占操作 | 给出可见轻提示替代静默丢弃，等待前一项操作完成后重试 |
| 906 | `操作期间记录已更新` | 前端核心 UI | `src/operation-status.ts:11` | 操作日志错误码 `changed` | 刷新后重新确认并操作 |
| 907 | `暂时未取得核验结果` | 前端核心 UI | `src/operation-status.ts:11` | 操作日志错误码 `check` | 稍后手动刷新核验 |
| 908 | `登录需要重新授权` | 前端核心 UI | `src/operation-status.ts:12` | 操作日志错误码 `denied` | 在账号详情重新授权 Codex |
| 909 | `数据校验未通过` | 前端核心 UI | `src/operation-status.ts:12` | 操作日志错误码 `validation` | 检查输入数据或同步完整性 |
| 910 | `操作未完成，请核对原提示` | 前端核心 UI | `src/operation-status.ts:12` | 操作日志兜底错误码 `review` | 查看界面完整错误提示排查 |
| 911 | `连接暂时不可用` | 前端核心 UI | `src/operation-status.ts:4` | 操作日志错误码 `network`（连接中断/超时/网关等） | 检查网络与代理后重试 |
| 912 | `回执未确认，先核对服务端版本` | 前端核心 UI | `src/operation-status.ts:4` | 操作日志错误码 `receipt`（上传确认未收到/传输中断） | 等待自动核对或在团队同步查看最新状态 |
| 913 | `请求限流` | 前端核心 UI | `src/operation-status.ts:5` | 操作日志错误码 `throttled` | 稍候等待自动重试 |
| 914 | `资料版本有变化` | 前端核心 UI | `src/operation-status.ts:5` | 操作日志错误码 `rebase` | 等待自动合并或重新打开核对 |
| 915 | `设备访问暂停` | 前端核心 UI | `src/operation-status.ts:6` | 操作日志错误码 `suspended` | 在团队空间恢复该设备访问权限 |
| 916 | `设备合同到期` | 前端核心 UI | `src/operation-status.ts:6` | 操作日志错误码 `contract` | 联系主设备续期设备合同 |
| 917 | `账号身份或工作区待核对` | 前端核心 UI | `src/operation-status.ts:7` | 操作日志错误码 `identity` | 核对登录邮箱/工作区或重新授权 |
| 918 | `团队邮箱待核对` | 前端核心 UI | `src/operation-status.ts:7` | 操作日志错误码 `email` | 确认团队换绑邮箱 |
| 919 | `操作权限不足` | 前端核心 UI | `src/operation-status.ts:7` | 操作日志错误码 `permission` | 检查当前设备权限等级 |
| 920 | `设备正在断开` | 前端核心 UI | `src/operation-status.ts:8` | 操作日志错误码 `disconnect` | 等待设备退出团队完成 |
| 921 | `其他任务正在进行` | 前端核心 UI | `src/operation-status.ts:8` | 操作日志错误码 `busy` | 等待正在进行的 Codex/换号任务完成 |
| 922 | `对应窗口尚未退出` | 前端核心 UI | `src/operation-status.ts:8` | 操作日志错误码 `process` | 保存任务并手动关闭对应的 Codex 窗口 |
| 923 | `窗口状态无法确认` | 前端核心 UI | `src/operation-status.ts:9` | 操作日志错误码 `unknownWindow` | 检查桌面 Codex 进程状态后重试 |
| 924 | `报价同步失败，等待下次刷新。` | 前端核心 UI | `src/pool-view.tsx:215` | `priceFeed.error` 非空且当前无缓存 `quote` | 检查网络连接或到价格监控页手动刷新 |
| 925 | `请输入有效的价位范围，最高价须大于或等于最低价。` | 前端核心 UI | `src/price-view.tsx:246` | 价格筛选框中 `min`/`max` 非法、负值或 `max < min` | 调整最低价/最高价使范围有效 |
| 926 | `已点击「发送验证电子邮件」，但未等到验证码输入框。请查看网页手动输入验证码并验证。` | 前端核心 UI | `src/rebind.tsx:285` | `open_chatgpt_page` 返回 `verify_timeout` | 在已打开的浏览器页面手动完成验证码输入 |
| 927 | `未能完成验证码填写或点击「验证」。请在网页手动核对并点击验证。` | 前端核心 UI | `src/rebind.tsx:286` | `open_chatgpt_page` 返回 `verify_failed` | 在网页手动核对验证码并点击验证 |
| 928 | `已发送验证邮件，但未能自动获取新验证码。请到对应邮箱查看验证码并手动输入验证。` | 前端核心 UI | `src/rebind.tsx:287` | `open_chatgpt_page` 返回 `inbox_code_timeout` | 通过「本地收件箱」或网页邮箱查看验证码并手动输入 |
| 929 | `网页上的验证码框已有内容，未覆盖。请手动核对并点击验证。` | 前端核心 UI | `src/rebind.tsx:288` | `open_chatgpt_page` 返回 `verify_existing` | 在网页检查已有验证码并确认 |
| 930 | `未能点击「发送验证电子邮件」，请在网页核对新邮箱后手动点击。` | 前端核心 UI | `src/rebind.tsx:290` | `open_chatgpt_page` 返回 `target_send_failed` | 在网页核对新邮箱后手动点发送验证邮件 |
| 931 | `已填写新邮箱，但未自动点击「发送验证电子邮件」，请在网页核对后手动点击。` | 前端核心 UI | `src/rebind.tsx:291` | `open_chatgpt_page` 返回 `target_filled` | 在网页核对新邮箱后手动点击发送 |
| 932 | `网页上的邮箱框已有内容，未覆盖。请手动核对地址。` | 前端核心 UI | `src/rebind.tsx:292` | `open_chatgpt_page` 返回 `target_existing` | 在网页确认或修改邮箱地址 |
| 933 | `未能确认新邮箱填写成功，请在网页上核对。` | 前端核心 UI | `src/rebind.tsx:293` | `open_chatgpt_page` 返回 `target_failed` | 在网页检查新邮箱是否已填入 |
| 934 | `登录窗口已离开前台，自动操作已停止。请在原窗口继续。` | 前端核心 UI | `src/rebind.tsx:295` | `open_chatgpt_page` 返回 `focus_lost` | 切回浏览器窗口手动继续 |
| 935 | `页面跳转后无法确认登录地址，已停止自动操作。` | 前端核心 UI | `src/rebind.tsx:296` | `open_chatgpt_page` 返回 `redirect_stopped` | 检查浏览器当前页面 URL 并手动继续 |
| 936 | `验证页未出现可用的密码入口，请手动选择「使用密码继续」。` | 前端核心 UI | `src/rebind.tsx:297` | `open_chatgpt_page` 返回 `option_timeout` | 在登录页手动选择密码登录入口 |
| 937 | `无法确认或点击唯一的密码入口，请手动选择「使用密码继续」。` | 前端核心 UI | `src/rebind.tsx:298` | `open_chatgpt_page` 返回 `option_failed` | 在登录页手动点击「使用密码继续」 |
| 938 | `提交密码后，30 秒内未等到身份验证器页面。` | 前端核心 UI | `src/rebind.tsx:299` | `open_chatgpt_page` 返回 `otp_timeout` | 检查网页是否报错或需要其他验证方式 |
| 939 | `已进入验证页，未识别到可填写的身份验证器输入框。` | 前端核心 UI | `src/rebind.tsx:300` | `open_chatgpt_page` 返回 `otp_field` | 手动复制并输入 2FA 验证码 |
| 940 | `验证码框已有内容，已停止填写。` | 前端核心 UI | `src/rebind.tsx:301` | `open_chatgpt_page` 返回 `otp_existing` | 在网页核对已有验证码后继续 |
| 941 | `未能完成验证码填写。请在原窗口手动输入。` | 前端核心 UI | `src/rebind.tsx:302` | `open_chatgpt_page` 返回 `otp_write` | 复制 2FA 码在原浏览器手动填写 |
| 942 | `当前账号未保存身份验证器密钥，请手动输入验证码。` | 前端核心 UI | `src/rebind.tsx:303` | `open_chatgpt_page` 返回 `otp_missing` | 手动输入验证码或先在编辑页保存 TOTP 密钥 |
| 943 | `已点击邮箱入口，12 秒内未确认编辑框打开。请查看网页。` | 前端核心 UI | `src/rebind.tsx:304` | `open_chatgpt_page` 返回 `editor_timeout` | 查看浏览器是否需重新认证或页面卡顿 |
| 944 | `未能确认邮箱按钮的点击位置，请手动点击邮箱旁的铅笔。` | 前端核心 UI | `src/rebind.tsx:305` | `open_chatgpt_page` 返回 `pencil_stopped` | 在 ChatGPT 设置页手动点击邮箱旁的编辑图标 |
| 945 | `验证后未找到与当前账号匹配的邮箱入口。请检查登录结果和账号设置页。` | 前端核心 UI | `src/rebind.tsx:306` | `open_chatgpt_page` 返回 `account_timeout` | 检查网页登录的是否为当前账号并手动进入设置页 |
| 946 | `未找到唯一匹配的邮箱入口。请手动填写登录邮箱，登录后点「设置 → 账号 → 邮箱」。` | 前端核心 UI | `src/rebind.tsx:313` | `open_chatgpt_page` 返回 `manual` 或兜底状态 | 手动登录并进入设置页修改邮箱 |
| 947 | `账号已更新，请关闭后重新打开换绑。` | 前端核心 UI | `src/rebind.tsx:379` | 换绑弹窗打开期间 `account.editVersion !== source.editVersion` | 关闭重开换绑弹窗 |
| 948 | `新邮箱与当前邮箱相同。` | 前端核心 UI | `src/rebind.tsx:379` | 换绑输入的新邮箱（忽略大小写）与原登录邮箱一致 | 输入不同的目标邮箱 |
| 949 | `请先选择邮箱地址。` | 前端核心 UI | `src/rebind.tsx:48` | `LocalInbox` 在 `email` 为空时触发读取本地收件箱 | 先输入或选择有效邮箱地址 |
| 950 | `这份邮箱库中没有可用的新邮箱地址。` | 前端核心 UI | `src/rebind.tsx` | 所选邮箱库解析后不包含可用的新邮箱地址（或全部已用完） | 更换邮箱库文件或直接手动输入新邮箱地址 |
| 951 | `无法生成收据图片。` | 前端核心 UI | `src/receipt-image.ts:50`, `src/receipt-image.ts:54` | Canvas 2D 上下文获取失败或 `canvas.toBlob` 返回 `null` | 重试复制或检查浏览器图形上下文 |
| 952 | `两次输入的主密码不一致。` | 前端核心 UI | `src/ui.tsx:298` | 创建账号库时主密码与确认密码不相等 | 重新核对两次输入的主密码 |
| 953 | `移入后备注超过 2000 字，请先缩短备注。` | 前端核心 UI | `src/ui.tsx:393` | 将旧版长标签移入备注时拼接后超过 2000 字符上限 | 先精简已有备注内容再移入 |
| 954 | `无法读取当前账号的凭据，请关闭编辑器后重新打开。` | 前端核心 UI | `src/ui.tsx:415` | 编辑器挂载调用 `read_editor_credentials` 失败（常因后台刷新变更 `editVersion`） | 【本轮已自适应替代】改为非阻断提示「凭据暂时未能读取，可点击重试或先保存其他资料修改。」，支持原地重试且允许保存其他资料。 原处理：关闭编辑器重新打开 |
| 955 | `账号归属或个人编号已变化，请重新打开编辑页。` | 前端核心 UI | `src/ui.tsx:423` | 提交编辑表单时 `team` 归属、`personalNumber` 或 `account.id` 与打开时不一致 | 重新打开编辑页确认归属后再保存 |
| 956 | `疑似满载，未收到有效回复` | 前端核心 UI | `src/ui.tsx:503` | 指纹记录 `status === 'overloaded'` | 稍后重试或切换模型/时间段 |
| 957 | `测试超时，未收到有效回复` | 前端核心 UI | `src/ui.tsx:504` | 指纹记录 `status === 'timeout'` | 检查代理/网络延迟后重试 |
| 958 | `测试失败，未收到有效回复` | 前端核心 UI | `src/ui.tsx:505` | 指纹记录 `status` 为其他失败值 | 检查具体 `fingerprint.reason` 与授权状态 |
| 959 | `凭据暂时未能读取，可点击重试或先保存其他资料修改。` | 前端核心 UI | `src/ui.tsx` | 打开账号编辑器时异步读取已有密码/2FA 失败 | 可点击内联「重试读取凭据」，且不再锁死保存其他基础资料字段 |
| 960 | `窗口操作未完成，请重试。` | 前端核心 UI | `src/window-frame.tsx:27` | Tauri 窗口 `minimize`/`toggleMaximize`/`close` 调用异常 | 重试窗口按钮操作 |
| 961 | `编号已占用` | 前端团队与设备空间 UI | `src/device-desk.tsx:270` | `NumberEditor` 校验新输入的团队编号与同空间另一团队账号编号（忽略大小写）冲突 | 更换未占用的编号，或先调整冲突账号编号 |
| 962 | `团队账号或分发清单已更新，请关闭后重新核对。` | 前端团队与设备空间 UI | `src/device-desk.tsx:297` | `Distribution` 打开期间 `space.version` 变化或当前 `space.grants[device.id]` 与初始快照不一致，阻止提交 | 关闭并重开分发弹窗核对（建议无冲突自动续用新版本） |
| 963 | `本地记录已变化，请取消后重新选择` | 前端团队与设备空间 UI | `src/device-desk.tsx:393` | `ClaimTask` 中候选本地账号的 `editVersion` 与建待办时记录的 `intent.version` 不一致（`entry.stale`）或本地账号不存在 | 取消/撤回本机认领后重新选择（建议支持就地刷新版本，不破坏审批） |
| 964 | `设备同步服务需要升级，暂时无法提交新账号或认领。` | 前端团队与设备空间 UI | `src/device-desk.tsx:649` | `(space.protocol ?? 0) < 2`，服务端不支持协议 v2 认领/上传 | 升级设备同步服务端至 protocol v2 |
| 965 | `记录已变化，清空选择` | 前端团队与设备空间 UI | `src/device-desk.tsx:711` | 同步本地账号页勾选后，已选账号被删除或 `editVersion` 变化（`stale`） | 点击按钮清空选择后重新勾选（建议仅刷新变更项而非全清） |
| 966 | `选择后账号已变化，请重新选择。` | 前端团队与设备空间 UI | `src/device-desk.tsx:758` | 核对同步清单弹窗打开状态下 `stale` 为真，禁止提交 | 关闭弹窗重新选择待同步账号 |
| 967 | `名称过长，请缩短` | 前端团队与设备空间 UI | `src/device-desk.tsx:843` | 设备名称 `name.trim()` UTF-8 字节数 > 12 | 缩短至 ≤12 UTF-8 字节（最多 4 个常用汉字） |
| 968 | `请输入有效名称` | 前端团队与设备空间 UI | `src/device-desk.tsx:843` | 设备名称非空但 `trim()` 为空或包含控制字符 `[\x00-\x1f\x7f-\x9f]` | 移除不可见控制字符并输入有效设备名 |
| 969 | `请选择晚于当前时间的合同到期时间。` | 前端团队与设备空间 UI | `src/device-desk.tsx` | 配置或续约临时设备时手动填写了早于当前时间的截止时间 | 选择晚于当前时间的到期时间（过期临时设备打开弹窗时已自动顺延 1 天） |
| 970 | `该编号已占用或已保留` | 前端团队与设备空间 UI | `src/device-desk.tsx` | 同步本地账号页修改编号时与团队已占编号或已保留的个人编号冲突 | 更换其他空闲编号或使用自动顺延的推荐编号 |
| 971 | `分发清单或所选账号状态已更新，请核对最新基准后继续。` | 前端团队与设备空间 UI | `src/device-desk.tsx` | 分发弹窗打开期间分发清单或所选账号发生变化 | 点击「刷新最新清单并保留勾选」原地对齐最新基准，不丢失已勾选账号 |
| 972 | `本地记录已更新，可核对最新资料后继续（保留审批状态）` | 前端团队与设备空间 UI | `src/device-desk.tsx` | K6 认领审批期间本地账号信息发生非邮箱变更 | 点击「核对最新本地资料并继续」原地刷新版本号，无需撤回重来丢失已获审批 |
| 973 | `请填写服务器地址和团队 ID。` | 前端团队与设备空间 UI | `src/team-view.tsx:176`, `src/team-view.tsx:388` | `SetupCard` / `TeamSettingsCard` 点击「测试连接」时 `serverUrl` 或 `teamId` 为空 | 补全服务器地址和团队 ID |
| 974 | `测试连接需要输入访问令牌。` | 前端团队与设备空间 UI | `src/team-view.tsx:177` | `SetupCard` 点击「测试连接」时 `token.trim()` 为空 | 填入团队访问令牌后再测试 |
| 975 | `连接测试未完成，请查看右下角提示。` | 前端团队与设备空间 UI | `src/team-view.tsx:182`, `src/team-view.tsx:394` | `test()` 回调返回 `undefined`（异常已在外部 toast 捕获但未抛回） | 查看全局通知错误并修正连接参数 |
| 976 | `测试连接需要输入访问令牌；保存时可留空保持原令牌。` | 前端团队与设备空间 UI | `src/team-view.tsx:389` | `TeamSettingsCard` 点击「测试连接」时未重新输入 `token` | 填入访问令牌（已配置且端点未变时应支持用已存令牌测试） |
| 977 | `无法自动复制，请手动选中密钥文本并复制。` | 前端团队与设备空间 UI | `src/team-view.tsx:417` | `invoke('copy_team_key')` 写入剪贴板失败 | 手动选中输入框中的团队密钥文本复制 |
| 978 | `团队显示名不能为空。` | 前端团队与设备空间 UI | `src/team-view.tsx:422` | `TeamSettingsCard.updateName` 中 `displayName.trim()` 为空 | 输入 1–40 字符的团队显示名 |
| 979 | `显示名未更新，请查看右下角提示。` | 前端团队与设备空间 UI | `src/team-view.tsx:426` | `updateDisplayName()` 返回 `undefined` | 查看全局提示并确认团队在线且权限正常 |
| 980 | `请先阅读并勾选同意共享范围。` | 前端团队与设备空间 UI | `src/team-view.tsx:436` | `consentRequired` 为真（首次启用/切换团队/新开 `shareAll`）但未勾选 `consent` | 勾选「我已阅读并同意上述共享范围」后保存 |
| 981 | `启用团队同步需要填写服务器地址和团队 ID。` | 前端团队与设备空间 UI | `src/team-view.tsx:437` | 启用同步保存时 `serverUrl` 或 `teamId` 为空 | 填写有效的服务器地址和团队 ID |
| 982 | `启用团队同步需要填写访问令牌。` | 前端团队与设备空间 UI | `src/team-view.tsx:438` | 启用同步且首次配置或切换团队/服务器（`endpointChanged`）时未填 `token` | 填写新团队的访问令牌 |
| 983 | `请先阅读并勾选同意端到端凭据共享。` | 前端团队与设备空间 UI | `src/team-view.tsx:439` | 启用凭据收发或新增密钥范围（`importConsentRequired`）但未勾选 `importConsent` | 勾选「我理解并同意所选的凭据共享范围」后保存 |
| 984 | `请先复制并确认已安全保存团队密钥。` | 前端团队与设备空间 UI | `src/team-view.tsx:440` | 输入了 `teamKey` 但未勾选 `keyConfirm` | 勾选确认后保存（粘贴他人密钥不应强制按生成密钥拦截） |
| 985 | `保存未完成，请查看右下角提示。` | 前端团队与设备空间 UI | `src/team-view.tsx:449` | `save()` 返回 `undefined` | 查看全局提示中的具体保存失败原因 |
| 986 | `团队账号或访问权限已变化，请重新选择。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:668` | 一键登录确认弹窗打开期间 `loginRow` 缺失、不可登录、设备变更或 `row.revision !== login.revision` | 关闭弹窗重新选择（无害 revision 变更可自动续用） |
| 987 | `团队连接已中断，请恢复连接后重试。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:670` | 一键登录弹窗打开时 `!team.connected` | 等待团队重连或检查网络后重试 |
| 988 | `该账号当前已标记不可用，暂不允许一键登录。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:774` | 团队账号 `latest.availability === 'unavailable'`，禁用一键登录 | 管理员在确认账号恢复后修改状态为正常可用 |
| 989 | `记录已变更，请核对最新标记后重新编辑。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:923` | 编辑团队标记期间 `entry.version` 发生变化（`changedRemotely`），禁用保存与撤销 | 【本轮已自适应替代】改为「其他成员已将标记更新为「…」，可直接覆盖保存或载入最新。」，不再禁用保存或清空输入。 原处理：点击「载入最新标记」后重新编辑（tag 未变时应自动 rebase） |

## 二、拼接片段

| # | 报错信息 / 原文 | 所属层级 | 源码位置 | 实际触发原因 | 处理方法 |
| ---: | --- | --- | --- | --- | --- |
| 1 | `目标账号：{e}` | 客户端核心 Rust | `desktop_switch.rs:111`, `167`, `quick_switch.rs:168` | `device_book::guard_desktop` 对目标账号返回团队权限/锁定限制时加前缀 | 按具体 `{e}` 原因在设备工作台处理目标账号 |
| 2 | `a + &b`（`recovery` 与 `device_warning` 直接拼接） | 客户端核心 Rust | `main.rs:621` | `unlock` 时 `disconnect::recover` 警告与 `remember_device`/`forget` 警告同时非空时直接首尾拼接 | 分别处理断开恢复写入权限与本机信任凭据异常（注：建议用空格/换行分隔） |
| 3 | `换号缓存` / `独立实例` / `默认窗口` + `{label}：{reason}` + `failures.join(" ")` + `本机授权未完全解除。{}` | 客户端核心 Rust | `quick_switch.rs:1210-1219` | `revoke()` 并行清理三处本机授权时，将所有失败项按 `标签：原因` 以空格拼接成汇总错误 | 逐项处理未清理成功的载体后重试解除 |
| 4 | `未替换桌面授权。{e}` | 客户端核心 Rust | `quick_switch.rs:1371` | 切号写盘阶段失败（并尝试恢复拉起旧窗口）后为底层错误追加说明前缀 | 查看后半段具体原因 `{e}` 后重试 |
| 5 | `启动未完成，已恢复原授权。{e}` | 客户端核心 Rust | `quick_switch.rs:1394` | 替换 `auth.json` 后目标客户端未启动就绪，成功回滚旧授权并重新拉起旧窗口 | 检查 Codex 启动异常原因 `{e}` |
| 6 | `切出账号：{e}` | 客户端核心 Rust | `quick_switch.rs:355` | `device_book::guard_desktop` 对当前桌面切出账号返回团队限制时加前缀 | 按具体 `{e}` 原因核对切出账号 |
| 7 | `USAGE` 常量片段：`Account Desk.exe --renumber-team [--apply] [--data-dir <绝对路径>]\nAccount Desk.exe --announce-team <UTF-8 文本文件> [--apply] [--data-dir <绝对路径>]` | 客户端同步与扩展 Rust | `cli.rs:11`（拼入 `cli.rs:80, 164` `"用法：{USAGE}"`） | CLI 参数非法或 `--announce-team` 缺少文件路径 | 按提示用法重新输入 CLI 参数 |
| 8 | `device_book.rs` `verify_replacement_server` 子错误 `reason` | 客户端同步与扩展 Rust | `device_book.rs:1256`（拼入 `"验证新地址失败。{reason} 仍使用原同步地址。"`） | 更换同步地址验证除 `REMOVED`/`SUSPENDED`/`EXPIRED` 外的失败原因 | 根据内嵌 `reason` 排查网络/403/409/429 后重试 |
| 9 | `模型名称` / `推理强度` | 客户端同步与扩展 Rust | `fingerprint.rs:490, 491`（作为 `label` 拼入 `fingerprint.rs:157` `"{label}格式无效。"`） | 传入的 `model` 或 `effort` 为空、超 80 字节或含非法字符 | 选择有效的模型名称或推理强度 |
| 10 | `mail.rs` 子错误片段（`ADDRESS_MISMATCH`/`MAIL_DENIED`/`AUTH_INVALID` 及 `170–338` 各瞬时错误） | 客户端同步与扩展 Rust | `mail.rs:70–75`（被 `preflight_error_message` 拼入 `"无法自动收件：{}"` 或 `"暂时无法确认新邮箱能否收件：{}请稍后重试。"`） | 换绑前预检或 `inspect_mailbox` 失败时按 `fatal` 分支加前缀/后缀包装 | 依据具体内嵌原因处理凭证问题或稍后重试 |
| 11 | `team/mod.rs` 存储错误 `error` 片段 | 客户端同步与扩展 Rust | `team/mod.rs:260`（拼入 `"团队同步已暂停，请检查磁盘后重新解锁。{error}"`） | 持久化 `team-state.cache`/批量保存恢复失败写入 `status.last_error` | 根据内嵌原因排查磁盘/文件损坏后重新解锁 |
| 12 | `共享账号已存在或已删除，等待下一次同步。` / `账号凭据已被其他成员更新，本地版本未覆盖团队版本。` / `共享账号已被删除，等待下一次同步。` | 客户端同步与扩展 Rust | `team/sync.rs:422, 455, 459`（经 `notices.join(" ")` 在 `team/sync.rs:495` 空格拼接返回） | 批量发布共享账号遇到 409 冲突或 404 已删除时汇总多条提示 | 等待下一次拉取刷新目录后按需重试 |
| 13 | `'布局保存失败，' + String(reason)` | 前端核心 UI | `src/cluster/ClusterPage.tsx:50` | `account_cluster_layout` 保存布局 IPC 失败 | 检查本地磁盘/解锁状态后重试调整布局 |
| 14 | `'集群加载失败，' + String(reason)` | 前端核心 UI | `src/cluster/ClusterPage.tsx:59` | 读取集群布局或 `mountScene` 抛错 | 切出重进或修复损坏布局文件 |
| 15 | `'不符合「' + z.name + '」的归类条件'` | 前端核心 UI | `src/cluster/scene.js:1383` | 拖拽账号球进入自动规则集群但不满足路径规则 | 拖入匹配的集群或手动分组 |
| 16 | `'目标授权已提交，窗口核验未完成。请核对默认窗口的邮箱和工作区，先不要重复切换。' + message` | 前端核心 UI | `src/desktop-access.tsx:87` | 快速桌面换号返回 `{outcome: 'submitted', message}` | 到默认 Codex 窗口核对实际账号，勿立即重复切换 |
| 17 | `' · 授权未核验'` / `' · 未匹配台账账号'` / `' · 设备同步失败 ' + identity.teamError` / `' · ' + identity.quotaError` | 前端核心 UI | `src/local-login.tsx:129-130` | 顶栏本机 Codex 状态悬停提示拼接 | 点击顶栏「本机 Codex」检测，或检查台账匹配与设备同步 |
| 18 | `'无法保存账号筛选。' + errText(reason)` | 前端核心 UI | `src/main.tsx:270` | `save_account_filters` IPC 失败 | 检查账号库锁定/写入状态后重新调整筛选 |
| 19 | `review + ' 个账号的身份待核对。'` | 前端核心 UI | `src/main.tsx:751` | 手动刷新后存在 `identityUnverified` 或 `identityMismatch` 账号 | 打开对应账号详情核对登录邮箱与工作区 |
| 20 | `failed + ' 个账号检查失败，请在详情查看原因。'` | 前端核心 UI | `src/main.tsx:752` | 手动刷新后存在 `unreachable` 账号 | 打开对应账号详情查看网络/CLI 错误原因 |
| 21 | `paused + ' 个账号需重新登录。'` | 前端核心 UI | `src/main.tsx:753` | 手动刷新范围内存在 `state === 'reauth'` 的可用账号 | 前往待复核或账号详情重新授权登录 |
| 22 | `'未检查任何账号，请确认本机绑定和停用状态。'` | 前端核心 UI | `src/main.tsx:754` | 手动 CLI 刷新完成但 `checked.length === 0`（拼接至刷新摘要） | 确认存在未停用且已绑定的托管 CLI 账号 |
| 23 | `'所有有效读数均为零消耗，可在刷新结果中核对各周期。'` | 前端核心 UI | `src/main.tsx:755` | 多个有效读数全为 0% 消耗时的核对提示（拼接至刷新摘要） | 点击「查看结果」核对各账号重置周期与账号绑定 |
| 24 | `{error} + (current && ' 正在显示上次保存的报价。')` | 前端核心 UI | `src/price-view.tsx:213` | 价格同步或打开报价页失败时拼接 | 检查网络后点「刷新报价」 |
| 25 | `{syncError} + (data ? ' 当前显示上次同步的记录。' : '')` | 前端核心 UI | `src/radar-panel.tsx:184` | `sync_radar` 失败时保留旧雷达数据并提示 | 检查网络后点「刷新雷达」 |
| 26 | `(autoRefresh ? '自动重试至少间隔 15 分钟。' : '已关闭自动刷新。') + '网络恢复后可手动刷新。'` | 前端核心 UI | `src/ui.tsx:645` | 账号详情 `observation.state === 'unreachable'` | 恢复网络/代理后手动刷新 |
| 27 | `{account.desktopIssue} + ' 显示上次成功核验的数据。'` | 前端核心 UI | `src/ui.tsx:647` | 已保存桌面授权后台抽样失败后详情页拼接旧数据提示 | 手动点击「刷新额度」或排查具体报错 |
| 28 | `' · 部分日志暂时无法读取，已保留上次统计并更新可读来源（' + data.inaccessible + ' 处异常）'` | 前端核心 UI | `src/usage-view.tsx:132` | 用量扫描部分会话日志文件权限/损坏/被占用 | 检查日志目录权限，已读来源统计保持正常 |
| 29 | `' · ' + error` | 前端核心 UI | `src/usage-view.tsx:134` | 有旧用量数据时后台刷新 `local_usage` 失败 | 点击「刷新用量」重试或检查日志设置 |
| 30 | `'旧版重复 · ' + rows.length + ' 条'` | 前端团队与设备空间 UI | `src/device-desk.tsx:384` | 同邮箱在旧版数据中存在多条团队记录（`rows.length > 1`） | 由 K7/K8 展开认领任务并合并旧版重复记录 |
| 31 | `'离线 · 最近联系 ' + shortDate(d.seen)` | 前端团队与设备空间 UI | `src/device-desk.tsx:594` | 设备未冻结且有 `d.seen`，但 `online(d)` 为 false（超过 90s 或时钟偏移） | 等待设备重新联网心跳（本地时钟偏差导致误报离线） |
| 32 | `' · 需升级同步服务'` | 前端团队与设备空间 UI | `src/device-desk.tsx:642` | 服务端不支持 `idleManager`，禁用移交目标「空闲」选项 | 升级同步服务后可将账号设为空闲归属 |
| 33 | `' · 已冻结'` | 前端团队与设备空间 UI | `src/device-desk.tsx:676` | 左侧设备列表中该 K6/K2 设备 `d.suspended === true` | 由 K7/K8 在设备面板点击「恢复团队库访问」 |
| 34 | `' · 需升级服务'` | 前端团队与设备空间 UI | `src/device-desk.tsx:899` | `!space?.externalDevices`，禁用 K2 设备的「分发账号」按钮 | 升级设备同步服务以启用 K2 账号分发 |
| 35 | `'操作结果待确认，请先同步核对，避免重复提交。' + String(e)` | 前端团队与设备空间 UI | `src/device-desk.tsx:90` | 非 `sync`/非 `changeServer` 操作失败且 `reasonFor(String(e))` 为 `network` 或 `receipt` | 先手动同步核对服务端状态后再决定是否重试（首次配对/建连失败误触发） |
| 36 | `'，另有 ' + stats.unpriced + ' 笔未计价'` | 前端团队与设备空间 UI | `src/member-pass.tsx:106` | 工牌绩效统计中存在无法匹配价格表的用量记录（`stats.unpriced > 0`） | 仅作计价不完整提示，Token 仍计入统计 |
| 37 | `'不可用 · '` | 前端团队与设备空间 UI | `src/team-desk.tsx:113` | 共享资源被标记 `r.unavailable` | 在共享管理中确认恢复后点击「恢复可用」 |
| 38 | `pending.size + ' 个账号有待处理的归属申请，点击卡片或切换筛选即可一键同意。'` | 前端团队与设备空间 UI | `src/team-directory.tsx:426` | 管理员视图下存在待审批归属申请（`pending.size > 0`） | 点击「查看申请」筛选并审批分配 |
| 39 | `'你申请的 ' + pending.size + ' 个账号正在等待管理员确认。'` | 前端团队与设备空间 UI | `src/team-directory.tsx:427` | 非管理员存在自己提交的待审批归属申请 | 等待管理员审批或进入详情撤回申请 |
| 40 | `first.name + first.status + (all.length > 1 ? ' · 另 ' + (all.length - 1) + ' 人' : '')`（`status` 含 `'登录待确认'` / `'近期在其他设备登录'` / `'近期登录'` / `'近期选择'`） | 前端团队与设备空间 UI | `src/team-usage.tsx:131,136,140` | 180s/300s 窗口内检测到其他成员或同账号其他设备的登录/选择活动 | 登录前先核对其他成员是否仍在运行任务 |
| 41 | `(rows.length === 1 ? names[0] : rows.length + ' 人') + '近期选择'` | 前端团队与设备空间 UI | `src/team-usage.tsx:153` | 无 `workspace` 时兼容旧版 `team.usage` 300s 内选择标记 | 核对后再切换使用该账号 |
| 42 | `(n ? '已处理 ' + n + ' 项。' : '') + String(e)` | 前端团队与设备空间 UI | `src/team-workspace.tsx:229` | 批量执行 `workspace_action` 中途第 `n+1` 项抛出错误，前 `n` 项已成功 | 刷新团队目录确认剩余未完成项后重试 |

## 三、模板

| # | 报错信息 / 原文 | 所属层级 | 源码位置 | 实际触发原因 | 处理方法 |
| ---: | --- | --- | --- | --- | --- |
| 1 | `无法读取开机自启动设置。{error}` | 客户端核心 Rust | `autostart.rs:44` | 读取 `HKCU\...\Run` 注册表值发生非 `NotFound` 错误（拼接原始 `io::Error`） | 检查系统权限或注册表访问拦截 |
| 2 | `无法确定账号簿程序路径。{error}` | 客户端核心 Rust | `autostart.rs:56` | `std::env::current_exe()` 失败（拼接原始 `io::Error`） | 检查运行环境后重试 |
| 3 | `无法更新开机自启动设置。{error}` | 客户端核心 Rust | `autostart.rs:68` | 写入或删除 `HKCU\...\Run\Account Desk` 注册表值失败（拼接原始 `io::Error`） | 检查杀毒软件对启动项注册表的拦截 |
| 4 | `浏览器授权邮箱为 {}，与台账的 {} 不一致。请切换到正确的账号。` | 客户端核心 Rust | `codex.rs:692` | 托管 OAuth 回调完成后 CLI 读到的邮箱与台账目标邮箱不同 | 切换浏览器中登录的 ChatGPT 账号并重试 |
| 5 | `该范围内有 {} 个可用编号，本次需要 {} 个。请扩大编号范围。` | 客户端核心 Rust | `import.rs:181` | 指定的起止编号范围内减去已被占用的 `GPT-xxx` 后不足以分配本次导入条数 | 扩大结束编号或留空自动分配 |
| 6 | `账号簿无法打开。\n{error}` | 客户端核心 Rust | `main.rs:2021` | 应用构建或 `prepare_desktop` 启动失败时弹出原生 Windows `MessageBoxW` | 按弹窗内具体原因排查 |
| 7 | `通过 Windows 程序包启动 Codex 失败。{e}` | 客户端核心 Rust | `quick_switch.rs:527` | 通过 `chatgpt-desktop.exe` 应用执行别名 `spawn()` 失败（拼接原始 `io::Error`） | 检查 Store 版 Codex 安装与应用执行别名 |
| 8 | `用法：{USAGE}` | 客户端同步与扩展 Rust | `cli.rs:80, 164` | CLI 未知选项、重复选项或 `--announce-team` 缺少文件路径 | 参照打印的 CLI 用法重新执行 |
| 9 | `验证新地址失败。{reason} 仍使用原同步地址。` | 客户端同步与扩展 Rust | `device_book.rs:1256` | `ChangeServer` 验证新同步地址时底层请求失败 | 排查网络/服务状态，原地址保持不变 |
| 10 | `当前设备无法改动团队编号 {old}，本批没有写入。` | 客户端同步与扩展 Rust | `device_book.rs:2609` | CLI 整理编号时某条账号当前设备无 `can_manage` 权限（含待认领状态） | 先处理认领或由有管理权的设备执行 |
| 11 | `{} 的编号 {} 已被团队账号 {} 占用，请先修改编号再同步。` | 客户端同步与扩展 Rust | `device_book.rs:2874` | `Action::Publish` 发布本地账号时与远端其他邮箱账号编号冲突 | 【本轮已自适应消除】发布本地账号到团队时若编号冲突，自动复用顺延分配空闲编号并保留本地 `owned` 编号。 原处理：修改本地账号编号后再同步 |
| 12 | `{label}格式无效。` | 客户端同步与扩展 Rust | `fingerprint.rs:157` | `validate_token` 校验 `模型名称` 或 `推理强度` 未通过 | 选择合法的模型名称或推理强度 |
| 13 | `无法打开内置收件箱，请选择「浏览器打开」。{reason}` | 客户端同步与扩展 Rust | `inbox.rs:139` | `WebviewWindowBuilder::build()` 创建内置收件箱失败（含原始英文 `tauri::Error`） | 改用「浏览器打开」并检查 WebView2 运行时 |
| 14 | `无法自动收件：{}` | 客户端同步与扩展 Rust | `mail.rs:72` | `preflight_error_message` 处理致命邮箱错误（授权失效/地址不匹配/缺 Mail.Read） | 更换邮箱库凭证或选择手动换绑 |
| 15 | `暂时无法确认新邮箱能否收件：{}请稍后重试。` | 客户端同步与扩展 Rust | `mail.rs:74` | `preflight_error_message` 处理瞬时网络/Graph 服务错误 | 稍后重试或改选手动换绑 |
| 16 | `PriceAI 暂无法读取（HTTP {}）。` | 客户端同步与扩展 Rust | `prices.rs:162` | PriceAI 索引或快照接口返回非 2xx（含 3xx 重定向） | 稍后重试 |
| 17 | `{} 缺少密码或 2FA 密钥，无法导出。` | 客户端同步与扩展 Rust | `rebind.rs:295` | 批量换绑导出中某账号密码或 TOTP 为空 | 补全密码与 2FA 密钥或取消勾选该账号 |
| 18 | `导出未完成，请手动删除残留的明文文件 {}` | 客户端同步与扩展 Rust | `rebind.rs:356` | 写入 `new` 文件失败后回滚删除已写入的 `old` 明文文件也失败 | 手动定位并删除残留的明文 TXT 文件 |
| 19 | `{prefix}：连接超时，请检查网络后重试。` | 客户端同步与扩展 Rust | `src-tauri/src/team/sync.rs` | 旧版团队接口请求超时（`team_net_error`） | 检查网络后重试，不再泄露原始英文 `reqwest` 错误与完整地址 |
| 20 | `{prefix}：无法连接团队服务器，请检查地址和网络。` | 客户端同步与扩展 Rust | `src-tauri/src/team/sync.rs` | 旧版团队接口建连/DNS/TLS 失败（`team_net_error`） | 核对服务器地址和网络状态后重试 |
| 21 | `{prefix}：网络连接中断，请稍后重试。` | 客户端同步与扩展 Rust | `src-tauri/src/team/sync.rs` | 旧版团队接口连接异常断开（`team_net_error`） | 稍后重试同步 |
| 22 | `团队密钥版本不匹配：数据 v{key_version}，本地 v{}。` | 客户端同步与扩展 Rust | `team/crypto.rs:132` | 远端密文 `key_version == 0` 或高于本地配置 `self.version` | 在团队设置更新密钥与版本号 |
| 23 | `团队操作失败（{status}）` | 客户端同步与扩展 Rust | `team/grades.rs:49` | `/v1/grades` 返回非 2xx 且响应未含 `error.message` | 检查服务端状态与权限后重试 |
| 24 | `无法连接团队服务器: {error}` | 客户端同步与扩展 Rust | `team/mod.rs:1075` | `test_connection` 请求 `/v1/team` 发生 `reqwest` 错误 | 检查网络、地址与服务器状态 |
| 25 | `团队服务器返回 {}` | 客户端同步与扩展 Rust | `team/mod.rs:1077` | `test_connection` 收到非 2xx HTTP 状态码 | 根据状态码核对令牌/服务状态 |
| 26 | `协议版本不匹配：服务器 {}，客户端 {}。` | 客户端同步与扩展 Rust | `team/mod.rs:1087` | `/v1/team` 返回的 `protocolVersion != 2` | 升级客户端或团队服务端使其版本一致 |
| 27 | `更新团队显示名失败: {error}` | 客户端同步与扩展 Rust | `team/mod.rs:1239` | PATCH `/v1/me` 网络失败 | 检查网络后重试 |
| 28 | `更新团队显示名失败: HTTP {status}` | 客户端同步与扩展 Rust | `team/mod.rs:1251` | PATCH `/v1/me` 返回其他非 2xx 状态码 | 稍后重试 |
| 29 | `删除团队账号失败: {error}` | 客户端同步与扩展 Rust | `team/mod.rs:1287` | DELETE `/v1/accounts/{id}` 网络失败 | 检查网络后重试 |
| 30 | `删除团队账号失败: HTTP {status}` | 客户端同步与扩展 Rust | `team/mod.rs:1295` | DELETE `/v1/accounts/{id}` 返回其他非 2xx 状态码 | 稍后重试 |
| 31 | `团队同步已暂停，请检查磁盘后重新解锁。{error}` | 客户端同步与扩展 Rust | `team/mod.rs:260` | 团队同步持久化/恢复失败触发 `storage_error` | 检查磁盘与同步文件后锁定并重新解锁 |
| 32 | `无法完成团队设置保存: {e}` | 客户端同步与扩展 Rust | `team/secrets.rs:113` | `SaveBatch::finish` 写入完成后删除 `team-save.pending` 失败 | 检查目录权限与文件占用 |
| 33 | `创建共享账号失败: {error}` / `创建共享账号失败: HTTP {status}` | 客户端同步与扩展 Rust | `team/sync.rs:387, 424` | POST `/v1/accounts` 网络错误或非 2xx/409 状态码 | 检查网络与服务端状态后重试 |
| 34 | `更新共享账号失败: {error}` / `更新共享账号失败: HTTP {status}` | 客户端同步与扩展 Rust | `team/sync.rs:450, 461` | PATCH `/v1/accounts/{id}` 网络错误或非 2xx/409/404 状态码 | 检查网络与服务端状态后重试 |
| 35 | `读取团队事件失败: {error}` / `读取团队事件失败: HTTP {}` | 客户端同步与扩展 Rust | `team/sync.rs:536, 542` | GET `/v1/events` 网络错误或非 2xx/401 状态码 | 等待自动退避重试或检查服务状态 |
| 36 | `读取共享账号失败: {error}` / `读取共享账号失败: HTTP {}` | 客户端同步与扩展 Rust | `team/sync.rs:586, 589` | GET `/v1/accounts` 网络错误或非 2xx 状态码 | 等待自动退避重试或检查服务状态 |
| 37 | `备份失败: {e}` | 服务端 Rust | `backup.rs:16` | `VACUUM INTO` 失败（如目标文件已存在、磁盘满、只读） | 使用不存在的新路径并确认磁盘空间 |
| 38 | `无法读取备份: {e}` | 服务端 Rust | `backup.rs:20` | 打开刚生成的备份文件做校验失败 | 检查文件系统权限/IO 错误 |
| 39 | `备份校验失败: {e}` | 服务端 Rust | `backup.rs:24` | 对备份执行 `PRAGMA integrity_check` 失败 | 检查磁盘健康后重试 |
| 40 | `无法读取备份版本: {e}` | 服务端 Rust | `backup.rs:28` | 对备份执行 `PRAGMA user_version` 失败 | 检查备份文件完整性 |
| 41 | `备份写盘失败: {e}` | 服务端 Rust | `backup.rs:37` | 对备份文件执行 `sync_all` 失败 | 检查磁盘/挂载点状态 |
| 42 | `无法创建迁移备份目录: {e}` | 服务端 Rust | `backup.rs:76` | 升级前在数据库同级目录创建 `pre-v*-to-v*` 失败 | 检查数据库目录写权限 |
| 43 | `无法读取迁移前数据库: {e}` | 服务端 Rust | `backup.rs:80` | 只读打开迁移前数据库失败 | 检查文件权限与锁状态 |
| 44 | `无法监听 {}: {error}` | 服务端 Rust | `cli.rs:161` | `TcpListener::bind` 失败（端口占用、地址非法或无权绑定） | 更换端口或检查 `bind` 配置 |
| 45 | `服务器退出: {error}` | 服务端 Rust | `cli.rs:165` | `axum::serve` 运行期异常终止 | 查看错误详情与系统日志 |
| 46 | `查询失败: {error}` | 服务端 Rust | `cli.rs:281` | CLI `account-list` 查询数据库失败 | 检查数据库完整性 |
| 47 | `无法读取配置文件 {}: {error}` | 服务端 Rust | `config.rs:22` | 读取 `--config` 指定文件失败（路径不存在或无权限） | 检查配置文件路径与读权限 |
| 48 | `配置文件格式错误: {error}` | 服务端 Rust | `config.rs:24` | `server.toml` TOML 语法或字段类型错误 | 按示例修复 TOML 配置 |
| 49 | `数据库版本 {version} 与当前服务端不兼容` | 服务端 Rust | `db.rs:111` | `PRAGMA user_version` 为负或高于当前服务端支持的最大迁移号（22） | 升级服务端二进制或恢复对应版本数据库 |
| 50 | `数据库迁移不完整：accounts 只有 {columns}/5 个凭据列。` | 服务端 Rust | `db.rs:127` | 历史未版本化 v2 库仅部分存在 5 个凭据列 | 从迁移前备份恢复或人工修复表结构 |
| 51 | `数据库迁移 {} 失败: {e}` | 服务端 Rust | `db.rs:151` | 执行第 N 号 SQL 迁移失败（事务自动回滚） | 查看 SQLite 错误详情，利用同目录 `pre-v*-to-v*` 快照排查 |
| 52 | `创建团队失败: {error}` | 服务端 Rust | `db.rs:169` | CLI `team-create` 插入 `teams` 表失败 | 查看底层 SQLite 错误 |
| 53 | `查询团队失败: {error}` | 服务端 Rust | `db.rs:181` | CLI `token-create` 查询 `teams` 表失败 | 查看底层 SQLite 错误 |
| 54 | `撤销令牌失败: {error}` | 服务端 Rust | `db.rs:271` | CLI `token-revoke` 更新 `users.disabled` 失败 | 查看底层 SQLite 错误 |
| 55 | `无法打开数据库: {error}` | 服务端 Rust | `db.rs:37` | SQLite 文件无法创建/打开或权限不足 | 检查数据库目录权限与磁盘状态 |
| 56 | `SQLite BEGIN task failed: {err}` | 服务端 Rust | `db.rs:68` | `tokio::spawn(Transaction::begin(...))` 任务 join 异常（panic/cancelled） | 记录为 `sqlx::Error::Protocol`，服务端返回 500 并打日志 |
| 57 | `共享账号 {} 不存在。` | 服务端 Rust | `db.rs:990` | `POST /v1/observations` 中某条 `accountId` 不存在或已删除（HTTP 404） | 刷新团队账号列表多条批次中单条同团队已删账号不应回滚整批 |
| 58 | `` `本地消费账本 · ${totals.pricedRequests}/${totals.requests} 条可计价${error ? ' · 上次入账' : ''}` `` | 前端核心 UI | `src/account-receipt.tsx:107` | 收据卡片读取账本有缓存但最近刷新报错（降级显示上次入账） | 查看用量统计排查账本刷新错误 |
| 59 | `` `已归属 ${totals.requests} 条请求 · 暂无适用的模型费率` `` | 前端核心 UI | `src/account-receipt.tsx:108` | 账号有已归属请求但均无法匹配计价费率 | 仅展示 Token 消耗，等待后续费率覆盖 |
| 60 | `` `已逾期 ${overdueDays} 天` `` | 前端核心 UI | `src/domain.ts:457` | 订阅到期日已过且满 1 天以上（另见 `src/ui.tsx:117` 拼接） | 核对续费状态或标记停用/归档 |
| 61 | `当前重试日志始于 {stamp(data.oldest)}，日志轮换可能导致记录不全。` | 前端核心 UI | `src/health-view.tsx:360` | Codex 本地日志存在轮换截断起点 | 仅作历史时间边界提示 |
| 62 | `` `${stopped ? '已取消批量指纹测试' : '批量指纹测试完成'}：成功 ${succeeded} 个，失败 ${failed} 个，取消 ${cancelled} 个${skipped ? `，跳过 ${skipped} 个不符合条件的账号` : ''}。` `` | 前端核心 UI | `src/main.tsx:1153` | 批量指纹测试结束或取消汇总（`failed > 0` 时以错误样式弹出） | 打开失败账号详情查看原因并按需重测 |
| 63 | `` `已冻结，仍有 ${pending} 个账号的本机授权待解除。请结束任务后在账号详情重试。` `` | 前端核心 UI | `src/main.tsx:953` | 冻结账号时未能自动退出对应 Codex 窗口清理桌面授权 | 保存并关闭 Codex 窗口，在详情页点「解除本机授权」重试 |
| 64 | `已更新 ${done} 个本机授权账号，${failedCount} 个失败：${failure}` | 前端核心 UI | `src/main.tsx` | 批量刷新本机授权账号时部分成功、部分失败 | 清楚展示成功数与失败数及首条错误原因，按失败原因分别处理 |
| 65 | `` `建议先增配 ${firstAdd} 个 ${pool.label} 账号${pool.gap > 3 ? `，再复测。持续维持当前峰值预计缺 ${pool.gap} 个` : ''}。` `` | 前端核心 UI | `src/pool-view.tsx:62-63` | 仪表盘账号池计算出现供给缺口或近 7 天多日全组耗尽 | 按建议扩充对应套餐账号 |
| 66 | `第 {issue.line} 行 · {issue.reason}` | 前端核心 UI | `src/quick-import.tsx:100` | 单行导入解析失败明细（后端返回具体跳过原因） | 点击该条定位原文行修正格式或删除重复项 |
| 67 | `已导入 {batch.ids.length} 条账号${issues.length ? `，跳过 ${issues.length} 条` : ''}。` / `可添加 {preview?.count} 条，跳过 {issues.length} 条` | 前端核心 UI | `src/quick-import.tsx:97-98` | 批量导入校验/提交后存在格式错误或重复行被跳过 | 点击下方跳过明细行定位并修正原文 |
| 68 | `` `已过 ${duration(now - timestamp / 1000)}，等待确认` `` / `` `已过 ${duration(now - plannedSeconds)}` `` | 前端核心 UI | `src/radar-panel.tsx:178`, `src/radar-panel.tsx:208` | ProdClub 全员重置预告时间已过但尚未收到确认事件 | 等待雷达刷新确认或直接刷新账号实际额度 |
| 69 | `` `${label}${record.reason ? ` · ${record.reason}` : ''}` `` | 前端核心 UI | `src/ui.tsx:514` | 指纹历史日志中非 `ok` 记录（`疑似满载`/`超时`/`失败`）摘要 | 展开历史查看原因并择机重测 |
| 70 | `团队邮箱已变更为 {account.pendingEmail}。此账号暂停同步。确认后将使用团队资料覆盖本机资料，保留历史用量。{account.linkProfile ? '请先断开旧邮箱的独立 CLI。' : ...}` | 前端核心 UI | `src/ui.tsx:621-622` | 团队端邮箱发生改绑待本机确认 | 若绑有旧 CLI 先断开，再点「确认换绑并采用团队资料」 |
| 71 | `{fingerprintStatusLabel(fingerprint.status)}{fingerprint.reason ? `：${fingerprint.reason}` : ''}` | 前端核心 UI | `src/ui.tsx:726` | 详情页当前指纹测试失败时的 `role="alert"` 模板 | 根据冒号后原因排查代理/额度/授权并点「重新测试」 |
| 72 | `{taskCount} 个同名账号待处理` | 前端团队与设备空间 UI | `src/device-desk.tsx:652` | 存在旧版重复、本地认领候选或待审批认领任务（`tasks.length > 0`） | 点击「处理同名账号」逐组审批或合并 |
| 73 | `编号冲突 {selectedConflicts.length} 个` | 前端团队与设备空间 UI | `src/device-desk.tsx:709` | 同步本地账号已选项中存在与团队其他邮箱撞号的账号，禁用「核对清单」 | 在对应行修改本地编号后再同步 |
| 74 | `` `团队已有 ${match.rows[0].number} · ${comparison}` ``（`comparison` 含 `'疑似旧冲突副本，请核对'` / `'资料有差异'`） | 前端团队与设备空间 UI | `src/device-desk.tsx:719,737` | 本地账号与团队已有同邮箱账号重复，且包含冲突标签或字段差异 | 点击「一键按团队」保留团队版，或勾选发起认领逐项对比合并 |
| 75 | `编号 {a.number} 已被团队 {conflict.email} 占用` | 前端团队与设备空间 UI | `src/device-desk.tsx:729` | 本地待同步账号编号与团队库内不同邮箱账号重复，禁用该行勾选 | 在行内输入框修改为未占用编号并点击「保存编号」 |
| 76 | `` `旧版重复 ${match.rows.length} 条` `` | 前端团队与设备空间 UI | `src/device-desk.tsx:737` | 同步本地账号页检测到同邮箱在团队中有多条旧版重复记录 | 由 K7/K8 先在「处理同名账号」中合并旧版重复记录 |
| 77 | `{nameBytes} / 12 字节 · {nameBytes>12?'名称过长，请缩短':name&&invalidName?'请输入有效名称':'最多 4 个常用汉字'}` | 前端团队与设备空间 UI | `src/device-desk.tsx:843` | 设备名称实时字节长度与合法性校验提示 | 保持有效字符且不超过 12 UTF-8 字节 |
| 78 | `当前筛选下有 {rows.length} 个账号需要处理。` | 前端团队与设备空间 UI | `src/identity-desk.tsx:17` | 待复核队列（重登录/连接检查/人工确认）存在待处理账号 | 点击「检查这份记录」逐项处理 |
| 79 | `{unpriced} 笔未计价，仅计入 Token` | 前端团队与设备空间 UI | `src/member-pass.tsx:63` | 近 7 天设备用量中有未匹配到价格模型的请求 | 仅提示美元估值不含未计价请求 |
| 80 | `首次发放于 {date(r.issuedAt,true)}，不可重复发放。` | 前端团队与设备空间 UI | `src/team-desk.tsx:114` | 该共享资源已发放过一次，禁止二次发放 | 仅可查看或标为不可用释放席位 |
| 81 | `` ` · 预计 ${formatDate(team.retryAt,true)} 重试` `` | 前端团队与设备空间 UI | `src/team-view.tsx:287` | 团队同步失败（`team.lastError`）并已排期下次退避重试时间 | 等待自动重试或点击「立即同步」 |
| 82 | `其他成员已将标记更新为「${currentTag || '无'}」，可直接覆盖保存或载入最新。` | 前端团队与设备空间 UI | `src/team-workspace.tsx` | 编辑团队标记期间其他成员更新了同一账号的标记 | 可直接点「覆盖保存」或点「载入最新标记」，不再禁用保存或直接清空输入 |

## 四、必要状态提示（含协议错误码与原始非中文报错）

| # | 报错信息 / 原文 | 所属层级 | 源码位置 | 实际触发原因 | 处理方法 |
| ---: | --- | --- | --- | --- | --- |
| 1 | `err.to_string()`（原始 `tauri::Error`） | 客户端核心 Rust | `autostart.rs:21`, `main.rs:1830` | `app_local_data_dir()` 获取失败时直接返回英文 `tauri::Error` | 建议转为友好中文提示 |
| 2 | 拼接原始 `{error}` / `{e}`（系统/英文 `io::Error`） | 客户端核心 Rust | `autostart.rs:44,56,68`, `quick_switch.rs:527` | 注册表操作、`current_exe()`、应用执行别名 `spawn()` 失败时直接拼接 `std::io::Error` | 可保留简洁中文分类提示（如权限/未找到） |
| 3 | `身份仍待核对，本次复核未成功。已保留旧归属和暂停状态。` | 客户端核心 Rust | `codex.rs:851` | 原状态为 `IdentityMismatch` 的账号手动复核遇到网络/暂态失败，保留暂停状态写入 `outcome.detail` | 恢复网络后再次手动复核 |
| 4 | `error.to_string()`（原始 `tauri::Error`） | 客户端核心 Rust | `compact_window.rs:15,23,48,69-75,92,99,103,121-133`, `credential_window.rs:89,114,122,176`, `main.rs:1996` | 窗口创建/聚焦/显隐/调整尺寸或 Tauri Builder 初始化失败时直接透传英文错误 | 建议映射为中文错误文案 |
| 5 | `std::io::Error::last_os_error().to_string()` | 客户端核心 Rust | `compact_window.rs:31,49,76` | Win32 `SetWindowPos`/`GetWindowPlacement`/`SetWindowPlacement` 返回 0 时直接透传原始 OS 错误 | 建议封装中文提示并修复回滚状态 |
| 6 | `登录流程已提交，尚未核对到目标邮箱。如果 Codex 显示欢迎页，请完成引导后在个人资料中确认当前账号。` | 客户端核心 Rust | `desktop_switch.rs:17`（L131 以 `Ok(Some(...))` 返回） | 浏览器换号已完成密码/2FA 提交，但 Codex 显示欢迎页或未确认到侧栏目标邮箱 | 在 Codex 完成引导并手动核对当前账号 |
| 7 | `默认 Codex 日志已停用，未扫描。可在用量统计恢复默认目录。` | 客户端核心 Rust | `health.rs:322` | 读取历史时默认日志目录处于停用状态，加入 `report.warnings` | 在用量统计中恢复默认目录 |
| 8 | `未找到 Codex 主目录。` | 客户端核心 Rust | `health.rs:326` | `codex::local_home()` 返回 `None`，加入 `report.warnings` | 检查 `CODEX_HOME` 或 `USERPROFILE` |
| 9 | `轮次历史不可用，完成状态可能缺失。` | 客户端核心 Rust | `health/scan.rs:549` | 打开/查询 `thread_history_1.sqlite` 失败，加入 `warnings` | 检查文件是否存在或被锁定 |
| 10 | `未能读取 Codex 重试库，重试记录可能不完整。` | 客户端核心 Rust | `health/scan.rs:553` | 打开/查询 `logs_2.sqlite` 失败，加入 `warnings` | 检查文件是否存在或被锁定 |
| 11 | `Codex 重试库为空，暂无可用的重试日志。` | 客户端核心 Rust | `health/scan.rs:555` | `logs_2.sqlite` 中 `SELECT MIN(ts) FROM logs` 为 `NULL`，加入 `warnings` | 正常提示，无需处理 |
| 12 | `部分会话文件读取失败，已保留未归属记录。` | 客户端核心 Rust | `health/scan.rs:592` | `discover` 遍历或 `read_file` 读取 rollout 失败，加入 `warnings` | 重试刷新 |
| 13 | `日志量较大，单次最多读取最近 12000 轮和 20000 条重试日志。` | 客户端核心 Rust | `health/scan.rs:605` | 达到 SQLite 查询上限触发截断提示，加入 `warnings` | 正常截断提示 |
| 14 | `记录已删除，但 Codex 本地授权清理失败。` | 客户端核心 Rust | `main.rs:1018` | 删除账号已提交，但后续 `release_profile` 清理托管目录/登出失败，以 `warning` 返回 | 手动检查或清理残留 profile |
| 15 | `记录已删除，但本机快速换号缓存清理失败。` | 客户端核心 Rust | `main.rs:1020` | 删除账号已提交，但删除 `.dpapi` 缓存失败，以 `warning` 返回 | 稍后检查残留 `.dpapi` 文件 |
| 16 | `新连接已建立，但旧的本地授权清理失败。` | 客户端核心 Rust | `main.rs:1540` | 重连新 profile 成功，但清理旧 profile 失败，以 `warning` 返回 | 无需中断使用，必要时检查旧目录 |
| 17 | `已取消登录，临时授权清理未完成。` | 客户端核心 Rust | `main.rs:1562` | 取消连接登录时，5 秒内未能清完临时 profile，以 `warning` 返回 | 必要时稍后重试清理 |
| 18 | `此账号已冻结或不可用，已暂停检测。` | 客户端核心 Rust | `main.rs:452` | `local_codex_identity` 发现当前桌面邮箱对应台账中被冻结/手动不可用的账号，返回 `status: "review"` | 先解除冻结或恢复账号可用状态 |
| 19 | `仅匹配到邮箱，未返回身份 ID。无法核验身份或归属账号范围内的日志。` | 客户端核心 Rust | `ownership.rs:15`（写入 `codex.rs:750`, `main.rs:542`） | `Connected` 成功但无 `user_id`，作为降级提示保留在 `detail` / `quotaError` | 升级 Codex CLI 或重新授权 |
| 20 | `检测到运行中任务，正在等待` | 客户端核心 Rust | `quick_switch.rs:1037` | `wait_for_idle = true` 且检测到运行中任务时的等待状态提示 | 等待任务结束或手动取消 |
| 21 | `等待窗口就绪，正在复核` | 客户端核心 Rust | `quick_switch.rs:1063` | 首次启动返回超时/隐藏/未就绪后进入 `ready` 复核的步骤提示 | 等待客户端窗口加载完成 |
| 22 | `已成功切换。重复缓存未清除，请在本机授权中核对。` | 客户端核心 Rust | `quick_switch.rs:1400`（经 `L1764` 返回 `Ok({"outcome":"cleanup","message":...})`） | 桌面换号并启动验证已成功，但旧 `.dpapi` 文件删除失败 | 在本机授权页手动清理残留缓存 |
| 23 | `连接中断，正在重新核对身份` | 客户端核心 Rust | `quick_switch.rs:692` | `verify()` 首次遇到 `CONNECTION_LOST` 时推送的自动重试步骤提示 | 稍候自动重试结果 |
| 24 | `请在浏览器手动完成授权，未打开可复制授权链接` | 客户端核心 Rust | `quick_switch.rs:813` | 临时登录中自动填表失败时降级推送给前端的 `desktop-step` 提示（同通道也会转发 `PASSWORD_FIELD`/`PASSWORD_SUBMIT`/`PASSWORD_NEXT`） | 在浏览器中手动完成登录或复制授权链接 |
| 25 | `已授权，在线核验显示当前为 Free，已更新订阅状态。` | 客户端核心 Rust | `quick_switch.rs:997` | 目标账号原标记/预期为 Team，但在线核验工作区套餐为 `free` 时的降级提示 | 核对工作区是否已降级或选错空间 |
| 26 | `The application did not close in time.` | 客户端核心 Rust | `src-tauri/src/apply-update.ps1` | 自动更新脚本等待旧版主程序退出超时 | 手动关闭正在运行的账号簿窗口后重试更新 |
| 27 | `The new version did not stay running.` | 客户端核心 Rust | `src-tauri/src/apply-update.ps1` | 自动更新替换文件并拉起新版后进程未能保持运行 | 检查杀毒软件拦截或重新执行安装/更新 |
| 28 | `unknown process` | 客户端核心 Rust | `src-tauri/src/desktop_runtime.ps1` | 探测运行中的 Codex 进程无法确认可执行文件路径或命令行 | 由客户端映射为中文提示并要求重启 Codex 后重试 |
| 29 | `client updated` | 客户端核心 Rust | `src-tauri/src/desktop_runtime.ps1` | Microsoft Store 版 Codex 后台自动更新导致运行中进程映像路径已切换 | 由 `quick_switch.rs` 映射为「检测到 Codex 客户端已更新，请重启正在运行的 Codex 窗口后再试。」 |
| 30 | `无法最小化到系统托盘。请重试，或在设置中选择直接退出。` | 客户端核心 Rust | `window_behavior.rs:164` | 关闭窗口策略为 `Tray` 但创建托盘图标或 `window.hide()` 失败时弹出系统提示框 | 重试或改设为关闭直接退出 |
| 31 | `团队库访问已暂停，请在同步管理核对设备访问状态。` | 客户端同步与扩展 Rust | `device_book.rs:2193` | 本机处于 `parked`（冻结/暂停）状态时尝试使用团队账号桌面能力 | 前往同步管理核对访问状态并恢复 |
| 32 | `正在断开团队连接，请等待断开完成。` | 客户端同步与扩展 Rust | `device_book.rs:2195` | `s.leaving == true` 期间阻止使用团队账号 | 等待断开清理完成 |
| 33 | `退出团队的请求待确认，请保持联网等待处理。` | 客户端同步与扩展 Rust | `device_book.rs:2197` | `s.leave_requested == true` 期间阻止使用团队账号 | 保持联网等待服务端确认退出 |
| 34 | `本机设备合同已到期，请联系管理设备核对期限。` | 客户端同步与扩展 Rust | `device_book.rs:2199` | 本地检测到合同期限 `end <= now` 时阻断团队账号使用 | 联系 K8 管理设备确认/续期合同 |
| 35 | `团队邮箱换绑待确认，请在账号详情核对原邮箱与新邮箱。` | 客户端同步与扩展 Rust | `device_book.rs:2201` | 账号处于 `held`（远端邮箱已变但本地有已保护登录） | 在账号详情核对并确认新旧邮箱 |
| 36 | `本机邮箱与团队记录不一致，请同步后在账号详情核对。` | 客户端同步与扩展 Rust | `device_book.rs:2203` | 本地账号邮箱与团队基线 `s.base[id]` 不一致 | 先同步并在账号详情核对邮箱 |
| 37 | `服务未确认 K2 分发能力，已暂停团队访问。请核对客户端版本和同步入口的分发请求头。` (`DISTRIBUTION_REQUIRED`) | 客户端同步与扩展 Rust | `device_book.rs:2397, 1375` | 服务端返回 423 且提示升级客户端接收分发账号，客户端自动冻结(`park`)团队访问 | 核对客户端版本及反向代理是否透传 `x-account-desk-distribution` 请求头 |
| 38 | `团队库访问已冻结，配对仍然保留。` (`SUSPENDED`) | 客户端同步与扩展 Rust | `device_book.rs:2398, 1377, 3856` | 服务端返回 423 `suspended`，本机已暂存团队账号(`park`)但保留配对 | 联系管理设备解除冻结后重新同步恢复 |
| 39 | `账号簿有新改动，将在下一轮重新合并。` (`CHANGED`) | 客户端同步与扩展 Rust | `device_book.rs:32`（用于 `918, 920, 927, 941, 1616, 1827, 1834, 1845, 1857, 1860, 1878, 1882, 1888, 2423, 2520, 2528, 2542, 2557, 2574, 2678, 2789, 2809, 2819, 2847, 2882, 2888, 3036, 3186, 3681, 3691, 3885, 3890, 3979, 3987, 3995, 4012, 4041, 4118, 4135, 4138, 4145, 4251`）；`device_book/distribution.rs:60, 64, 66` | 同步或操作期间本地/远端状态变化，自动同步返回 `{"retry": CHANGED, "kind": "rebase"}` | 自动后台同步会重排下一轮；交互操作需刷新后重试 |
| 40 | `本机已被移除，已返回个人空间。` (`REMOVED`) | 客户端同步与扩展 Rust | `device_book.rs:322, 1390, 2466` | 服务端返回结构化 401 `unauthorized` 确认本机已被主设备移除，已自动断开并保留个人账号 | 通知用户已返回个人空间；如需重新加入请联系主设备 |
| 41 | `已断开团队空间，仅保留本机账号。` (`LEFT`) | 客户端同步与扩展 Rust | `device_book.rs:323, 2671, 3491, 3805, 3834, 3843` | 主动退出团队或续作断开完成，已清理配对并恢复个人编号 | 正常断开完成提示 |
| 42 | `设备合同已到期，配对已清除，本地账号已保留。` (`EXPIRED`) | 客户端同步与扩展 Rust | `device_book.rs:324, 1367, 2466` | 服务端返回 HTTP 410 或合同到期离线清理配对 | 通知用户合同到期，如需继续使用联系管理设备续期重配 |
| 43 | `无法连接设备同步服务，本机账号簿仍可使用。` (`OFFLINE`) | 客户端同步与扩展 Rust | `device_book.rs:325, 1351, 1382, 3836` | 非 sync 请求网络失败或非预期 423；降级为离线可用 | 保持离线使用本地账号簿，网络恢复后同步 |
| 44 | `同步连接建立失败，请检查网络或代理。本机账号簿仍可使用。` (`CONNECT_FAILED`) | 客户端同步与扩展 Rust | `device_book.rs:326, 1353` | 同步请求 TCP/TLS 建连失败；自动同步返回 `kind: "network"` | 检查网络/代理，离线继续使用本地账号簿 |
| 45 | `拉取团队数据超时，已保留本地记录。` (`PULL_TIMEOUT`) | 客户端同步与扩展 Rust | `device_book.rs:327, 1358, 3574` | 拉取/心跳超时；自动同步返回 `kind: "network"` | 稍后重试同步，本地记录不受影响 |
| 46 | `等待上传确认超时，下次同步会先核对服务器版本。` (`PUSH_TIMEOUT`) | 客户端同步与扩展 Rust | `device_book.rs:328, 1356` | 上传请求超时但服务端可能已落库；自动同步返回 `kind: "receipt"` | `sync_round` 会重连核对版本，避免重复提交 |
| 47 | `同步响应传输中断，下次同步会先核对服务器版本。` (`INTERRUPTED`) | 客户端同步与扩展 Rust | `device_book.rs:329, 1361, 1402` | 响应流传输中断；自动同步返回 `kind: "receipt"` | `sync_round` 会先拉取核对服务端版本 |
| 48 | `同步期间本机共享资料发生编辑，已保留新改动。` (`LOCAL_EDIT`) | 客户端同步与扩展 Rust | `device_book.rs:33, 3036` | 普通同步期间本机发生实质编辑导致 `sync_guard` 不一致 | `sync_round` 自动重算基线重试，不覆盖本机新编辑 |
| 49 | `同步网关暂时不可用，已保留本地记录。` (`GATEWAY_FAILED`) | 客户端同步与扩展 Rust | `device_book.rs:330, 1398` | sync 请求遇到 HTTP 502–504；自动同步返回 `kind: "network"` | 稍后自动/手动重试 |
| 50 | `同步操作太频繁，请稍后重试。` (`BUSY`) | 客户端同步与扩展 Rust | `device_book.rs:36, 1397` | 服务端返回 HTTP 429；自动同步返回 `{"retry": BUSY, "kind": "throttled"}` | 稍后重试或等待退避调度 |
| 51 | `团队版本持续变化，本轮同步未完成，本机改动已保留。` (`CONFLICT_LIMIT`) | 客户端同步与扩展 Rust | `device_book.rs:37, 2499` | 连续重试达到上限（6 次或 300 秒）仍冲突；自动同步返回 `kind: "rebase"` | 本地改动安全保留，稍后自动或手动再同步 |
| 52 | `退出请求待确认，将自动重试。请联网并保留另一台主设备。` | 客户端同步与扩展 Rust | `device_book.rs:3849` | 主设备退出时未能收到服务端 200 确认（网络超时/中断） | 保持联网并确保有另一台主设备后自动重试 |
| 53 | Dubias / Codex CLI 原始英文 `stderr` / JSON `reason`（截断 360 字符直出） | 客户端同步与扩展 Rust | `fingerprint.rs:224, 320, 355–374` | 非 `not logged in` / `401` / 凭据关键字的错误原样进入 `FingerprintRecord.reason`（如 `"received 0 valid samples"`, `"Timed out after 240s..."`） | 补充常见网络/超时/容量错误的中文化映射，仅在诊断详情中展示原文 |
| 54 | `疑似满载：未在等待期限内收到完整回复。` | 客户端同步与扩展 Rust | `fingerprint.rs:603` | 指纹测试超过 `TEST_TIMEOUT`（270 秒），写入 `status="overloaded"` 记录 | 稍后避开高峰重测 |
| 55 | `tauri::Error` 英文原文拼接在 `无法打开内置收件箱，请选择「浏览器打开」。{reason}` 末尾 | 客户端同步与扩展 Rust | `inbox.rs:139` | WebView2 窗口创建失败 | 将常见 WebView2 错误转中文，隐藏底层英文堆栈 |
| 56 | `暂时无法确认新邮箱能否收件：连接 Microsoft 邮箱服务超时，请稍后重试或更换邮箱。` (`PREFLIGHT_TIMEOUT`) | 客户端同步与扩展 Rust | `mail.rs:19`（用于 `mail.rs:606`, `rebind.rs:618`） | `verify_receivable` 超过 25 秒超时 | 稍后重试、检查代理或更换邮箱/手动换绑 |
| 57 | `邮箱库中没有该地址的完整凭证，无法自动预检收件；请确保能手动查收验证码。` | 客户端同步与扩展 Rust | `mail.rs:579` | `inspect_mailbox` 返回 `status="manual"`（邮箱库仅含邮箱列无四列凭证） | 确保可手动登录收件箱查收验证码 |
| 58 | `将为当前列表中选中的 {} 个账号生成两个明文 TXT 文件。...`（高危明文导出二次确认弹窗） | 客户端同步与扩展 Rust | `rebind.rs:243` | 批量换绑导出涉及明文密码/2FA/refreshToken 的必要安全提示弹窗 | 确认保存到可信目录，否则取消 |
| 59 | `open_chatgpt_page` 31 个英文状态码（`"cancelled"`, `"clicked"`, `"prefilled"`, `"continued"`, `"password_selected"`, `"password_filled"`, `"password_submitted"`, `"focus_lost"`, `"redirect_stopped"`, `"option_timeout"`, `"option_failed"`, `"otp_filled"`, `"otp_timeout"`, `"otp_field"`, `"otp_existing"`, `"otp_write"`, `"otp_missing"`, `"account_timeout"`, `"editor_timeout"`, `"pencil_stopped"`, `"target_filled"`, `"target_existing"`, `"target_failed"`, `"target_sent"`, `"target_send_failed"`, `"verify_clicked"`, `"verify_timeout"`, `"verify_failed"`, `"inbox_code_timeout"`, `"verify_existing"`, `"manual"`） | 客户端同步与扩展 Rust | `rebind.rs:570, 634–812` | PowerShell 自动换绑助手退出码/阶段状态映射，供前端展示对应引导文案 | 前端状态机必需契约（需确保前端已全量映射避免裸显英文） |
| 60 | `网络异常且本机缓存的设备合同已到期，已暂停团队访问。请联网后同步以确认最新期限。` | 客户端同步与扩展 Rust | `src-tauri/src/device_book.rs` | 临时设备本地缓存的合同到期时间已过且离线/网络失败，无法向服务端确认是否已续约 | 改为安全暂停（`park`）保留本地配对配置，联网后自动同步确认最新期限，不再永久清除配对 |
| 61 | `reqwest::Error` 英文原文（**含完整服务器 URL**）及 `HTTP {status}` 英文短语 | 客户端同步与扩展 Rust | `team/mod.rs:1075, 1077, 1239, 1251, 1287, 1295`; `team/sync.rs:387, 424, 450, 461, 536, 542, 586, 589`; `team/grades.rs:46–49` | 旧版团队请求失败直接 `{error}` / `{status}` 插值或透传服务端 `error.message` | 统一映射为中文网络/网关/鉴权提示并剥离 URL |
| 62 | `std::io::Error` / `serde_json::Error` 英文原文 (`e.to_string()`) | 客户端同步与扩展 Rust | `team/secrets.rs:95, 109, 113` | `SaveBatch::recover` / `finish` 中文件系统或 JSON 错误未转中文 | 映射为中文磁盘/配置保存错误文案 |
| 63 | `设备授权已失效，已清除本机团队访问。` | 客户端同步与扩展 Rust | `team/sync.rs:272` | 旧版团队同步验证返回包含 `"401"` 的错误，已自动 `detach` 清除团队访问 | 重新核对授权或重新加入团队 |
| 64 | 原始英文来源 / 状态码 | 客户端同步与扩展 Rust | 源码位置 | 实际触发原因 | 处理方法 |
| 65 | 原始英文 `sqlx::Error` / `io::Error` 字符串透传至 CLI stderr（`e.to_string()`） | 服务端 Rust | `backup.rs:29,53,61,83,88`、`cli.rs:220,232,244,255,263,275,321,322`、`db.rs:101,105,109,121,140,156,157,203,206,207`、`main.rs:9` | CLI 命令或迁移阶段数据库/文件操作失败时直接打印英文错误文本 | 面向服务端运维排障可接受，保留错误细节 |
| 66 | 服务端运行日志：`account-desk-server listening` / `SQLite storage` / `migration_snapshot_verified ...` / `retention cleanup failed` / `database size unavailable` / `discarding SQLite connection with an open transaction` / `team request needs attention` / `internal server error` | 服务端 Rust | `cli.rs:133,150,153,162`、`backup.rs:90`、`db.rs:48`、`routes.rs:74`、`error.rs:57` | 服务端启动、存储指标、迁移快照验证、慢请求/429/5xx 告警与异常日志 | 必要运维可观测性，保留 |
| 67 | `注意：token 只显示这一次，请立即保存。` | 服务端 Rust | `cli.rs:195` | `admin token-create` 成功创建令牌后的安全提示 | 正常 CLI 提示，保留 |
| 68 | `已撤销 user_id: {user}` / `已删除共享账号: {remote_id}` / `backup: {path}` | 服务端 Rust | `cli.rs:199, 315, 325` | CLI 管理命令执行成功回执 | 正常 CLI 输出 |
| 69 | 协议错误码：`unauthorized`(401) / `forbidden`(403) / `invalid`(400) / `not_found`(404) / `conflict`(409) / `rate_limited`(429) / `internal`(500) / `expired`(410) / `suspended`(423) / `timeout`(504) | 服务端 Rust | `error.rs:27,33,37,41,45,51,60`、`device_books.rs:370,377,421`、`turns.rs:107` | 服务端 `ApiErrorBody { error: { code, message } }` 结构化机器码，客户端按 `status` 与 `code` 分流处置（如 401 清除配对、410 过期断开、423 暂存冻结、409 冲突文案映射） | 保持与客户端状态机严格对齐；新增瞬态 `busy`(503) 可无缝触发客户端 `502..=504` 自动重试 |
| 70 | SQLite 触发器英文中止：`invalid account merge` / `immutable issuance` | 服务端 Rust | `migrations/0006_account_aliases.sql`、`migrations/0009_team_grades.sql` | 非法账号合并或非法修改已发放职级资源 `holder` 时触发 SQLite `RAISE(ABORT)`，经 `error.rs:85` 记入错误日志并返回 500 | 关键数据不变式保护，保留 |
| 71 | Axum / `tower_http` 原始英文纯文本拒绝（400/413/422） | 服务端 Rust | `routes.rs:43`（`RequestBodyLimitLayer` 256KB）、`routes.rs:52`（`DefaultBodyLimit` 5MB）、`protocol/src/lib.rs` 及各 `#[serde(deny_unknown_fields)]` | JSON 解析错误、未知字段（422）或请求体超限（413）时由 Axum 默认返回英文纯文本，非 `ApiErrorBody` JSON | 422 拒绝未知字段属安全设计（防止明文密码字段越界）；256KB 限流需扩容以适配 `MAX_OBSERVATIONS=500` |
| 72 | SSE 状态事件：`usage.changed` / `team.changed` / `snapshot.required` | 服务端 Rust | `routes.rs:460,462,473`、`workspace.rs:51` | 实时通知客户端增量失效或全量刷新 | 正常协议机制 |
| 73 | `请先在设备工作台处理待核对事项。` / `当前设备仅可查看团队归属。` / `请先保存资料，再执行团队操作。` | 前端核心 UI | `src/account-history.tsx:158-159` | 编辑器团队管理区操作受限提示 | 先保存左侧资料或在设备工作台处理冲突/待核对项 |
| 74 | `请在用量统计中接入本机日志` / `无法匹配账号的请求已计入总量。可在日志设置中查看来源。` | 前端核心 UI | `src/account-receipt.tsx:110`, `src/usage-view.tsx:137` | 未接入日志目录或存在未归属请求 | 在「用量统计 → 日志设置」接入/指定目录归属 |
| 75 | `当前分组只显示一个账号，暂无可交换的位置` | 前端核心 UI | `src/account-row.tsx:76` | 当前筛选/分组仅 1 行时拖拽手柄禁用说明 | 展开更多账号或清空筛选后排序 |
| 76 | `本地账号需先在团队空间完成同步` / `无移交权限` / `请先在团队空间处理重复账号或认领申请` / `此集群只读` / `已到最大层级` / `其他设备 · 只读` / `测试未完成` | 前端核心 UI | `src/cluster/model.ts:126,134,136,138`, `src/cluster/scene.js:1895,2063` | 账号集群节点权限、层级与移交阻断提示 | 在团队空间同步/解决冲突，或调整至合法层级与可写集群 |
| 77 | `账号库已锁定` / `解锁后显示额度` / `账号已停用` / `返回完整工作台，连接 Codex 或检测本机登录` | 前端核心 UI | `src/compact-pass.tsx:43,50,55` | 紧凑置顶卡锁库、停用或不可刷新状态提示 | 返回完整工作台解锁或授权 |
| 78 | `切换结果待核对` / `上级设备已收回当前账号。你仍可切换到目标账号，本机不会保存当前登录。` / `当前存储方式不支持快速切换。如使用系统钥匙串，请在 Codex 客户端退出登录。` / `未检测到该账号的本机桌面授权。` | 前端核心 UI | `src/desktop-access.tsx:119,127,138,156` | 快速桌面换号前置检查、存储不兼容或解除检查结果 | 按提示在 Codex 客户端退出、核对默认窗口或改用独立实例 |
| 79 | `尚未核验` / `待确认` / `待确认账号` / `待核验` / `暂无已核验额度` / `暂无额度数据` | 前端核心 UI | `src/domain.ts:11,642,660`, `src/quota-ui.tsx:40`, `src/compact-pass.tsx:24,51`, `src/account-value-view.tsx:51` | 缺少在线核验时间、手动待核验或无有效观测 | 发起授权或刷新 Codex 完成核验 |
| 80 | `检查失败` / `读取失败` / `暂无法核验` | 前端核心 UI | `src/domain.ts:15,635`, `src/local-login.tsx:8,128`, `src/quota-ui.tsx:41`, `src/refresh-report.tsx:20` | `observation.state === 'unreachable'` 或本机身份读取失败 | 检查网络与代理设置后手动刷新 |
| 81 | `账号待确认` | 前端核心 UI | `src/domain.ts:15,636` | `connectionState === 'identityMismatch'`（登录邮箱与台账不一致） | 核对账号邮箱是否已改绑或重新授权正确账号 |
| 82 | `需重新登录` | 前端核心 UI | `src/domain.ts:15`, `src/compact-pass.tsx:24`, `src/refresh-report.tsx:16` | `observation.state === 'reauth'`（Token 失效/401） | 在详情页重新授权 Codex 或重连 CLI |
| 83 | `额度用尽` / `额度不足` / `工作区受限` | 前端核心 UI | `src/domain.ts:18,656`, `src/account-value.ts:28`, `src/cluster/scene.js:54` | 5 小时窗 <10% 或周窗 <5%、额度归零或工作区被限 | 切换其他可用账号、等待重置或排查工作区状态 |
| 84 | `请先恢复归档账号` | 前端核心 UI | `src/domain.ts:493` | 归档账号禁止直接切换/授权/刷新订阅 (`desktopAccessBlock`) | 在详情页点击「恢复到账号列表」 |
| 85 | `请先核对团队换绑` | 前端核心 UI | `src/domain.ts:494` | 存在 `account.pendingEmail` 阻断桌面操作 | 先在详情页确认团队换绑 |
| 86 | `请先核对未完成的断开操作` | 前端核心 UI | `src/domain.ts:495` | 存在 `account.pendingDisconnect` 阻断桌面操作 | 先在详情页核对并清理本地关联 |
| 87 | `账号冻结中，请先解除冻结` | 前端核心 UI | `src/domain.ts:496` | 账号手动状态为 `frozen` 阻断桌面操作 | 点击「解除冻结」恢复可用 |
| 88 | `账号已停用，请先确认可用` | 前端核心 UI | `src/domain.ts:497` | 账号手动状态为 `unavailable` 阻断桌面操作 | 点击「确认可用」后再操作 |
| 89 | `账号状态待更新，请重新打开详情` | 前端核心 UI | `src/domain.ts:498` | 账号缺少 `editVersion` 字段阻断桌面操作 | 刷新快照或重新打开详情 |
| 90 | `请先保存登录密码` | 前端核心 UI | `src/domain.ts:502`, `src/ui.tsx:664` | 浏览器自动换号/自动连接 CLI 需要已保存密码 | 编辑账号补全密码，或改用快速桌面授权/手动连接 |
| 91 | `授权核验未通过，后台监控暂停` | 前端核心 UI | `src/domain.ts:544` | `account.monitorPaused` 为真（后台采样 401） | 手动刷新额度确认，若仍拒绝则重新授权 |
| 92 | `等待团队分配监控设备` | 前端核心 UI | `src/domain.ts:545` | 协同监控开启但暂无有效租约 | 等待下轮团队同步分配监控设备 |
| 93 | `断开待核对` | 前端核心 UI | `src/domain.ts:625`, `src/ui.tsx:62,922`, `src/refresh-report.tsx:14` | `account.pendingDisconnect` 非空，上次 CLI 注销未确认 | 核对远端/钥匙串状态后清理本地关联 |
| 94 | `仅匹配邮箱` / `仅匹配邮箱，身份待核对` | 前端核心 UI | `src/domain.ts:639`, `src/account-value.ts:26` | `observation.identityUnverified` 为真 | 刷新完整核验以确认用户 ID |
| 95 | `未返回额度` / `未返回额度窗口` / `缺少已核验的额度` / `缺少已核验的套餐或完整额度` | 前端核心 UI | `src/domain.ts:641`, `src/quota-ui.tsx:41`, `src/refresh-report.tsx:22`, `src/account-value.ts:27,35` | 核验成功但缺少有效额度或完整双窗口/套餐信息 | 刷新 Codex 或查看该套餐是否仅含周窗 |
| 96 | `周期已结束` / `上周期` / `限额周期结束` / `部分额度周期已结束` / `额度已过期` | 前端核心 UI | `src/domain.ts:646,648`, `src/quota-ui.tsx:13`, `src/account-value.ts:30`, `src/refresh-report.tsx:23` | 窗口 `resetsAt <= now`，本地读数已跨过重置点 | 刷新额度获取新周期读数 |
| 97 | `已提交，待核验` / `已恢复原授权` / `已切换，待清理` / `未完成` / `未记录结果` / `证据冲突` / `证据不足` / `原账号已移除` / `超载失败` / `连接失败` / `请求超时` / `轮次失败` | 前端核心 UI | `src/health-view.tsx:14-21,83,144,156-160,216`, `src/account-history.tsx:47` | 历史记录页切换结果、匹配依据与 Codex 重试失败事件状态 | 可点击未归属行手动指定账号，或据失败类型排查网络/限流 |
| 98 | `未登录 ChatGPT` / `刷新暂不可用` / `额度被拒绝` / `工作区不可用` / `登录已变化，请重新检测` / `授权未核验` / `邮箱已核对 · 待检测` | 前端核心 UI | `src/local-login.tsx:7-8,127-128,134` | 顶栏本机 Codex 桌面登录与核验异常/待检状态 | 点击顶栏重新检测或在桌面 Codex 登录/重新授权 |
| 99 | `需重新授权` / `待重新登录` / `需重新登录以读取额度` | 前端核心 UI | `src/local-login.tsx:7`, `src/quota-ui.tsx:40`, `src/compact-pass.tsx:51` | 本机桌面检测或额度槽位处于 `reauth` 状态 | 重新授权登录以恢复额度读取 |
| 100 | `只读监控暂缓刷新，保留上次数据并稍后重试。` | 前端核心 UI | `src/local-login.tsx` | 已有有效本机登录态时后台只读监控遇到瞬时失败 | 保留当前登录身份与上次有效额度，仅附加温和状态说明并缩短退避自动重试 |
| 101 | `本地关联已清理。远端授权状态仍需自行核对。` | 前端核心 UI | `src/main.tsx:1230` | 对 `pendingDisconnect` 账号执行恢复性本地清理 | 自行确认网页/钥匙串中旧会话已登出 |
| 102 | `桌面邮箱已核对。工作区授权待手动检测，旧会话能否继续尚未确认。` | 前端核心 UI | `src/main.tsx:1248` | 传统浏览器桌面换号完成后的提示 | 点顶栏「本机 Codex」核验工作区授权 |
| 103 | `请先在设置中配置 Codex CLI` / `请在设置中选择 Codex CLI 程序，无需单独登录。` | 前端核心 UI | `src/main.tsx:1314`, `src/ui.tsx:526` | 未配置 `codexPath` 时禁用指纹测试的提示 | 在设置中查找或选择 Codex CLI |
| 104 | `请等待当前操作完成` | 前端核心 UI | `src/main.tsx:1315`, `src/ui.tsx:132`, `src/cluster/scene.js:2286` | 全局 `busy` 或已有指纹/集群任务运行时的禁用原因 | 等待当前操作结束 |
| 105 | `已更新账号簿，请用新邮箱重新连接 Codex。` | 前端核心 UI | `src/main.tsx:1633` | 已绑定独立 CLI 的账号完成换绑后提示 | 断开旧 CLI 并用新邮箱重新授权 |
| 106 | `本机授权正在使用或已变化，请稍后刷新。` | 前端核心 UI | `src/main.tsx:649` | 手动 `sampleSaved` 全部返回 `applied = false` | 等待桌面操作结束或稍后重试 |
| 107 | `上传结果待确认，正在等待自动核对` / `本机改动已保留，等待自动合并` / `同步暂缓，稍后自动重试` / `连接暂时不可用，等待自动重试` | 前端核心 UI | `src/operation-status.ts:51-54` | 团队同步可重试异常状态文案 (`retryLabel`) | 保持联网等待自动重试 |
| 108 | `目标授权已提交，窗口待核验` / `启动未完成，已恢复原授权` / `已切换，重复缓存待清理` | 前端核心 UI | `src/operation-status.ts:9-10` | 桌面换号非完全成功状态码 (`submitted`/`restored`/`cleanup`) | 按提示核对桌面窗口或清理缓存 |
| 109 | `待评估` / `采集中` / `需要关注` / `供给紧张` / `建议扩容` / `待核验 Plus / Team 实时额度` / `等待有效报价` | 前端核心 UI | `src/pool-view.tsx:26,50-51,204` | 仪表盘健康度与大盘评级数据不足或容量预警 | 持续采集额度样本或按建议补仓 |
| 110 | `PriceAI 将本次数据源标记为过期，报价和库存可能已有变化。` | 前端核心 UI | `src/price-view.tsx:211` | 价格接口返回 `current.stale === true` | 稍后刷新或点击打开 PriceAI 报价页确认 |
| 111 | `本机设置无法写入，本次运行中生效。` | 前端核心 UI | `src/quick-fingerprint.tsx:45` | 快捷指纹默认配置写入 `localStorage` 失败 | 本次运行仍生效，检查本机存储权限 |
| 112 | `账号已冻结` / `账号已标记为不可用` / `请先核对断开状态` / `请先核对账号状态` / `请先授权 Codex 或核验本机登录` | 前端核心 UI | `src/quick-fingerprint.tsx:50-55`, `src/ui.tsx:130` | 指纹测试/订阅刷新前置禁用原因 | 恢复账号状态、完成核对或先授权 Codex |
| 113 | `预告时间已过 · 等待确认` | 前端核心 UI | `src/radar-panel.tsx:207`, `src/pool-view.tsx:169` | 全员重置预告时间已过尚未确认 | 等待雷达同步或刷新账号实际额度 |
| 114 | `收件箱和垃圾箱暂无可读取邮件。` | 前端核心 UI | `src/rebind.tsx` | 本地内置收件箱拉取成功但当前无可读取邮件 | 等待片刻点击刷新，或确认验证码邮件是否发往其他地址 |
| 115 | `未绑定托管 Codex` / `本机检测结果较新` / `本次跳过` / `无核验记录` / `已手动停用` | 前端核心 UI | `src/refresh-report.tsx:13-19` | Codex 刷新结果弹窗中未计入本次 CLI 有效读数的原因 | 确认绑定方式（注：桌面授权误归入未取得额度） |
| 116 | `请先确认或撤销团队修改` | 前端核心 UI | `src/ui.tsx:495` | `Editor` 中右侧团队管理区处于草稿态 (`teamDraft`) | 确认或撤销右侧团队编号/管理设备修改 |
| 117 | `换绑待核对` | 前端核心 UI | `src/ui.tsx:61` | `account.pendingEmail` 非空时的连接列徽章 | 打开账号详情确认团队换绑 |
| 118 | `本机桌面授权待解除。请结束任务并退出对应窗口，或点「解除本机授权」重试。` | 前端核心 UI | `src/ui.tsx:613` | `account.desktopRevokePending` 为真 | 退出对应 Codex 窗口后重试解除本机授权 |
| 119 | `正在断开，已暂停检查。` / `尚未确认注销结果，已暂停检查。请先核对授权状态，再清理这个账号的本地关联。` | 前端核心 UI | `src/ui.tsx:628-629` | 断开中或 `pendingDisconnect` 态的说明 | 等待断开结束或核对后点「清理本地关联」 |
| 120 | `身份待核对` | 前端核心 UI | `src/ui.tsx:64`, `src/local-login.tsx:8`, `src/refresh-report.tsx:21` | `identityUnverified` 或本机检测返回 `review` | 核对登录邮箱、用户 ID 与工作区 |
| 121 | `额度待核验` | 前端核心 UI | `src/ui.tsx:66` | 存在非空 `account.desktopIssue` | 点击刷新额度 |
| 122 | `其他账号正在运行指纹测试，仅对应账号可取消。` | 前端核心 UI | `src/ui.tsx:705` | 其他账号正在跑指纹测试时禁用本账号测试按钮 | 等待另一账号完成或切到该账号取消 |
| 123 | `请在设备工作台从团队移除，保留各设备的本地账号` | 前端核心 UI | `src/ui.tsx:775` | `account.deleteLocked` 为真，禁止在详情页直接删除 | 前往团队/设备工作台移出团队 |
| 124 | `分发账号 · 仅可使用` | 前端核心 UI | `src/ui.tsx:776` | `account.distributedReadOnly` 为真，隐藏编辑按钮 | 仅可使用/切换，不可修改资料 |
| 125 | `当前服务端不支持协同监控，暂由各设备独立检查。` | 前端核心 UI | `src/ui.tsx:892` | 团队服务端未启用 `monitorLeases` 能力 | 升级服务端或由本机独立监控 |
| 126 | `团队同步期间已暂停独立 CLI 刷新` | 前端核心 UI | `src/ui.tsx:903` | `book.devices.enabled` 开启时禁用旧独立 CLI 定时刷新 | 使用桌面授权自动监控 |
| 127 | `未选择账号，后台检查为零。` / ` 当前已关闭自动刷新。` | 前端核心 UI | `src/ui.tsx:914-915` | 后台检查范围选「仅指定账号」但列表为空，或自动刷新关闭 | 勾选需要监控的账号或开启自动监控 |
| 128 | `当前未找到 Codex CLI` | 前端核心 UI | `src/ui.tsx:930` | `book.codexPath` 为空 | 点「自动查找」或「选择程序」 |
| 129 | `无法核对 Windows 用户环境。` / `启动环境与用户环境不同。请核对启动参数，环境更新后可重新打开应用。` | 前端核心 UI | `src/ui.tsx:959,962` | 代理环境诊断 `proxyReport` 存在差异或无法读取 | 核对系统/启动代理变量后重启应用 |
| 130 | `原冻结提醒时间已过，已默认顺延 24 小时。` | 前端核心 UI | `src/ui.tsx` | 对原冻结到期时间已过的账号再次打开冻结弹窗 | 已自动预填顺延 24 小时的合法时间，避免表单被静默校验拦住 |
| 131 | `待评分` | 前端团队与设备空间 UI | `src/access-pass.tsx:112` | 账号尚无有效评分数据（`value?.kind !== 'ranked'`） | 触发一次本机/额度刷新获取评分 |
| 132 | `解锁后查看额度` | 前端团队与设备空间 UI | `src/access-pass.tsx:228` | 账号簿处于锁定状态（`locked`） | 解锁主密码后查看账号额度 |
| 133 | `正在评分…` | 前端团队与设备空间 UI | `src/access-pass.tsx:79`, `src/access-pass.tsx:228` | `awaitingScore` 为真（刷新中且尚未选定已评分账号） | 等待刷新完成（不应隐藏卡面与详情入口） |
| 134 | `当前服务使用旧版权限。...请升级同步服务以启用新权限。` | 前端团队与设备空间 UI | `src/device-desk.tsx:1001` | `!space.deviceRolesV2`，提示旧权限能力边界 | 升级同步服务启用新版权限模型 |
| 135 | `待连接` | 前端团队与设备空间 UI | `src/device-desk.tsx:1009` | 个人空间尚未配对设备同步 | 填写服务地址与开通码/配对码完成连接 |
| 136 | `团队库访问已冻结` + `本机仍已配对，个人账号可继续使用。主设备或辅助设备恢复权限后自动同步，合同到期仍将断开。` | 前端团队与设备空间 UI | `src/device-desk.tsx:1027-1028` | `space.suspended === true`，隐藏整个设备工作台 | 等待 K7/K8 恢复团队库访问权限 |
| 137 | `已确认团队换绑，请重新核验本机登录` | 前端团队与设备空间 UI | `src/device-desk.tsx:22` | `acceptEmail` 完成后本机旧登录缓存已清除，需重验 | 回到账号详情或 Codex 重新登录核验新邮箱 |
| 138 | `需升级同步服务` | 前端团队与设备空间 UI | `src/device-desk.tsx:245` | 服务端未开启 `externalDevices`，无法配置 K2 外部设备 | 升级同步服务 |
| 139 | `当前服务不支持调整其他 K8 的权限。` | 前端团队与设备空间 UI | `src/device-desk.tsx:247` | `!rolesV2`，服务端尚不支持修改其他主设备权限 | 升级同步服务至 rolesV2 |
| 140 | `降级后，这台设备将无法配对新设备或调整设备等级，未使用的配对码立即失效。` | 前端团队与设备空间 UI | `src/device-desk.tsx:248` | 将原 K8 主设备调整为非 K8 等级时的风险提示 | 确认团队仍有其他 K8 后再保存 |
| 141 | `请先恢复团队库访问，再调整权限或续约。` | 前端团队与设备空间 UI | `src/device-desk.tsx:249` | 目标设备 `d.suspended` 为真，禁用「保存权限」 | 先在设备面板点击「恢复团队库访问」 |
| 142 | `请先升级同步服务，再设置此档位。` | 前端团队与设备空间 UI | `src/device-desk.tsx:253` | 选中了当前服务端能力不支持的 K2/K6 档位（`unavailable`） | 升级同步服务或改选受支持档位 |
| 143 | `仅接收 K7 或 K8 分发的账号，不能上传或认领。` | 前端团队与设备空间 UI | `src/device-desk.tsx:253` | 选中 K2 外部设备档位时的能力受限说明 | 需上传/认领时改用 K6/K7 |
| 144 | `合同到期后仅保留本机账号。` / `保存后，此设备将获得全部团队账号。` / `生成新码后，原配对码立即失效。` | 前端团队与设备空间 UI | `src/device-desk.tsx:253` | 临时设备到期后果、K2 升档授权扩大、覆盖原配对码的必要风险告知 | 确认变更影响后再提交 |
| 145 | `访问已冻结，只能收回已分发的账号。` | 前端团队与设备空间 UI | `src/device-desk.tsx:295` | `Distribution` 中目标 K2 设备处于冻结状态，禁止新增分发 | 仅可取消勾选收回账号，或先恢复设备访问后再新增分发 |
| 146 | `待核对` | 前端团队与设备空间 UI | `src/device-desk.tsx:310` | `Distribution` 中该账号存在 `a.pendingEmail`（换绑待核对），禁用新增勾选 | 先在账号详情核对团队换绑后再分发 |
| 147 | `团队中还没有账号，请先同步本地账号。` | 前端团队与设备空间 UI | `src/device-desk.tsx:313` | K2 分发清单打开时团队库为空 | 先同步本地账号到团队再进行分发 |
| 148 | `仅本机可见` / `已通过，待确认` / `同步暂缓` / `待审批或确认` | 前端团队与设备空间 UI | `src/device-desk.tsx:384` | 同名认领任务卡片的阻断/待办状态徽标 | 展开卡片提交审批、审批他人申请或确认合并 |
| 149 | `仅本机可见 · 提交后由 K7 或 K8 审批` / `仅本机可见 · 确认合并后同步` / `等待管理设备审批` / `本机申请 · 尚未上传资料` | 前端团队与设备空间 UI | `src/device-desk.tsx:394-395` | 本地同名认领草稿与已提交审批状态提示 | 按角色点击「提交审批」「确认合并」或等待 K7/K8 审批 |
| 150 | `密码不同` / `二次验证不同` | 前端团队与设备空间 UI | `src/device-desk.tsx:412` | 同名账号本机与团队凭据存在差异 | 核对两版资料后再选择保留哪一版 |
| 151 | `当前服务仅支持本机认领。升级同步服务后可保留原管理设备。` | 前端团队与设备空间 UI | `src/device-desk.tsx:413` | `!space.retainManager`，合并同名账号无法保留原管理设备 | 升级同步服务或由本机接管管理权 |
| 152 | `请由 K7 或 K8 先合并旧记录。` | 前端团队与设备空间 UI | `src/device-desk.tsx:431` | K6 临时设备遇到旧版多条重复记录时无权合并 | 联系 K7/K8 设备先合并旧版重复记录 |
| 153 | `旧版重复` / `本机待处理` / `待认领` / `同步冲突` | 前端团队与设备空间 UI | `src/device-desk.tsx:572` | 团队账号列表行中的异常/待处理状态标签 | 点击展开或进入「处理同名账号」处理 |
| 154 | `等待重试` / `待核对` | 前端团队与设备空间 UI | `src/device-desk.tsx:59,88,131,142` | 写入运行状态日志的同步/操作重试与异常阶段 | 查看状态日志与网络状态，必要时手动同步 |
| 155 | `访问已冻结` | 前端团队与设备空间 UI | `src/device-desk.tsx:594,600,912` | 目标设备 `d.suspended === true` | 由 K7/K8 恢复该设备团队库访问 |
| 156 | `尚未联系` | 前端团队与设备空间 UI | `src/device-desk.tsx:594,600` | 设备从未上报 `d.seen` | 确认该设备已联网完成首次同步 |
| 157 | `同步异常，在线状态未知` / `等待同步，在线状态未知` | 前端团队与设备空间 UI | `src/device-desk.tsx:594` | `sync.error` 或 `sync.waiting` 为真，屏蔽所有设备在线状态 | 恢复同步或清除异常 |
| 158 | `该账号有待处理的认领` | 前端团队与设备空间 UI | `src/device-desk.tsx:627` | 账号存在未完结认领任务，暂时隐藏改号/移交/移除按钮 | 点击「查看认领」完成处理 |
| 159 | `查看最近一次同步冲突的另一版资料` / `密码或二次验证资料有差异，请核对当前团队授权。` | 前端团队与设备空间 UI | `src/device-desk.tsx:632,636` | 最近一次并发同步产生 `entry.alternative` 冲突备份 | 核对两版资料并确认团队授权有效 |
| 160 | `请升级同步服务，主设备即可直接改号或移除团队账号。` | 前端团队与设备空间 UI | `src/device-desk.tsx:640` | 旧服务端未开启 `primaryAccountControl`，主设备不能直接管理他人名下账号 | 升级同步服务 |
| 161 | `本机仅可使用已分发的团队账号。` / `暂无分发账号，请联系 K7 或 K8 在设备工作台分发。` | 前端团队与设备空间 UI | `src/device-desk.tsx:650` | 当前为 K2 外部设备（`space.external`）受限视图提示 | 联系 K7/K8 在设备工作台勾选分发账号 |
| 162 | `疑似旧冲突副本，请核对` / `资料有差异` | 前端团队与设备空间 UI | `src/device-desk.tsx:719` | 本地待同步账号带「同步冲突」标签或与团队版字段不同 | 核对差异后再决定按团队覆盖或发起认领 |
| 163 | `当前同步服务不支持团队颜色同步。` | 前端团队与设备空间 UI | `src/device-desk.tsx:812` | `!space.deviceColor`，禁用团队颜色选择器 | 升级同步服务以启用团队编号配色同步 |
| 164 | `请升级同步服务后再分发` | 前端团队与设备空间 UI | `src/device-desk.tsx:898` | `!space?.externalDevices`，分发按钮 hover 禁用原因 | 升级设备同步服务 |
| 165 | `升级同步服务后可查看设备绩效。` | 前端团队与设备空间 UI | `src/device-desk.tsx:914` | `!space.devicePass`，工牌不展示绩效汇总 | 升级同步服务 |
| 166 | `本机未配对` | 前端团队与设备空间 UI | `src/device-desk.tsx:927` | 成员工牌页未开启设备同步（`!ready`） | 点击「设置设备同步」创建或加入空间 |
| 167 | `访问已暂停` / `同步异常` / `等待自动同步` / `等待首次同步` | 前端团队与设备空间 UI | `src/device-desk.tsx:935,1035` | 顶部/连接卡片的同步降级、冻结与异常状态指示 | 冻结时由上级恢复；异常时排查网络或同步地址 |
| 168 | `当前服务端暂不支持公告` / `暂无团队公告` | 前端团队与设备空间 UI | `src/device-desk.tsx:937` | 公告按钮禁用提示（服务端未支持或无公告） | 升级服务端或等待管理员发布公告 |
| 169 | `已有有效配对码，原码仅在生成的页面可见。` / `配对码已失效或已使用。` | 前端团队与设备空间 UI | `src/device-desk.tsx:979,980` | 切换页面丢失内存中的 `issued.code` 或配对码已过期 | 点击「重新生成配对码」（原码即刻作废） |
| 170 | `原合同已过期或即将到期，已默认顺延 1 天。` | 前端团队与设备空间 UI | `src/device-desk.tsx` | 对已过期或临期临时设备打开权限/续约弹窗 | 已自动预填顺延 1 天的合法到期时间，用户可直接确认或再调整 |
| 171 | `重新登录` / `连接检查` / `人工确认` | 前端团队与设备空间 UI | `src/identity-desk.tsx:4` | 待复核页面三条异常复核队列分类 | 进入对应队列逐一复核账号 |
| 172 | `尚未上报` / `等待设备同步用量` / `尚未签发` | 前端团队与设备空间 UI | `src/member-pass.tsx:40,62,101` | 工牌未签发或设备尚未上报 7 天用量统计 | 完成配对并触发本机同步/检测后自动填充 |
| 173 | `允许手动发布账号已关闭，暂停发送凭据。` / `配置团队密钥并确认接收后生效。未配置时只同步团队状态。` | 前端团队与设备空间 UI | `src/team-advanced.tsx:27,31` | 凭据上传/接收前置条件未满足时的降级说明 | 开启「允许手动发布账号」或配置团队密钥 |
| 174 | `暂无可发放账号` | 前端团队与设备空间 UI | `src/team-desk.tsx:100` | 无未停用、未发放、非待认领的可用共享账号 | 先提供并认领新的共享账号 |
| 175 | `待认领` | 前端团队与设备空间 UI | `src/team-desk.tsx:113,212` | 共享资源尚无认领负责人 | 管理员直接认领/指派，或 K6 申请认领 |
| 176 | `未连接` / `等待连接` / `等待启用` / `等待服务端升级` / `离线` | 前端团队与设备空间 UI | `src/team-desk.tsx:174,219` | `TeamDesk` 连接、启用或服务端接口未就绪状态 | 按下方提示完成邀请加入、检查连接、启用新版团队或升级服务端 |
| 177 | `使用邀请码加入团队，已有成员可在连接设置中配置设备。` / `可检查连接设置，重新获取成员信息。` / `请联系组长或高级专员续约。个人库与历史发放记录保留。` / `由团队所有者启用职级、合同和独立共享目录。` / `当前服务尚未提供职级和合同接口。升级团队服务后，由所有者启用。` | 前端团队与设备空间 UI | `src/team-desk.tsx:190` | `!ws` 时对应的降级/阻断引导文案 | 分别按提示加入、重连、续约、启用或升级服务端 |
| 178 | `合同已过期` / `合同过期` / `暂停访问` | 前端团队与设备空间 UI | `src/team-desk.tsx:75,174,207,209` | 成员 `m.end <= now`（合同到期导致目录访问暂停） | 联系 K8/K7 延长合同（时钟偏移误判） |
| 179 | `合同过期，暂停发放。` | 前端团队与设备空间 UI | `src/team-desk.tsx:97` | 目标成员合同已过期，阻止向其发放共享账号 | 先续期该成员合同后再发放 |
| 180 | `席位已满。确认原账号不可用后可在共享管理中停用。` | 前端团队与设备空间 UI | `src/team-desk.tsx:98` | `m.cap !== null && m.held >= m.cap`，阻止继续发放 | 先将原失效账号标为不可用释放席位或调整职级 |
| 181 | `当前名单只有你。共用访问令牌的设备会显示为同一位成员。` / `尚未获取成员名单。` | 前端团队与设备空间 UI | `src/team-directory.tsx:406-407` | 已连接但仅 0–1 名成员时的身份核对警告 | 点击「核对成员身份」确认未共用令牌 |
| 182 | `连接中断，显示上次同步的目录。登录、凭据和管理操作已暂停。` | 前端团队与设备空间 UI | `src/team-directory.tsx:418` | `!team.connected`，离线只读降级提示并禁用全部操作 | 恢复网络/服务器连接后自动解除 |
| 183 | `暂无额度观测` / `待核验` / `尚无可用快照。` | 前端团队与设备空间 UI | `src/team-directory.tsx:62,83,97,558` | 无额度观测、窗口已过期或离线无缓存快照 | 在线同步并完成本机核验 |
| 184 | `已停用` / `暂无核验记录` / `未核验` | 前端团队与设备空间 UI | `src/team-hub.tsx:21,39` | 团队账号已停用或从未进行 Codex 核验 | 恢复可用状态或执行一次 Codex 核验 |
| 185 | `请私下发送给受邀人。关闭后无法再次查看邀请码，其中不包含团队密钥。` | 前端团队与设备空间 UI | `src/team-invites.tsx:70` | 邀请码一次性展示安全提示 | 立即复制发给受邀人，若需凭据另行分发团队密钥 |
| 186 | `其他成员近期选择或登录过此账号，当前任务状态未知，请核对后再继续。` | 前端团队与设备空间 UI | `src/team-usage.tsx:162` | `UsageWarning` 检测到其他成员近期选择或登录过同一团队账号 | 确认对方无运行中任务后再切换登录 |
| 187 | `暂缓使用` / `不可用` / `需重新登录` / `检查失败` / `账号待确认` / `离线缓存` / `待核验` / `工作区受限` / `额度用尽` / `等待观测` / `已标记不可用` | 前端团队与设备空间 UI | `src/team-usage.tsx:35,67-91,103-106` | `accountQuickState` / `observationStatus` 判定账号当前不可用/需复核/受限状态 | 按状态重新登录、等待重置、核验或恢复可用 |
| 188 | `服务器暂不支持登录标记，本机登录不受影响。` | 前端团队与设备空间 UI | `src/team-view.tsx:286` | `team.connected && !team.usageSupported` 能力降级提示 | 升级服务端以启用登录冲突标记 |
| 189 | `当前连接未返回完整成员名单，请检查客户端和服务端版本。` | 前端团队与设备空间 UI | `src/team-view.tsx:307` | `ready && !team.workspace && team.connected`，服务端未返回 workspace 目录 | 升级客户端或服务端以对齐协议 |
| 190 | `更换服务器或团队后，原令牌和团队密钥将不再保留。请先备份原密钥，并填写新团队的凭据。` | 前端团队与设备空间 UI | `src/team-view.tsx:493` | `switchingTeam` 为真（服务器地址或团队 ID 变更） | 备份原密钥并填写新团队令牌/密钥 |
| 191 | `保存后浏览器/应用不会再显示这份团队密钥。丢失后共享凭据无法解密，只能重新生成并分发给所有成员。` | 前端团队与设备空间 UI | `src/team-view.tsx:507` | `teamKey.trim()` 非空时的密钥防丢失警告 | 妥善备份密钥后再勾选保存 |
| 192 | `未配置团队密钥，暂不收发完整凭据。配置密钥并确认共享范围后生效。` | 前端团队与设备空间 UI | `src/team-view.tsx:525` | 启用了凭据开关但尚未配置 `teamKey` | 在「连接与团队密钥」中粘贴或生成密钥 |
| 193 | `待刷新` / `未共享额度` / `上次记录` / `尚未同步` / `未启用` / `待配置` / `未连接` / `尚未获取成员身份` / `未配置团队密钥` | 前端团队与设备空间 UI | `src/team-view.tsx:74,89,104,232,246-248,263,282` | 团队连接、额度陈旧、密钥缺失状态标识 | 完成配置、连接或刷新观测 |
| 194 | `已排除` / `待核实` | 前端团队与设备空间 UI | `src/team-workspace.tsx:181` | 发布预览中本地账号被排除、存在冲突或未解析远端关联，禁止勾选发布 | 解除排除或先核实账号关联 |
| 195 | `本机访问已清除，服务器退组尚未确认。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:222` | 仅执行 `detach` 清除本地连接，服务端仍保留成员身份 | 如需退组请联系管理员或恢复连接后执行「退出团队」 |
| 196 | `请与其他成员核对团队编号和成员编号。团队编号应相同，每个人的成员编号应不同。若使用了同一访问令牌，请分别通过邀请加入。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:369` | `ws.members.length <= 1` 时的单人/共用令牌排查提示 | 通过邀请码为各成员创建独立身份 |
| 197 | `当前角色或设置仅允许查看匹配结果。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:499` | `!canShare`（观察者/操作员角色或关闭 `shareAll`），禁用发布 | 调整角色或开启「允许手动发布账号」 |
| 198 | `无法确认全部任务状态。请检查 Codex 的其他会话与后台任务。` | 前端团队与设备空间 UI | `src/team-workspace.tsx:660` | 一键登录前提示应用无法感知所有运行中的 Codex 会话 | 人工确认无进行中任务后勾选复选框 |
| 199 | `暂无额度窗口记录。` / `在「团队设置」中配置团队密钥并启用「按需访问团队凭据」后即可一键登录，凭据不会写入个人库。` / `此账号只共享了状态，没有可用于登录的凭据。` / `一键登录需要管理员授予该账号的凭据读取权限（级别 ≥ 3）。` / `离线，状态未知` / `暂无团队标记（当前权限只读）` | 前端团队与设备空间 UI | `src/team-workspace.tsx:747,787,793-794,803,943` | 账号详情中的额度缺失、凭据权限不足、离线或只读降级提示 | 按提示配置密钥、申请 ≥3 级权限或等待联网 |

## 五、误报错、过度防御与可自适应错误修复总表（106 项全量闭环）

所有 106 项排查发现均已逐项闭环，无静默跳过。

### 5.1 客户端核心与桌面运行时（`src-tauri/src/`，29 项）

| 编号 | 级别与类型 | 原始问题 / 防御点 | 落地状态 | 修复方案与验证说明 |
| --- | --- | --- | --- | --- |
| D1-B1 | High · 过度防御拦截 | `edit_version` 包含后台同步/额度/指纹等自动更新字段导致编辑与换号频报冲突 | ✅ 已修复并验证 | 新增 `Vault::switch_version` 与字段级脏判定，后台同步更新不再打断前端编辑、换号与凭据读取 |
| D1-B2 | High · 过度防御拦截 | `resolve_outgoing` 禁止从已归档/冻结/停用的默认桌面账号切出 | 🛡️ 部分修复（保留安全契约） | 精准邮箱匹配的受限当前桌面账号允许不落缓存直接切出至健康账号；保留 `quick_switch::tests::outgoing_does_not_guess_by_previous_address_or_partial_identity` 对换绑旧邮箱 `user_id` 模糊匹配的拦截 |
| D1-B3 | High · 误报错 | `reserve_desktop()` 无条件清空 `verified_desktop` 破坏智能监控与当前桌面态 | ✅ 已修复并验证 | 保留已核验 `verified_desktop` 至新状态确立或真正登出，不再因单次跳过或 55s 内复检丢状态 |
| D1-B4 | High · 误报错 | 多无痕窗口标题（`Incognito (2)` / `无痕 (2)` / `無痕` / `Private`）无法匹配导致登录超时 | ✅ 已修复并验证 | 扩展 `desktop_switch.ps1` 无痕窗口标题正则覆盖多窗口编号及简繁英文变体 |
| D1-B5 | High · 可自适应错误 | `codex_proxy.rs` 仅设 `NO_PROXY` 屏蔽系统代理、缺 scheme 报错、空协议段/SOCKS 整体失效 | ✅ 已修复并验证 | 仅设 `NO_PROXY` 时继续读取系统代理；缺 scheme 自动补全；跳过空段并兼容 SOCKS 兜底（保留 `codex_proxy::tests` 显式环境变量优先契约） |
| D1-B6 | High · 可自适应错误 | 用量与健康扫描期间后台额度更新触发「日志来源已变更 / 账号信息已变化」 | ✅ 已修复并验证 | 改为按不可变身份签名对比而非全量账号快照，消除后台刷新引发的扫描中止 |
| D1-B7 | High · 可自适应错误 | Store 版 Codex 自动更新后旧路径失效 60s；删空目录账号仍要求 CLI 路径 | 🛡️ 部分修复（保留安全契约） | 新增 `resolve_codex_exe` 在旧路径失效时按需重发现；保留 `v2.4.0-beta.3` `codex_jobs::tests::deletion_during_a_batch_persists_and_late_samples_cannot_restore_the_row` 对删除绑定账号需有效 `codex_exe` 的契约 |
| D1-B8 | High · 过度防御拦截 | 后台锁零等待直接拒绝前台操作（`codex_jobs` / `devices` / `desktop_job`） | ✅ 已对齐并验证 | `codex_jobs` 已由主线 `v2.4.0-beta.3`（PR #62）按账号隔离解决；本 PR 全面适配 `codex_jobs::Jobs`，并保留对 `devices.lock()` 与 `desktop_job.lock()` 的 3s 有界等待 |
| D1-B9 | High · 可自适应错误 | 默认桌面已登录目标账号但 `access_token` 过期（401）且无缓存时直接报错 | ✅ 已修复并验证 | 先走受控续期再判定失败，避免不必要的强制重新登录 |
| D1-B10 | High · 误报错 | `desktop_monitor.rs::measurement` 对百分比超 100%、窗口时长和时间戳校验过严 | 🛡️ 部分修复（保留安全契约） | 对轻微 >100% 用量执行 `[0, 100]` 钳位并放宽合理窗口容差；保留 `desktop_monitor::tests::isolated_measurements_check_identity_and_windows` 对 `reset_at <= now` 的拒绝契约 |
| D1-B11 | High · 误报错 | 多处对 `auth.json` 做原始字节/精确 token 相等比较，正常续期误判为「身份变化」 | 🛡️ 部分修复（保留安全契约） | 换号与成功额度读回路径按账号身份键比对容忍正常 token 续期；`desktop_monitor.rs` 失败/`401 REAUTH` 路径严格保留 `#53` 的精确 `access_token`+`id_token` 比对，防止旧在途请求误暂停新授权（新增单测 `stale_error_never_matches_rotated_token_but_success_allows_same_identity`） |
| D1-B12 | High · 可自适应错误 | 批量导入拒收 BOM、2 列无尾 `----`、空行计上限、单填起始号、`GPT-xxx`/全角数字、大写 `OTPAUTH://` | ✅ 已修复并验证 | 自动去 BOM、兼容 2/3/4 列、空行不计 1000 行上限、自动规范全角数字/`GPT-` 前缀及大小写 `otpauth://` |
| D1-B13 | High · 可自适应错误 | 单账号编辑、归档与标签预设缺少安全自动归一化 | ✅ 已修复并验证 | 支持直接粘贴 `otpauth://` 提取 secret、自动裁剪空白与规范日期/邮箱/标签预设 |
| D1-B14 | High · 可自适应错误 | `preference == "system"` 时非白名单默认浏览器未自动回退已安装支持浏览器 | ✅ 已修复并验证 | 仅在 `system` 模式下回退探测 Edge/Chrome/Firefox/Brave（保留 `browser::tests::missing_explicit_browser_does_not_fall_back_to_default` 对显式指定浏览器的严格校验） |
| D1-B15 | Medium · 误报错 | `codex.rs` 与 `desktop_switch.rs` OAuth URL 来源白名单不一致 | ✅ 已修复并验证 | 统一两侧 OAuth 授权来源白名单（含 OpenAI/ChatGPT 官方授权域） |
| D1-B16 | Medium · 可自适应错误 | Windows 瞬态文件共享锁（`os error 5/32/33`）缺少读/删/锁重试 | ✅ 已修复并验证 | 在 `vault.rs` 统一提供带退避的 `read_retry` / `remove_file_retry` 并在授权清理、恢复备份与团队缓存清理处复用 |
| D1-B17 | Medium · 可自适应错误 | `desktop_runtime.ps1` 退出轮询过短、末尾误报 `unknown`、Store 更新误报 | 🛡️ 部分修复（保留安全契约） | 在 `#54` 二次空扫描基础上将轮询由 1.2s 延至 5.4s、修复末尾 `$empty == 1` 边界误报 `unknown` 并细分 `client-updated`；严格保留 `tools/desktop-runtime-test.ps1` 对未知 `--user-data-dir` 抛出 `unknown profile` 的安全契约 |
| D1-B18 | Medium · 过度防御拦截 | `ownership::reconcile_login` 禁止未知 `plan`/Enterprise/Edu 及 Team A↔Team B 换区 | 🛡️ 部分修复（保留安全契约） | 放宽旧记录未知/Enterprise/Edu 套餐兼容；保留 `quick_switch::tests::explicit_team_login_updates_personal_free_and_drops_old_expiry` 对 Team A→Team B 跨团队隔离的安全契约 |
| D1-B19 | Medium · 可自适应错误 | 剪贴板 `OpenClipboard` 无退避自旋 8 次易与剪贴板工具争用失败 | ✅ 已修复并验证 | 改为带退避的 20 次渐进重试，兼容 Ditto/远程桌面等剪贴板监听工具 |
| D1-B20 | Medium · 可自适应错误 | Codex CLI 10s 启动超时偏短、异常退出误报不兼容、额度查错未重试 | ✅ 已修复并验证 | 启动超时提升至 20s，区分进程异常与版本不兼容，重连后首次查额度允许短重试 |
| D1-B21 | Medium · 误报错 | `quick_switch.rs` 非 file 存储解绑报错、`desktop_snapshot` 不回退、协同跳过返 `Err` | ✅ 已修复并验证 | 非 file 存储兼容清理、快照平滑回退，并将协同监控跳过与真实失败清晰分层 |
| D1-B22 | Medium · 可自适应错误 | `~/.codex/config.toml` 含 UTF-8 BOM 导致 `file_store` 解析失败 | ✅ 已修复并验证 | 解析前自动剥离 UTF-8 BOM 并保留原始配置结构 |
| D1-B23 | Medium · 可自适应错误 | `health/scan.rs` 单文件消失中止整目录扫描、SQLite `busy_timeout` 仅 350ms、全新安装缺库告警 | 🛡️ 部分修复（保留安全契约） | 单文件瞬态消失改跳过继续、SQLite `busy_timeout` 提至 2000ms；保留 `health::scan::tests::missing_dbs_are_reported_and_never_created` 对缺失 DB 的 2 条只读诊断告警契约 |
| D1-B24 | Medium · 过度防御拦截 | `Vault::decode` 强制 `Settings::validate()` 导致跨版本升降级锁死账号库 | ✅ 已修复并验证 | 新增 `normalize_for_load()` 在加载旧/新版本库时安全钳位刷新间隔与设置值，不锁死解密 |
| D1-B25 | Medium · 主线已合入 | `main.rs` (`desktop_account`) 与 `model.rs` (`Account::observation`) 状态冲突展示 | ✅ 主线已合入并继承 | 已由主线 `v2.4.0-beta.2`（PR `#49` / `#50` / `#61`）解决，本 PR 完整继承无改动 |
| D1-B26 | Low · 误报错/英文泄露 | `compact_window.rs` 回滚遗漏与断屏异常、`autostart.rs` 路径大小写敏感、泄露英文 `tauri::Error` | ✅ 已修复并验证 | 补齐回滚复位与可用显示器回退、Windows 路径大小写不敏感比对、全部底层窗口错误转为清晰中文 |
| D1-B27 | Low · 可自适应错误 | `copy_mail_code` 拒绝带空格或短横线的常见验证码（如 `123-456` / `123 456`） | ✅ 已修复并验证 | 自动清理空白和短横线后校验数字格式再写入剪贴板 |
| D1-B28 | Low · 可自适应错误 | `desktop_switch.ps1` 邮箱输入框冲突检查未 `.Trim()` | ✅ 已修复并验证 | 比对前后对输入框文本执行 `.Trim()` |
| D1-B29 | Low · 可自适应/一致性 | `clipboard::write_image` 仅接受 RGBA、`usage_commands.rs` 死代码、`desktop_monitor.rs` 行为不一致 | ✅ 已修复并验证 | 支持 RGB/Grayscale/GrayscaleAlpha 自动转 RGBA；清理冗余/死代码并对齐监控判断 |

### 5.2 客户端同步与扩展服务（`src-tauri/src/`，29 项）

| 编号 | 级别与类型 | 原始问题 / 防御点 | 落地状态 | 修复方案与验证说明 |
| --- | --- | --- | --- | --- |
| D2-F1 | High · 可自适应错误 | 服务器地址规范化拒收省略 `https://`、尾随 `/readyz` 与 IPv6 `[::1]` | ✅ 已修复并验证 | `team/mod.rs` 与 `device_book.rs` 自动补全 `https://`、剥离 `/readyz`/`/healthz`/`/v1/device-books` 并兼容 `[::1]`，仍严格拒绝非回环明文 `http://` |
| D2-F2 | High · 误报错/可自适应 | 500/502–504/Cloudflare 520–530 误报「服务未开通或请求无效」且跳过重试 | ✅ 已修复并验证 | 映射为可重试 `GATEWAY_FAILED`；503 `busy` 映射为 `BUSY` 自动退避重试 |
| D2-F3 | High · 可自适应错误 | 显式操作（`Publish`/`Withdraw`/`Renumber`/`Distribute`/`Resolve`）不重拉重试并发冲突 | ✅ 已修复并验证 | 新增 `sync_selection_retry`、CAS 安全自动重基与 `Resolve` 采纳团队行时容忍 `intent.version` 漂移 |
| D2-F4 | High · 误报错 | `sync_inner` 已提交成功后，`distribution::refresh` 竞态失败导致整轮误报失败 | ✅ 已修复并验证 | `distribution::refresh` 改为提交后 best-effort，不推翻已成功的同步结果 |
| D2-F5 | High · 过度防御/可自适应 | 发布本地账号到团队时硬拒绝重复编号，未复用顺延分配 | ✅ 已修复并验证 | 冲突时自动分配空闲团队编号并保留本地 `s.owned` 个人编号 |
| D2-F6 | High · 误报错/过度防御 | 合同设备缓存到期后遇到单次网络瞬断被不可逆地永久清除配对 | ✅ 已修复并验证 | `expire_on_error` 改为 `park()` 暂停访问并保留配对，联网同步确认真正过期后再断开 |
| D2-F7 | High · 过度防御拦截 | K8 主设备离线/旧入口失效时点击退出导致永久死锁 | ✅ 已修复并验证 | 退出同步加 15s 超时保护；`ChangeServer` 通过 `device_revoked.notify_waiters()` 唤醒卡住的同步且允许在 `leave_requested` 期间换服自救 |
| D2-F8 | High · 可自适应错误 | Delta 增量同步回放失配时无全量快照回退导致同步永久卡死 | ✅ 已修复并验证 | 增量回放返回 `BAD` 时自动回退拉取完整快照并重建游标 |
| D2-F9 | Medium · 误报错 | `process()` 兜底分支将非权限竞态统一误报为「只有主设备可以管理配对」 | ✅ 已修复并验证 | 按具体 `Action` 拆分精确中文提示（配对管理 / 冻结权限 / 状态变化 / 兜底提示） |
| D2-F10 | Medium · 可自适应错误 | 开通码大小写敏感与配对码粘贴换行/尾随 `=` 被拒 | ✅ 已修复并验证 | `Create`/`Join` 自动清理空白、零宽字符、大写十六进制转小写并容忍尾随 `=` |
| D2-F11 | Medium · 可自适应错误 | 手动同步遇 `CHANGED`/`BUSY(429)` 未退避重试 + 颜色格式不兼容缺 `#` 或 `#RGB` | ✅ 已修复并验证 | `sync_round` 自动退避重试 `CHANGED`/`BUSY`；颜色自动补 `#` 与展开 `#RGB` 为 `#RRGGBB` |
| D2-F12 | Medium · 误报错 | CLI 公告按字节截断误报非 UTF-8 + 改号对指纹/额度变动过度敏感 | ✅ 已修复并验证 | 公告去 BOM 并精确校验 8192 字节纯文本；`checked_index_row` 按核心字段 `same_core` 校验 |
| D2-F13 | High · 过度防御拦截 | 换绑每 300ms 及确认提交强校验全量 `edit_version`，后台同步即中途打断换绑 | ✅ 已修复并验证 | 改用 `switch_version`（仅关注登录凭据与邮箱身份），并通过 `check_rebind_version` 放行无关同步更新 |
| D2-F14 | High · 误报错/过度防御 | 邮箱库解析四重陷阱（BOM 吞首行、CSV 严格 4 列、单行 GBK 拖死整库、`----` 行中断） | 🛡️ 部分修复（保留安全契约） | 自动去 BOM、CSV 允许 ≥4 列、TXT 逐行解码跳过 GBK 表头、混合文件跳过无关 `----` 行；保留 `rebind::tests::batch_csv_preserves_password_spaces_and_rejects_ambiguous_fields` 对纯歧义 CSV 的报错契约 |
| D2-F15 | High · 误报错 | 微软个人邮箱 `/me` 返回空 `mail` 误报「授权与地址不匹配」 | ✅ 已修复并验证 | HTTP 200 且 `mail`/`proxyAddresses` 均空时安全回退校验 `inbox_id` |
| D2-F16 | High · 误报错/可自适应 | 验证码正则漏匹配英文 `"code is 123456"` 且发件人漏掉 `@chatgpt.com` | ✅ 已修复并验证 | 扩展正则支持 `code is 123456` / `chatgpt code`、兜底前剔除 URL 防止误抓链接数字，并纳入 `@chatgpt.com` / `openai` 发件人 |
| D2-F17 | Medium · 可自适应错误 | `junkemail` 瞬态故障拖垮 `inbox` 正常收件 + 预检零重试锁死流程 | 🛡️ 部分修复（保留安全契约） | 新增 `folder_unavailable` 标志仅对 `junkemail` 的 HTTP 404/5xx 降级跳过；保留 `mail::tests::mail_authorization_and_message_list_are_still_required` 对畸形 200 `{}` 响应报错的契约 |
| D2-F18 | Medium · 过度防御拦截 | 邮箱输入未 `.trim()`、拒收 `\?\C:\`、记住的库文件被删/用尽体验差 | ✅ 已修复并验证 | 输入自动 `.trim()`、兼容 `Prefix::VerbatimDisk`、仅在库有效时写入记忆路径、删文件返回 `Ok(None)`、导出自动去重与同名加后缀 |
| D2-F19 | Medium · 可自适应错误 | 自动收件轮询窗口 45s 偏短且基准码预取超时误采 120s 旧码 | ✅ 已修复并验证 | 延长轮询至 90s，记录基准邮件 `id` 并将时间下限收紧为 `started - 15s` 避免采旧码 |
| D2-F20 | Medium · 可自适应错误 | 内置收件箱复焦漏 `show()`、泄露英文错、域名白名单缺微软新域 | ✅ 已修复并验证 | 复焦自动 `unminimize()` + `show()` + 失败重建、隐藏原始英文 `tauri::Error`、新增 `outlook.cloud.microsoft`/`m365.cloud.microsoft`/`proofs.live.com`/`consent.live.com`/`login.windows.net` |
| D2-F21 | High · 过度防御拦截 | 价格雷达损坏缓存永久锁死刷新、后台失败阻手动 60s、写缓存失败丢数据 | ✅ 已修复并验证 | 损坏 JSON 自动自愈清空重建、手动刷新失败冷却降至 3s、写缓存改为 best-effort、允许 ≤2 次同主机 HTTPS 重定向 |
| D2-F22 | High · 误报错/可自适应 | 重置雷达失败冷却锁死手动刷新、301/302 误报格式错、X 链接尾斜杠被拒 | ✅ 已修复并验证 | 手动失败/空结果冷却降至 3s、支持 ≤2 次同主机 HTTPS 重定向、缓存写入 best-effort、`valid_radar_source` 支持尾斜杠及 `/i/web/status/`、`/photo|video/` |
| D2-F23 | High · 误报错/过度防御 | 指纹测试拒收 Scoop/Volta/fnm Node、写坏 BOM `config.toml`、安装触发锁库 | ✅ 已修复并验证 | 互补主线 `beta.2`（`#56` 系统代理）与 `beta.4`（`#64/#65` 移除多余在线预检），本 PR 处理运行环境：扩展 Scoop/Volta/fnm/`NVM_SYMLINK` Node 发现并 `canonicalize`、`npm ci` 重试 1 次、保留 BOM `config.toml`、安装后刷新 `vault.activity()` 与网络中文提示 |
| D2-F24 | Medium · 误报错/可自适应 | 更新器将代理/TLS 错判为 `CLI_ERROR` 跳过直连回退，且空 `HTTPS_PROXY` 阻系统代理检测 | ✅ 已修复并验证 | 继承主线 `beta.2`（`#58` 无 `gh` 公开更新检查），补齐网络错误识别、忽略空 `HTTPS_PROXY`、兼容 `socks=`、排空 >16KB stderr、下载前预检 `CodexJob::Install` |
| D2-F25 | High · 误报错（破坏性） | `e.contains("401")` 子串误把含 `"401"` 的 URL/端口网络错当 401 永久清除团队配置 | ✅ 已修复并验证 | 改为 `verify_detailed()` 精确匹配 `StatusCode::UNAUTHORIZED`，彻底消除误清除 |
| D2-F26 | High · 误报错 | 按需凭据读取将 5xx/429 误报「团队授权已失效」，工作台 6s 超时偏短 | ✅ 已修复并验证 | 超时升至 15s、区分 401/403/429/5xx 精确中文提示且对 5xx 自动重试 1 次 |
| D2-F27 | Medium · 可自适应错误 | `test_connection` 未 `.trim()` 令牌，粘贴空白报错 | ✅ 已修复并验证 | `test_connection_detailed` 自动 `.trim()`，且 `test_team_connection` 在输入框留空时复用当前团队已保存令牌 |
| D2-F28 | Medium · 可自适应错误 | 团队邀请码与 Base64 密钥拒收折行空白与省略 `=` 填充 | ✅ 已修复并验证 | `team/invites.rs` 与 `team/crypto.rs` 自动剥离空白并兼容无填充 Base64 |
| D2-F29 | Low · 误报错/信息泄露 | 旧版团队网络与持久化错误直接泄露英文 `reqwest`/`io` 与完整 URL | ✅ 已修复并验证 | 新增 `team_net_error` 与 `secrets.rs` 中文错误映射，并复用 Windows 文件删除重试 |

### 5.3 服务端同步与协议（`server/crates/`，15 项）

| 编号 | 级别与类型 | 原始问题 / 防御点 | 落地状态 | 修复方案与验证说明 |
| --- | --- | --- | --- | --- |
| D5-F1 | High · 可自适应错误 | `PrepareSync` 25s 写令牌过期误报 409，同设备重试自锁阻塞全队 | ✅ 已修复并验证 | 延长写令牌窗口至 60s，且同设备重试自动续约/轮换令牌不再自锁（已由 API 集成测试覆盖） |
| D5-F2 | High · 可自适应/协议不匹配 | SQLite 瞬态锁忙返回 500，客户端误判且不重试 | ✅ 已修复并验证 | 识别 SQLite busy/locked 统一返回 HTTP 503 + `code: "busy"` + 「服务繁忙，请稍后重试。」并配置 5000ms `busy_timeout` |
| D5-F3 | High · 过度防御拦截 | 固定 120 req/min 限流拦断批量发布，未认证请求耗尽全局桶 | ✅ 已修复并验证 | 提升限流配额并按认证身份/来源隔离限流桶，未认证失败请求不再耗尽正常配对桶 |
| D5-F4 | High · 误报错/非幂等 | `RefreshCopies` 与纯撤销 `Distribute` 过严依赖全局版本误报 409；容量超限误报 400 | ✅ 已修复并验证 | `RefreshCopies` 对旧版本幂等返回 200；容量超限改返 HTTP 413（保留 `api.rs:4027` 未知注册表 ID 返回 400 契约） |
| D5-F5 | High · 误报错 | 设备改名 `Rename` 未清理已过期设备幽灵名称导致误报 409 | ✅ 已修复并验证 | 改名查重排除已过期设备，允许复用其历史设备名 |
| D5-F6 | High · 误报错/非幂等 | `Retract`/`Review`/`Claim`/`Remove`/`Suspend` 重试或并发误返 403 | ✅ 已修复并验证 | `Remove`/`Suspend`/`Retract` 等重复请求改为幂等 200，并发冲突改返精确 409 替代误导性 403 |
| D5-F7 | High · 误报错/过度防御 | 职级团队 `check` 并发报 403 回滚绩效，`publish`/`withdrawOwn`/`remove`/`activate` 非幂等 | ✅ 已修复并验证 | 补齐职级团队操作幂等语义与并发冲突区分 |
| D5-F8 | High · 过度防御/可自适应 | `POST /v1/observations` 对时钟快漂、大批量、空批次、批次单条已删与 >100% 边界过严 | ✅ 已修复并验证 | 空批次幂等返回 `accepted: 0`、容忍适度时钟偏快、钳位轻微超界用量百分比、跳过批次内已删项不连累整批（已由 API 测试验证） |
| D5-F9 | High · 误报错/协议不匹配 | 邀请 `join` 重试窗口被过期截断，重复撤销返 404 | ✅ 已修复并验证 | 保留已创建成员的幂等 `requestId` 重试成功；重复撤销邀请按幂等处理 |
| D5-F10 | Medium · 过度防御拦截 | 配对 K2（`external: true`）设备强迫合并增量记录报 409 | ✅ 已修复并验证 | K2 仅读取授权分发副本，跳过增量检查点强制合并校验（已由 API 测试验证） |
| D5-F11 | Medium · 误报错/过度防御 | 工作区重复认领报 409、重复吊销/移除报 403、清登录标记误检 `accountId` 权限 | ✅ 已修复并验证 | 补齐重复认领/吊销/移除幂等处理，清空自身登录标记放宽不必要校验 |
| D5-F12 | Medium · 可自适应错误 | 监控租约校验失败回滚整笔 `Sync`/心跳并返回 400 | ✅ 已修复并验证 | `active` 不在 `candidates` 时自动丢弃 `active` 继续调度（保留非法非 64-hex 证明格式 400 校验） |
| D5-F13 | Medium · 过度防御拦截 | `Request::Access` 禁止对已冻结临时设备续期并返模糊 403 | ✅ 已修复并验证 | 允许延长已冻结临时设备的到期时间；试图直接升为永久时返回精确 409「请先恢复设备访问，再调整为永久权限。」 |
| D5-F14 | Low · 过度防御/运维误报 | `device_setup_hash` 未做大小写/空白归一化且 `bind` 未 `.trim()` | ✅ 已修复并验证 | 配置加载自动 `.trim()` 并对 `device_setup_hash` 做小写归一化及严格 64-hex 校验 |
| D5-F15 | Low · 语义不准确 | 写队列 150s 等待超时误报 `429 请求过于频繁` | ✅ 已修复并验证 | 改返 HTTP 503 `busy`「其他设备正在同步，请稍后重试。」与真实限流区分 |

### 5.4 前端核心交互 UI（`src/`，17 项）

| 编号 | 级别与类型 | 原始问题 / 防御点 | 落地状态 | 修复方案与验证说明 |
| --- | --- | --- | --- | --- |
| D3-1 | High · 误报错/粘滞状态 | `desktopIssues` 将团队监控租约变更与瞬时失败永久粘滞为「额度待核验」 | ✅ 已修复并验证 | 区分协同跳过/瞬态错误与真实待核验，并在后续成功扫描时自动清除粘滞问题 |
| D3-2 | High · 过度防御拦截 | `RebindEmail` 因后台定时刷新推进 `editVersion` 直接锁死整个换绑流程 | ✅ 已修复并验证 | 换绑锁定与提交对齐最新 `switchVersion`，无关同步不再打断或锁死提交 |
| D3-3 | High · 过度防御/粘滞死锁 | `Editor` 读凭据失败永久锁死「保存账号」；无关字段编辑被后台同步打断 | ✅ 已修复并验证 | 凭据错误与表单保存解耦，支持内联「重试读取凭据」并允许继续保存非凭据资料 |
| D3-4 | High · 过度防御拦截 | `RebindEmail` 邮箱预检超时硬锁死「打开邮箱设置」，读邮箱库期间锁死手动输入框 | ✅ 已修复并验证 | 取消只读锁死，预检进行中或失败时仍允许点「打开邮箱设置」或直接手填新邮箱 |
| D3-5 | High · 误报错/状态丢失 | `useLocalLogin` 单次失败即抹除当前登录态并退避 15 分钟；`matchAccount` 含归档账号且拒 `userId=null` | ✅ 已修复并验证 | 保留上次有效身份并附加温和状态说明、缩短瞬态重试退避；匹配跳过归档账号并容忍缺失 `userId` |
| D3-6 | High · 过度防御/路由失配 | `CompactPass` 漏判桌面授权、`refreshManual`/`refreshOne` 静默无响应或误报缺 Codex CLI | ✅ 已修复并验证 | 放宽小窗刷新前置条件（不再因缺少历史 observation 禁用），统一桌面/CLI 刷新路由与汇总提示 |
| D3-7 | High · 可自适应错误 | `ClusterPage` 读取可选本地布局失败即阻断整页渲染且报错条无法关闭 | ✅ 已修复并验证 | 读取布局失败降级为默认布局并允许继续浏览 3D 视图，报错条支持手动关闭及重载自动清空 |
| D3-8 | Medium · 粘滞报错/误删 | `PinnedCredential` 30s 刷新偶发失败即清空邮箱密码并永久砖化窗口 | ✅ 已修复并验证 | 瞬态刷新失败保留现有已加载凭据并提供「重试」按钮，仅终态（锁定/失效/关闭）才清空 |
| D3-9 | Medium · 过度防御拦截 | `TeamControls` 编号空格锁死编辑页、无关同步打断确认、`conflict` 计入已归档重复号 | ✅ 已修复并验证 | 自动 trim 编号、仅当目标账号编号/归属变化才要求重确认、查重排除已归档记录 |
| D3-10 | Medium · 误报错/过度降级 | 单窗口套餐与刚重置短窗口误判「待核验」，桌面账号被刷新报告归为「未取得额度」 | ✅ 已修复并验证 | 区分周窗口与可用短窗口过期语义，刷新报告正确展示桌面监控已更新状态（避让 Draft PR `#49/#50` 状态覆盖逻辑） |
| D3-11 | Medium · 误删数据/崩溃 | `rebind.tsx` 收件箱刷新失败抹除验证码、无竞态保护、邮箱库无 `@` 崩溃 | ✅ 已修复并验证 | 刷新失败保留已有验证码、增加请求序号防过期响应覆盖、安全解析缺 `@` 字符串 |
| D3-12 | Medium · 缺失规范化/丢操作 | `QuickImport`/`Editor` 缺少空白与粘贴规范化，`main.tsx:perform` 静默丢弃并发操作 | ✅ 已修复并验证 | 补齐输入规范化与 `otpauth://` 引导，并发冲突弹出明确轻提示而非静默无反应 |
| D3-13 | Medium · 粘滞报错/污染 | `SwitchPrompt` 重测不清旧错、正则误锁切换按钮、`cancel` 缺异常捕获 | ✅ 已修复并验证 | 重测/复制自动清旧错、精确区分不兼容与普通提示、为 `cancel` 补齐 `try/catch` 与卸载守卫 |
| D3-14 | Medium · 误删数据/粘滞错 | `HistoryView` 刷新即清空旧记录、手动指定弹窗切换账号不清旧错 | ✅ 已修复并验证 | 保留旧列表直至新数据返回，切换下拉账号自动清空旧报错 |
| D3-15 | Medium · 过早校验/卡死 | `PriceView` 价位输入中途闪红/外链错拼旧文案；`RadarPanel` 隐藏启动按钮永锁「同步中…」 | ✅ 已修复并验证 | 价位区间改为失焦/合理范围校验并分离外链报错与报价同步报错；修复雷达初始状态防按钮永锁 |
| D3-16 | Low · 次要粘滞与误中断 | `window-frame`、`app-updates`、`quick-fingerprint`、`health-view`、`ui` 次要粘滞报错与重试缺失 | ✅ 已修复并验证 | 吐司支持点击关闭、自启/状态错误补内联重试、仅明确 `gh` 错误才提示 `gh auth login`（避让 Draft PR `#58`） |
| D3-17 | Low · 过度限制/误导 | 集群操作文案误导、归档强迫填原因、冻结过期时间被原生表单静默卡住 | ✅ 已修复并验证 | 当前账号文案改为「打开 Codex」、归档允许留空原因、冻结弹窗对过期原时间自动顺延 24 小时并提示 |

### 5.5 前端团队与设备空间 UI（`src/`，16 项）

| 编号 | 级别与类型 | 原始问题 / 防御点 | 落地状态 | 修复方案与验证说明 |
| --- | --- | --- | --- | --- |
| D4-B1 | High · 过度防御/可自适应 | 服务地址输入框用原生 `type="url"` 且不自动补 `https://`，裸域名被直接拦截 | ✅ 已修复并验证 | 新增 `src/server-input.ts`（`normalizeServerInput`）及 Node 单测，输入框改 `type="text" inputMode="url"` 并在失焦/提交时规范化 |
| D4-B2 | High · 可自适应/过度防御 | `Distribution` 弹窗对无关 `space.version` 递增直接标 `stale` 丢弃全部勾选 | ✅ 已修复并验证 | 仅当清单或所选账号变化才提示，并提供「刷新最新清单并保留勾选」原地重基 |
| D4-B3 | High · 误报错/过度防御 | `useDeviceSync` 后台心跳恢复不清 `error`，单次表单校验错把全工作台标「同步异常」 | ✅ 已修复并验证 | 分离 `syncError` 与表单局部 `error`，心跳恢复自动清 `syncError`，提示条支持手动关闭 |
| D4-B4 | High · 过度防御/可自适应 | 后台自动同步（最长 180s）禁用全工作台按钮，锁死「更换同步服务地址」自救入口 | ✅ 已修复并验证 | 区分前台交互 `busy` 与后台 `syncing`，更换同步服务地址等自救入口始终可用 |
| D4-B5 | High · 误报错/可自适应 | 同步本地账号页 `freeNumber` 漏 `s.owned` 且改号后反触发 `stale` 锁死已选项 | ✅ 已修复并验证 | 编号查重纳入 `s.owned`、实时标红冲突并允许原地「同步最新版本号」保留多选 |
| D4-B6 | High · 过度防御/可自适应 | `Access` 弹窗对过期临时设备沿用过期原时间导致原生校验静默卡住 | ✅ 已修复并验证 | 打开弹窗检测到过期/临期合同自动顺延 1 天并展示温和提示，自定义校验提示明确中文 |
| D4-B7 | High · 过度防御/可自适应 | `ClaimTask` 的 `entry.stale` 误禁「清空本组申请」且强迫 K6 撤回重来丢失审批 | ✅ 已修复并验证 | 解除无关按钮禁用，联动后端 `Action::RefreshClaim` 提供「核对最新本地资料并继续」保留审批状态 |
| D4-B8 | Medium · 过度防御/可自适应 | 配对码/开通码/邀请码/设备名未清理空白、换行、零宽字符与大写十六进制 | ✅ 已修复并验证 | 统一接入 `cleanTokenInput` 与 `sanitizeDeviceName`（已覆盖 `tools/server-input.test.mjs`） |
| D4-B9 | Medium · 误报错 | `DeviceDesk` 在线判断用本地 `Date.now()` 减服务端 `d.seen`，时钟偏差 >30s 误报全员离线 | ✅ 已修复并验证 | 改用服务端基准时间偏移对齐后再计算在线窗口 |
| D4-B10 | Medium · 误报错/过度防御 | `useDeviceSync` 对首次配对和纯建连失败也强加恐怖前缀「操作结果待确认…」 | ✅ 已修复并验证 | 仅对非幂等写操作且非「连接建立失败」的收据/断连不确定场景添加该警告前缀 |
| D4-B11 | High · 可自适应/过度防御 | （旧版团队 UI）`WorkspacePanel` 一键登录确认弹窗因无关 `revision` 刷新直接报错 | ✅ 已修复并验证 | 按目标账号凭据版本判定而非全局团队 `revision` |
| D4-B12 | High · 可自适应/过度防御 | （旧版团队 UI）团队标记编辑器因无关 `entry.version` 禁用保存且载入最新清空输入 | ✅ 已修复并验证 | 提示远程最新标记内容并允许直接「覆盖保存」或主动载入最新，不再清空输入 |
| D4-B13 | High · 过度防御/误报错 | （旧版团队 UI）粘贴他人密钥误按新密钥拦截、URL 大小写误报换团队、测试连接强迫重输令牌 | ✅ 已修复并验证 | 区分新生成密钥与粘贴已有密钥、大小写规范化后再比对 URL、测试连接允许留空复用已存令牌 |
| D4-B14 | Medium · 误报错 | （旧版团队 UI）`grades.ts` `live()` 与 `team-desk.tsx` `active()` 用本地时间判合同过期 | ✅ 已修复并验证 | 统一传入服务端 `ws.time` 判定合同有效期，消除客户端时钟快漂导致的误锁 |
| D4-B15 | Medium · 误报错/过度防御 | （旧版团队 UI）`team-usage.tsx` 将 `resetsAt === null` 的满额窗口误判「待核验 / 不可用」 | ✅ 已修复并验证 | 与 `domain.ts` 对齐，满额且未过期窗口正确识别为可用状态 |
| D4-B16 | Low · 过度防御拦截 | `access-pass.tsx` 刷新评分期间将 `account` 置 `undefined` 锁死翻卡与详情入口 | ✅ 已修复并验证 | 保留当前 `account` 引用，仅将评分徽章显示为「正在评分…」，不阻断翻卡与查看详情 |

### 5.6 严格保留的安全边界与上游契约测试

本轮修复严格遵守「只消解误报错与过度防御、不削弱任何加密/权限/隔离安全底线」原则，以下 9 项上游安全与契约测试保持 100% 原样通过：

1. `tools/desktop-runtime-test.ps1`：`Test-DesktopProfile` 对未知 `--user-data-dir` 必须抛出 `unknown profile`（仅 `desktop-local/instances/<uuid>/window` 返回 `$false`）。
2. `desktop_monitor::tests::isolated_measurements_check_identity_and_windows`：`measurement()` 必须拒绝 `reset_at <= now`。
3. `health::scan::tests::missing_dbs_are_reported_and_never_created`：缺失 `thread_history_1.sqlite` / `logs_2.sqlite` 必须只读上报 2 条诊断告警，绝不自动建库。
4. `quick_switch::tests::explicit_team_login_updates_personal_free_and_drops_old_expiry`：`ownership::reconcile_login` 必须拒绝 Team A → Team B 跨团队工作区覆盖。
5. `quick_switch::tests::outgoing_does_not_guess_by_previous_address_or_partial_identity`：按旧邮箱 `owner.user_id` 模糊匹配到的已归档/冻结/停用原账号必须拦截，绝不静默切出。
6. `mail::tests::mail_authorization_and_message_list_are_still_required`：`junkemail` 返回畸形 HTTP 200 `{}` 仍必须报错「未返回邮件列表」（仅 HTTP 404/5xx 瞬态不可用才跳过）。
7. `rebind::tests::batch_csv_preserves_password_spaces_and_rejects_ambiguous_fields`：仅含歧义 `----` 行的 CSV 仍必须报错拒绝。
8. `server/crates/server/tests/api.rs`（`Distribute` 未知注册表 ID）：向未知注册表 ID 分发仍返回 HTTP 400（容量超限返回 413）。
9. `codex_proxy::tests` 与 `browser::tests`：显式进程环境变量保持 `Source::Process` 最高优先级；显式指定缺失浏览器绝不静默回退（仅 `"system"` 模式回退）。
10. `codex_jobs::tests::deletion_during_a_batch_persists_and_late_samples_cannot_restore_the_row`：删除已绑定 CLI 的账号时仍要求有效 `codex_exe` 路径（`v2.4.0-beta.3` 新增契约）。
11. `desktop_monitor::tests::stale_error_never_matches_rotated_token_but_success_allows_same_identity`：`401 REAUTH`/失败路径严格保持 `#53` 的精确 `access_token`+`id_token` 比对，防止旧在途请求误暂停新授权。

### 5.7 与近期主线合入版本（`#36` / `#49` / `#50` / `#53` / `#54` / `#56` / `#58` / `#62` / `#64` / `#65`）的对齐关系

本分支已基于最新 `v2.4.0-beta.4`（`1340be5`）完成 rebase 对齐，确保与维护者近期修复无缝继承与互补：

- **`#53`（旧额度请求误暂停新授权）**：`desktop_monitor.rs` 失败/`REAUTH` 路径严格保留精确 token 校验，仅成功读回新额度时容忍同身份续期 token，并新增单测锁定。
- **`#54`（退出后二次扫描与配对码过期换号）**：完整继承配对码过期回归修复；`desktop_runtime.ps1` 在 `#54` 二次空扫描基础上补充延长退出轮询与末尾边界保护。
- **`v2.4.0-beta.2`（`#49` / `#50` / `#56` / `#57` / `#58` / `#61`）**：完整继承桌面状态核验、按归属设备分组、指纹系统代理与无 `gh` 公开更新检查，仅互补运行环境与代理容错。
- **`v2.4.0-beta.3`（`#36` / `#62`）**：全面适配按账号隔离的 `codex_jobs::Jobs` 与 schema 23 空号回收，保留其新增契约单测，文档同步移除旧版全局锁描述。
- **`v2.4.0-beta.4`（`#64` / `#65`）**：完整继承集群多视图/撤销重做/任务记录、换绑逐字段复制与指纹测试免多余在线预检，并让 `copy_rebind_field` 一并兼容 `switch_version` 防止后台同步打断。
