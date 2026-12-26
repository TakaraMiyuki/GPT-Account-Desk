# Agent handoff

- 项目是 Windows x64 本地账号管理应用，产品版本见 [Tauri 配置](src-tauri/tauri.conf.json)。开发入口和环境要求见 [开发手册](docs/DEVELOPMENT.md)。
- 改动前运行 `git worktree list`，核对目标分支、`git status` 和最近提交。在对应工作树根目录操作，并行任务使用独立工作树和 Vite 端口。
- 本机所有附加工作树统一放在 `F:\GPT-Account-Desk\.worktrees\<任务名>`。从主仓库创建，先检查已有工作树和 F 盘空间。不要在盘符根目录、其他盘或子工作树中另建工作树。空间不足时先告知用户，未经同意不要改用其他位置或清理已有工作树。
- 运行 PowerShell 脚本时使用 npm.cmd。常用命令是 ./tools/dev.ps1 -Task Setup、-Task Check、-Task Dev、-Task Build 和 -Task Smoke。
- 开发和测试使用脚本分配的 .qa 数据目录及模拟账号。用户的账号库、Codex 会话日志、登录缓存、授权信息和本机工具链留在版本库之外。桌面烟雾测试默认使用模拟数据。
- 前端入口为 src/main.tsx，Tauri 命令与启动入口为 src-tauri/src/main.rs。遵循现有 Rust 数据类型和前端域类型。涉及加密库结构时验证旧版本数据的兼容性。
- 变更后按涉及范围验证。改动影响 Windows 桌面交互时，先 Build 再 Smoke。需要实时验证 PriceAI 时使用文档中的 LivePrice 模式。
- 本机已配置 `.env.client.local.json` 的工作区统一用 `./tools/dev.ps1 -Task Build` 交付到指定的账号簿客户端。构建后会先用模拟库跑 Team 冒烟。验收时核对客户端文件哈希，若旧进程仍在运行，正常退出后重新启动同一路径并确认新版窗口。仅做隔离验证时使用 `-SkipDeploy`。
