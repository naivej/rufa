//! Player-facing descriptions for describe_environment. Keep these alongside
//! Preview::describe's supported cases. All IDs, presets and fit data come from it.
use super::Environment;

const EXAMPLE_EFT: &str = include_str!("../../examples/kestrel-zh-cn.eft");

pub(super) fn localize(env: &mut Environment) {
    env.implementation.coverage = "茶隼级单舰预览";
    env.combat_profiles.coverage = "茶隼级的生命值、伤害共振系数、有效生命值，以及计入目标抗性前后的纸面伤害。使用 All 0、All 5 或符合条件的已保存驾驶员。捕获环境下的 All 5 比较要求使用已保存的自定义本地角色、四座装填鞭挞轻型导弹的发射器、combat_profiles=true、零安和角色植入体。";
    env.local_fitting.coverage = LOCAL_FITTING;
    env.local_fitting.validation_status =
        "已按指定 Pyfa 版本与游戏数据验证当前维护的装配组合，包括绝念级舰载机的机动和装填。";

    let cap = &mut env.capacitor;
    cap.example_eft = EXAMPLE_EFT;
    cap.coverage = "示例茶隼级的加力燃烧器和护盾回充增量器可以是 active 或 online。按 schedule_fits 登记装配。跃迁核心稳定器、投射效果或预热使用 All 5，磁轨炮可用 All 0 或 All 5。All 5 茶隼级可在本舰启用一个小型掠能器 II（13001），也可在 5000 或 7500 米处投射到空船上。将投射状态设为 online 可停用该连接。磁轨炮可开启或关闭 factor_reload。维德马克级的事件轨迹最长 120 秒。";
    let fleet = &mut env.fleet;
    for example in cap
        .schedule_fits
        .iter_mut()
        .chain(&mut fleet.example_fits)
        .chain([&mut fleet.ancillary_repair_fit])
    {
        example.title = match example.title {
            "Kestrel" => "茶隼级",
            "Basilisk" => "皇冠蜥级",
            "Vulture" => "兀鹫级",
            "Basilisk ancillary repair" => "皇冠蜥级辅助遥修",
            "Kestrel with Warp Core Stabilizer I" => "茶隼级 · 跃迁核心稳定器 I",
            "Merlin with 125mm Railgun I and Iron Charge S" => {
                "小鹰级 · 125mm磁轨炮 I 和铁质轨道弹 S"
            }
            "Kestrel with Small Shield Booster I" => "茶隼级 · 小型护盾回充增量器 I",
            "Vedmak with Heavy Entropic Disintegrator I and Tetryon Exotic Plasma M" => {
                "维德马克级 · 重型熵能分解者 I 和四重子异种等离子弹 M"
            }
            "Raven with no fitted modules" => "乌鸦级空船",
            "Kestrel with Small Energy Nosferatu II" => "茶隼级 · 小型掠能器 II",
            "Bare Kestrel for incoming Nosferatu" => "茶隼级空船 · 掠能器目标",
            other => other,
        };
    }
    fleet.coverage = "皇冠蜥级可为茶隼级和其他皇冠蜥级遥修、传电。一条连接只施加一种效果。复现 Pyfa 中皇冠蜥级同时开启两种装备的投射时，两条连接的启用状态和距离须一致。兀鹫级可为支持的目标及自身提供指挥加成。使用 All 0 或 All 5。对已装配的茶隼级，可用 generic_command_boost 直接施加 Pyfa 的 Shield Harmonizing 预设，无需来源舰。指定 strength（0 至 5）和 active，mindlink 默认为 false。预设与兀鹫级实际装备的同类加成重叠时，取最强的 Harmonizing 效果。兀鹫级的 Shield Extension 独立生效。";
    fleet.stasis_web_coverage = "登记结构化茶隼级（602），仅装一件 active 或 online 的停滞缠绕光束 II（527）。目标为 fleet.example_fits 中已装配的茶隼级，可用结构化版本或 EFT 版本。使用 All 0 或 All 5。stasis_web 连接指定 source、recipient、active 和 range_m（0 至 300000）。每个受支持的茶隼级方案中，具名舰船会返回 max_speed_m_per_s。多艘来源舰可同时网住同一目标。";
    fleet.energy_neutralizer_coverage = "登记结构化茶隼级（602），仅装一件 active 或 online 的中型能量中和器 II（12267）。目标为 fleet.example_fits 中已装配的茶隼级。energy_neutralizer 连接指定 source、recipient、active 和 range_m（0 至 300000）。多艘来源舰可作用于同一目标。毁电量与接收传电量分别报告。";
    fleet.fighter_attack_coverage = "两舰之间设置一条 fighter_attack 连接。来源为已登记的结构化绝念级，使用 All 5 和掷矛手 I、掷矛手 II 或联邦海军掷矛手中队。目标为茶隼级空船，或仅装一个 online 或 offline 的小型护盾扩展装置 I，驾驶员用 All 0 或 All 5。指定 range_m（0 至 500000）、target_speed_percent（0 至 100）和 active。可用 apply_target_resists 计入目标护盾抗性。factor_reload=true 时纸面与实际 DPS 均计入攻击方装填时间。来源舰的 outgoing_fighter_damage 显示实际 DPS 和单轮伤害。";
    fleet.incoming_repair_coverage = "使用 All 5。登记仅装一件重型突变适应远程装甲维修器 I（49770）的扎玛德级（49713），配合已装配的示例茶隼级。维修器的 spool 选 kind=spool_scale，amount 为 0 或 1。在 7500 米建立一条 armor_repair 连接。\n配合示例皇冠蜥级与装有 online 或 active 会战装备 I（20280）的莫洛级（19724）时，可在莫洛级上加一件 active 的旗舰级装甲维修器 I（20701）。在 5000 米建立 shield_repair 和 capacitor_transfer 连接。\n结构遥修时登记茶隼级（602），仅在第一个高槽装一件 active 或 online 的小型远程结构维修器 I（27932）。来源舰及一至两艘已装配的示例茶隼级均用 All 5。在 5000 或 12000 米最多建立一条 hull_repair 连接。\nremote_incoming_per_s 是 Pyfa 显示的 HP/s，未计入接收方生命值容量和维修阻抗。莫洛级的电容结果已计入实际电容阻抗。会战状态返回装配后的三项阻抗。armor_repair.amount 表示投射装配总数，默认 1，最多 20。active=false 停用，amount=0 移除。被移除或超限的数量见 projection_adjustments。";
    fleet.remote_repair_graph_coverage = "示例皇冠蜥级启用遥修，使用 All 0 或 All 5。显式指定锁定距离选项，查看 0 至 300000 米内平均护盾遥修量（HP/s）。";
    fleet.remote_repair_time_graph_coverage = "使用普通皇冠蜥级示例或登记 fleet.ancillary_repair_fit。选择 All 0 或 All 5，遥修器设为 active 或 online。在 0 至 2500 秒内提供最多 201 个标记时间、阶梯图或两者。可选距离为 0 至 300000 米。辅助遥修器默认计入装填。";

    let graphs = &mut env.graphs;
    graphs.example_eft = EXAMPLE_EFT;
    graphs.lock_time_coverage = "示例茶隼级，All 0 或 All 5。加力燃烧器和护盾回充增量器可分别处于 active 或 online。提供 1 至 201 个严格递增的目标信号半径，须为至少 1 米的有限数值。";
    graphs.simulated_capacitor_coverage = "示例茶隼级，All 0 或 All 5，关闭装填。加力燃烧器和护盾回充增量器可分别处于 active 或 online。使用按时间绘制的 capacitor_amount_gj。提供标记时间、绘图区间或两者。初始电容默认为 100%。";
    graphs.mobility_coverage = "示例茶隼级，All 0 或 All 5。加力燃烧器和护盾回充增量器可分别处于 active 或 online。在 0 至 3600 秒内按顺序采样 1 至 201 个时刻。撞击目标的默认质量为 1,300,000,000 千克，惯性系数为 0.015。两项均须为非负有限值，质量经 Pyfa 百万千克单位换算后也须为有限值。";
    graphs.warp_time_coverage = "示例茶隼级，All 0 或 All 5，加力燃烧器和护盾回充增量器处于 active 或 online。最多 201 个标记距离，曲线分 500 段。距离输入用米，按 Pyfa 的千米单位归一化。绘图边界按装配的跃迁距离截取，截取后两端相同时只返回一个点。";
    graphs.ecm_burst_coverage = "示例茶隼级，All 0 或 All 5，均匀来袭伤害，高安，关闭装填。加力燃烧器和护盾回充增量器可分别为 active 或 online。图表假设每 30 秒一次 ECM 脉冲成功。登记示例时，在中槽 2、3 装一至两件带扫描分辨率脚本的远程感应抑阻器 II，可设为 active 或 online。不能有无人机或外来投射。默认开启抑阻。source_scan_resolution_multiplier 是装配后 Damp ScanRes 列的倍率（1 表示空白）。apply_damps=false 时 effective_scan_resolution_multiplier 为 1。敌方 DPS 默认 200，扫描分辨率默认 700 毫米，持续时间修正默认 1 秒，最大循环数默认 3。";
    graphs.ewar_coverage = "登记茶隼级，装一至两件同类装备，状态为 active 或 online。web 对应停滞缠绕光束 II（527），neutralizer 对应中型能量中和器 II（12267），lock_range_damp 对应远程感应抑阻器 II（1969）及脚本 29015，ecm_strength 对应雷达ECM II（2575），tracking_disruptor_optimal 对应索敌扰断器 II（2109）及脚本 29005，guidance_disruptor_range 对应制导干扰器 II（37546）及脚本 40334，target_painter_strength 对应目标标记装置 II（19806）。ECM 返回各装备最强感应强度之和。索敌扰断、制导干扰和目标标记分别返回炮台最佳射程降幅、导弹飞行距离降幅和信号半径增幅。lock_range_damp 距离上限为 400000 米，target_painter_strength 为 500000 米，其余为 300000 米。使用 All 0 或 All 5，不接受外来投射。";
    graphs.missile_graph_coverage = "使用 All 5 示例茶隼级，开启加力燃烧器和护盾回充增量器，无投射。两种目标任选其一。小目标半径 25 米、信号半径 38 米、速度 350 m/s，大目标半径 250 米、信号半径 400 米、速度 60 m/s，角度均为 90°。攻击方速度 120 m/s，角度 25°。在 0 至 300000 米内提供 1 至 201 个有序距离。支持在高安、使用装配植入体、无投射、关闭装填时捕获的茶隼级。用 capture_fit 并设 combat_profiles=true。省略目标物理属性或抗性比例时，分别从捕获的目标继承，目标角度固定为 90°。显式传值会覆盖对应部分。使用 All 5 或等效的捕获驾驶员。";
    graphs.missile_time_graph_coverage = "示例茶隼级，All 5，四座 active 的轻型导弹发射器 I 装填鞭挞轻型导弹。明确指定 missile_graph 中的两种目标之一及对应抗性比例。在 0 至 2500 秒内提供最多 201 个有序时刻和一个可选的绘图区间。series 可选 dps、volley 或 damage。传 distance_m 以计入射程和所选的锁定距离限制。要检查网子投射，将中槽 2 的电容回充器 I 换成 active 的停滞缠绕光束 II（527）。apply_projected 默认为 true，在指定距离施加效果，未给距离时按全效计算。Pyfa 时间图计入导弹弹仓的装填时间。无网子的已保存茶隼级沿用 missile_graph 的捕获、设置和驾驶员。每次请求都要复制解析后的 target 和 target_resistances。暂不支持其他投射。";
    graphs.fighter_range_graph_coverage = "使用 All 5 的结构化绝念级版本。用 target_revision 在同一工作区选择茶隼级空船，或装有一件 online 或 offline 小型护盾扩展装置 I 的茶隼级。登记目标可用 target_pilot 指定 all_0 或 all_5。默认目标为 All 5 茶隼级空船，登记目标默认驾驶员也是 All 5。在 0 至 500000 米内提供 1 至 201 个有序距离。目标速度是所选驾驶员下最大速度的百分比。提供 plot_range_m 可包含 Pyfa 绘图采样点。设 factor_reload=true 可计算计入装填的持续 DPS。可选忽略来源舰锁定距离或应用目标护盾抗性。";
    graphs.spool_time_graph_coverage = "登记电容时间表示例中的维德马克级（47270，启用一件 47273 并装填 47886），All 5，无无人机或投射。伤害时间图在 0 至 600 秒间接收 1 至 201 个递增的标记时间，从零预热开始并计入首轮伤害。只支持半径 100 米、信号半径 400 米、速度和角度为 0、距离 10000 米、零抗性的目标。忽略锁定距离，攻击方静止。装填发生在此时间窗外。可选 dps、volley 或 damage，返回标记点。";
    graphs.application_profile_coverage = "使用原版示例茶隼级、All 5 和 missile_graph 中的两种目标。弹药可选 t1、navy 或 all。目标抗性可选全零、混合 [0.6,0.1,0,0.9] 或动能全抗 [0,0,1,0]。在 0 至 100000 米内提供 1 至 201 个有序标记，可另选 0 至 100 千米内完整的 251 点曲线段。省略 series 或选 dps 时单位为 HP/s，选 volley 时标记和曲线点为四座发射器每轮造成的 HP 伤害。T2 交叉处按标记顺序返回 marker_ammunition 和每座发射器的切换单轮伤害。T1 单段结果的最佳弹药见 ammo。此视图无锁定距离截断，计入目标抗性，无投射效果，拒绝带投射的装配。攻击方速度 120 m/s，角度 25°。固定测试用例启用 Ignore Lock Range 和 Apply Projected。装有四座轻型导弹发射器 II 的 EFT 可用大目标、零抗性、All 弹药等级，返回 Pyfa 标记弹药及切换处的分段曲线。";
    graphs.target_damage_graph_coverage = "伊什塔级在低槽 0 装一件 online 的无人机伤害增效装置 II，携带五架蛮妖 II，active_quantity 为 0 至 5。仅伊什塔级支持 drone_options 的 mode（auto、stick_to_target 或 stick_to_attacker）、ignore_lock_range 和 ignore_drone_control_range。省略时使用 auto 并启用两种距离限制。复现 Pyfa 时，用 inspect_pyfa_preferences 的 include_drone_graph_options 读取三项设置后传入。伊什塔级默认速度 120 m/s、角度 25°，可在 attacker 中设置 speed_percent（最大速度的 0 至 100%）和 angle_deg（−180 至 180°）。Pyfa 初始值为 0% 和 90°。\n另可登记唤风级，在高槽 0 启用一件中型电弧弦投射器 I 并装填加瓦波电容包 M，或登记维德马克级，在高槽 0 启用一件重型熵能分解者 I 并装填四重子异种等离子弹 M。维德马克级速度为 120 m/s，角度 25°。Pyfa 时间输入为空且默认满预热时，图表使用版本存储的循环数（0 至 31），未设时满预热。\n使用 All 5。小目标半径 25 米、信号半径 38 米、速度 350 m/s，大目标半径 250 米、信号半径 400 米、速度 60 m/s，两者角度均为 90°。伊什塔级还允许将目标速度设为 0 至 10000 m/s、角度设为 −180 至 180°。auto 在 2062.5 m/s 及以下跟随目标，更高速度时跟踪攻击方。提供 1 至 201 个递增的舰船表面间距（0 至 100000 米）。返回各组成部分的纸面和实际 DPS、锁定距离、无人机控制距离、电弧弦射程上限或炮台的最佳射程、失准和跟踪属性。";
}

