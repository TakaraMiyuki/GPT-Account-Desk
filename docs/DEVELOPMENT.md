# 账号簿开发与交接

[PR #63 的 106 项复核与回归记录](PR63_REVIEW.md) 说明 beta.4 已有保护、采纳范围及验证结果。

## 在本机开始

客户端图标源文件是 `src-tauri/icons/icon.svg`。安装前端依赖后，在仓库根目录运行 `node tools/icon.mjs`，重新生成界面使用的 PNG 和 Windows 各缩放比例使用的 ICO。卡片上的单色标志在 `src/product-mark.tsx`。

本机主工作目录为 `F:\GPT-Account-Desk`。开始前用 `git worktree list` 核对任务所在目录和分支。项目用 React、TypeScript 和 Vite 构建界面，通过 Tauri 2 调用 Rust 后端。

Windows x64 验证环境为 Node.js 24.20.0、Rust 1.100.0、MinGW-w64 与 Edge WebView2 Runtime。Node 的 `argon2Sync` 用于生成测试库。主工作目录已有独立的 `.toolchain`，同一 Git 仓库的 worktree 会自动找到它。在另一台机器上可安装 Rust、rustfmt、Windows C++ 构建工具和 WebView2 Runtime，或者将 `ACCOUNT_DESK_TOOLCHAIN` 指向已有的便携工具链。这个目录应包含 `cargo\bin`、`rustup`、`mingw64\bin`。Node、Git 和 PowerShell 需可在终端中调用。

```powershell
cd F:\GPT-Account-Desk
./tools/dev.ps1 -Task Setup
./tools/dev.ps1 -Task Dev
```

`Setup` 按锁文件安装 JS 依赖并准备 Rust 依赖。已准备好依赖时可直接运行 `Dev`。重新运行 `Setup` 前先关闭该 worktree 的开发窗口，让 Windows 释放依赖文件。开发模式支持热重载，使用 `.qa\dev-1420` 下独立的账号库和 WebView2 用户目录。开发窗口关闭后，目录仍可供下一次启动复用。

## 并行工作

本机所有附加工作树统一放在 `F:\GPT-Account-Desk\.worktrees\<任务名>`。发布、修复、评审和临时验证都遵守此规则。即使当前位于其他工作树，也要回到主仓库创建，避免在子工作树内再建一层 `.worktrees`。不要在盘符根目录或其他盘另建工作树。

先查看已有工作树、目标分支和 F 盘可用空间。已有对应工作树时，确认无人占用后直接复用。空间不足时先告知用户，未经同意不要改用其他位置或清理已有工作树。

```powershell
Set-Location -LiteralPath 'F:\GPT-Account-Desk'
git worktree list
Get-PSDrive -Name F
git check-ignore -v -- .worktrees/example
```

确认目标目录受 Git 忽略后再创建。以下示例从本地记录的 `origin/main` 创建新分支。按任务替换短目录名、分支名、基准提交和端口。

```powershell
git worktree add --no-track -b feature/example .worktrees/example origin/main
Set-Location -LiteralPath '.worktrees\example'
git status --short --branch
git log -1 --oneline
./tools/dev.ps1 -Task Setup
./tools/dev.ps1 -Task Dev -Port 1421
```

并行任务各用独立的工作树和 Vite 端口。依赖、构建产物和 `.qa` 测试数据保留在各自的工作树内。主仓库中的 `.worktrees` 包含独立的 Git 工作树，清理构建缓存时不要删除该目录。

### 合并、发版和清理前

按[改动清单](CHANGE_CHECKLIST.md)逐项复核。在包含检查工具的工作树根目录运行以下命令。

```powershell
node tools/change-checklist.mjs --all
git status --short --branch --untracked-files=all
git diff --cached --stat
```

先确认改动归属。同一文件被不同任务修改时逐块核对，单独暂存本任务的部分。提交前检查 `git diff --cached`，提交后用 `git show --stat` 核对范围。查看其他工作树时，在对应目录重复检查 Git 状态和差异。

在包含本轮全部功能的候选分支上运行 `node tools/change-checklist.mjs --check --details`，记录需要复核的文件和有意暂缓的项目。按下文执行行为测试和共享客户端验收。工作树清理前先核对独有提交和未提交文件的保留位置。

## 团队公告回归

`node tools/announcement-test.mjs` 在 Edge 中使用模拟数据检查 K8 和普通成员的只读视图、历史版本、最小窗口、中文排版、图片放大、外部图片拦截，以及跨批次搜索第 161 条公告。准备好本机调试服务端和桌面候选版后，用以下命令验证 K8 命令行预览和发布、5 MiB 图片分块上传与读取、旧版纯文本、Markdown 和重连。两台模拟设备都会直接调用原来的发布、上传、置顶和撤回命令，确认桌面接口拒绝这些操作。全部使用回环地址和隔离模拟账号。

```powershell
. ./tools/rust-env.ps1
cargo build --manifest-path server/Cargo.toml --locked
./tools/dev.ps1 -Task Build -SkipDeploy
$env:QA_ANNOUNCEMENT_ONLY='1'
try { node tools/team-pair-smoke.mjs } finally { Remove-Item Env:QA_ANNOUNCEMENT_ONLY }
```

在同一个场景中另设 `ACCOUNT_DESK_SMOKE_PEER` 指向 v2.4.4，在 dev.26 及以上服务端核对旧设备能同步账号，但同步和心跳都收不到公告或摘要。脚本随后用新版程序打开同一份模拟库，验证原配对可接收最新图文公告并补看历史。另一次只设 `ACCOUNT_DESK_SMOKE_SERVER` 指向 dev.24，核对纯文本发布与图文升级提示。若同时将 `ACCOUNT_DESK_SMOKE_UPGRADE_SERVER` 指向新版服务端，脚本将在同一个模拟库中升级，核对最后一条公告、已读状态和新公告发布。每次均使用独立模拟库，运行后清除环境变量。

## 同名账号回归

`node tools/device-workbench-test.mjs` 覆盖 112 组模拟账号的筛选、勾选、人工核对和确认。运行 `node tools/observation-test.mjs` 检查本机登录标记。Rust 测试 `device_book::duplicates` 验证原始标识、加密账本、过期清单、并发任务和重新配对。

准备好桌面候选版及本机测试服务端后，用以下命令在两个隔离的模拟库中验证枢纽选择与筛选、同名覆盖、编号冲突和撤回、过期记录隔离，以及首次配对、后续同名记录的批量合并、退出与重新加入。仅使用回环地址。

```powershell
$env:QA_PUBLISH_ONLY='1'
try { node tools/team-pair-smoke.mjs } finally { Remove-Item Env:QA_PUBLISH_ONLY }
$env:QA_DUPLICATES_ONLY='1'
try { node tools/team-pair-smoke.mjs } finally { Remove-Item Env:QA_DUPLICATES_ONLY }
```

## 运行验证

Windows 桌面回归需要 PowerShell 7（`pwsh.exe`）。桌面验收、更新、双设备配对和旧版客户端烟雾脚本默认通过 `tools/qa-desktop.ps1` 在独立的 Windows 桌面运行。测试程序和重启后的窗口都留在该桌面，不切换当前桌面。隔离失败会终止测试。运行日志保存在 `.qa/DeskQA-*/output.log`，截图和模拟库仍在原测试目录。可用 `./tools/qa-desktop-test.ps1` 核对隔离与错误回传。

```powershell
./tools/dev.ps1 -Task Check
./tools/dev.ps1 -Task Build
./tools/dev.ps1 -Task Smoke
```

- `Check` 构建前端、检查 Rust 格式并运行 Rust 测试。首次原生构建可能需要数分钟。
- `Build` 生成 `src-tauri\target\release\account-desk.exe` 和 `WebView2Loader.dll`。运行时两者放在同一目录。
- `Smoke` 依次在隔离库运行 Team、CodexSafety、Fingerprint、Update、Editor、Compact 和 Cluster，支持 `-SkipClipboard` 和独立端口 `-Port`。截图、模拟库和各阶段日志位于 `.qa\desktop-*`。单独运行 `desktop-smoke.ps1` 默认执行 Team。

### 本机客户端验收

共享便携版的 `.env.client.local.json` 仅放在主工作区，格式为 `{"executable":"F:/Apps/Account Desk/Account Desk.exe"}`。旧工作树如有同目标配置，将其改名为 `.env.client.local.json.disabled` 留存。独立工作树运行 `Build -SkipDeploy`，不要把其产物复制到共享安装目录。

1. 先用 `./tools/dev.ps1 -Task Status` 看安装哈希、上次交付快照、当前产品源码是否匹配和需核对的文件。磁盘程序可能已更新，正在运行的进程仍加载上一版。到「设置 → 应用更新」核对构建号（启动时 SHA-256 前 12 位）。同版本号不能代替这一步。
2. 用 `git worktree list` 和各工作树的 `git status --short --branch` 核对并行开发，包含未跟踪的新文件。将本轮要交付的改动整合至主工作区，记录暂缓的分支、功能、冲突及测试。脚本不会自动合并其他工作树。运行 `./tools/dev.ps1 -Task Check`、`node --test tools/*.test.mjs` 和 `./tools/client-delivery-test.ps1`（后者需要已有构建）。
3. 主工作区 main 的 `./tools/dev.ps1 -Task Build` 持有安装目录的独占文件句柄。源码快照覆盖 src、src-tauri、tools、.cargo 及前端构建入口与配置，包含 Git 未忽略的新文件，不改变真实暂存区。首次交付、缺少记录、历史不连续或上次未提交文件有变化时，先检查提示中的差异。可用 `git diff 上次快照 当前快照 -- src src-tauri tools` 核对，确认已保留需要的改动后，使用本次提示的 `-ReviewedDelta` 值重跑。不要自动填入该值。该值绑定安装文件和两次快照。
4. 程序与加载器复制到独立候选目录，顺序跑 Team、CodexSafety、Fingerprint、Update、Editor、Compact、Cluster，默认跳过真实剪贴板。每个场景校验运行中的完整程序哈希。测试后重新核对源码和安装文件，备份到 `backup-before-local-*`，替换后再次核对。`.qa/client-delivery` 保存以程序哈希命名的本机记录和可回放的源码补丁，清理测试数据时保留。回退须先正常退出并核对原始备份。
5. 仅验收时使用 `Build -SkipDeploy` 和 `Smoke -SkipClipboard`，不替换、不重启。记录候选程序和已安装程序各自的哈希、运行状态、覆盖及未覆盖场景。若使用旧分支脚本、手动复制、应用内更新，文件锁无法保证这些操作也遵守交付流程，须重新核对。验收只对当时的程序和源码有效。

仅需要构建产物时运行 `./tools/dev.ps1 -Task Build -SkipDeploy`。未配置本机路径时，Build 只生成产物。Build 和 Smoke 都支持通过 `CARGO_TARGET_DIR` 指向独立的 Cargo 构建目录。

```powershell
./tools/desktop-smoke.ps1 -Scenario DefaultLogs
./tools/desktop-smoke.ps1 -Scenario LivePrice
./tools/desktop-smoke.ps1 -Scenario Update
./tools/desktop-smoke.ps1 -Scenario UpdateLive
./tools/desktop-smoke.ps1 -Scenario Team
./tools/desktop-smoke.ps1 -Scenario Editor -SkipClipboard
./tools/desktop-smoke.ps1 -Scenario Cluster -SkipClipboard
./tools/desktop-smoke.ps1 -Scenario Performance -Port 19748 -SkipClipboard
./tools/desktop-smoke.ps1 -Scenario PerformanceLarge -Port 19752 -SkipClipboard
node --test tools/cluster-texture.test.mjs
node tools/cluster-team-test.mjs
node tools/hints-test.mjs
./tools/desktop-smoke.ps1 -Scenario Fingerprint
./tools/desktop-smoke.ps1 -Scenario Rebind
./tools/update-smoke.ps1
./tools/update-smoke.ps1 -SimulateFailure
./tools/desktop-smoke.ps1 -Scenario CodexSafety -SkipClipboard
./tools/desktop-switch-smoke.ps1
./tools/switch-guard-test.ps1
./tools/desktop-runtime-test.ps1
node tools/edge-email-smoke.mjs
```

`Performance` 用 150 个模拟账号测量卡片与表格勾选、滚动、排序保存和账号集群缩放。`PerformanceLarge` 用 450 个账号执行同样的操作。脚本会把截图和 `performance.json` 写入本次运行的 `.qa/desktop-*`。比较前后版本请在同一台机器上串行运行，保持账号数量、窗口大小和缩放一致。详见[桌面性能验证](PERFORMANCE.md)。

悬停提示由 `src/hints.tsx` 统一控制。简短说明使用 `data-hint`，多字段摘要使用 `data-hint-heading`、`data-hint-rows`（键值对数组的 JSON）和可选的 `data-hint-note`。图标按钮保留可访问名称。提示内容只使用可公开展示的字段，避免写入凭据。`node tools/hints-test.mjs` 使用 Edge 验证键盘焦点、禁用控件、滚动、弹窗、SVG 和集群的 Shadow DOM 切换。

`Cluster` 在模拟库中验证账号球的额度、视角复原、拖入冻结、批测确认范围和锁库后布局恢复。批测在发送前取消。`cluster-team-test.mjs` 使用 Edge 和三台模拟设备验证同图展示、K8 移交确认与 K6 只读范围，命令只记录在测试页面内。测试还会检查收到托盘后再次启动能否恢复同一窗口。集群规则、队列和坐标默认保存在本机加密库，团队归属继续通过现有同步命令变更。

同步服务数据库迁移到第 19 版后会声明 `clusterLayouts`。在集群目录开启「共享本机布局」后，下一轮团队同步会上传按设备加密的子集群名称、规则、层级和名下团队账号的相对坐标。关闭共享会在下次同步中移除本设备的服务端副本。单设备密文上限 48 KiB，团队布局响应上限 512 KiB。个人账号、批量队列及视角保留在本机。

用 PowerShell 7 运行换号脚本测试。`desktop-runtime-test.ps1` 使用 Windows 参数解析器和模拟进程检查系统通知、默认窗口、独立实例、短暂的启动重叠和多个默认进程。快速切换与「退出并自动登录」共用窗口筛选逻辑。默认实例通过程序包别名启动，`--user-data-dir` 和 `CODEX_ELECTRON_USER_DATA_PATH` 同时指向 `%APPDATA%\Codex\web\Codex`。独立实例继续使用各自的 `desktop-local\instances\<账号 ID>\home` 和同级的 `window`。更新 Codex 后复测时，用空白的测试目录核对两种启动顺序是否只有一个默认窗口，并验证独立窗口仍可单独打开。

`desktop-switch-smoke.ps1` 用模拟控件检查无套餐标记的团队名称、个人空间排在首位、只剩个人空间、选项不可用及多窗口场景，还会验证邮箱验证码单框、分格、页面变化与手动输入保护。Rust 测试覆盖重新授权时同一用户从团队切换至个人工作区、拒绝不匹配的身份及旧订阅状态清理。`edge-email-smoke.mjs` 在 `.qa` 使用独立 Edge 配置和本地模拟表单，先后打开两个 InPrivate 窗口，验证只有新窗口提交模拟邮箱、测试密码和带前导零的模拟验证码，覆盖邮箱首次输入后和密码框聚焦时重建控件的情况。可在命令末尾指定 Edge 可执行文件路径。

脚本按毫秒输出耗时。`handoff` 从启动 PowerShell 到请求打开新窗口，`form` 从该请求到本地表单收到邮箱，`total` 覆盖两段。性能对比建议在同一台机器连续运行三次，取 `total` 的中位数。这些耗时不包含真实网络授权、验证码和额度查询。

`DefaultLogs` 验证从模拟的默认 Codex 目录导入。 `LivePrice` 访问 PriceAI 官方数据源，需要联网。`codex-login-smoke.ps1`、旧 Offline 中涉及独立 CLI 的断言仅适用于历史构建。旧版升级回归脚本 `windows-smoke.ps1` 和 `quota-smoke.ps1` 需额外提供相应的历史可执行文件。

`Team` 在页面内模拟授权与额度响应，用 `tools/team-mock.mjs` 启动本地 HTTP 模拟团队服务器（端口为 `-Port + 1`），用模拟账号验证旧配置隔离、工牌翻面、个人绑定和配对确认。检查本机资料未被覆盖、后台未请求密文、个人操作未上报标记或额度。

`Editor` 验证旧库打开、跨账号标签预设及删除、账号标签移除、UTF-8 字节上限、旧长标签移入备注、键盘和拖动优先级、独立指纹列、窗口缩放、悬浮层、备注位置、改密与换邮历史。双客户端脚本另测管理设备名、团队编号颜色预览、跨设备登录标记与退出后清除、个人编号恢复、团队改号、管理移交和操作设备归属。

`Archive` 验证取消归档、原因多选、组合筛选与搜索、重新解锁和恢复账号。

`Fingerprint` 和 `Rebind` 使用模拟指纹结果和换绑页面响应。前者还会验证无独立 CLI 连接时的指纹入口、订阅来源、日历按钮的天数和颜色边界、无本机授权时展示团队订阅来源、单账号订阅刷新、切换弹窗取消与确认，再检查快捷设置、长按单账号测试、短按取消、整块填色动效、批量测试默认跳过 Free、全选、清空及按勾选清单执行，同时验证打开和关闭账号详情时指纹提示的倒计时保持连续。指纹工具的版本、传递依赖及完整性校验值记录在 `src-tauri/src/fingerprint_runtime/package-lock.json`。实际使用时需要 Node.js 22+ 和随附的 npm，每次启动账号簿后首次运行指纹测试会通过 npm 公共仓库安装锁定依赖。

指纹集成测试要求 Node.js 和 npm 能下载锁定的 Dubias 依赖。测试构造模拟授权，使用真实评分库，由本机模拟服务核对 3 次请求的访问令牌、工作区、模型和推理强度。测试不读真实登录、不发起线上模型请求，默认 Check 跳过它。

```powershell
. ./tools/rust-env.ps1
cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked authorized_detector_loopback -- --ignored
```

### Codex 任务与本地操作

`src-tauri/src/codex_jobs.rs` 负责登记运行中的任务。账号按本地 UUID 区分，不能用编号或邮箱代替。登记时短暂持有互斥锁，命令在网络请求和本地清理期间只持有自己的任务凭据，返回、报错或取消后自动释放。以下范围只描述 Codex 任务之间的冲突。

|操作|保护范围|
|---|---|
|删除记录、清理旧版关联|目标账号。保留目录独占、团队权限、待断开和独立实例检查。|
|手动刷新、监控和订阅|按账号和任务种类去重。已保存授权的额度请求最多并行 4 个，订阅 2 个。默认登录另行检测。自动请求检查监控范围和团队租约。换号或交互授权优先登记，只中止相关账号的额度和订阅读取，等已开始的写入收尾。指纹测试、删除与凭据变更仍受保护。|
|单次和批量指纹|共用 8 个位置，每账号并行 3 组挑战。可与同账号只读额度及订阅查询并行。批量取消只影响该批次。|
|授权、切换、独立实例|交互式登录共用浏览器。仅变更默认桌面时占用默认桌面锁。切换保护切出账号，授权可转到后台。|
|清除缓存、解除独立实例、撤销本机授权|保护目标账号。涉及默认桌面的撤销另外保护桌面。取消按请求 ID 登记。|
|恢复备份、安装更新|变更整库或退出程序前独占。选择和解密备份、下载更新包期间不占用账号任务。|

普通编辑、导入、归档、设置和导出备份不经过这套任务登记。归档与冻结等操作仍需遵守已有的账号库、团队权限或设备同步约束。冻结后的授权清理独立执行。不要把设备同步锁、桌面进程锁或前端防重复提交开关当作同一把锁。

授权流程见 codex.rs。回调仅监听回环地址，校验 Host、路径、唯一 state 和 PKCE。仅用户发起的切换或实例恢复可尝试续期。监控、手动刷新和指纹测试不续期。Rust 负责 HTTP 请求，评分脚本接收挑战回复，不接收授权。更新 lmfpd 时需一起核对锁文件、内部模块路径和回环集成测试。

默认桌面换号时，窗口暂不可读会在 350 和 900 毫秒后各复查一次。身份核验连接中断或未指定 Retry-After 的 502、503、504 可补查一次。401、限流、真实活动任务和身份不匹配不走该重试。禁止自动重复退出、启动、提交授权和付费指纹请求。

### Codex 联动回归

先完成 `Check` 和 `Build`。下列测试使用独立的 `.qa` 模拟库，按顺序运行。`-SkipClipboard` 跳过对系统剪贴板的操作。若设置了 `CARGO_TARGET_DIR`，把 `$client` 指向该目录的 `release\account-desk.exe`。`Empty` 场景要求能保留显式空字符串的 PowerShell 7.5 或更高版本。

```powershell
$client = 'src-tauri/target/release/account-desk.exe'
./tools/switch-guard-test.ps1
node --test tools/*.test.mjs
node tools/observation-test.mjs
./tools/desktop-smoke.ps1 -Executable $client -Scenario Fingerprint -Port 29870 -SkipClipboard
./tools/desktop-smoke.ps1 -Executable $client -Scenario CodexSafety -Port 29871 -SkipClipboard
```

- 窗口保护测试只载入 PowerShell 脚本中的任务判断函数，输入模拟控件。桌面切换测试停在取消或拦截分支，不执行真实退出。无法用这些样例证明所有隐藏任务已结束。
- 指纹桌面场景模拟返回值，验证批量选择、通知、订阅和锁库。CodexSafety 用隔离库检查旧入口退役、并发与取消。真实浏览器授权、线上额度和模型兼容性需要另行验收。
- 旧版使用模拟 app-server 的脚本不能证明账号授权链路有效。不要将这些模拟程序配置为真实登录工具。

设置 `$env:QA_LEGACY_CONFLICT_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，验证旧版同步冲突副本能关联到同邮箱的已归档团队记录，且查看提示不会改变账号 ID 或团队成员关系。测试接着只删除模拟的个人副本，重启模拟客户端并再次同步，核对原个人编号可复用、团队账号及团队归档状态未变。最后由管理端恢复并同步，核对另一端已清空归档时间和原因。运行完毕后清除该变量。`node tools/observation-test.mjs` 还会验证同邮箱匹配不唯一、没有标签、待核对邮箱或暂停同步时不作推断。

双端专项回归（QA_*_ONLY）默认两台设备都用候选构建。设置 `$env:ACCOUNT_DESK_SMOKE_PEER` 为另一份可执行文件的绝对路径，可让设备 B 使用旧构建，仍使用 `.qa` 下的模拟账号、登录和 WebView 数据。分别设置 `QA_DELTA_ONLY=1`、`QA_CONFLICT_ONLY=1` 运行 `node tools/team-pair-smoke.mjs`，检查增量上传、响应丢失和冲突保留。测试后清除场景变量和 `ACCOUNT_DESK_SMOKE_PEER`。同一候选构建可另设 `QA_STABILITY_ONLY=1` 检查连续编辑、离线重启和恢复同步。

设置 `$env:QA_QUEUE_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，在第一笔移交等待上传时提交第二笔，切换页面后核对两台设备的归属、事件条数，并验证过期的归属选择不能覆盖新归属。运行其他场景前清除该变量。

设置 `$env:QA_LEAVE_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，将两个账号移交给第二台模拟设备，让它退出团队。第一台设备连续同步两次，核对两个账号均为空闲、首次来源不变、每个账号只新增一条退组记录，并在账号历史中检查归属变化。运行其他场景前清除该变量。

设置 `$env:QA_CONFLICT_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，验证两台模拟设备并发修改同一账号的备注后不会增加个人记录，并检查团队详情中的冲突资料仅在本机可见。运行其他场景前清除该变量。

设置 `$env:QA_RENAME_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，检查 K8 在设备工作台修改下级设备名称、对端心跳刷新、权限与账号归属保持不变，以及旧名称和同级改名被拒绝。运行其他场景前清除该变量。

设置 `$env:QA_REBIND_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，在同一候选构建的两台模拟设备上分别换绑同一账号。检查重新加载后仍能核对邮箱、返回上一步、确认保留本机邮箱，并验证另一端同步后收到所选地址。运行其他场景前清除该变量。

设置 `$env:QA_ANNOUNCEMENT_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，在隔离双端模拟库测试公告预览、K8 权限、自动弹窗、本机关闭、重新查看与重连收取最新公告。运行其他场景前清除该变量。

运行 `node tools/observation-test.mjs` 验证多设备额度汇总、空读数撤销登录徽标和更新提醒到期。桌面 Offline 场景还会在模拟库内验证本机刷新、退出登录和历史账号筛选。DefaultLogs 验证移除再接入默认目录会同步恢复历史记录。

### 双客户端回归

在候选构建完成后，设置 `$env:QA_ISSUES_ONLY='1'` 并运行 `node tools/team-pair-smoke.mjs`。两份模拟库使用相同的内部标识和不同邮箱，验证「同步问题」中的冲突原因、按团队资料同步、作为独立账号新增及退出后恢复个人编号、邮箱和登录关联。运行后清除该变量。另设 `QA_PUBLISH_ONLY=1` 可检查同批版本变化与成功新增的逐项回执。

配对只接收团队记录。A 同步两个账号，B 发起同名认领、取消、重新发起并重启后，核对 A 没有申请记录且仍可管理账号。K7 直接确认合并，K6 提交审批并获批后确认合并，K2 只能使用已分发的账号。设置环境变量 `QA_DISTRIBUTION_ONLY=1` 可单独验证三台设备的分发、收回、冻结及升降级。该场景在隔离目录模拟默认登录，检查部分收回后的切出提示、工作区变更拦截和旧换号请求拒绝。Rust 用例 `k2_withdrawn_desktop_can_only_switch_out_without_caching` 使用模拟窗口验证授权替换、失败恢复和缓存隔离。设置环境变量 `QA_LEGACY_CLAIMS=1` 可模拟没有直接合并能力的协议 2 响应。回归还核对退出和停止同步后两端原始 ID、不同个人编号、备注、凭据是否恢复。运行 `node tools/device-workbench-test.mjs` 检查四种角色和旧库合并交互。手动验收请从「账号枢纽 → 同步本地账号」开始。

在仓库根目录运行。服务端是 `server/` 下独立构建的 Rust 工作区。测试自动在 `.qa/pair-*` 分配本地数据库、临时设备、模拟账号库和独立端口。两个桌面实例通过本地服务验证同一人多设备配对、K8 相互调整权限、K7 跨设备改号、K6 名下账号管理、唯一编号、认领审批、额度隔离、合同到期、主动断连、主设备移除和重新配对，并检查个人账号 ID 与编号恢复，不会实际切换 Codex。先运行 `Build -SkipDeploy` 以确保桌面程序对应当前源码。非默认构建目录可用 `ACCOUNT_DESK_SMOKE_SERVER` 和 `ACCOUNT_DESK_SMOKE_CLIENT` 指定两个可执行文件。

完整回归会用 Cargo 生成同一源码的 Rust 测试程序，限于 `.qa/pair-*` 中的模拟库。该程序只模拟桌面额度的上游响应，经过 `monitor_desktop` 核对身份、保存读数，再由团队同步传递登录标记和额度。命令行改号仍调用候选版。用专项回归验证候选程序或混合版本，完整回归不要指定旧版设备 B。

```powershell
. ./tools/rust-env.ps1
cargo build --manifest-path server/Cargo.toml --locked
./tools/dev.ps1 -Task Build -SkipDeploy
node ./tools/team-pair-smoke.mjs
```

运行 `node tools/observation-test.mjs` 检查自动调度。用 PowerShell 设置 `$env:QA_MONITOR_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，可单独验证两个模拟库同时申领同一任务、非持有者禁止自动查询、新身份缺少固定出口时拒绝手动查询、监控移交与恢复、禁用后的接管和设置页面。测试先确认仅保存授权不会申请任务，再用 Rust 测试程序和隔离的模拟主窗口验证同账号监控移交。执行完整配对回归前清除该环境变量。

运行 `node --test tools/egress-policy.test.mjs` 和 `node tools/identity-panel-test.mjs` 核对旧账号、缺授权、缺出口、清除出口和恢复全局设置时的提示。Rust 单测用合成授权、临时目录和模拟窗口检查浏览器参数、授权失败、排队期间变更配置、迟到样本与换号回滚。以上检查不连接真实代理，也不验证公网 IP。

`upstream::tests` 验证从 HTTP 响应解析秒数和日期格式的等待时间、同一账号多个等待期取最长、不同账号互不影响。指纹测试使用本机模拟服务返回 401、403 和 429，核对第一项失败后不再发出后续请求。桌面换号模拟测试验证限流期间保留原窗口和原授权，允许主动清理缓存。

为双客户端脚本设置 `QA_LOST_REPLIES=1` 可在本机模拟服务提交后丢失响应，检查创建、加入、首次同步和主设备退出能否恢复。

`Update` 场景用模拟响应检查更新界面。`UpdateLive` 在模拟库解锁后，验证真实的后台版本检查，不执行安装。有 gh 时实际请求调用 `gh.exe api --hostname github.com`；缺少 gh、未登录或调用失败时回退为匿名 HTTPS 读取公开仓库的 `releases.atom`，并从 `github.com` 下载发布附件（不经过匿名 GitHub API 限额）。「接收 Beta 版本更新」由本机偏好控制，未选择时沿用当前安装版本的通道。关闭时使用最新正式发布，开启时从最近 50 条发布中按 SemVer 选择更高的正式版或标记为预发布的 `vX.Y.Z-beta.N`，忽略草稿、服务端标签和其他预发布类型。安装时重新检查版本并校验附件 SHA-256。优先使用 GitHub CLI 标准安装目录，也可在绝对 PATH 目录中查找。客户端未显式配置 HTTPS_PROXY 时会尝试使用 Windows 手动代理；仅在本机回环代理下尝试直连重试。公开源仅在订阅列出的版本中选择，使用随版本发布的 SHA256SUMS-vX.Y.Z.txt 验证安装包。显式设置 HTTPS_PROXY 时不改变路由。程序不会传递 GH_TOKEN 或 GITHUB_TOKEN 给更新子进程。

通过 `gh auth login --hostname github.com` 登录有私有仓库访问权限的账号后，可运行以下真实网络测试。它们读取最新版本、下载附件，并在临时目录校验解压，不会安装或重启客户端。

```powershell
. ./tools/rust-env.ps1
cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked updater::tests:: -- --ignored --test-threads=1
```

`update-smoke.ps1` 用独立模拟库检查 Windows 文件替换和保留 `--data-dir` 参数的重启，加 `-SimulateFailure` 可验证部分替换失败后的回退。发布时在同一 GitHub Release 上传 `Account-Desk-v<版本>-windows-x64.zip`，ZIP 根目录需包含 `Account Desk.exe` 和 `WebView2Loader.dll`。客户端用 GitHub API 返回的附件 SHA-256 校验下载。

### 协议换绑与 Codex JSON 导出助手

`gpt-rebind-helper/` 随仓库提供源码（Python 3.10+，唯一运行时第三方依赖 `curl_cffi`），包含协议换绑入口 `rebind_helper.py` 与 Codex JSON 导出入口 `codex_export_helper.py`。干净检出后先安装一次依赖：

```powershell
python -m pip install -r gpt-rebind-helper/requirements.txt
python -m unittest discover -s gpt-rebind-helper/tests -v
```

正式版把助手打包成自包含的 `src-tauri/embedded/account-desk-helper.exe` 并嵌入主程序，更新包仍然只包含客户端和 WebView2 加载器。最终用户不需要安装 Python，也不需要把 `gpt-rebind-helper/` 放到程序目录。客户端运行时会把内置助手释放到 `%LOCALAPPDATA%\AccountDesk\helper\`（按内容哈希命名并校验），再通过 `--mode rebind|codex-export --stdin` 调用，不向上级目录查找脚本。

修改 `gpt-rebind-helper/` 源码后，先运行 `gpt-rebind-helper/build_windows.ps1` 重新生成 `src-tauri/embedded/account-desk-helper.exe`，再提交或构建客户端（需要 `pyinstaller`、`curl_cffi`）。调试构建和单元测试在没有内置产物时仍可回退到源码根目录的 Python 脚本。需要用外部脚本调试时，可把 `ACCOUNT_DESK_REBIND_HELPER` 或 `ACCOUNT_DESK_CODEX_EXPORT_HELPER` 设为入口文件的绝对路径；`.py` 走系统 Python，`.exe` 直接带模式参数执行，配置无效时停止调用。助手会处理账号凭据，请只使用可信脚本。不要把账号库、授权文件或邮箱库提交到仓库。

## 代码入口

| 领域 | 文件 |
| --- | --- |
| 设备工牌、工作台、账号枢纽 | `src/member-pass.tsx`、`src/device-desk.tsx`、`src/main.tsx` |
| 设备配对、同步和权限 | `src-tauri/src/device_book.rs`、`server/crates/server/src/device_books.rs`、`server/migrations/0011_device_roles.sql` |
| 账号台账、导航和设置 | `src/main.tsx`、`src/ui.tsx`、`src/domain.ts` |
| 解锁、账号数据与备份 | `src-tauri/src/main.rs`、`model.rs`、`vault.rs`、`device.rs` |
| Codex 登录、额度与重置卡 | `src-tauri/src/codex.rs`、`login.rs`、`quota.rs`、`src/quota-ui.tsx` |
| 会话用量与目录归属 | `src/usage-view.tsx`、`src-tauri/src/usage.rs`、`usage_commands.rs` |
| PriceAI 快照与图表 | `src/price-view.tsx`、`src/usage-charts.tsx`、`src-tauri/src/prices.rs` |

发布版的默认数据目录是 `%LOCALAPPDATA%\local.accountdesk.vault`。手工测试已构建的程序时可使用 `--data-dir` 加绝对路径。仓库仅保存源码、构建输入、测试脚本和文档。
