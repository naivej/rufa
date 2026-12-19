# EVE 配船中英术语表

[中文指南](guide.md) · [英文原文](../glossary.md) · [比较装配](comparing.md)

可按中文名、英文名或常见缩写查找。舰队聊天里说 “more alpha” 是想提高单轮伤害，装配写 “Alpha-friendly” 则表示阿尔法克隆也能用。涉及具体装备时，以游戏数据库中的名称和类型 ID 为准。

[武器与伤害](#武器与伤害) · [机动控距与跃迁](#机动控距与跃迁) · [锁定反跳与电子战](#锁定反跳与电子战) · [船体装配与驾驶员](#船体装配与驾驶员) · [防御维修与电容](#防御维修与电容) · [无人机舰队与旗舰](#无人机舰队与旗舰) · [采矿扫描与作战环境](#采矿扫描与作战环境)

## 武器与伤害

| 中文 | 英文与简称 | 含义 |
| --- | --- | --- |
| **单轮伤害，齐射伤害** | Alpha strike (alpha, volley damage) | 一组就绪武器同时开火一次造成的伤害，单位为 HP。舰队说“能不能一轮带走”，问的是能否赶在维修生效前用一次齐射击毁目标。 [资料](https://wiki.eveuniversity.org/EVE_Lexicon) |
| **每秒伤害、纸面 DPS 和实际 DPS** | Damage per second (DPS), paper DPS and applied DPS | 纸面 DPS 是给定弹药、技能和装备状态下的理论输出。实际 DPS 还要看目标的距离、运动、信号半径和所选抗性等条件。 |
| **爆发 DPS 与持续 DPS** | Burst DPS and sustained DPS | 爆发看短时间的输出，持续看较长交战中的平均值。比较时要说明是否计入装填、超载、预热和电容续航。 |
| **射速与循环时间** | Rate of fire (RoF) and cycle time | 循环时间是两次启用之间的秒数。循环越短，每分钟能打出的齐射越多。每 10 秒造成 3000 HP 伤害，不计装填时为 300 DPS。 |
| **等效炮台数** | Effective turrets | 把船体伤害和射速加成折算成无加成的同款炮台数量。加达里战列巡洋舰操作 V 下，猛鲑级六门中型混合炮加 25% 伤害，等效 7.5 门。 [资料](https://wiki.eveuniversity.org/Ferox) |
| **弹仓、换弹与装填** | Magazine, reload and clip | 弹仓是武器一次能容纳的弹药。重新装填会中断射击，对高爆发、长装填的快速导弹发射器尤其重要。 |
| **伤害类型与伤害分布** | Damage types and damage profile | 电磁、热能、动能和爆炸分别受每层防御对应抗性的影响。伤害分布表示各类型占比，均匀伤害通常指各占 25%。 |
| **伤害应用，打得实不实** | Damage application | 指在特定交战条件下真正打到目标的伤害占潜在伤害的比例。网子或目标标记能提高导弹的实际伤害，纸面 DPS 可以保持不变。 [资料](https://wiki.eveuniversity.org/Missile_mechanics) |
| **火力投送** | Damage projection | 指在给定距离保持有效输出的能力。近距离纸面 DPS 较低的装配，也可能在远处持续压制对手。 |
| **最佳射程与失准距离** | Optimal range and falloff | 在最佳射程内，炮台没有距离惩罚。目标角速度为零时，最佳射程加一倍失准处的命中率为 50%，加两倍失准时为 6.25%。 [资料](https://wiki.eveuniversity.org/Turret_mechanics) |
| **炮台跟踪** | Tracking | 炮台跟上横向移动目标的能力。目标角速度越大、信号半径越小，越难命中。 [资料](https://wiki.eveuniversity.org/Turret_mechanics) |
| **横向速度** | Transversal velocity (transversal) | 相对速度中垂直于两舰视线的部分，单位为 m/s。两舰同向同速平行飞行时，即使都很快，横向速度也为零。 [资料](https://wiki.eveuniversity.org/Velocity) |
| **角速度** | Angular velocity (angular) | 两舰视线转动的速率，单位为 rad/s。用横向速度除以间距即可得到。横向速度为 1000 m/s 时，相距 10 km 对应 0.10 rad/s，相距 20 km 对应 0.05 rad/s。 [资料](https://wiki.eveuniversity.org/Velocity) |
| **钻炮底** | Getting under the guns | 贴近敌舰并保持较高的横向速度，让对方炮台跟不上。直冲目标时，即使速度很快，角速度也可能接近零。 [资料](https://wiki.eveuniversity.org/Turret_mechanics) |
| **径向速度** | Radial velocity (radial) | 相对速度中沿两舰视线的部分，单位为 m/s。正值表示距离增大，负值表示接近。 [资料](https://wiki.eveuniversity.org/Velocity) |
| **信号半径与信号膨胀** | Signature radius (sig, sig radius) and sig bloom | 信号半径以米为单位，表示目标在武器和传感器眼中的大小。开微型跃迁推进器或被目标标记会让信号半径增大。 [资料](https://wiki.eveuniversity.org/Signature_radius) |
| **爆炸半径与爆炸速度** | Explosion radius and explosion velocity | 导弹伤害应用取决于目标信号半径相对爆炸半径的大小，以及目标速度相对爆炸速度的大小。小而快的目标即使迎面飞来也能减伤。 [资料](https://wiki.eveuniversity.org/Missile_mechanics) |
| **导弹飞行速度与飞行时间** | Missile velocity and flight time | 两者决定导弹能否追上目标。目标高速远离时，即使发射一刻还在标称射程内，导弹也可能追不上。 [资料](https://wiki.eveuniversity.org/Missiles) |
| **射弹炮台，自动加农炮与火炮** | Projectile turrets (AC, arty) | 自动加农炮（AC）偏近战，常在失准区作战。远程火炮（arty）以单轮伤害大、射击间隔长著称。 |
| **混合炮台，疾速炮与磁轨炮** | Hybrid turrets (blasters, rails) | 疾速炮适合近战，磁轨炮适合远程。两者都消耗电容和混合弹药，造成动能与热能伤害。 |
| **能量炮台，脉冲与集束激光** | Energy turrets (lasers, pulse, beams) | 脉冲激光偏近程，集束激光偏远程。频率晶体决定射程与电磁、热能伤害之间的取舍。 [资料](https://wiki.eveuniversity.org/Turrets) |
| **导弹与发射器简称** | Missile and launcher shorthand (LM, LML, RLML, HM, HML, HAM, HAML, RHML) | LML 和 RLML 分别为轻型、快速轻型导弹发射器，都发射轻型导弹（LM）。HML 和 RHML 发射重型导弹（HM）。HAML 发射射程较短的重型攻击导弹（HAM）。 |
| **火箭、鱼雷与巡航导弹** | Rockets, torpedoes (torps) and cruise missiles | 火箭是护卫舰级的近程弹药。鱼雷和巡航导弹属于战列舰级武器，鱼雷通常用射程与伤害应用换取更高伤害。 [资料](https://wiki.eveuniversity.org/Missiles) |
| **精准、愤怒、标枪与狂乱** | Precision, Fury, Javelin and Rage | 常见 T2 导弹型号。精准降低伤害以改善应用，愤怒用应用换伤害。短程系列中标枪偏射程，狂乱偏伤害。 |
| **武器增伤装备** | Weapon damage modules (gyro, magstab, heat sink, BCS, DDA) | 回转稳定器强化射弹炮，磁性力场稳定器强化混合炮，散热槽强化激光。弹道控制系统（BCS 或 BCU）强化导弹，无人机伤害增效装置（DDA）强化无人机。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **索敌与制导装备** | Tracking computer (TC), tracking enhancer (TE) and guidance modules | 索敌计算机（TC）是可装脚本的主动中槽装备，索敌增强器（TE）是被动低槽装备。导弹制导计算机（MGC）和导弹制导增强器（MGE）改善导弹射程或伤害应用。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **预热，逐轮增伤或增修** | Spool-up (ramp, ramp-up) | 熵能分解者持续攻击同一目标时伤害逐轮增加。突变适应远程装甲维修器的维修量也会逐轮增加。更换目标会重置累积效果。 [资料1](https://wiki.eveuniversity.org/Turrets) [资料2](https://wiki.eveuniversity.org/Logistics) |
| **炸弹、立体炸弹与轰炸** | Bomb, smartbomb and bomb run | 隐形轰炸舰发射炸弹造成区域伤害。立体炸弹以本舰为中心造成范围伤害，无需锁定目标。 [资料1](https://wiki.eveuniversity.org/Bombs) [资料2](https://wiki.eveuniversity.org/Smartbombs) |
| **电弧弦投射器，链式闪电** | Vorton projector (chain lightning) | 伊甸联合防御阵线的武器，放电可从主目标跳向附近目标。伤害应用受爆炸属性、目标速度和信号半径影响。 [资料](https://wiki.eveuniversity.org/Vorton_Projectors) |

## 机动控距与跃迁

| 中文 | 英文与简称 | 含义 |
| --- | --- | --- |
| **起跳时间，对齐时间** | Align time (time to warp) | 舰船从静止开始，朝跃迁目标加速到亚光速最高速度 75% 所需的时间，由质量和惯性系数决定。原本正向其他方向飞行时可能更久。 [资料](https://wiki.eveuniversity.org/Acceleration) |
| **秒跳，两秒内起跳** | Insta-align (instawarp, sub-2-second align, sub-2s) | 旅行装常用说法，指从静止到进入跃迁落在两个服务器时刻内。起跳时间 1.90 秒的船，从处理命令起通常需要两次模拟更新。 [资料](https://wiki.eveuniversity.org/Instant_align) |
| **一秒内起跳，单个服务器时刻起跳** | Sub-1-second align (sub-one-second align, sub-1s, one-tick align) | 从静止起跳时间低于 1.00 秒。0.99 秒的船可在一个服务器时刻达到速度门槛，1.01 秒则需要两个。高速模式下的赫卡特级可以做到。泡泡等跃迁限制仍有效。 [资料1](https://wiki.eveuniversity.org/Travel_fits#Hecate) [资料2](https://wiki.eveuniversity.org/Server_tick) |
| **服务器时刻** | Server tick (tick) | EVE 通常每秒更新一次移动状态。从鼠标点击开始计时，还要算上服务器收到命令的时机。 [资料](https://wiki.eveuniversity.org/Server_tick) |
| **预对齐，朝向** | Pre-aligned | 已经朝跃迁目标飞行并达到起跳速度，服务器处理命令后即可跃迁。静止时船模看起来朝向哪里都没有加速优势。 [资料](https://wiki.eveuniversity.org/Acceleration) |
| **灵活性与惯性系数** | Agility (inertia modifier) | 惯性系数和质量一起决定加速和转向能力。质量相同时，惯性系数越低，起跳越快。 |
| **加力燃烧器，AB** | Afterburner (AB) | 提高亚光速航速，开启时没有 MWD 那样的信号膨胀。被跃迁扰频器命中时仍可运行。 [资料](https://wiki.eveuniversity.org/Propulsion_equipment) |
| **微型跃迁推进器，MWD** | Microwarpdrive (MWD) | 大幅提高亚光速航速，代价是耗电和增大信号半径。舰队里的 burn 常指开推进装备接近或拉开距离。 [资料](https://wiki.eveuniversity.org/Propulsion_equipment) |
| **双推、跨级推和推进装备** | Dual prop, oversized prop and prop mod | 双推常指同时带 AB 和 MWD。跨级推是装更大一级的推进装备，如给护卫舰装 10MN 加力燃烧器，开启时也会增加质量。 |
| **微型跳跃引擎与微型跳跃力场发生器** | Micro Jump Drive (MJD) and Micro Jump Field Generator (MJFG, boosh) | MJD 预热结束后将本舰向前跳跃一段距离。boosh 通常指用 MJFG 带着附近符合条件的船一起跳。 [资料](https://wiki.eveuniversity.org/Propulsion_equipment) |
| **控距、风筝、近战与短反风筝** | Range control (kite, brawl, scram kite) | 风筝船靠速度和射程保持有利距离。近战船贴身输出。短反风筝在跃迁扰频器射程边缘控住对手，同时避开近战船的最佳输出区。 |
| **弹弓机动与螺旋接近** | Slingshot and spiral approach | 弹弓机动靠突然反向让追击者冲过头或丢失反跳。螺旋接近则在缩短距离时维持对敌方炮台的横向速度。 [资料](https://wiki.eveuniversity.org/Velocity) |
| **纳米、惯稳和超速** | Nano, i-stab and overdrive | 纳米纤维内部构架以结构 HP 换速度和灵活性。惯性稳定器改善灵活性但增大信号半径，超载喷注系统以货舱换极速。Nano 也指高速机动作战风格。 [资料](https://wiki.eveuniversity.org/Travel_fits) |
| **跃迁速度** | Warp speed (AU/s) | 单位为天文单位每秒（AU/s）。总行程用时还受起跳、跃迁加速和减速影响。 [资料](https://wiki.eveuniversity.org/Warp_mechanics) |
| **隐形与隐秘行动隐形** | Cloak and covert ops cloak (covops cloak) | 隐形能隐藏舰船并限制部分操作。兼容船体装隐秘行动隐形装置后可以隐形跃迁。过门隐形是通过星门后的临时保护。 [资料](https://wiki.eveuniversity.org/Cloaking) |
| **隐跳，MWD 加隐形起跳** | MWD cloak trick | 旅行机动。用一轮 MWD 和隐形配合，在对齐时积累速度，再解除隐形进入跃迁。通常用于装有普通隐形装置的船。 [资料](https://wiki.eveuniversity.org/Travel_fits) |

## 锁定反跳与电子战

| 中文 | 英文与简称 | 含义 |
| --- | --- | --- |
| **锁定、锁定时间与扫描分辨率** | Lock, lock time and scan resolution (scan res) | 大多数定向武器和辅助装备需要锁定。扫描分辨率越高，锁定越快。信号半径大的目标也更容易快速锁定。 [资料](https://wiki.eveuniversity.org/Targeting) |
| **秒锁、本地与远程感应增强** | Instalock, sensor booster (sebo) and remote sensor booster (resebo) | 秒锁指对特定大小的目标能极快锁定。sebo 提升本舰扫描分辨率或锁定距离，resebo 把加成给另一艘船。 [资料](https://wiki.eveuniversity.org/Targeting) |
| **感应强度与反电子对抗** | Sensor strength and ECCM | 感应强度有助于抵抗 ECM 干扰。ECCM 指反电子对抗，包括感应增强器使用的感应强度脚本。 [资料](https://wiki.eveuniversity.org/Electronic_Countermeasures) |
| **抓人、反跳与长反** | Tackle, point and long point | Tackle 泛指把敌舰留在战场。Point 常指跃迁扰断器，也用来报告已经反跳。长反通常比短反作用距离远，目标仍可使用 MWD。 [资料](https://wiki.eveuniversity.org/Tackling) |
| **跃迁扰频器，短反** | Warp scrambler (scram, short point) | 近距离反跳装备，可以关闭目标的 MWD 或阻止微型跳跃。普通短反通常提供两点扰频强度。 [资料](https://wiki.eveuniversity.org/Tackling) |
| **网子与重型网** | Stasis webifier (web) and grappler | 停滞缠绕光束降低目标的亚光速最高速度。重型停滞捕捉光束是战列舰级近距离减速装备，进入失准区后效果减弱。 [资料](https://wiki.eveuniversity.org/Tackling) |
| **跃迁核心强度与跃迁核心稳定器** | Warp core strength, warp core stabilizer (WCS, stab) | 跃迁核心强度抵消定向反跳。跃迁核心稳定器启用时增加强度，也会带来锁定和无人机带宽惩罚。 [资料](https://wiki.eveuniversity.org/Tackling) |
| **泡泡、轻拦与重拦** | Bubble, dictor and HIC | 泡泡是范围跃迁扰断力场。轻型拦截舰发射扰断探针，重型拦截舰可在自身周围生成力场，也可装脚本集中作用于单一目标。 [资料](https://wiki.eveuniversity.org/Tackling) |
| **拦截失效，免疫泡泡** | Interdiction nullification (nullifier, nullified) | 效果生效时，符合条件的舰船可以忽略跃迁扰断泡泡。定向长反和短反仍能将其留下。 [资料](https://wiki.eveuniversity.org/Travel_fits) |
| **电子战与电子对抗** | Electronic warfare (EWAR) and ECM | 电子战泛指削弱对手的多类手段。ECM 按目标感应强度判定干扰成功率。被干扰的舰船仍能锁定施加干扰的来源舰。 [资料1](https://wiki.eveuniversity.org/Electronic_warfare) [资料2](https://wiki.eveuniversity.org/Electronic_Countermeasures) |
| **感应抑阻、索敌扰断与制导干扰** | Sensor dampener (damp), tracking disruptor (TD) and guidance disruptor (GD) | 感应抑阻降低锁定距离或扫描分辨率。TD 削弱炮台跟踪或射程，GD 削弱导弹射程或伤害应用。脚本可强化特定方向的作用。 [资料](https://wiki.eveuniversity.org/Electronic_warfare) |
| **目标标记，标记器** | Target painter (TP, paint) | 增大目标信号半径的投射装备。标记目标后，全队的导弹和炮台都可能打得更实。 [资料](https://wiki.eveuniversity.org/Electronic_warfare) |

## 船体装配与驾驶员

| 中文 | 英文与简称 | 含义 |
| --- | --- | --- |
| **船体、装配与配船** | Hull, fit and fitting | 船体是舰船型号，例如裂谷级。装配包含船体、装备、弹药、无人机和货舱物品。配船是选择并安装这些装备的过程。战报里的 in hull 指已经打到结构。 [资料](https://wiki.eveuniversity.org/Fitting_ships) |
| **槽位与槽组** | Slots and racks (highs, mids, lows) | 装备分布在高、中、低槽，同一类组成一组。装完主武器后还可放毁电或探针发射器等功能装备的高槽叫 utility high。 |
| **炮台与发射器挂点** | Hardpoints | 船体分别限制炮台和发射器数量。即使有空高槽，加装武器也需要对应的剩余挂点和装配资源。 [资料](https://wiki.eveuniversity.org/Fitting_ships) |
| **装配资源，CPU 和能量栅格** | Fitting resources (CPU, PG, grid) | CPU 用 tf 表示，能量栅格（PG）用 MW 表示。Grid tight 指栅格余量很小。太空中启用装备消耗的能量由电容提供。 [资料](https://wiki.eveuniversity.org/Fitting_ships) |
| **补 CPU 和栅格的装备及改装件** | Fitting modules and rigs (co-proc, RCU, MAPC, ACR) | 协处理器加 CPU。反应堆控制元件和微型辅助能源核心增加能量栅格。辅助电源路由器是加栅格的改装件。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **改装件与校准值** | Rig and calibration | 改装件装在尺寸匹配的改装件槽，消耗船体的校准值。拆卸已安装的改装件通常会摧毁它。 [资料](https://wiki.eveuniversity.org/Rig) |
| **装备、装料与脚本** | Module, charge and script | 装备装在舰船上，装料则装进装备，例如弹药、电容注电器装料或脚本。脚本让效果偏向某个方向，如跟踪或射程。 |
| **货物、货舱和专用舱** | Cargo, cargo hold and specialized hold | 备用弹药和换装装备可放在货舱。货舱里的物品不提供装配效果。专用舱只能装特定类别的货物，容量单独计算。 |
| **科技等级与衍生型号** | Tech level and meta variant (T1, T2, T3, named, compact, enduring, restrained) | T1 和 T2 标明装备或舰船系列。T3 常指战略巡洋舰和战术驱逐舰。具名、紧凑型、持久型、抑制型等型号在装配资源、耗电和负面效果之间有所取舍。 [资料](https://wiki.eveuniversity.org/Fitting_ships) |
| **势力、死亡空间、官员与奢华装** | Faction, deadspace, officer and bling | 势力、死亡空间和官员是不同的装备系列。Bling 泛指特别昂贵的装备，通常是为某项装配或性能优势而选用。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **船体加成、特有加成与舰队制式** | Hull bonus, role bonus and doctrine | 船体可同时有随技能增长的加成和固定角色加成。Doctrine 是舰队统一约定的装配和分工，通常围绕射程、防御及后勤支援制定。 |
| **舰船分级简称** | Ship class shorthand (frig, dessie, BC, BS) | frig 是护卫舰，dessie 是驱逐舰，BC 是战列巡洋舰，BS 是战列舰。巡洋舰和战列巡洋舰是两个不同级别。 [资料](https://wiki.eveuniversity.org/Ships) |
| **突击护卫舰、截击舰、重突与电子攻击护卫舰** | Assault frigate (AF), interceptor (inty, ceptor), HAC and EAF | 截击舰擅长高速追击和反跳。重型突击巡洋舰（HAC）与突击护卫舰（AF）侧重战斗，电子攻击护卫舰（EAF）侧重电子战。 [资料](https://wiki.eveuniversity.org/Ships) |
| **玩家对战、环境战斗与刷怪** | Player versus player (PvP), player versus environment (PvE) and ratting | PvP 装配用于和其他玩家交战。PvE 装配面向游戏控制的对手。Ratting 指猎杀 NPC 海盗，常按敌对势力选择伤害类型与防御抗性。 [资料](https://wiki.eveuniversity.org/EVE_Lexicon) |
| **战术驱逐舰，T3D** | Tactical destroyer (T3D) and mode | 可以在防御、高速和狙击模式间切换。模式改变实际属性，具体取决于船体提供的灵活性、锁定等加成。 [资料](https://wiki.eveuniversity.org/Tactical_Destroyers) |
| **战略巡洋舰与子系统，T3C** | Strategic cruiser (T3C) and subsystem | 战略巡洋舰有核心、防御、攻击和推进四类子系统。更换后可能改变槽位布局、防御、武器加成和辅助功能。 [资料](https://wiki.eveuniversity.org/Strategic_Cruisers) |
| **偷运舰、深空运输舰、跳货与黑隐** | BR, DST, JF and BLOPS | BR 是能隐秘运输的偷运舰。DST 是防御更强、有舰队机库的深空运输舰。跳跃货舰（JF）和黑隐特勤舰（BLOPS）都能跳跃，但任务不同。 [资料1](https://wiki.eveuniversity.org/Ships) [资料2](https://wiki.eveuniversity.org/Jump_drives) |
| **技能等级、辅助技能和装配技能** | Skill level, support skills and fitting skills | 技能可从 I 训练到 V。辅助技能在最低使用门槛之外改善舰船或装备表现。装配技能会改变船体 CPU、武器栅格需求等资源。 [资料](https://wiki.eveuniversity.org/Skills) |
| **阿尔法与欧米伽克隆** | Alpha clone and Omega clone | 克隆状态决定已训练技能中哪些能实际生效。Alpha fit 要能在阿尔法技能上限下使用，high-alpha fit 是指高单轮伤害。 [资料](https://wiki.eveuniversity.org/Clone_states) |
| **植入体、硬件、套装与太空舱** | Implant, hardwiring, implant set and pod | 技能硬件提供特定技能相关加成。植入体占用克隆体上的编号槽位，同套植入体之间可能相互强化。昂贵的蛋通常指插了昂贵植入体的太空舱。 [资料](https://wiki.eveuniversity.org/Implants) |
| **战斗增效剂，药** | Combat booster (drug) | 能暂时影响驾驶员的消耗品，有时会产生副作用。配船语境里的 booster 还可能指护盾回充增量器、电容注电器或提供舰队加成的船。 [资料](https://wiki.eveuniversity.org/Boosters) |
| **深渊装备、突变质体、洗属性与洗废** | Abyssal module, mutaplasmid, roll and brick | 突变质体会随机改变兼容物品的指定属性，生成一件独立的深渊物品。Bricked roll 通常指洗出了不理想的结果。Brick tank 则指高缓冲防御。 [资料](https://wiki.eveuniversity.org/Abyssal_modules) |
| **装备状态，离线、在线和启动** | Module state (offline, online, active) | offline 表示已安装但通常的运行效果不可用。online 的被动装备可以持续提供加成。active 表示装备在循环中施加主动效果。 [资料](https://wiki.eveuniversity.org/Module) |
| **超载、热量与烧毁** | Overheat (heat, overloading, hot, cold) and burnout | 可超载装备在超载时强化特定属性，同时使所在槽组积热。热量可能损坏相邻装备。烧毁的装备在修复前无法工作。Cold 指未超载时的数值。 [资料](https://wiki.eveuniversity.org/Overheating) |
| **叠加惩罚** | Stacking penalty | 部分作用于同一属性的修正会按强度排序，收益逐项递减。是否有惩罚取决于属性和修正类型，仅凭装了两件装备无法判断。 [资料](https://wiki.eveuniversity.org/Stacking_penalties) |

## 防御维修与电容

| 中文 | 英文与简称 | 含义 |
| --- | --- | --- |
| **防御、缓冲防御和重缓冲装** | Tank, buffer tank and brick tank | Tank 指装配承受伤害的手段。缓冲防御重视生命值和抗性。Brick tank 大量堆叠缓冲，常牺牲机动或伤害。 |
| **有效生命值与原始生命值** | Effective hit points (EHP) and raw HP | HP 是护盾、装甲和结构的实际点数。EHP 是在给定伤害分布下计入抗性后能承受的来袭伤害。一层有 1000 HP、对应抗性 50% 的防御有 2000 EHP。 [资料](https://wiki.eveuniversity.org/Tanking) |
| **抗性、抗性洞与全抗** | Resists, resist hole and omni tank | 每种抗性针对某层防御中的一种伤害类型。抗性洞是这一层中相对薄弱的类型。全抗装用来应对四种伤害的混合攻击。 |
| **主动防御与维修速率** | Active tank, repair rate (reps, HP/s, EHP/s) | 依靠本地护盾回充增量器或装甲维修器持续运转。HP/s 表示每秒实际修复的点数。EHP/s 表示在指定伤害分布下能抵消多少来袭 DPS。 [资料](https://wiki.eveuniversity.org/Tanking) |
| **被动回盾与回充峰值** | Passive shield tank and peak recharge | 被动盾抗依靠自然回充，速率随护盾余量变化，在约 25% 时达到峰值。堆盾量和抗性的缓冲盾装不一定以回充速度为目标。 [资料](https://wiki.eveuniversity.org/Passive_shield_tanking) |
| **速度抗与信号抗** | Speed tank and signature tank (sig tank) | 用高速度和小信号半径减少受到的实际伤害。炮台受方向和距离共同决定的角速度影响，导弹会直接计入目标速度与信号半径。 [资料1](https://wiki.eveuniversity.org/Turret_mechanics) [资料2](https://wiki.eveuniversity.org/Missile_mechanics) |
| **盾扩、甲板和三角甲插** | Shield extender (MSE, LSE), plate and trimark | 中型和大型盾扩增加护盾 HP。装甲附甲板增加装甲 HP 和质量。三角装甲聚合器是增加装甲 HP 的改装件。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **抗性增强器、多谱抗与旧称** | Hardener, multispec, invuln and EANM | 抗性增强器提高抗性。Invuln 是多谱式护盾增强器的旧称。EANM 指旧称 Energized Adaptive Nano Membrane 的装甲模块，现称多谱式电压薄膜。 [资料](https://wiki.eveuniversity.org/Fitting_ships) |
| **损伤控制，箱子与突击损控** | Damage Control (DC, DCU, suitcase) and Assault Damage Control (ADC, ADCU) | 损伤控制提高多层抗性，特别是结构抗性。突击型损伤控制可在受支持的舰船上手动启动，短时间内提供很高的抗性。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **反应式装甲增强器，自适应甲抗** | Reactive Armor Hardener (RAH) | 主动装甲抗性装备，随连续循环将抗性向最近受到的伤害类型转移。当前抗性分布取决于近期来袭伤害。 [资料](https://wiki.eveuniversity.org/Tanking) |
| **装甲维修器与双修** | Armor repairer (repper, SAR, MAR, LAR) and dual rep | SAR、MAR、LAR 分别为小、中、大型装甲维修器。双修指两件本地维修器，经常错开循环，让维修量分次生效。 |
| **辅助护盾回充增量器与辅助装甲维修器** | Ancillary shield booster (ASB) and ancillary armor repairer (AAR) | ASB 有装料时消耗电容注电器装料替代舰船电容。AAR 耗电，并消耗纳米体修复粘合剂来提高维修量。两者都存在装填空档。MASB 和 XLASB 分别指中型和超大型辅助盾修。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **电容、吉焦与耗电** | Capacitor (cap), GJ and cap draw | 舰船电容以 GJ 存储能量。装备启动消耗用每循环 GJ 表示，平均耗电和回充用 GJ/s 表示。舰队聊天里的 cap 也可能指旗舰。 [资料](https://wiki.eveuniversity.org/Capacitor) |
| **永动、电容续航与空电** | Cap stable, cap life and cap dry | 永动指给定的装备循环与进出效果能维持电容平衡。续航指特定负载下的预计持续时间。空电指电容耗尽或不足以启动下一轮。 [资料](https://wiki.eveuniversity.org/Capacitor) |
| **注电器、注电装料与电池** | Cap booster (injector), cap charges and cap battery | 电容注电器消耗装料，分次补充电容，装料可能耗尽。电容器电池提高容量，并提供抵抗敌方电容战的能力。 [资料1](https://wiki.eveuniversity.org/Capacitor) [资料2](https://wiki.eveuniversity.org/Capacitor_warfare) |
| **电容改装件与低槽装备** | Capacitor rigs and lows (CCC, SMC, CPR, PDS or PDU) | 电容器控制电路（CCC）缩短回充时间，半导体记忆电池（SMC）增加容量。电容能源继电器（CPR）改善回充但惩罚主动盾修。能源诊断系统（PDS 或 PDU）提供栅格、电容等多项小幅加成。 [资料](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide) |
| **能量中和器与掠能器，毁电和吸电** | Energy neutralizer (neut) and energy nosferatu (nos) | 毁电消耗自身电容来削减目标电容。吸电将对方电容转给本舰，通常要求目标剩余的绝对 GJ 数更大。部分船体加成能免除此条件。 [资料](https://wiki.eveuniversity.org/Capacitor_warfare) |

## 无人机舰队与旗舰

| 中文 | 英文与简称 | 含义 |
| --- | --- | --- |
| **无人机舱、带宽和控制距离** | Drone bay, bandwidth and control range | 舱容（m³）限制能带多少无人机，带宽（Mbit/s）限制能同时运行哪些无人机，控制距离限制可向多远的目标下达攻击指令。 [资料](https://wiki.eveuniversity.org/Drones) |
| **无人机编队、备机和出战无人机** | Drone flight, spares and active drones | 一组同时出战的无人机称为一个 flight。若驾驶员能控制五架，25 Mbit/s 的舰船可以放出五架各占 5 Mbit/s 的轻型无人机。多余舱容可装备机。 [资料](https://wiki.eveuniversity.org/Drones) |
| **岗哨、重型、中型和轻型无人机** | Sentry, heavy, medium and light drones | 岗哨无人机在固定位置战斗。移动式战斗无人机需要飞向目标，航速、抵达时间和跟踪都会影响实际伤害。 [资料](https://wiki.eveuniversity.org/Drones) |
| **无人机链接增效器、导航电脑和全方位索敌连接** | Drone Link Augmentor (DLA), Drone Navigation Computer and omnidirectional tracking link (omni) | DLA 延长控制距离，导航电脑提高无人机的微型跃迁推进速度，全方位索敌连接改善无人机跟踪和武器射程。 [资料](https://wiki.eveuniversity.org/Drones) |
| **ECM 无人机与维修无人机** | ECM drones (EC-300, “ECs”) and repair drones | ECM 无人机尝试干扰目标。维修无人机为友方维修。两者都与伤害无人机共用舱容、带宽和驾驶员可控制的出战数量。 [资料](https://wiki.eveuniversity.org/Drones) |
| **舰载机中队、发射管、齐射和补给** | Fighter squadron, tube, salvo and refuel | 舰载机按中队出动和作战。舱容限制携带数量，发射管限制可部署的中队数量。存活的舰载机参与攻击，部分能力的齐射次数有限，补给时恢复。 [资料](https://wiki.eveuniversity.org/Fighters) |
| **本地效果、投射效果和远程辅助** | Local effect, projected effect and remote assistance | 本地效果作用于提供效果的舰船。投射效果作用于其他舰船或目标，例如敌方网子、毁电，以及友方遥修和传电。 [资料1](https://wiki.eveuniversity.org/Electronic_warfare) [资料2](https://wiki.eveuniversity.org/Logistics) |
| **后勤、遥修与维修循环** | Logistics (logi), remote repair (RR, remote reps) and rep cycles | 后勤舰用远程盾修或甲修维持其他舰船存活。盾修通常在循环开始时生效，甲修在循环末尾生效。面对高单轮伤害时，这个时差很关键。 [资料](https://wiki.eveuniversity.org/Logistics) |
| **传电、电容链和传电伙伴** | Cap transfer, cap chain and cap buddy | 远程电容传输装备为另一艘船提供电容。电容链中的舰船相互传电来维持装备运行。Cap buddy 是分配给自己的传电伙伴。 [资料](https://wiki.eveuniversity.org/Logistics) |
| **指挥脉冲、装料与思维网络芯片** | Command burst (boosts, links), charge and mindlink | 指挥脉冲向范围内符合条件的舰队成员提供有时限的加成，具体效果由装料决定。船体加成、技能和对应的思维网络芯片可强化脉冲。 [资料](https://wiki.eveuniversity.org/Command_Bursts) |
| **舰队指挥、首要目标、锚点与斩首** | Fleet commander (FC), primary, anchor and headshot | FC 负责点名目标和指挥机动。Primary 是当前集火目标，anchor 是队员跟随走位的驾驶员。斩首指优先击毁敌方指挥。 [资料](https://wiki.eveuniversity.org/EVE_Lexicon) |
| **无畏舰、会战与高角炮** | Dreadnought (dread), siege and HAW | 无畏舰进入会战循环后，以行动能力和远程辅助换取战斗加成。高角武器（HAW）是针对非旗舰目标改善伤害应用的旗舰级武器。 [资料](https://wiki.eveuniversity.org/Capital_ships) |
| **战力辅助舰、会战支援与堡垒** | Force auxiliary (FAX), triage and bastion | 战力辅助舰（FAX）用 triage 模式提供旗舰后勤。堡垒是掠夺舰的战斗模式。两者都有固定循环和移动、受援限制，各自的用途与加成不同。 [资料1](https://wiki.eveuniversity.org/Capital_ships) [资料2](https://wiki.eveuniversity.org/Marauders) |
| **诱导力场、跳跃引擎与架桥** | Cynosural field (cyno), jump drive and bridge | 诱导力场为兼容的跳跃引擎或跳跃通道提供目的地信标。跳跃引擎带本舰跳跃，架桥让符合条件的其他舰船前往信标。 [资料](https://wiki.eveuniversity.org/Jump_drives) |

## 采矿扫描与作战环境

| 中文 | 英文与简称 | 含义 |
| --- | --- | --- |
| **采矿产量、循环与残渣** | Mining yield, cycle and residue (waste) | 产量是实际采回的矿石或冰，常用每循环或每秒 m³ 表示。残渣是矿体中额外消耗、未进入货舱的资源。 [资料](https://wiki.eveuniversity.org/Mining) |
| **露天采矿器、采集晶体与残渣倍率** | Strip miner, mining crystal and residue multiplier | 调制型露天采矿器可装兼容晶体。A 型适合均衡开采，B 型以较多残渣换取更快产出，C 型主要用于消耗矿体。 [资料](https://wiki.eveuniversity.org/Mining_crystals) |
| **工业核心、压缩与重水** | Industrial core (indy core), compression and heavy water | 工业核心消耗重水，运行期间工业指挥舰受固定循环限制，装配加成和机动性随之变化。启用适合的核心后才能运行相应的舰队采矿压缩装备。 [资料](https://wiki.eveuniversity.org/Industrial_Core) |
| **定向扫描、核心探针与作战探针** | Directional scanner (d-scan), core probes and combat probes | 定向扫描显示指定距离和角度内的接触目标。核心扫描探针可定位宇宙信号，作战扫描探针还能定位舰船和其他可扫描物体。 [资料1](https://wiki.eveuniversity.org/Directional_scanning) [资料2](https://wiki.eveuniversity.org/Probe_scanning) |
| **宇宙信号、异常与探针强度** | Cosmic signature (sig), anomaly (anom) and probe strength | 宇宙信号需要扫描定位后才能跃迁，异常可直接跃迁。探针强度影响定位信号的能力。战斗配船中的 sig 通常指舰船信号半径。 [资料](https://wiki.eveuniversity.org/Probe_scanning) |
| **数据与遗迹分析仪、病毒强度和一致性** | Data analyzer, relic analyzer, virus strength and coherence | 地点类型决定破解容器时使用哪种分析仪。破解小游戏中，病毒强度是每次攻击造成的伤害，一致性是病毒剩余的生命值。 [资料](https://wiki.eveuniversity.org/Hacking) |
| **高安、低安、零安与虫洞空间** | Highsec (HS), lowsec (LS), nullsec (NS) and wormhole space (WH, w-space) | 各类空间对泡泡、炸弹等装备有不同限制。C3、C5 等编号指虫洞星系的等级。 [资料1](https://wiki.eveuniversity.org/Tackling) [资料2](https://wiki.eveuniversity.org/Wormhole_space) |
| **星系效果、虫洞效果与深渊天气** | System effect, wormhole effect and Abyssal weather | 星系和地点效果会改变装配的工作条件。例如脉冲星虫洞星系增加护盾 HP，电子深渊改变电磁抗性与电容回充。 [资料1](https://wiki.eveuniversity.org/Wormhole_space) [资料2](https://wiki.eveuniversity.org/Abyssal_Deadspace) |
| **昇威建筑、服务装备和燃料块** | Upwell structure, service module and fuel block | 建筑可安装服务装备，提供制造等功能。服务上线时有一次性消耗，运行期间还要持续消耗燃料。 [资料](https://wiki.eveuniversity.org/Upwell_structures) |