// Keep the same case order as the English local fitting description.
const LOCAL_FITTING: &str = concat!(
    "维德马克级武器预热。登记 capacitor.schedule_fits 中的维德马克级，用 set_module_spool_cycles 设置高槽 0，可填 0 至 31 之间的整数，null 重置。All 5，默认装配指标，关闭装填。可选装配全局预热，不强制覆盖，spool_scale 选 0、0.5 或 1，或设 cycles 为 2。省略 spool 时默认满预热，装备已保存的设置优先。对比父子版本的 paper_dps 和 paper_volley_hp。\n",
    "对外遥修。使用 metrics=outgoing_repairs，直接传入装配或使用本地版本，驾驶员为 All 5。皇冠蜥级（11985）依次装 3608 和 12102 时也可用 All 0。辅助遥修皇冠蜥级只装 41482，空仓或装填 31998，factor_reload=true 可计入装填时间。茶隼级（602）用舰队示例、空船或仅装 27932。多米尼克斯级（645）启用两件 11359。扎玛德级（49713）装一件 49770。皇冠蜥级、茶隼级结构遥修器和扎玛德级使用 active 或 online，从高槽 0 开始。请求使用不强制覆盖的 spool_scale，选 0、0.5 或 1（默认）。启用遥修的扎玛德级可用 set_module_spool_cycles 设 0 至 15，null 重置。装备循环数优先。remote_outgoing_per_s 未计入接收方影响，电容用 GJ/s，维修用 HP/s。比较 armor_spool 两端时取三位有效数字，用于判断预热标记。\n",
    "锁定。metrics=targeting，All 5 空堡（35832）仅在改装件槽 0 装一件 online 的屹立中型锁定增强系统 I（37234）。可直接传入或登记后用 set_system_security 创建子版本。每个候选项报告所选与生效的星系安全等级、target_range_m 和 scan_resolution_mm。可选 hisec、lowsec、nullsec、wspace。设为 null 恢复未设置状态，此时使用 nullsec。省略候选覆盖值时继承版本设置，直接传入的装配则视为未设置。保留不变的父版本以便恢复原选择并比较。\n",
    "安抚者级（44993）使用 shield_repair、All 5 和均匀伤害，仅在中槽 0 启用一件小型护盾回充增量器 I（399）。用 pilot_security.character 指定角色安全等级，省略 pilot_security 默认为 5。已登记版本的 set_pilot_security 编辑可覆盖角色值，候选项覆盖值优先于编辑，null 恢复继承角色值。比较勾选的菜单项、生效的安全等级与 effective_shield_repair_hp_per_s。已保存的安抚者级用 capture_fit 并设 combat_profiles=true，再用 evaluate_fits、captured 和 shield_repair 比较。\n",
    "建筑服务。metrics=structure_service，All 5 空堡（35832）不装装备，或仅在服务槽 0 装一件屹立制造厂 I（35878）。登记后应用 {\"edit\":\"install_module\",\"slot\":\"service\",\"slot_index\":0,\"type_id\":35878}，用 set_state 和 remove_module 操作同一槽位。新装或直接传入的工厂默认为 online。比较 offline 与 online 的燃料、槽位、CPU、能量栅格、全功率系数、护盾和装甲 HP。省略 system_security，保持 factor_reload=false。\n",
    "舱内生存能力。metrics=bay_survival，All 5，直接传入或登记装配。多米尼克斯级（645）仅带地精灵 I / II（2454、2456）或武士 I / II（2486、2488），包括轻型突变无人机（60478）变体。绝念级（23911）仅带掷矛手 I（23059）、掷矛手 II（40558）或联邦海军掷矛手（83583）。空舱返回空列表。按从 0 开始的 stack_index 读取 bay_survival，含单个单位的装配后 HP、EHP、护盾峰值回充（HP/s 和 EHP/s）与最大速度（m/s）。无人机还返回 optimal_m、falloff_m 和 normalized_tracking（Miscellanea 评分）。结果含数量，并区分选中的舰载机能力与运行中的能力。各候选项 incoming_damage_weights 默认为 [25,25,25,25]。按电磁、热能、动能、爆炸顺序提供非负有限值，至少一项为正。星系安全等级和装填使用本地默认设置。\n",
    "启用限制。metrics=activation，All 5。天梯级（37480）仅在中槽 0 装微型跳跃力场发生器（37479），或逆戟鲸级（28606）仅在高槽 0 装大型工业核心 I（58945）。可将任一件放到茶隼级（602）上检查船体不符的状态。状态可选 offline、online 或 active，省略时默认为 active。候选项的 system_security 可选 hisec 或 nullsec，默认本地 hisec。返回装配状态、循环、燃料、速度、信号半径、质量、跃迁扰频状态、船体兼容性和星系安全等级限制。登记后可用 set_state 编辑，或登记支持的空船再用 install_module 安装。\n",
    "采矿。metrics=mining，显式指定 All 5，关闭装填。登记或直接传入猎获级（17480），启用露天采矿器 I（17482），上线采矿激光器提升器 I（22542），配五架采矿无人机 I（10246），放为一组或两组出战数量不同的无人机。另一种装配仅启用调制型露天采矿器 II（17912），不装晶体或装填普通小行星采集晶体 A、B、C 型 I（60276、60279、60280）。各槽组使用位置 0。结果含矿石产量、小行星消耗量、采矿循环与残渣属性。一组无人机只要有一架出战，Pyfa 就计算整组。\n",
    "穹顶级（85087）使用 All 5，仅在高槽 0 装一件小型突破者座舱发射器（85084）。设为 active、online 或 offline，装填圣甲虫突破者座舱S（85088）或留空。使用默认装配指标，关闭装填。直接传入或已登记的候选项可设 target_hp 为 0 至 100000，省略时不限制目标 HP。paper_dps 和 paper_volley_hp 含取决于目标的纯伤害分量，breacher 返回发射器纸面 DPS 和实际目标设置。\n",
    "太阳神级（11172）使用 All 5。隐秘行动隐形装置 II（11578）、拦截失效装置 I（58919）和跃迁核心稳定器 I（10998）各最多一件，逐件指定 offline、online 或 active。最多携带一架地精灵 I（2454），可收回或出战。直接传入装配，或登记后用 set_state 编辑实际槽位。默认装配结果包括 travel 和无人机带宽，超限见 fitting_diagnostics。\n",
    "茶隼级（602）护盾维修。metrics=shield_repair，All 5，装一件小型护盾回充增量器 I（399）。返回均匀来袭伤害下的 effective_shield_repair_hp_per_s。不带植入体作基准，每个占用槽位只装一个水晶植入体。可将高级水晶—欧米伽型（20161）设为 active=false 比较停用后的维修量。对登记的茶隼级，用 browse_builtin_implant_sets 查看高、中、低级套装。通过 derive_fit 增删或切换装配植入体，用 set_implant_variation 换等级，或应用已保存的高级套装。对已保存的茶隼级，选择装配植入体并设 crystal_implants=true 进行捕获，再用 evaluate_fits 和捕获的驾驶员计算。关闭装填。\n",
    "魔像级（28710）使用 All 5，直接传入或登记。装备堡垒装备 I（33400）、装填鞭挞愤怒巡航导弹（24533）的巡航导弹发射器 II（19739）、超大型护盾回充增量器 II（10842），可另加一件损伤控制 I（2046）。不超载，比较堡垒 active 与 online。选 metrics=shield_repair 查看爆发维修量（EHP/s）。设 factor_reload=true 将装填计入导弹 DPS。\n",
    "飓风级（16231）使用 metrics=shield_repair，直接传入 All 5 装配。中槽 0 至 4 中选一处装超大型辅助护盾回充增量器（32780），装填海军电容注电器装料 400（32006），状态可选 active、online 或 offline。incoming_damage_weights 省略时伤害均匀，或按电磁、热能、动能、爆炸顺序提供非负有限值，至少一项为正。纯电磁用 [100,0,0,0]。显式权重随候选项返回。爆发和持续维修见 shield_repair_hp_per_s 和 sustained_shield_repair_hp_per_s（HP/s），有效值见 effective_shield_repair_hp_per_s 和 effective_sustained_shield_repair_hp_per_s（EHP/s）。被动回充峰值见 shield_recharge_hp_per_s 和 shield_recharge_ehp_per_s。factor_reload 默认 false，设为 true 将装填计入持续维修。online 和 offline 的主动维修量为零，仍计算被动回充。\n",
    "战术模式。metrics=tactical_mode，All 5 忏悔者级空船（34317），可直接传入或用结构化输入登记。省略 mode_type_id 使用防御模式（34319），也可选择狙击模式（34321）或高速模式（34323）。tactical_mode 返回生效 ID、装配后信号半径（米）和以承受伤害比例表示的装甲共振系数。在 derive_fit 中用 set_tactical_mode 创建子版本。\n",
    "推进。metrics=propulsion，直接传入或登记结构化茶隼级（602），只在中槽 0 启用 1MN加力燃烧器 I（439），高槽 0 上线加强型隐形装置 II（11577）。传入 inspect_pyfa_character 返回的完整驾驶员，比较阿尔法与欧米伽实际技能、原生计算报告的缺失技能、舰船最大速度与加力燃烧器循环时间（毫秒）。\n",
    "跃迁扰频。metrics=warp_scramblers，All 5 茶隼级中槽装一至两件跃迁扰频器 II（448）。至多一件使用不稳定的跃迁扰频器突变质体（47730）转为深渊跃迁扰频器（47732）。状态为 active、online 或 offline。返回各实际槽位、装配状态、optimal_m 和 scramble_strength。突变属性映射只传属性 54。直接输入的数值被截取时，fitting_diagnostics 中的 mutation_clamp 会列出请求和实际米数。用 set_module_mutation 转换或修改已装的扰频器，空属性表重置为默认数值，mutation 为 null 时还原为基础型号。\n",
    "绝念级（23911）使用 All 5，直接传入或登记。可为空舰载机舱，或按顺序提供最多四个中队，每队 1 至 6 架，型号为掷矛手 I（23059）、掷矛手 II（40558）或联邦海军掷矛手（83583）。低槽 0 至 5 最多装一件 online 的无人机伤害增效装置 II（4405）。active=false 收回，true 出战。active_effect_ids 可任选导弹攻击（6431）、微型跃迁推进器（6441）和炮台攻击（6465）的组合。省略时启用两种攻击，传 [] 则关闭所有能力。用 derive_fit 的 add_fighter、set_fighter_variation、set_fighter_active、set_fighter_ability 和 set_fighter_quantity 编辑结构化中队。直接传入的装配及含受支持中队的 ESI 版本可在货舱另带这三种掷矛手，最多 128 组。结果单独列出体积，超出容量时 fitting_issues 含 cargo_m3。ESI 版本使用 set_fighter_active。fighter_squadrons 返回各中队保存和生效的 ID、最大速度与信号半径。明确指定第四个中队出战时见 fitting_diagnostics。factor_reload=true 可将装填计入纸面 DPS。\n",
    "火箭装配。All 5 狞獾级（621）和裂谷级（587）使用 active、online 或 offline 的火箭发射器 I（10629）。装填雷神火箭（2512）或留空。空仓时只能装这些发射器，可在货舱携带雷神火箭。保留空槽时每座发射器都要指定实际位置，狞獾级最多五座，裂谷级最多三座。紧凑输入也会报告狞獾级六座或裂谷级三座的超限。可对构建的版本，或从 EFT、DNA、装配链接或离线 ESI 导入的火箭狞獾级，比较弹药或状态改动。\n",
    "裂谷级其他槽位为空时，可装一个小型护盾扩展装置 I（377）、一个大型护盾扩充器I（3839）或各一个，设为 online 或 offline，驾驶员用 All 5。直接输入和已登记版本均可比较能量栅格超限，诊断给出需求与可用 MW。\n",
    "幼龙级 EFT 支持多谱式护盾增强器 II、装填鞭挞愤怒重型导弹的重型导弹发射器 II、带射程脚本的导弹制导计算机 II、10MN加力燃烧器 II、抑制型护盾能源继电器 D型、电磁护盾增效器 II 和中型热能护盾强化装置 II。兀鹫级 EFT 支持装填鞭挞重型导弹的重型导弹发射器 I。富豪级 EFT 支持跃迁核心稳定器 I 或 II、纳米纤维内部构架 II 和 Y-T8紧凑型5MN微型跃迁推进器。使用 All 0 或 All 5 比较。\n",
    "狂暴级 EFT 支持大型装甲维修器 II 和 1400mm榴弹炮 II，可装填电磁脉冲弹 L。用 All 0 或 All 5 比较能量栅格、伤害和有效装甲维修。导入时可保留超限状态，在子版本上将部分装备下线可修复装配。\n",
    "断崖级（629）使用 All 5。低槽 0 装 online 或 active 的反应式装甲增强器（4403），低槽 1 启用中型装甲维修器 II（3530）。按此顺序登记或直接传入相同装配。在低槽 0 用 set_state 或 set_reactive_armor_pattern 创建子版本。可选 fit_pattern、do_not_adapt、kinetic、uniform。选装配指标并关闭装填，incoming_damage_weights 用 [0,0,100,0] 表示纯动能，[25,25,25,25] 表示默认的均匀伤害。这些权重用于衡量维修量，并在 fit_pattern 下决定抗性适应。返回所选增强器模式、来袭伤害权重、按承受伤害比例表示的 armor_resonance 和 effective_armor_repair_hp_per_s（EHP/s）。\n",
    "狂怒者级 EFT 支持损伤控制 I、10MN加力燃烧器 I 和双联150mm磁轨炮 I 各一件，炮台可装填反物质轨道弹 M。无人机舱可有一组地精灵 I，最多五架出战，货舱可携带反物质轨道弹 M 或地精灵 I。ESI 导入支持相同类型，磁轨炮空仓，无人机收回。比较已装配且有一组数量大于零的无人机的狂怒者级，使用 All 0 或 All 5。\n",
    "旧版金鹏级 EFT（29984）支持在对应子系统槽安装放大节点、辅助保护幕墙或隐形优化器，以及加速弹射舱和燃料催化器。使用 All 0 或 All 5。\n",
    "带弹药的金鹏级使用 All 5，装电子效能组合逻辑元件、辅助保护幕墙或隐形优化器、加速弹射舱、燃料催化器，高槽 0 启用一座装填鞭挞重型导弹的重型导弹发射器 II。可在原槽位替换防御子系统。返回 subsystem_attributes 中的原始 shield_hp、armor_hp 和 capacitor_gj，以及装配后的发射器与槽位容量。",
);
