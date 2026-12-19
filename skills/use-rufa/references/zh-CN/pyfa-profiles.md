# 使用 Pyfa 档案

## 连接存档与确认权限

用 `attach_profile` 指向含 `saveddata.db` 的存档目录，传绝对路径。检查 `access.mode` 及返回的问题，向玩家说明能做的操作和缺少的条件。有写入或桌面协作需求时再配置[受管 Pyfa](managed-pyfa.md)。

| 访问模式 | 可用功能 |
| --- | --- |
| `committed_only` | 读取已持久保存的状态。计算引擎锁定的版本无法证明此存档来自哪个 Pyfa 版本。 |
| `managed_offline` | 关闭 Pyfa 后，可向已登记的本机档案执行受保护的写入。 |
| `managed_live` | 可使用与登记桌面协商成功的能力。每个动作都要单独检查，包括显示装配。 |

用 `browse_saved_fits` 确认装配 ID，再用 `capture_fit` 获取已提交的快照。记录来源、实际驾驶员、设置与摘要。Pyfa 启动时可能改变回退驾驶员，重新捕获以核对指派结果。

保留禁用、缺失和不支持的行以便诊断。出现 `unsupported_ship` 时，分别检查目录中是否存在该船和能否捕获它。

## 实时桌面

1. 逐项检查协商得到的权限。能列出标签页不一定能捕获装配。用 `inspect_live_tabs` 查看当前存档 ID、全局驾驶员和伤害选择、待保存的备注。草稿、计划中的延迟保存和屏幕标签可能不同。切换前让玩家完成编辑。
2. 切换时使用局部驾驶员和伤害选择。用 `inspect_live_tabs` 取得新鲜的 `selection_token`，与目标存档 ID 一起传给 `select_live_fit`。若响应丢失，用相同令牌与 ID 重试。随后重新检查标签页。重放返回先前的选择结果。当前伤害权重可能与切换所用的服务设置不同。
3. 捕获前检查 `access.effective_fit_capture` 与具体船型、状态对应的能力。显示相关面板和列，编辑发射器时要有 Ammo、Base Name、State，超载还需 Heat。若界面尚未稳定，等刷新完成后再用 `capture_live_fit`。捕获是只读操作。将它与 `capture_fit` 放在同一工作区，用 `evaluate_fits` 和 `captured` 驾驶员比较。解释差异前核对临时技能、出战状态和实际设置。

撤销、重做时，按 `replacement_operation_id` 在 `inspect_live_history` 中匹配条目，避免重复标签造成误判。只有相邻目标提供可用令牌。传给 `step_live_history` 时配合新鲜的现场捕获，操作后重新捕获验证。

先用 `manage_live_logging` 检查日志状态。只有玩家提出要求且已开启转储权限时才转储。转储可能持久保存敏感数据，每次重复都会增加一条 Critical 记录。

## 受保护的写入步骤

1. 确认受管档案及其代次。捕获目标或预览变更。展示涉及的记录，取得对预期效果的同意，包括相关的删除或桌面切换。
2. 放弃预览时不提交。提交时逐字重用已核对的文本、选择或有序编辑，附上最新的版本校验值和唯一的 `operation_id`。改动方案后重新预览并更换 ID。
3. 结果不明时只可使用原 ID 重试完全相同的请求。恢复出的回执可能描述历史状态，恢复前先检查实际结果。`unchanged` 可能表示既未写入，也没有备份或回执。
4. 导入植入体或战斗档案时，报告实际已提交的部分，以及格式错误、跳过、中止或尚未处理的各行。每次写入后都要重新读取相关记录，按存档 ID 再次捕获受影响的装配，再做下一次编辑。改名、备注、货舱和指派也遵循这一步骤。

| 来源 | 返回值和用途 |
| --- | --- |
| `attach_profile` | 将 `profile` 和 `access.profile_generation` 作为 `profile` 和 `profile_generation` 传给受管或桌面操作 |
| `edit_attribute_overrides` 预览 | `override_revision` → `expected_override_revision` |
| `clear_price_cache` 预览 | `cache_revision` → `expected_cache_revision` |
| `edit_saved_character_skills` 或 `refresh_saved_character` 预览 | `character_revision` → `expected_character_revision` |
| `edit_saved_character_roster` 预览 | `roster_revision` → `expected_roster_revision` |
| `import_saved_implant_sets`、`edit_saved_implant_set`、`import_combat_profiles` 或 `edit_combat_profiles` 预览 | `library_revision` → `expected_library_revision` |
| `capture_fit` | 复制、变更或删除时使用 `saved_fit_revision` → `expected_source_revision` |
| `capture_fit` 或新装配默认值 | 保存或更改装配时使用 `pilot_revision` → `expected_pilot_revision` |
| `inspect_pyfa_preferences` 的新装配默认值 | `save_fit` 的 `create_new` 使用 `settings_revision` → `expected_settings_revision` |
| `inspect_pyfa_character` | `select_saved_fit_pilot` 使用 `selection_revision` → `expected_selection_revision` |
| `browse_combat_profiles` | `select_saved_fit_combat_profiles` 使用 `values` → `expected_values` |
| `capture_live_fit` | 替换或 `step_live_history` 使用 `effective_revision` → `expected_effective_revision` |
| `inspect_live_history` | 相邻的撤销或重做令牌 → `step_live_history` 的 `target` |
| `inspect_live_tabs` | `selection_token` → `select_live_fit` |
| 调用方 | 为每项受保护的写入生成 `operation_id`，保留供恢复回执使用 |
| `delete_saved_fit` 回执 | 删除时的 `operation_id` → `recover_deleted_fit` 的 `original_operation_id`，恢复操作另用新的 `operation_id` |

