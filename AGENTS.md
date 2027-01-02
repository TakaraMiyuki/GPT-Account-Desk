# Agent handoff

- 项目是 Windows x64 本地账号管理应用，产品版本见 [Tauri 配置](src-tauri/tauri.conf.json)。开发入口和环境要求见 [开发手册](docs/DEVELOPMENT.md)。
- **仅限 Codex**。Codex 在本项目中不得启用或调用 Computer Use，包括用它查看或操控账号簿窗口、核对构建号或重启客户端。验证时使用项目脚本和隔离测试。若只能通过真实客户端界面确认某项结果，交由用户核对。
- 改动前运行 `git worktree list`，核对目标分支、`git status` 和最近提交。在对应工作树根目录操作，并行任务使用独立工作树和 Vite 端口。
- 合并、发版或清理工作树前，按[改动清单](docs/CHANGE_CHECKLIST.md)运行 `node tools/change-checklist.mjs --all`，核对各基线独有改动、暂存区和未跟踪文件。交接时记录合入提交、待合入项和验收范围。只提交本任务负责的文件或差异块。
- 本机所有附加工作树统一放在 `F:\GPT-Account-Desk\.worktrees\<任务名>`。从主仓库创建，先检查已有工作树和 F 盘空间。不要在盘符根目录、其他盘或子工作树中另建工作树。空间不足时先告知用户，未经同意不要改用其他位置或清理已有工作树。
- 运行 PowerShell 脚本时使用 npm.cmd。常用命令是 ./tools/dev.ps1 -Task Setup、-Task Check、-Task Dev、-Task Build 和 -Task Smoke。
- 开发和测试使用脚本分配的 .qa 数据目录及模拟账号。用户的账号库、Codex 会话日志、登录缓存、授权信息和本机工具链留在版本库之外。桌面烟雾测试默认使用模拟数据。
- 前端入口为 src/main.tsx，Tauri 命令与启动入口为 src-tauri/src/main.rs。遵循现有 Rust 数据类型和前端域类型。涉及加密库结构时验证旧版本数据的兼容性。
- 变更后按涉及范围验证。改动影响 Windows 桌面交互时，先 Build 再 Smoke。需要实时验证 PriceAI 时使用文档中的 LivePrice 模式。
- 共享客户端只从主工作区 main 交付。并行工作树不要配置同一客户端。开发与候选验证用 Build -SkipDeploy。先运行主工作区的 ./tools/dev.ps1 -Task Status，核对安装哈希、运行中构建号、各工作树未提交和新文件。逐项记录已整合与待整合差异，禁止用旧分支的独立产物直接覆盖。
- 交付前检查上次源码快照，按开发手册处理 ReviewedDelta。由主工作区 Build 串行执行七组隔离验收，失败时保留日志和原安装。交付后核对安装哈希与正在运行的构建号。仅在用户允许的交付时机正常重启，不能强制结束。用户要求保留运行版本时只验收候选版，分别报告两版结果。
