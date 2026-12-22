# Ship fitting

[English and Simplified Chinese terms](terms-zh.md)

EVE Online fitting terms and the shorthand pilots use in fits, fleet chat and combat reports. “More alpha” asks for a bigger volley. “Alpha-friendly” describes a fit an Alpha clone can fly.

[Weapons and damage](#weapons-and-damage) · [Movement, range control and warp](#movement-range-control-and-warp) · [Targeting, tackle and electronic warfare](#targeting-tackle-and-electronic-warfare) · [Hulls, fitting and pilots](#hulls-fitting-and-pilots) · [Tank, repairs and capacitor](#tank-repairs-and-capacitor) · [Drones, fleet support and capitals](#drones-fleet-support-and-capitals) · [Mining, scanning and operating space](#mining-scanning-and-operating-space)

## Language

### Weapons and damage

**Alpha strike (alpha, volley damage)**
Damage from firing a group of ready weapons once, measured in HP. “Can we alpha it?” asks whether one coordinated volley can destroy the target before repairs land. [Pilot terminology](https://wiki.eveuniversity.org/EVE_Lexicon)

**Damage per second (DPS), paper DPS and applied DPS**
Paper DPS is a fit’s theoretical output under the stated ammunition, skills and module states. Applied DPS is what reaches a particular target under specified conditions such as range, motion, signature radius and, when included, resistances.

**Burst DPS and sustained DPS**
Burst DPS describes a short firing window. Sustained DPS averages over a longer engagement, so specify whether reloads, heat, spool-up and capacitor endurance are included.

**Rate of fire (RoF) and cycle time**
Cycle time is the interval in seconds between activations. A shorter firing cycle gives more volleys per minute from the same weapon. A 3,000 HP volley every 10 seconds gives 300 raw DPS before reloads.

**Effective turrets**
The number of identical turrets without hull bonuses needed to match a ship’s turret paper DPS after its hull damage and rate-of-fire bonuses are applied. At Caldari Battlecruiser V, a Ferox with six medium hybrid turrets and a 25% hull damage bonus has 7.5 effective turrets. [Ferox example](https://wiki.eveuniversity.org/Ferox)

**Magazine, reload and clip**
A magazine or clip is the set of charges a weapon holds at once. The reload interrupts firing, which matters on rapid launchers with high burst damage and a long reload.

**Damage types and damage profile**
EM, thermal (therm), kinetic (kin) and explosive (exp or explo) damage meet a separate resistance on each defensive layer. A damage profile specifies their proportions. An omni or uniform profile usually means 25% of each.

**Damage application**
The fraction of potential weapon damage delivered under the engagement conditions. A web or target painter can improve a missile ship’s application while leaving its paper DPS unchanged. [Missile damage](https://wiki.eveuniversity.org/Missile_mechanics)

**Damage projection**
The ability to deliver useful damage at a given distance. A fit with good projection can keep pressure on a distant opponent even if its close-range paper DPS is lower.

**Optimal range and falloff**
A turret takes no range penalty inside optimal. Against a target with zero angular velocity, hit chance is 50% at optimal plus one falloff and 6.25% at optimal plus two falloffs. [Turret hit chance](https://wiki.eveuniversity.org/Turret_mechanics)

**Tracking**
A turret’s ability to hit a target moving across its line of sight. High angular velocity and a small target signature make tracking harder. [Tracking and signature](https://wiki.eveuniversity.org/Turret_mechanics)

**Transversal velocity (transversal)**
The component of one ship’s velocity relative to the other that runs across their line of sight, in m/s. Two ships flying parallel at the same speed have zero transversal even when both are moving fast. [Velocity](https://wiki.eveuniversity.org/Velocity)

**Angular velocity (angular)**
The rate at which the line of sight rotates, in rad/s, equal to transversal in m/s divided by separation in metres. At 1,000 m/s transversal it is 0.10 rad/s at 10 km and 0.05 rad/s at 20 km. [Velocity](https://wiki.eveuniversity.org/Velocity)

**Getting under the guns**
Flying close enough and across the target’s line of sight fast enough that its turrets struggle to track. A direct approach can leave angular velocity near zero even at high speed. [Turret mechanics](https://wiki.eveuniversity.org/Turret_mechanics)

**Radial velocity (radial)**
Relative speed along the line of sight, in m/s. Positive radial means range is opening and negative radial means the ships are closing. [Overview velocities](https://wiki.eveuniversity.org/Velocity)

**Signature radius (sig, sig radius) and sig bloom**
Signature radius, measured in metres, is a ship’s effective target size. Sig bloom is an increase in that size, for example from activating a microwarpdrive or being target painted. [Signature radius](https://wiki.eveuniversity.org/Signature_radius)

**Explosion radius and explosion velocity**
Missile application uses target signature relative to explosion radius and target speed relative to explosion velocity. A small, fast target can reduce incoming missile damage even when it flies straight at the launcher. [Missile mechanics](https://wiki.eveuniversity.org/Missile_mechanics)

**Missile velocity and flight time**
Missile speed and time in flight govern whether a missile can reach its target. A target burning away can outrun a shot fired inside its nominal range. [Missiles](https://wiki.eveuniversity.org/Missiles)

**Projectile turrets (AC, arty)**
Autocannons are the short-range projectile family and commonly fight in falloff. Artillery is the long-range family, known for large volleys and long intervals between shots.

**Hybrid turrets (blasters, rails)**
Blasters are short-range hybrid turrets and railguns are their long-range counterparts. Both consume capacitor and hybrid charges and deal kinetic and thermal damage.

**Energy turrets (lasers, pulse, beams)**
Pulse lasers are the shorter-range family and beam lasers the longer-range family. Their frequency crystals set the balance of range and EM/thermal damage. [Turret families and ammunition](https://wiki.eveuniversity.org/Turrets)

**Missile and launcher shorthand (LM, LML, RLML, HM, HML, HAM, HAML, RHML)**
A light missile launcher (LML) and rapid light missile launcher (RLML) both fire light missiles. Heavy missile launchers (HML) and rapid heavy missile launchers (RHML) fire heavy missiles. Heavy assault missile launchers (HAML) fire shorter-range heavy assault missiles (HAMs).

**Rockets, torpedoes (torps) and cruise missiles**
Rockets are short-range frigate ammunition. Torpedoes and cruise missiles are battleship-scale families, with torpedoes generally trading range and application for damage. [Launcher families](https://wiki.eveuniversity.org/Missiles)

**Precision, Fury, Javelin and Rage**
Common Tech II missile names. Precision trades damage for application and Fury trades application for damage in the guided families that use them. Javelin extends range and Rage favors damage in the shorter-range families.

**Weapon damage modules (gyro, magstab, heat sink, BCS, DDA)**
Gyrostabilizers improve projectiles, magnetic field stabilizers improve hybrids, and heat sinks improve lasers. Ballistic Control Systems (BCS or BCU) improve missiles, and Drone Damage Amplifiers (DDA) improve drone damage. [Weapon upgrades](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Tracking computer (TC), tracking enhancer (TE) and guidance modules**
A TC is an active, scriptable mid-slot turret upgrade. A TE is a passive low-slot turret upgrade. Missile Guidance Computers (MGC) and Missile Guidance Enhancers (MGE) improve missile range or application. [Fitting modules](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Spool-up (ramp, ramp-up)**
Entropic disintegrators increase damage over uninterrupted cycles on one target, and mutable remote armor repairers similarly ramp repair output. Changing targets resets that buildup. [Turrets](https://wiki.eveuniversity.org/Turrets) · [Remote repairs](https://wiki.eveuniversity.org/Logistics)

**Bomb, smartbomb and bomb run**
A bomb is a launched area-effect payload used by stealth bombers. A smartbomb pulses damage around the firing ship without needing a target lock. [Bombs](https://wiki.eveuniversity.org/Bombs) · [Smartbombs](https://wiki.eveuniversity.org/Smartbombs)

**Vorton projector (chain lightning)**
An EDENCOM weapon whose discharge can arc from the primary target to nearby targets. Its application depends on speed and signature through explosion attributes. [Vorton projectors](https://wiki.eveuniversity.org/Vorton_Projectors)

### Movement, range control and warp

**Align time (time to warp)**
The fitted time from a dead stop to reach 75% of maximum subwarp speed toward the warp destination. Mass and inertia modifier determine this time. A ship already moving in another direction can take longer. [Acceleration](https://wiki.eveuniversity.org/Acceleration)

**Insta-align (instawarp, sub-2-second align, sub-2s)**
Travel-fit shorthand for getting into warp within the two-tick align bracket from rest. A 1.90 s align takes two normal simulation ticks once the warp command begins. [Instant align](https://wiki.eveuniversity.org/Instant_align)

**Sub-1-second align (sub-one-second align, sub-1s, one-tick align)**
A fitted align time below 1.00 s from rest. A 0.99 s fit can meet the speed threshold in one tick, while 1.01 s needs two. A propulsion-mode Hecate can reach the lower bracket. Bubbles and other warp restrictions still apply. [Travel fits](https://wiki.eveuniversity.org/Travel_fits#Hecate) · [Server ticks](https://wiki.eveuniversity.org/Server_tick)

**Server tick (tick)**
EVE normally processes movement in one-second simulation steps. Timing a departure from a mouse click also includes when the server receives the command. [Server tick](https://wiki.eveuniversity.org/Server_tick)

**Pre-aligned**
Moving toward a warp destination fast enough to enter warp as soon as the command is processed. The direction a stationary ship’s model appears to face gives it no head start. [Acceleration](https://wiki.eveuniversity.org/Acceleration)

**Agility (inertia modifier)**
Together with mass, the inertia modifier determines how quickly a ship accelerates and changes its velocity vector. Lower inertia means faster alignment for the same mass.

**Afterburner (AB)**
A propulsion module that increases subwarp speed without the signature bloom of an active MWD. A warp scrambler leaves an afterburner running. [Propulsion equipment](https://wiki.eveuniversity.org/Propulsion_equipment)

**Microwarpdrive (MWD)**
A propulsion module that gives a large subwarp speed boost with capacitor and signature costs. Pilots say “burn” to mean using propulsion to close or open range. [Propulsion equipment](https://wiki.eveuniversity.org/Propulsion_equipment)

**Dual prop, oversized prop and prop mod**
A dual-prop fit carries two propulsion options, often an AB and an MWD. An oversized prop fit mounts a larger class, such as a 10MN afterburner on a frigate. The larger module also adds mass while active.

**Micro Jump Drive (MJD) and Micro Jump Field Generator (MJFG, boosh)**
After a spool delay an MJD jumps the ship forward. A “boosh” uses a field generator to carry eligible nearby ships along with the jump. [Propulsion equipment](https://wiki.eveuniversity.org/Propulsion_equipment)

**Range control (kite, brawl, scram kite)**
A kiter uses speed and reach to keep damage on an opponent at a favorable separation. A brawler closes for short-range damage. A scram kiter holds near the edge of scrambler range to tackle while staying outside a brawler’s best reach.

**Slingshot and spiral approach**
A slingshot is a course reversal intended to make a pursuing ship overshoot or lose tackle. A spiral approach closes range while keeping transversal against turrets. [Velocity](https://wiki.eveuniversity.org/Velocity)

**Nano, i-stab and overdrive**
A Nanofiber Internal Structure improves speed and agility at a hull-HP cost. An Inertial Stabilizer improves agility with a signature penalty, and an Overdrive Injector adds top speed at a cargo cost. “Nano fit” also describes a fast, mobile fighting style. [Travel fittings](https://wiki.eveuniversity.org/Travel_fits)

**Warp speed (AU/s)**
Speed in warp, given in astronomical units per second. Align time, warp acceleration and deceleration also affect how long a trip takes. [Warp mechanics](https://wiki.eveuniversity.org/Warp_mechanics)

**Cloak and covert ops cloak (covops cloak)**
A cloak conceals a ship and limits its actions. A compatible ship with a Covert Ops Cloaking Device can warp cloaked. Gate cloak is the temporary protection after a gate jump. [Cloaking](https://wiki.eveuniversity.org/Cloaking)

**MWD cloak trick**
A travel maneuver that combines an MWD cycle and a cloak to build speed while aligning, then decloaks to enter warp. It is useful on ships that carry an ordinary cloak. [Travel fits](https://wiki.eveuniversity.org/Travel_fits)

### Targeting, tackle and electronic warfare

**Lock, lock time and scan resolution (scan res)**
A target lock enables most directed weapons and support modules. Higher scan resolution shortens locking time, and a larger target signature is quicker to lock. [Targeting](https://wiki.eveuniversity.org/Targeting)

**Instalock, sensor booster (sebo) and remote sensor booster (resebo)**
“Instalock” describes very fast target acquisition on a specified target size. A sebo can improve scan resolution or targeting range on the fitted ship, and a resebo gives the bonus to another ship. [Targeting](https://wiki.eveuniversity.org/Targeting)

**Sensor strength and ECCM**
Sensor strength helps a ship resist ECM jams. ECCM means electronic counter-countermeasures, including the sensor-strength script for a sensor booster. [Electronic countermeasures](https://wiki.eveuniversity.org/Electronic_Countermeasures)

**Tackle, point and long point**
Tackle holds a target in a fight. “Point” commonly means a warp disruptor, or a call that warp disruption is applied. A long point offers more reach than an ordinary scram and leaves the target’s MWD working. [Tackling](https://wiki.eveuniversity.org/Tackling)

**Warp scrambler (scram, short point)**
A short-range tackle module that applies warp disruption and shuts down an MWD or prevents a micro jump. An ordinary scram supplies two points of disruption strength. [Tackling](https://wiki.eveuniversity.org/Tackling)

**Stasis webifier (web) and grappler**
A web reduces a target’s maximum subwarp speed. A heavy stasis grappler is a battleship-sized close-range slowing module with weakening effect in falloff. [Tackling](https://wiki.eveuniversity.org/Tackling)

**Warp core strength, warp core stabilizer (WCS, stab)**
Warp core strength counters targeted disruption. A Warp Core Stabilizer supplies extra strength when active and carries targeting and drone-bandwidth penalties. [Tackling](https://wiki.eveuniversity.org/Tackling)

**Bubble, dictor and HIC**
A bubble is an area of warp disruption. An interdictor (dictor) launches disruption probes and a heavy interdictor (HIC) can generate a field around itself or focus its generator on one target with a script. [Tackling](https://wiki.eveuniversity.org/Tackling)

**Interdiction nullification (nullifier, nullified)**
Nullification lets an eligible ship ignore warp disruption bubbles while the effect applies. A targeted point or scram can still hold the ship. [Travel fits](https://wiki.eveuniversity.org/Travel_fits)

**Electronic warfare (EWAR) and ECM**
EWAR includes several ways to impair another ship. Electronic countermeasures (ECM or jams) use a chance-based effect against sensor strength. A jammed ship can still target the source jamming it. [Electronic warfare](https://wiki.eveuniversity.org/Electronic_warfare) · [ECM](https://wiki.eveuniversity.org/Electronic_Countermeasures)

**Sensor dampener (damp), tracking disruptor (TD) and guidance disruptor (GD)**
Damps reduce targeting range or scan resolution. TDs impair turret tracking or range. GDs impair missile reach or application. Scripts specialize these effects. [Electronic warfare](https://wiki.eveuniversity.org/Electronic_warfare)

**Target painter (TP, paint)**
A projected module that enlarges a target’s signature radius. Painting can improve the whole fleet’s missile and turret application against that target. [Electronic warfare](https://wiki.eveuniversity.org/Electronic_warfare)

### Hulls, fitting and pilots

**Hull, fit and fitting**
The hull is the ship type, such as a Rifter. A fit or loadout is that hull with its equipment, charges, drones and cargo. Fitting is the act of choosing or installing that equipment. In a damage call, “in hull” means damage has reached structure HP. [Fitting ships](https://wiki.eveuniversity.org/Fitting_ships)

**Slots and racks (highs, mids, lows)**
Modules occupy high, medium and low slots, grouped into racks. A utility high is a high slot available for equipment such as a neutralizer or probe launcher after the main weapons are fitted.

**Hardpoints**
Separate hull limits on the number of turrets and launchers. An empty high slot can accept a weapon only when the hull also has the appropriate hardpoint and fitting resources. [Fitting ships](https://wiki.eveuniversity.org/Fitting_ships)

**Fitting resources (CPU, PG, grid)**
Modules draw processing capacity measured in teraflops (tf) and powergrid measured in megawatts (MW). “Grid tight” means the fit is close to its PG limit. Capacitor powers activation in space. [Fitting ships](https://wiki.eveuniversity.org/Fitting_ships)

**Fitting modules and rigs (co-proc, RCU, MAPC, ACR)**
A co-processor adds CPU. Reactor Control Units and Micro Auxiliary Power Cores supply powergrid. An Ancillary Current Router is a powergrid rig. [Module and rig guide](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Rig and calibration**
A rig occupies a size-appropriate rig slot and spends some of the ship’s calibration budget. Removing an installed rig normally destroys it. [Rigs](https://wiki.eveuniversity.org/Rig)

**Module, charge and script**
A module is fitted equipment. A charge is an item loaded into it, such as ammunition, a cap booster charge or a script. A script specializes a module’s effect, for example toward tracking or range.

**Cargo, cargo hold and specialized hold**
Cargo includes spare ammunition and refits in storage. An item in the hold grants no fitted effect. Specialized holds accept particular classes of cargo and have their own capacities.

**Tech level and meta variant (T1, T2, T3, named, compact, enduring, restrained)**
Tech I and Tech II describe equipment or ship families, while T3 commonly identifies strategic cruisers and tactical destroyers. Named module variants trade attributes such as fitting cost, capacitor demand or drawbacks. [Fitting ships](https://wiki.eveuniversity.org/Fitting_ships)

**Faction, deadspace, officer and bling**
Faction, deadspace and officer are distinct equipment families. “Bling” is pilot slang for particularly expensive equipment, often chosen for a specific fitting or performance advantage. [Module and rig guide](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Hull bonus, role bonus and doctrine**
A hull can have bonuses that scale with a ship skill and fixed role bonuses. A doctrine is a fleet’s agreed set of fits and roles, often with a particular range, tank and logistics support in mind.

**Ship class shorthand (frig, dessie, BC, BS)**
Frig and dessie mean frigate and destroyer. BC means battlecruiser and BS means battleship. A cruiser and a battlecruiser are different hull classes. [Ship classes](https://wiki.eveuniversity.org/Ships)

**Assault frigate (AF), interceptor (inty, ceptor), HAC and EAF**
Interceptors specialize in speed and tackle. Heavy assault cruisers (HACs) and assault frigates are combat hulls, and electronic attack frigates (EAFs) specialize in electronic warfare. [Ship classes](https://wiki.eveuniversity.org/Ships)

**Player versus player (PvP), player versus environment (PvE) and ratting**
A PvP fit is intended for combat with other pilots. A PvE fit is built for an activity against game-controlled opponents. Ratting means hunting NPC pirates, often with damage and tank tailored to a known faction. [Pilot terminology](https://wiki.eveuniversity.org/EVE_Lexicon)

**Tactical destroyer (T3D) and mode**
A tactical destroyer can switch between defense, propulsion and sharpshooter modes. Mode changes the effective fit, including agility or targeting bonuses where the hull provides them. [Tactical destroyers](https://wiki.eveuniversity.org/Tactical_Destroyers)

**Strategic cruiser (T3C) and subsystem**
A strategic cruiser fits core, defensive, offensive and propulsion subsystems. A subsystem swap can change slot layout, defenses, weapon bonuses and utility. [Strategic cruisers](https://wiki.eveuniversity.org/Strategic_Cruisers)

**BR, DST, JF and BLOPS**
A blockade runner (BR) is a covert transport. A deep space transport (DST) is a tougher transport with a fleet hangar. A jump freighter (JF) and a Black Ops battleship (BLOPS) are jump-capable ships with different roles. [Ship classes](https://wiki.eveuniversity.org/Ships) · [Jump drives](https://wiki.eveuniversity.org/Jump_drives)

**Skill level, support skills and fitting skills**
Skills train through levels I–V. Support skills improve a ship or its equipment beyond the minimum needed to use it. Fitting skills change resources such as hull CPU or weapon powergrid demand. [Skills](https://wiki.eveuniversity.org/Skills)

**Alpha clone and Omega clone**
Clone state determines which trained skills a pilot can use. An “Alpha fit” must work under Alpha skill limits. A “high-alpha fit” describes volley damage. [Clone states](https://wiki.eveuniversity.org/Clone_states)

**Implant, hardwiring, implant set and pod**
A hardwiring grants a specific skill-related bonus. Implants occupy numbered slots in the pilot’s clone, and matching set implants can strengthen one another. “An expensive pod” usually means an expensive set of installed implants. [Implants](https://wiki.eveuniversity.org/Implants)

**Combat booster (drug)**
A consumable that temporarily affects the pilot, sometimes with side effects. In a fit discussion, “booster” can also refer to a shield booster, capacitor booster or fleet boosting ship. [Boosters](https://wiki.eveuniversity.org/Boosters)

**Abyssal module, mutaplasmid, roll and brick**
A mutaplasmid rolls selected attributes of a compatible item to create an individual Abyssal item. A “brick” or “bricked roll” is an unfavorable result. A “brick tank” instead means a large buffer. [Abyssal modules](https://wiki.eveuniversity.org/Abyssal_modules)

**Module state (offline, online, active)**
An offline module is installed with its normal operating effects unavailable. An online passive module can grant a bonus continuously, while an active module delivers its activated effect during a cycle. [Modules](https://wiki.eveuniversity.org/Module)

**Overheat (heat, overloading, hot, cold) and burnout**
Running an eligible module hot improves a particular attribute and builds heat in its rack. Heat can damage neighboring modules. A burnt-out module stops working until repaired, while “cold” figures assume no overheat. [Overheating](https://wiki.eveuniversity.org/Overheating)

**Stacking penalty**
Certain modifiers to the same attribute give progressively smaller benefits, ranked by effect strength. The penalty depends on the affected attribute and modifier type, so fitting two modules does not by itself imply a penalty. [Stacking penalties](https://wiki.eveuniversity.org/Stacking_penalties)

### Tank, repairs and capacitor

**Tank, buffer tank and brick tank**
A tank is the fit’s means of surviving incoming damage. A buffer tank emphasizes HP and resistance. A brick tank commits heavily to buffer, often sacrificing mobility or damage.

**Effective hit points (EHP) and raw HP**
Raw HP counts shield, armor and structure points. EHP measures the incoming damage those layers can absorb after resistances for a stated damage mix. A layer with 1,000 HP and 50% resistance to the incoming type has 2,000 EHP. [Tanking](https://wiki.eveuniversity.org/Tanking)

**Resists, resist hole and omni tank**
A resistance reduces one damage type on one defensive layer. A resist hole is a relatively weak damage type on that layer. An omni tank is fitted to handle a broad mix of all four damage types.

**Active tank, repair rate (reps, HP/s, EHP/s)**
Active tank relies on cycling local shield boosters or armor repairers. HP/s measures raw repair throughput. EHP/s expresses the incoming DPS those repairs offset for a stated damage mix. [Tanking](https://wiki.eveuniversity.org/Tanking)

**Passive shield tank and peak recharge**
A passive shield tank relies on natural recharge. Its rate varies with shield level and peaks near 25%. A shield buffer fit can use extenders and resists without being built for recharge. [Passive shield tanking](https://wiki.eveuniversity.org/Passive_shield_tanking)

**Speed tank and signature tank (sig tank)**
Speed and small signature reduce incoming application. For turrets, direction and range determine angular velocity. For missiles, target speed and signature enter the damage calculation. [Turrets](https://wiki.eveuniversity.org/Turret_mechanics) · [Missiles](https://wiki.eveuniversity.org/Missile_mechanics)

**Shield extender (MSE, LSE), plate and trimark**
Medium and Large Shield Extenders add shield HP. Armor plates add armor HP and mass. A Trimark Armor Pump is a rig that increases armor HP. [Fitting modules and rigs](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Hardener, multispec, invuln and EANM**
A hardener raises resistance. “Invuln” is an older name for a Multispectrum Shield Hardener. EANM means Energized Adaptive Nano Membrane, the former name of the armor module now called a Multispectrum Energized Membrane. [Fitting ships](https://wiki.eveuniversity.org/Fitting_ships)

**Damage Control (DC, DCU, suitcase) and Assault Damage Control (ADC, ADCU)**
A Damage Control improves resistances, notably structure resists. An Assault Damage Control adds a brief, manually activated period of very high resistance on eligible ships. [Fitting modules](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Reactive Armor Hardener (RAH)**
An active armor hardener that shifts resistance toward the damage types hitting the ship over successive cycles. Its current distribution depends on recent incoming damage. [Tanking](https://wiki.eveuniversity.org/Tanking)

**Armor repairer (repper, SAR, MAR, LAR) and dual rep**
SAR, MAR and LAR mean Small, Medium and Large Armor Repairer. “Dual rep” means two local repairers, often staggered so their repairs land at different times.

**Ancillary shield booster (ASB) and ancillary armor repairer (AAR)**
An ASB consumes loaded capacitor booster charges in place of ship capacitor until empty. An AAR uses capacitor and consumes loaded Nanite Repair Paste for stronger repairs. Both have a reload gap. MASB and XLASB specify medium and extra-large shield boosters. [Module and rig guide](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Capacitor (cap), GJ and cap draw**
A ship’s capacitor stores energy in gigajoules. A module’s activation cost is GJ per cycle, while average demand and recharge are measured in GJ/s. “Cap” can also mean a capital ship in fleet chat. [Capacitor](https://wiki.eveuniversity.org/Capacitor)

**Cap stable, cap life and cap dry**
A stable fit can sustain the specified cycling modules and incoming or outgoing effects at a capacitor equilibrium. Cap life estimates endurance under a given load. “Cap dry” means the capacitor is exhausted or too low for the next activation. [Capacitor](https://wiki.eveuniversity.org/Capacitor)

**Cap booster (injector), cap charges and cap battery**
A cap booster consumes charges for discrete capacitor injections, so a fit can eventually run out of charges. A cap battery increases capacity and provides resistance to hostile capacitor warfare. [Capacitor](https://wiki.eveuniversity.org/Capacitor) · [Capacitor warfare](https://wiki.eveuniversity.org/Capacitor_warfare)

**Capacitor rigs and lows (CCC, SMC, CPR, PDS or PDU)**
Capacitor Control Circuits improve recharge time. Semiconductor Memory Cells increase capacity. A Capacitor Power Relay improves recharge with a shield-boost penalty. A Power Diagnostic System provides several smaller bonuses including grid and capacitor. [Module and rig guide](https://wiki.eveuniversity.org/Fitting_Modules_and_Rigs_Guide)

**Energy neutralizer (neut) and energy nosferatu (nos)**
A neut spends the user’s capacitor to deplete a target’s. A nos transfers capacitor to the user, ordinarily when the target has more absolute GJ than the user. Some hulls have a bonus that removes that condition. [Capacitor warfare](https://wiki.eveuniversity.org/Capacitor_warfare)

### Drones, fleet support and capitals

**Drone bay, bandwidth and control range**
Bay volume in m³ limits the drones carried, bandwidth in Mbit/s limits what can operate together, and control range limits how far away a pilot can issue an attack order against a target. [Drones](https://wiki.eveuniversity.org/Drones)

**Drone flight, spares and active drones**
A flight is a group of drones deployed together. A 25 Mbit/s ship can field five light drones at 5 Mbit/s each if the pilot can control five. Extra bay space can carry replacements. [Drones](https://wiki.eveuniversity.org/Drones)

**Sentry, heavy, medium and light drones**
Sentries fight from a stationary position. Mobile combat drones travel to their target, so flight speed, travel time and tracking affect how much damage they deliver. [Drones](https://wiki.eveuniversity.org/Drones)

**Drone Link Augmentor (DLA), Drone Navigation Computer and omnidirectional tracking link (omni)**
A DLA extends drone control range. A navigation computer increases drone MWD speed. An omnidirectional tracking link improves drone tracking and weapon ranges. [Drones](https://wiki.eveuniversity.org/Drones)

**ECM drones (EC-300, “ECs”) and repair drones**
ECM drones attempt to jam a target. Maintenance bots repair a friendly target. Both compete with damage drones for bay space, bandwidth and the pilot’s active drone limit. [Drone roles](https://wiki.eveuniversity.org/Drones)

**Fighter squadron, tube, salvo and refuel**
Fighters launch and operate in squadrons. Bay volume limits what a ship can carry, and launch tubes limit deployed squadrons. Surviving fighters contribute to the attack, and some abilities have limited salvos replenished during refueling. [Fighters](https://wiki.eveuniversity.org/Fighters)

**Local effect, projected effect and remote assistance**
A local effect applies to the ship providing it. A projected effect acts on another ship or target. Examples include hostile webs and cap warfare, friendly remote repair, and capacitor transfer. [Electronic warfare](https://wiki.eveuniversity.org/Electronic_warfare) · [Logistics](https://wiki.eveuniversity.org/Logistics)

**Logistics (logi), remote repair (RR, remote reps) and rep cycles**
Logi ships keep other ships alive using remote shield boosters or armor repairers. Shield reps normally land at the start of a cycle and armor reps at its end, which matters when a fleet takes a large volley. [Logistics](https://wiki.eveuniversity.org/Logistics)

**Cap transfer, cap chain and cap buddy**
A remote capacitor transmitter supplies energy to another ship. In a cap chain, ships exchange capacitor so the chain can sustain their modules. A cap buddy is an assigned transfer partner. [Logistics](https://wiki.eveuniversity.org/Logistics)

**Command burst (boosts, links), charge and mindlink**
A command burst gives eligible fleet members in range a timed bonus determined by its charge. Hull bonuses, skills and a matching mindlink implant can improve the burst. [Command bursts](https://wiki.eveuniversity.org/Command_Bursts)

**Fleet commander (FC), primary, anchor and headshot**
The FC calls targets and maneuvers. The primary is the current focus-fire target. An anchor is the pilot a group follows for positioning. A headshot attempts to remove an opposing FC. [Pilot terminology](https://wiki.eveuniversity.org/EVE_Lexicon)

**Dreadnought (dread), siege and HAW**
Siege is a dreadnought’s committed combat cycle, trading mobility and remote assistance for combat bonuses. High-angle weapons (HAW) are capital weapons designed to apply better to subcapital targets. [Capital ships](https://wiki.eveuniversity.org/Capital_ships)

**Force auxiliary (FAX), triage and bastion**
A FAX uses triage for capital logistics. Bastion is a marauder’s combat mode. Both commit the ship for a cycle with restrictions on movement and incoming help, but their roles and bonuses differ. [Capital ships](https://wiki.eveuniversity.org/Capital_ships) · [Marauders](https://wiki.eveuniversity.org/Marauders)

**Cynosural field (cyno), jump drive and bridge**
A cyno provides a destination beacon for compatible jump drives or jump portals. A jump drive moves its own ship, while a bridge lets other eligible ships travel to the beacon. [Jump drives](https://wiki.eveuniversity.org/Jump_drives)

### Mining, scanning and operating space

**Mining yield, cycle and residue (waste)**
Yield is the ore or ice recovered, often quoted in m³ per cycle or per second. Residue is additional resource removed from the deposit without entering the hold. [Mining](https://wiki.eveuniversity.org/Mining)

**Strip miner, mining crystal and residue multiplier**
Modulated strip miners can load compatible crystals. Type A favors balanced extraction, Type B favors faster yield with more residue, and Type C specializes in depleting the deposit. [Mining crystals](https://wiki.eveuniversity.org/Mining_crystals)

**Industrial core (indy core), compression and heavy water**
An industrial core consumes Heavy Water and commits its industrial command ship for a cycle, changing its fitting bonuses and mobility. A suitable active core enables the fitted compression equipment used for fleet mining. [Industrial Core](https://wiki.eveuniversity.org/Industrial_Core)

**Directional scanner (d-scan), core probes and combat probes**
D-scan gives a directional contact list within its selected range and angle. Core probes resolve cosmic signatures. Combat probes can also locate ships and other eligible objects. [Directional scanning](https://wiki.eveuniversity.org/Directional_scanning) · [Probe scanning](https://wiki.eveuniversity.org/Probe_scanning)

**Cosmic signature (sig), anomaly (anom) and probe strength**
A cosmic signature must be scanned down to resolve a warpable location, while anomalies are directly warpable. Probe strength affects how well probes resolve a signature. In combat fitting, “sig” commonly means ship signature radius. [Probe scanning](https://wiki.eveuniversity.org/Probe_scanning)

**Data analyzer, relic analyzer, virus strength and coherence**
Site type determines which analyzer can hack a container. Virus strength is damage dealt per attack in the hacking minigame, and coherence is the virus’s remaining health. [Hacking](https://wiki.eveuniversity.org/Hacking)

**Highsec (HS), lowsec (LS), nullsec (NS) and wormhole space (WH, w-space)**
These are operating environments with different restrictions on equipment such as bubbles and bombs. A number such as C3 or C5 denotes a wormhole-system class. [Tackling](https://wiki.eveuniversity.org/Tackling) · [Wormhole space](https://wiki.eveuniversity.org/Wormhole_space)

**System effect, wormhole effect and Abyssal weather**
System and site effects modify the conditions under which a fit operates. For example, a Pulsar wormhole system increases shield HP, while an Electrical Abyss modifies EM resistance and capacitor recharge. [Wormhole space](https://wiki.eveuniversity.org/Wormhole_space) · [Abyssal Deadspace](https://wiki.eveuniversity.org/Abyssal_Deadspace)

**Upwell structure, service module and fuel block**
A structure can fit service modules that enable activities such as manufacturing. A service has an onlining cost and an ongoing fuel requirement. [Upwell structures](https://wiki.eveuniversity.org/Upwell_structures)