例如，用已连接档案的 ID 代替下面的 1，向 `clear_price_cache` 传 `{"operation":"preview","profile":1}`。展示 `rows_before`，说明这将清空整个档案的价格缓存。重试返回原回执，`current_rows` 包含提交后新增的报价。

## 保存与恢复装配

先选来源再收集校验值。与玩家确认保留的装备、导入问题和是否需要自动打开。

- **新装配**。用 `save_fit` 的 `create_new`，采用所选版本标题，以及 `inspect_pyfa_preferences` 新装配默认值中的驾驶员 ID 和校验值。没有被复制的源装配。
- **命名副本**。用 `save_fit` 的 `create`，候选版本必须从 `capture_fit` 派生。保留源 ID 和捕获时的校验值。核对 `copied_from`，用 `saved_fit_id` 回读副本。
- **按 Pyfa 原方式复制**。用 `copy_saved_fit` 和源存档的校验值。
- **替换实时装配**。要求 `access.replace_active_fit` 和从 `capture_live_fit` 获得的合格茶隼级 `save_base`。派生候选时保留装配存档、驾驶员版本和原始 `effective_revision`。用 `save_fit` 的 `replace`，按操作 ID 核验撤销记录。遇到冲突时，候选版本仍可用于比较。

分别查看 `persistence`、`desktop_visibility` 与 `open_action`。离线保存成功时，打开动作可能仍未完成。保留回执，说明剩余步骤。工作区已释放或服务已重启时，也可用原操作 ID 调用 `recover_save_receipt`。只读核验省略 `apply_to_desktop`。遇到 `saved_revision_changed` 时重新检查当前装配、驾驶员与设置。

仅在匹配的受管桌面上确认显示能力后，才用 `apply_to_desktop=true` 执行记录的显示选择。未要求打开时，刷新浏览器会保留选中页。返回 `opened` 后用 `inspect_live_tabs` 核对 `active_fit_id` 与 `receipt.saved_fit_id`。对照 `capture_live_fit` 和 `capture_fit` 的槽位、弹药、货舱顺序与出战状态。自动打开可能改变备注时，先核对已保存的备注，再到舰船浏览器手动打开。

### 删除和恢复

在登记的离线档案中捕获确切的装配 ID，确认删除后用源装配及驾驶员校验值调用 `delete_saved_fit`。妥善保存备份和删除回执。丢失响应时用 `recover_save_receipt` 核验该装配确实已不存在。

选择性恢复时，在同一代次的离线档案使用 `recover_deleted_fit`。用删除操作的 ID 作为 `original_operation_id`，另设全新的 `operation_id`。事先确认是否打开。行 ID 被复用、备份变化、驾驶员或设置变化都可能阻止恢复。检查原 ID、装填、备注、出战状态和物品组顺序，包含重复项与零值。其他装配应保留此后发生的修改。

要在桌面显示恢复的装配，使用受管实时模式连接同一档案。检查恢复后显示能力，使用**恢复操作**的 ID 和 `apply_to_desktop` 调用 `recover_save_receipt`。按保存副本的方式核对显示结果。

## 维护已保存的驾驶员

用 `browse_saved_characters` 取得本地 ID，再用 `inspect_pyfa_character` 检查。修改前捕获所有受影响的装配。用 `edit_saved_character_skills` 预览训练变更，`edit_saved_character_roster` 预览角色列表变更。检查继承的安全等级、克隆技能上限和实际植入体记录。链接已保存的账号仅修改关联，[授权与刷新](esi.md)另行处理。

先[在本地比较预览的驾驶员](comparing.md)。调用 `select_saved_fit_pilot` 时，同时提供当前装配和驾驶员的校验值及目标的选择版本。提交后核对 ID 与训练情况，在原工作区用 `captured` 驾驶员比较前后快照。

删除驾驶员前先预览，给所有引用该角色的装配重新指派驾驶员并逐一验证。重复预览，直至引用为零，包括首批列表以外的项目。提交最后一次预览，核验删除并保留删除前的受保护备份。
