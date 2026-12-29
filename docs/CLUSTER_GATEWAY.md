# 账号集群 · 本地反代

## 启动

1. 在账号簿中确认所需账号的本机 Codex 授权和可用额度。在「账号集群」左侧点「本地反代」，也可以框选账号后点「本地反代」，或在集群菜单点「本组本地反代」。
2. 检查勾选清单。分组入口按当前筛选预选本组及下级可用账号。最多 64 个账号，服务启动后不会随团队布局改变。要更改名单，请先停止服务。
3. 选择端口和调度策略，点「启动服务」。只支持一个本机服务，默认地址为 `http://127.0.0.1:8317/v1`。运行时可分别复制地址和密钥。请勿将密钥发给其他人。
4. 在支持流式 Responses 的本机客户端中设置上述 Base URL 和 Bearer 密钥。客户端需要发送完整对话。不会自动替换系统或 Codex 的设置。
5. 关闭面板仍继续运行。停止、锁库、退出应用、退出团队或恢复备份后，原服务失效。重启服务后重新复制密钥。密钥和名单不随账号库同步。

## 验证

下列示例在 PowerShell 中运行。先复制密钥，随后手动输入所选账号支持的模型名。执行请求会把测试文本发送给上游并消耗该账号额度。若更改了端口，请同步修改地址。

```powershell
$key = (Get-Clipboard -Raw).Trim()
$model = Read-Host '模型名'
$body = @{
  model = $model
  instructions = 'Be concise.'
  input = @(@{ role = 'user'; content = @(@{type = 'input_text'; text = 'Say OK'}) })
  stream = $true
} | ConvertTo-Json -Depth 8
try {
  Invoke-RestMethod -Method Post -Uri 'http://127.0.0.1:8317/v1/responses' -ContentType 'application/json' -Headers @{ Authorization = "Bearer $key"; 'x-session-id' = 'local-check' } -Body $body
} finally {
  Remove-Variable key
}
```

## 请求行为和限制

- 仅接受本机客户端向 `127.0.0.1` 发送的 `POST /v1/responses`。拒绝带 Origin 的浏览器请求。请求体为未压缩 JSON，最大 8 MiB，必填 model、input 数组和 stream=true。上游固定为 ChatGPT Codex，强制 store=false。
- 轮询按请求分配账号，顺序优先从首个可用账号开始。按 session_id、x-session-id、prompt_cache_key 的优先级绑定会话，最多 2048 个标识。建议每段对话使用一个唯一值。没有标识的请求独立调度。
- 每次转发前检查本机权限、身份、工作区、冻结和已知耗尽状态。使用现有桌面授权，不代替用户续登。授权过期或额度记录过旧时，请在账号簿重新核验或刷新。
- 未绑定请求可在发出前跳过不可用账号。收到 401、403、429 或 503 后暂时冷却该账号，默认 60 秒。已绑定会话不会换号。网关不会自动重发已发送的请求，调用端如有自行重试需单独配置。
- 只记录最近 12 个 HTTP 状态、时间和账号编号映射，保存在内存。HTTP 200 表示上游已接受流式请求，最终结果以流中事件为准。最多同时处理 16 个连接，上游请求限时 10 分钟。
- 暂不支持 WebSocket、Chat Completions、模型目录、压缩接口、后台任务、previous_response_id 和跨账号上下文迁移。仅支持这些模式的客户端无法直接接入。
