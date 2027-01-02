# 团队日报导出

在「同步管理 → 团队日报」预览上一期，选择「保存 JSON」后通过系统对话框保存。仅已解锁的团队主设备可用，需要设备工牌和最近 30 分钟内一次成功的常规同步。不会定时写文件、监听端口或发送消息。导出后的文件由用户保管，锁库不会删除已另存的文件。

## 统计范围

- 北京时间 05:00 到次日 05:00，含起点、不含终点。无论本机时区如何，凌晨 04:59 打开的是上一个已经结束的周期。窗口内的自然日零点不清零。账号池另标生成预览时的快照时间。
- 每台设备从去重后的本机用量索引聚合。仅统计入队且账号带入之后能归属到共享账号的请求。在 05:00 之后扫描并进行常规同步，才能上报本期。单纯的心跳不会重新扫描。每台设备只保留最近结算的一期。
- 主机使用当前可见、未暂停、未到期且在结算前已加入的设备。按设备去重，同一设备的多次上报不会累加。跨设备复制日志可能导致重复。统计以设备为单位，不能用作个人结算。
- 每台上报设备都需要新版客户端。旧版没有本期字段时显示缺报，其他设备仍可导出。全部缺报时禁止保存空日报。即使旧工牌有自然日数据，也不作补齐。
- 上报复用原有的加密工牌。新增的可选字段为 `Pulse.daily`，不改变已有 `day` 的自然日口径。接收端还原后重新校验模型名。受原有 2048 字节限制，可能省略小时图或将低用量模型并入 `other`。只要该设备的本期汇总存在，合并都保留请求、Token、微美元和未计价次数。团队的小时图需每台计入的设备都有完整序列。
- 使用日志标出的模型名。成本估算表和已知公共型号名单以外的值归入 `other`，不会输出自定义端点或任意字符串。未计价的请求仍计入调用量。调用记录本身无法证明服务商后台使用了哪个实际模型。
- 账号池复用仪表盘算法，按团队账号去重，排除个人记录和重置估算。每个有效窗口满额按 100% 计。Plus / Team 汇总 5 小时，Pro 100 / Business 和 Pro 200 分别使用 7 天窗口。冻结、手动不可用、Free、未知、团队归档另列。无法对齐共享清单时省略账号池。
- 事件只提取本期最新 4 条可见团队变更。团队归档恢复后原归档时间可能已清空。套餐编辑不含前后值，不能断言 Plus 变为 Free。换绑资料更新也不代表换绑成功。代号仅供本次报表使用，不能据此跨期认人。

## 本机调用

客户端使用 `invoke('team_daily', {request})`。传入当前解锁会话的 `generation`、当前设备 `device`、团队版本 `version`、上次同步秒数 `lastSync`、`dailyPool(book, nowSeconds)` 返回的 `pool`（可省略）及 `save`。不接受任意文件路径。预览时 `save=false` 返回脱敏对象。确认保存时 `save=true` 重新校验权限、统计周期和数据范围，取消返回 null。账号池仅接受已知套餐和数字，5 分钟后需要刷新。原始设备标识仅用于进程内范围校验。

本机受信任设备也可通过 `account-desk.exe --team-daily` 读取第二版 JSON。该命令沿用受信设备登录，独立于桌面解锁会话，仅允许当前 Windows 用户的受信团队主设备，仍需启用设备工牌且 30 分钟内成功同步。只读现有团队状态和来源匹配的用量索引，不触发扫描、同步或写入。没有对外的 HTTP 接口。请勿将标准输出重定向到公共日志。

命令行会优先保留本期已同步的完整上报，缺少时尝试从本机现有索引补充。若本机记录不完整，额外的 `localEvidence` 提供范围与扫描标记、扫描时间、脱敏模型、小时用量和可核实小计。无可核实请求时小计为 null。该字段不计入正式总数。只有明确标注为本机部分数据的试发图才能单独展示该小计。命令行的账号池仅计算本地或已同步的有效窗口，跳过已重置的过期读数。

默认命令与桌面导出保留设备代号。通过本机 `--team-daily-named` 可额外获取已筛选设备的 `displayName` 和 `primary`，按设备登记名展示，账号仍使用代号。此模式包含设备名称，请按用途控制可见范围。

`--team-daily-check` 为本机核对专用。它读取与仪表盘一致的加密账本并和用量索引分别汇总，输出主设备登记名、工牌版本、同步和扫描时间、最近结算期与今天的分项，数值对依次为请求次数、Token。用量按已匹配、未归属、团队外、待核实、入队前和共享前划分。今天零时起与当期 05:00 起有重叠。核对数据包含非团队用量，不进入工牌、团队导出或 QQ 群消息。

手动运行 `--team-daily-reconcile` 可以重新扫描已接入的用量来源，在内存中对账。分项 `weeklyInferred` 表示通过唯一周窗口推定的团队请求和 Token。已确认的归属不会被覆盖，重复请求按原账本规则去重。命令不会写入账号库、账本或索引。

`--team-daily-trial` 使用相同的只读重扫，额外返回设备登记名和设备绩效。工牌可选字段 `device_usage` 延续工牌的本机总量口径，取设备入队后落在本期的所有请求、Token、费用与未计价数，含未归属和非团队用量，不携带这些请求的具体模型或账号。试发图用 `devices[].deviceUsage` 和 `deviceScannedAt` 展示这组总量。模型、曲线和 `usage` 仍只统计已匹配的团队账号。团队匹配不完整时，设备本身的总量仍可用。两个范围相互重叠，不能相加。旧客户端缺少设备字段时，不能用已有部分数据代替设备总量。

第二版字段如下。

| 字段 | 含义 |
| --- | --- |
| schemaVersion / scope | 2 / team-accounts |
| period | start、endExclusive、timeZone，带 +08:00 的 ISO 时间 |
| generatedAt | 生成时间，区别于用量截止和设备扫描时间 |
| coveredDevices / expectedDevices | 计入台数、当前应报台数 |
| usage | requests、tokens、costMicrosUsd、unpriced。总 Token 为输入加输出，缓存命中不重复累加。费用为美元乘一百万的整数 |
| devices | 代号和状态。ok 带 scannedAt、usage，含周窗口推定时带 weeklyInferred 次数。missing、outOfPeriod、partial、invalid 均不计入团队合计 |
| models / modelsFolded | 模型名、每模型 usage 及是否因容量合并。按 Token 降序 |
| hourlyTokens | 从 05:00 起的 24 个小时增量。缺少完整读数时为 null |
| pool | at 为 Unix 秒，groups 中 reported × 100 为额度分母，remaining 为账面余量，usable 为核验可用，ready 为核验可用账号数 |
| events | at、alias 与 kind。无归档原因、邮箱、备注或原始日志 |

## 离线复现

在独立工作树运行以下命令，使用模拟账号。最后一条将仪表盘模拟快照通过同一导出函数写到 `.qa/team-daily/report.json`。

```powershell
node tools/team-daily-test.mjs
. ./tools/rust-env.ps1
cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked report_day
cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked device_book::daily
cargo test --manifest-path src-tauri/Cargo.toml --release --features tauri/custom-protocol --locked export_daily_example -- --ignored
```
