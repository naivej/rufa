# EVE 账号与 ESI

## 登记 EVE 应用

玩家要求访问 ESI 时，由玩家在 CCP 登记用于 Rufa 的应用，申请 `esi-skills.read_skills.v1` 和 `esi-fittings.read_fittings.v1`。将公开的客户端 ID 和已注册的回环回调地址写入本地 JSON 文件。不要把客户端密钥、密码或令牌写入该文件或聊天。

```json
{"client_id":"<Rufa 客户端 ID>","redirect_uri":"http://127.0.0.1:<已注册的端口>/esi/callback"}
```

在 [MCP 启动参数](setup.md)中，先写数据库和可选的 Pyfa 参数，最后追加 `--esi-registration PATH`，使用 JSON 文件的绝对路径。默认使用只读会话，退出 Rufa 时结束。

- **记住只读授权**。追加 `--esi-remember SLOT`，槽位名由 1 至 32 个小写 ASCII 字母、数字或连字符组成。仅在玩家明确要求后台检查时才在末尾追加 `--esi-check-on-start`，否则手动恢复。
- **修改游戏内装配**。在 CCP 登记中另启用 `esi-fittings.write_fittings.v1`，在本地 JSON 中添加 `"allow_fitting_writes": true`。省略记忆槽位和启动检查参数。玩家登录时还要亲自选择修改装配权限。

配置变更后先[验证并报告](setup.md)。应用已登记和角色已授权是两个状态。

## 登录和复用会话

先调用 `get_esi_connection` 列出活动连接，按服务器、角色 ID 和已授予的权限匹配，复用合适的 `connection`。同一角色可能有多个句柄。Pyfa 的账号关联无法为 Rufa 授权。

已保存授权时先尝试手动恢复。需要新登录时调用 `begin_esi_connection`，展示 `sign_in_url` 前检查 `remember_grant`。玩家在运行 Rufa 的机器上打开链接，仅在 CCP 网站输入凭据。用返回的 `attempt` 轮询 `get_esi_connection`，放弃登录时调用 `cancel_esi_connection`。调用 `read_esi_character` 前再次确认连接与角色。

## 记住只读授权

一个槽位为当前系统用户保留一个角色的只读授权。若 `remember_grant` 为 true，继续前说明授权将被保留并取得玩家同意。后台启动检查会访问 EVE，需要单独选择启用，也不会自动创建会话句柄。允许写入的注册需要不带记忆槽位的独立会话。

同一注册和槽位同时只能由一个进程持有。保留锁文件。恢复和遗忘都要使用同一系统用户的凭据存储。若存储已锁定，由玩家解锁。仍不可用时可去掉 `--esi-remember` 和 `--esi-check-on-start`，仅连接本次会话。刷新授权始终留在系统凭据存储中。

若没有可复用句柄，查看选定槽位的 `startup_check`。空槽位需要重新登录。

| `startup_check` | 下一步 |
| --- | --- |
| 字段缺失 | 已有授权时手动调用 `resume_esi_connection` |
| `checking` | 等待后再次调用 `get_esi_connection` |
| `ready` | 调用 `resume_esi_connection` 使用本次刷新得到的授权，仅可使用一次 |
| `unchecked` | 结果已过期或已使用，手动恢复以重新检查 |
| `temporarily_unavailable` | 稍后重试恢复 |
| `sign_in_required` | 请玩家重新登录 |

`release_esi_connection` 结束当前会话，保留手动恢复能力。经玩家同意，`forget_esi_connection` 会停止待执行的检查、断开该槽位连接并清除本地授权。在 EVE Online 撤销 CCP 授权是另一个操作。

## 导入装配与刷新关联角色

用 `read_esi_character` 核对所属角色和装配 ID。将一条装配记录原样序列化，保留位置标志与数量，通过 `derive_fit` 作为离线 ESI JSON 导入。比较前核对各专用舱、货舱和省略警告。技能需求使用已训练等级。读取安全等级不会改动 Pyfa 存档角色。

刷新角色前连接[受管离线档案](pyfa-profiles.md)。将 `get_esi_connection` 中的 EVE 角色 ID 与 `inspect_pyfa_character` 中的 `esi_links` 核对。本地驾驶员 ID、保存的账号 ID 要分开记录。先捕获受影响的装配，再用 `refresh_saved_character` 预览。

与玩家核对新的角色和差异。已训练等级将覆盖原记录，未返回的技能会被清除，空列表会清空全部训练记录。安全等级读取出错时保留旧值。取得同意后，按[受保护的写入步骤](pyfa-profiles.md)在五分钟内用同一连接提交最新预览，过期后重新预览。按 ID 回读技能与安全等级，再次捕获受影响的装配。

## 发送或删除游戏内装配

先用 `get_esi_connection` 核对角色 ID 和 `esi-fittings.write_fittings.v1`。此权限同时允许新增和删除。每次请求都用 `manage_esi_fittings` 预览具体变更并单独取得玩家同意。用 `cancel_preview` 放弃不需要的预览。确认后在预览生成的五分钟内，用同一连接和角色提交返回的确认信息。

- **发送**。预览选定的可导出版本，按需求决定是否包括已装填弹药。展示角色、名称、描述、物品所在位置和数量。提交后核对 `created`，记录 `fitting_id`。
- **删除**。预览指定装配 ID 或该角色的完整列表。名称可能重复，EVE 列表可能有缓存。核实游戏内近期变化，逐条与玩家核对。单项删除时重复同一装配 ID，全部删除时使用对应的全部删除确认。每次删除独立执行，遇到首个问题即停止。分别列出已删除 `deleted`、已拒绝 `refused`、未确认 `unconfirmed` 和未尝试 `unattempted` 的 ID。

若响应丢失，只能在有效期内重用原确认信息。已过期或结果不明时，先用 `read_esi_character` 并在游戏里核实角色装配，再提议后续操作。
