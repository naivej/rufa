# 比较装配

## 先确定基准

以玩家原装配为基准，记下驾驶员、交战环境、预算和用途。一次改一个因素，同时更换多件装备时标为整套改装。例如，给一艘移动的小船选择弹药时，固定目标的信号半径、速度、角度、抗性和距离。比较这个位置的实际伤害，再检查预期作战距离内的排名是否变化。说明装填、超载和预热是否会影响结论。

先检查缺失技能、装配诊断和资源余量。分开列出现在能开的方案和需要补技能、换植入体或增加预算的方案。说明关键取舍和复现所需的确切改动。没有相应指标时明确说明。

## 用中文检索

中文服务用 `--lang zh-CN` 启动。查询 `browse_catalog` 时可以使用下面的参数。

| 用途 | 参数 |
| --- | --- |
| 找舰船 | `{"view":"ships","text":"茶隼"}` |
| 找装备 | `{"view":"market","text":"轻型导弹发射器"}` |
| 找技能 | `{"view":"skills","text":"射击学"}` |
| 搜索原始目录 | `{"view":"raw","text":"茶隼"}` |
| 按英文名找舰船 | `{"view":"ships","text":"Kestrel","game_data_language":"en"}` |

原始目录中文查询至少 2 个字符，其他语言至少 3 个字符。`inspect_catalog_item` 可按 `type_id`、英文标准名或唯一中文全名查找。英文名保留在 `name`，中文名取 `localized_names.zh`。重名时按 ID 区分。遇到英文版服务，可在舰船和市场查询时指定 `game_data_language="zh"`，导入前把物品名换成英文标准名。

## 市场与属性覆盖

翻页时保持筛选条件不变。即使本页为空，只要游标非空就继续。触及 Pyfa 初始候选上限时，先缩小查询再判断结果是否完整。档案俗称词典和偏好设置是独立快照。`jargon.file_sha256` 变化时，包括变成 null 或从 null 变为有值，从头查询。保留该摘要和 `inspect_pyfa_preferences` 返回的相关文件摘要。

用 `browse_market_groups` 定位分类，`browse_market_items` 列出物品，再用 `inspect_catalog_item` 核对变体。普通页按类型 ID 排列，市场快捷键按完整筛选列表的 Pyfa 显示顺序计算，使用返回的 ID。调用 `derive_fit` 前先核对 `describe_environment` 中可计算的装备和弹药。

复现市场视图要提供初始选择。在分类与弹药视图间切换时沿用 `inspect_pyfa_preferences` 中的筛选行为。实时 Pyfa 优先使用启动时协商的语言，分别记录 `ui_locale` 和 `game_data_language`。

用 `browse_market_items` 查看已保存的属性覆盖及未解析行。按物品与属性 ID 对照 `inspect_catalog_item`。用 `capture_fit` 比较同一存档开启与关闭覆盖时的结果。此项比较不会切换桌面开关或创建版本。普通捕获要求覆盖列表为空。要修改时按[受保护的写入步骤](pyfa-profiles.md)使用 `edit_attribute_overrides`，再回读核实。

## 导入、导出与复核

文本用 `derive_fit`，EFT Config 要明确指定格式。文件用 `import_fit_files`，支持多装配 XML 和 Config 分节。使用只有一个硬链接的普通文件。为保护 SQLite 锁，`saveddata.db` 及其日志文件名由 Rufa 保留。

以下是可以直接交给中文服务的 EFT。首行和装备与弹药之间都可以使用英文或全角逗号。保留 `[Empty … slot]` 和 `/offline` 等格式标记。

```text
[茶隼级, 轻导主动盾]

弹道控制系统 I
损伤控制 I

1MN加力燃烧器 I
小型护盾回充增量器 I
电容回充器 I
小型护盾扩展装置 I

轻型导弹发射器 I, 鞭挞轻型导弹
轻型导弹发射器 I, 鞭挞轻型导弹
轻型导弹发射器 I, 鞭挞轻型导弹
轻型导弹发射器 I, 鞭挞轻型导弹
```

保留文件索引、装配索引、导入状态、版本 ID 和有序问题列表。可以另做显示排序，导出时仍用原版本 ID。逐项区分 `accepted`、`partial` 和 `rejected`。部分成功的版本只能导出或保存实际保留的物品，交付前逐项解释缺失内容。重新导入时核对实际槽位和空位、状态、装填与携带的弹药、物品堆叠、标题和备注。

- 突变物品要记录来源、生效值、截断警告、物品组标识和抽取值。在同一父版本上重放。剪贴板和已提供的 ESI 数据可离线处理，公开物品查询会请求 ESI。
- 导出 ESI JSON 时，根据 `inspect_pyfa_preferences` 显式转换弹药偏好。导出可离线进行。[发送给 EVE](esi.md)要另行预览和确认。
- 导出 Stats 或 EFS 且全局伤害已启用时，用 `inspect_live_tabs` 核对当前伤害分布，存档中的权重可能过时。保留捕获的目标抗性。
- 备份集合时先检查 `backup_saved_fits` 省略的内容，测试重新导入 XML。XML 会损失状态信息，纯展示可用 `export_saved_html`。

## 对比改装版本

编辑前核对变体系列。实际槽位从 0 开始。有关联的槽位、货舱移动放在同一批，每项操作都基于前一项的结果，先释放资源再使用。整批被拒时不会生成子版本。除资源和伤害外，还要核对热量、弹仓和弹药分布。相同 DPS 可能掩盖装填差异。

