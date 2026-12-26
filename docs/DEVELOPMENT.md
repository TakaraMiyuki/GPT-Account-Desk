# 账号簿开发与交接

[PR #63 的 106 项复核与回归记录](PR63_REVIEW.md) 说明 beta.4 已有保护、采纳范围及验证结果。

## 在本机开始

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

## 运行验证

```powershell
./tools/dev.ps1 -Task Check
./tools/dev.ps1 -Task Build
./tools/dev.ps1 -Task Smoke
```

- `Check` 构建前端、检查 Rust 格式并运行 Rust 测试。首次原生构建可能需要数分钟。
- `Build` 生成 `src-tauri\target\release\account-desk.exe` 和 `WebView2Loader.dll`。运行时两者放在同一目录。
- `Smoke` 可用 `-SkipClipboard` 跳过系统剪贴板读写。用独立的模拟库启动发布版，覆盖账号详情、改绑标签、重置卡、页面缩放、用量归属、价格区间与库存筛选。截图和测试库位于 `.qa\desktop-*`。同一目录的 `fixture`、`preload`（仅 Team）和 `verify` 分别保留 Node 的 `.stdout.log` 与 `.stderr.log`。失败时按控制台提示查看对应的错误日志，其中保留了断言和堆栈。并行运行时可用 `-Port 19747` 指定独立端口。

### 本机客户端验收

如需把构建交付到已有的便携版客户端，可在当前工作区根目录创建 Git 忽略的 `.env.client.local.json`，只填写现有程序的绝对路径。例如 `{"executable":"D:/Apps/Account Desk/Account Desk.exe"}`。

配置后，`./tools/dev.ps1 -Task Build` 会先构建，再用隔离的模拟库运行 Team 桌面冒烟。验证通过后，脚本核对构建哈希及 WebView2 加载器，将旧版程序和加载器保存在客户端目录下的 `backup-before-local-*`，再替换主程序。相同构建跳过替换。正在运行的实例需要退出后重开，最小化到托盘的实例可通过托盘菜单退出。脚本不会强制结束进程。回退时先退出账号簿，再从对应备份目录恢复程序。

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
./tools/desktop-smoke.ps1 -Scenario Fingerprint
./tools/desktop-smoke.ps1 -Scenario Rebind
./tools/update-smoke.ps1
./tools/update-smoke.ps1 -SimulateFailure
./tools/codex-login-smoke.ps1 -Executable src-tauri/target/release/account-desk.exe -Output .qa/login
./tools/desktop-switch-smoke.ps1
./tools/switch-guard-test.ps1
./tools/desktop-runtime-test.ps1
node tools/edge-email-smoke.mjs
```

`Performance` 用 150 个模拟账号测量卡片与表格勾选、滚动、排序保存和账号集群缩放。`PerformanceLarge` 用 450 个账号执行同样的操作。脚本会把截图和 `performance.json` 写入本次运行的 `.qa/desktop-*`。比较前后版本请在同一台机器上串行运行，保持账号数量、窗口大小和缩放一致。详见[桌面性能验证](PERFORMANCE.md)。

`Cluster` 在模拟库中验证账号球的额度、视角复原、拖入冻结、批测确认范围和锁库后布局恢复。批测在发送前取消。`cluster-team-test.mjs` 使用 Edge 和三台模拟设备验证同图展示、K8 移交确认与 K6 只读范围，命令只记录在测试页面内。测试还会检查收到托盘后再次启动能否恢复同一窗口。集群规则、队列和坐标默认保存在本机加密库，团队归属继续通过现有同步命令变更。

同步服务数据库迁移到第 19 版后会声明 `clusterLayouts`。在集群目录开启「共享本机布局」后，下一轮团队同步会上传按设备加密的子集群名称、规则、层级和名下团队账号的相对坐标。关闭共享会在下次同步中移除本设备的服务端副本。单设备密文上限 48 KiB，团队布局响应上限 512 KiB。个人账号、批量队列及视角保留在本机。

用 PowerShell 7 运行换号脚本测试。`desktop-runtime-test.ps1` 使用 Windows 参数解析器和模拟进程检查系统通知、默认窗口、独立实例、短暂的启动重叠和多个默认进程。快速切换与「退出并自动登录」共用窗口筛选逻辑。默认实例通过程序包别名启动，`--user-data-dir` 和 `CODEX_ELECTRON_USER_DATA_PATH` 同时指向 `%APPDATA%\Codex\web\Codex`。独立实例继续使用各自的 `desktop-local\instances\<账号 ID>\home` 和同级的 `window`。更新 Codex 后复测时，用空白的测试目录核对两种启动顺序是否只有一个默认窗口，并验证独立窗口仍可单独打开。

`desktop-switch-smoke.ps1` 用模拟控件检查无套餐标记的团队名称、个人空间排在首位、只剩个人空间、选项不可用及多窗口场景。Rust 测试覆盖重新授权时同一用户从团队切换至个人工作区、拒绝不匹配的身份及旧订阅状态清理。`edge-email-smoke.mjs` 在 `.qa` 使用独立 Edge 配置和本地模拟表单，先后打开两个 InPrivate 窗口，验证只有新窗口提交模拟邮箱和测试密码，覆盖邮箱首次输入后和密码框聚焦时重建控件的情况。可在命令末尾指定 Edge 可执行文件路径。

脚本按毫秒输出耗时。`handoff` 从启动 PowerShell 到请求打开新窗口，`form` 从该请求到本地表单收到邮箱，`total` 覆盖两段。性能对比建议在同一台机器连续运行三次，取 `total` 的中位数。这些耗时不包含真实网络授权、验证码和额度查询。

`DefaultLogs` 验证从模拟的默认 Codex 目录导入。 `LivePrice` 访问 PriceAI 官方数据源，需要联网。登录取消脚本使用模拟 Codex App Server。旧版升级回归脚本 `windows-smoke.ps1` 和 `quota-smoke.ps1` 需额外提供相应的历史可执行文件。

`Team` 用 `tools/team-mock.mjs` 启动本地 HTTP 模拟团队服务器（端口为 `-Port + 1`），用模拟账号验证旧配置隔离、工牌翻面、个人绑定和配对确认。检查本机资料未被覆盖、后台未请求密文、个人操作未上报标记或额度。

`Editor` 验证旧库打开、跨账号标签预设及删除、账号标签移除、UTF-8 字节上限、旧长标签移入备注、键盘和拖动优先级、独立指纹列、窗口缩放、悬浮层、备注位置、改密与换邮历史。双客户端脚本另测管理设备名、团队编号颜色预览、跨设备登录标记与退出后清除、个人编号恢复、团队改号、管理移交和操作设备归属。

`Archive` 验证取消归档、原因多选、组合筛选与搜索、重新解锁和恢复账号。

`Fingerprint` 和 `Rebind` 使用模拟指纹结果和换绑页面响应。前者还会验证无独立 CLI 连接时的指纹入口、订阅来源、日历按钮的天数和颜色边界、无本机授权时展示团队订阅来源、单账号订阅刷新、切换弹窗取消与确认，再检查快捷设置、长按单账号测试、短按取消、整块填色动效、批量测试默认跳过 Free、全选、清空及按勾选清单执行，同时验证打开和关闭账号详情时指纹提示的倒计时保持连续。指纹工具的版本、传递依赖及完整性校验值记录在 `src-tauri/src/fingerprint_runtime/package-lock.json`。实际使用时需要 Node.js 22+ 和随附的 npm，每次启动账号簿后首次运行指纹测试会通过 npm 公共仓库安装锁定依赖。

仅桌面授权的指纹链路另有集成测试。先确保 PATH 中有原生 `codex.exe`、Node.js 和 npm，且能下载锁定的 Dubias 依赖。测试在 `.qa` 下构造缺少 `last_refresh` 的模拟登录，调用真实 Dubias 和 `codex exec`，由本机模拟服务核对三次请求的授权和工作区。它还检查临时文件清理和续期密钥隔离。此测试不使用真实账号，默认 `Check` 跳过它。

```powershell
. ./tools/rust-env.ps1
cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked desktop_only_exec -- --ignored
```

### Codex 任务与本地操作

`src-tauri/src/codex_jobs.rs` 负责登记运行中的任务。账号按本地 UUID 区分，不能用编号或邮箱代替。登记时短暂持有互斥锁，命令在网络请求和本地清理期间只持有自己的任务凭据，返回、报错或取消后自动释放。以下范围只描述 Codex 任务之间的冲突。

|操作|保护范围|
|---|---|
|删除记录、断开 CLI、清理中断的关联、指纹测试|目标账号。删除关联 CLI 的账号还要检查授权目录是否独占，保留团队权限、待断开和独立实例检查。|
|批量刷新额度|同一时间运行一批，最多同时检查三个 CLI。启动前逐个占用账号并复核当前关联。忙碌的账号在批量检查时跳过，单独检查时说明原因。已结束和仍在排队的账号可删除。合并结果时只统计仍匹配的账号和授权。|
|CLI 登录、桌面授权、切换、启动独立实例|交互式登录共用浏览器自动化。切换还会保护即将写入缓存的切出账号。|
|清除换号缓存、解除独立实例、撤销本机授权、冻结后的清理|目标账号及现有桌面操作保护。取消按请求 ID 登记，清理与其他账号的 CLI 登录可以并行。|
|恢复备份、安装更新|变更整库或退出程序前独占。选择和解密备份、下载更新包期间不占用账号任务。|

普通编辑、导入、归档、设置和导出备份不经过这套任务登记。归档与冻结等操作仍需遵守已有的账号库、团队权限或设备同步约束。冻结后的授权清理独立执行。不要把设备同步锁、桌面进程锁或前端防重复提交开关当作同一把锁。

`Check` 覆盖同账号互斥、跨账号并发、取消释放、迟到回写及切出缓存。运行下方 `Offline` 场景可在模拟 CLI 暂停时验证同账号删除被拦截、无关本地账号可删除，并在重新解锁后核对结果。

### Codex 联动回归

先完成 `Check` 和 `Build`。下列测试使用独立的 `.qa` 模拟库，按顺序运行。`-SkipClipboard` 跳过对系统剪贴板的操作。若设置了 `CARGO_TARGET_DIR`，把 `$client` 指向该目录的 `release\account-desk.exe`。`Empty` 场景要求能保留显式空字符串的 PowerShell 7.5 或更高版本。

```powershell
$client = 'src-tauri/target/release/account-desk.exe'
./tools/switch-guard-test.ps1
./tools/desktop-smoke.ps1 -Executable $client -Scenario CodexSafety -SkipClipboard -Port 29861
./tools/codex-login-smoke.ps1 -Executable $client -Output .qa/login -Port 29863
./tools/desktop-smoke.ps1 -Executable $client -Scenario Team -SkipClipboard -Port 29865
./tools/desktop-smoke.ps1 -Executable $client -Scenario Offline -SkipClipboard -Port 29867
./tools/disconnect-restart-smoke.ps1 -Executable $client -Port 29870
foreach ($case in 'Inherited','Missing','Override','Empty') {
    ./tools/update-smoke.ps1 -Executable $client -ProxyCase $case -Port 29876
}
./tools/update-smoke.ps1 -Executable $client -SimulateFailure -Port 29878
```

- 窗口保护测试只载入 PowerShell 脚本中的任务判断函数，输入模拟控件。桌面切换测试停在取消或拦截分支，不执行真实退出。无法用这些样例证明所有隐藏任务已结束。
- `CodexSafety` 覆盖待核对身份、跨工作区冲突、核验期间换号、后台范围和锁库恢复。固定用量样例的 6 个文件共 7 次请求，合计 6,833 个 Token，其中原账号 2,311、另一账号 80、未分配 4,442。异常核验前后须保持一致。
- 冷启动脚本使用从指定端口开始的 5 个端口。它只中断自己启动的测试进程，验证注销前、注销中、清理完成后和写回前的恢复。保留目录时只允许明确清理本地关联。
- 更新脚本在模拟安装目录中替换程序。`Inherited` 保留调用者的环境，`Missing` 删除四项进程变量，`Override` 模拟部分覆盖，`Empty` 模拟显式空值。每组均由模拟 CLI 核对自动、关闭、进程与用户四种模式。只输出来源、字段数量与相等性。普通终端继承测试无法证明其父进程是 Explorer，复核启动链时应另行记录父进程。

设置 `$env:QA_LEGACY_CONFLICT_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，验证旧版同步冲突副本能关联到同邮箱的已归档团队记录，且查看提示不会改变账号 ID 或团队成员关系。测试接着只删除模拟的个人副本，重启模拟客户端并再次同步，核对原个人编号可复用、团队账号及本机归档状态未变。运行完毕后清除该变量。`node tools/observation-test.mjs` 还会验证同邮箱匹配不唯一、没有标签、待核对邮箱或暂停同步时不作推断。

设置 `$env:QA_CONFLICT_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，验证两台模拟设备并发修改同一账号的备注后不会增加个人记录，并检查团队详情中的冲突资料仅在本机可见。运行其他场景前清除该变量。

设置 `$env:QA_ANNOUNCEMENT_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，在隔离双端模拟库测试公告预览、K8 权限、自动弹窗、本机关闭、重新查看与重连收取最新公告。运行其他场景前清除该变量。

运行 `node tools/observation-test.mjs` 验证多设备额度汇总、空读数撤销登录徽标和更新提醒到期。桌面 Offline 场景还会在模拟库内验证本机刷新、退出登录和历史账号筛选。DefaultLogs 验证移除再接入默认目录会同步恢复历史记录。

### 双客户端回归

配对只接收团队记录。A 同步两个账号，B 发起同名认领、取消、重新发起并重启后，核对 A 没有申请记录且仍可管理账号。K7 直接确认合并，K6 提交审批并获批后确认合并，K2 只能使用已分发的账号。设置环境变量 `QA_DISTRIBUTION_ONLY=1` 可单独验证三台设备的分发、收回、冻结及升降级。该场景在隔离目录模拟默认登录，检查部分收回后的切出提示、工作区变更拦截和旧换号请求拒绝。Rust 用例 `k2_withdrawn_desktop_can_only_switch_out_without_caching` 使用模拟窗口验证授权替换、失败恢复和缓存隔离。设置环境变量 `QA_LEGACY_CLAIMS=1` 可模拟没有直接合并能力的协议 2 响应。回归还核对退出和停止同步后两端原始 ID、不同个人编号、备注、凭据是否恢复。运行 `node tools/device-workbench-test.mjs` 检查四种角色和旧库合并交互。手动验收请从「账号枢纽 → 同步本地账号」开始。

在仓库根目录运行。服务端是 `server/` 下独立构建的 Rust 工作区。测试自动在 `.qa/pair-*` 分配本地数据库、临时设备、模拟账号库和独立端口。两个桌面实例通过本地服务验证同一人多设备配对、K8 相互调整权限、K7 跨设备改号、K6 名下账号管理、唯一编号、认领审批、额度隔离、合同到期、主动断连、主设备移除和重新配对，并检查个人账号 ID 与编号恢复，不会实际切换 Codex。先运行 `Build` 以确保桌面程序对应当前源码。非默认构建目录可用 `ACCOUNT_DESK_SMOKE_SERVER` 和 `ACCOUNT_DESK_SMOKE_CLIENT` 指定两个可执行文件。

```powershell
. ./tools/rust-env.ps1
cargo build --manifest-path server/Cargo.toml --locked
./tools/dev.ps1 -Task Build
node ./tools/team-pair-smoke.mjs
```

运行 `node tools/observation-test.mjs` 检查自动调度。用 PowerShell 设置 `$env:QA_MONITOR_ONLY='1'` 后运行 `node tools/team-pair-smoke.mjs`，可单独验证两个模拟库同时申领同一任务、非持有者禁止自动查询、禁用后的接管和设置页面。测试在 .qa 生成模拟授权存在标记，不使用实际登录。执行完整配对回归前清除该环境变量。

为双客户端脚本设置 `QA_LOST_REPLIES=1` 可在本机模拟服务提交后丢失响应，检查创建、加入、首次同步和主设备退出能否恢复。

`Update` 场景用模拟响应检查更新界面。`UpdateLive` 在模拟库解锁后，验证真实的后台版本检查，不执行安装。有 gh 时实际请求调用 `gh.exe api --hostname github.com`；缺少 gh、未登录或调用失败时回退为匿名 HTTPS 读取公开仓库的 `releases.atom`，并从 `github.com` 下载发布附件（不经过匿名 GitHub API 限额）。「接收 Beta 版本更新」由本机偏好控制，未选择时沿用当前安装版本的通道。关闭时使用最新正式发布，开启时从最近 50 条发布中按 SemVer 选择更高的正式版或标记为预发布的 `vX.Y.Z-beta.N`，忽略草稿、服务端标签和其他预发布类型。安装时重新检查版本并校验附件 SHA-256。优先使用 GitHub CLI 标准安装目录，也可在绝对 PATH 目录中查找。客户端未显式配置 HTTPS_PROXY 时会尝试使用 Windows 手动代理；仅在本机回环代理下尝试直连重试。公开源仅在订阅列出的版本中选择，使用随版本发布的 SHA256SUMS-vX.Y.Z.txt 验证安装包。显式设置 HTTPS_PROXY 时不改变路由。程序不会传递 GH_TOKEN 或 GITHUB_TOKEN 给更新子进程。

通过 `gh auth login --hostname github.com` 登录有私有仓库访问权限的账号后，可运行以下真实网络测试。它们读取最新版本、下载附件，并在临时目录校验解压，不会安装或重启客户端。

```powershell
. ./tools/rust-env.ps1
cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked updater::tests:: -- --ignored --test-threads=1
```

`update-smoke.ps1` 用独立模拟库检查 Windows 文件替换和保留 `--data-dir` 参数的重启，加 `-SimulateFailure` 可验证部分替换失败后的回退。发布时在同一 GitHub Release 上传 `Account-Desk-v<版本>-windows-x64.zip`，ZIP 根目录需包含 `Account Desk.exe` 和 `WebView2Loader.dll`。客户端用 GitHub API 返回的附件 SHA-256 校验下载。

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