比较资源需求时，保持其他条件相同，只切换 online 和 offline。按 ID 对照装配后修正、目录属性和技能。电容事件使用 `describe_environment` 中受支持的时间表，保留效果顺序，区分事件轨迹、被动回充和模拟图表采样。装备的预热覆盖优先于整船设置。

编辑无人机或舰载机后，物品组顺序可能变化。按替换映射重新读取索引，再做下一项编辑。单独比较出战状态、能力、机动和舱内生存能力，尤其要核对突变后的结果。

## 图表、舰队和投射

先确认装配和目标受支持。记录坐标轴、单位、标记范围和图表设置。精确标记值与采样曲线分开比较。导弹距离图可以继承捕获的目标和抗性，时间图需要显式传入这两项解析后的值。

### 图表选项

分别将 `inspect_pyfa_preferences` 中的 Damage Stats、Application Profile 和无人机设置传给 `evaluate_fits`。省略无人机选项时结果可能和 Pyfa 默认值不同。伤害统计中的 Apply Projected Items 对应 `apply_projected`。选中 Ignore Target Resists 时传零抗性，否则传目标的抗性比例。测试开关时固定目标和标记位置。

### 有方向的舰队效果

先用 `evaluate_local_fits` 和 `outgoing_repairs` 计算来源舰本身。用 `derive_fit` 将所有参与者登记在同一工作区，每艘船有独立 ID，连接从来源舰指向接收舰。对 `browse_saved_fits` 返回的布局，建立存档 ID 与参与者 ID 的映射，保留禁用的连接，按结构化输入登记装配。这类版本没有可直接写回的存档基底。

先读 `evaluate_fits` 的基准结果。每次替换都独立作用于基准。分别比较对外输出、实际接收效果，以及随时间或距离变化的曲线。把差异归因于船体前，先核对预热、装填、距离、阻抗和叠加惩罚。

### 投射装备与无人机

保留一个无投射的父版本，供保存、本地编辑和导出。锁定与直接维修分别建分支。已存储的锁定效果用 `revision_incoming_targeting` 评估。带投射的版本不能保存。

- **维修预热**。用 `derive_fit` 的 `add_projected_module` 将维修器置于固定距离，再在子版本上按 `revision.projected_modules` 内的索引执行 `set_projected_module_spool_cycles`。在相同预热比例下，用 `evaluate_fits` 和 `revision_incoming_repair` 比较两个版本。核对生效循环、接收装甲维修量和有效维修量。要考虑来源舰加成时，使用配好装备的扎玛德级舰队连接。
- **ECM**。单一场景可在父版本上使用临时 `incoming_ecm`。扫描多个参数时，从同一艘已装填的茶隼级出发，用 `set_projected_drones` 建不同数量或距离的分支。更换无人机型号后重新检查距离。用 `revision_incoming_ecm` 比较父子版本。投射舰载机要保留中队分组，因为分组会影响干扰概率。

## 估价和采购

多次调用 `estimate_fit_price` 时固定报价与计入项目。分开列出手动报价、已提交的 Pyfa 缓存与通过 `resolve_market_quotes` 显式联网取得的报价。刷新前检查网络权限和代理。若有代理或无法确认设置，保留原配置，报告缓存能覆盖的价格。清空缓存用 `clear_price_cache`，遵循[受保护的写入步骤](pyfa-profiles.md)。

普通估价中，调用方提供的零是已知价格。缓存和价格提供方返回的零表示不可用。过期正数仍可能计入。报告新鲜度、缺失 ID 与排除项。估价统计货舱中的弹药，MultiBuy 还可以加入弹仓中已装填的弹药。

落实 `plan_saved_fit_purchase` 的方案前，核对替换顺序和同价处理，替换选择排除零报价。若返回工作区，逐项检查父子版本的实际装备与货舱。汇总建议中被替换的货物可能仍在子版本里。用相同报价重新计算，对照 `export_fit` 输出的 MultiBuy。

## 驾驶员、植入体和战斗档案

用 `browse_saved_characters` 与 `inspect_pyfa_character` 核对存档 ID。使用检查、预览或 `import_skill_text` 返回的完整驾驶员。中文服务的技能文本可逐行输入 `射击学 IV` 和 `Caldari Frigate III`。区分已学习的 0 级与未学习、未受限与实际生效的等级。仅在确认等效后才换用预设。

为支持的茶隼级存档试算新驾驶员时，先 `capture_fit`，用 `export_fit` 导出 EFT，再用 `derive_fit` 导入内存。核对装备，用 `evaluate_local_fits` 比较当前与拟用驾驶员，确认后再[指派存档角色](pyfa-profiles.md)。

使用未舍入的 `security_status.effective_value`。省略比较时的覆盖值会保留版本选择，0 表示明确设为零，null 表示继承角色值。

用 `inspect_saved_implant_set` 核对已保存的植入体 ID 与启用状态。应用套装可能启用新植入体。比较父子版本并核对植入体来自装配还是角色，切换来源后重新捕获。检查训练需求时，将 `capture_fit` 或 `capture_live_fit` 返回的工作区与版本传给 `inspect_pyfa_character`，另选驾驶员。训练计算使用捕获的装备和植入体来源。已提交的驾驶员不含临时桌面技能编辑。

伤害权重和抗性比例始终按电磁、热能、动能、爆炸排列。单独标明原始伤害。执行 `select_saved_fit_combat_profiles` 前先比较 `browse_combat_profiles` 数值和基准。重新捕获以核验选择。在清空或删除库记录前，先改派所有引用它的装配。
