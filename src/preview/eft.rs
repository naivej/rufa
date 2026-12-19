//! Bounded EFT import for qualified ordinary hulls and equipment.
//!
//! Section and stub handling follows Pyfa `service/port/eft.py`.
use std::{
    collections::{HashMap, VecDeque},
    fmt::Write,
    sync::{Arc, LazyLock, Mutex},
};

use rusqlite::{Connection, OptionalExtension, params_from_iter};

use super::{
    fitting_restrictions::{FittingRestrictions, RejectedModule},
    model::{EftRackObservation, EftRackObservations},
};
use crate::{
    CargoStack, DroneStack, Fit, Module, ModuleState, Slot, TypeId,
    catalog::CatalogError,
    refine_data::{
        AFTERBURNER_10MN_II, APPLICATION_T2_MODULES, CARACAL, COMPACT_5MN_MICROWARPDRIVE, DRAKE,
        KESTREL, MAGNATE, MJOLNIR_ROCKET, MODULES, ModuleSupport,
        SMALL_CORE_DEFENSE_FIELD_EXTENDER_I, TEMPEST, VEXOR, VULTURE, archived_eft_modules,
        find_module, is_local_rig,
    },
    refine_tengu::{MAX_SUBSYSTEM_POSITIONS, SUBSYSTEM_CAPACITY, TENGU, subsystem_kind},
};

pub(super) const MAX_CACHED_IMPORTS: usize = 16;
pub(super) const ARCHIVED_HULLS: [TypeId; 5] = [DRAKE, VULTURE, MAGNATE, TEMPEST, VEXOR];
const EFT_HULLS: [TypeId; 8] = [
    KESTREL, CARACAL, DRAKE, VULTURE, MAGNATE, TEMPEST, VEXOR, TENGU,
];
type CachedImport = Result<Arc<ImportedFit>, ImportIssue>;

pub(super) fn archived_module_type_ids() -> impl Iterator<Item = TypeId> {
    ARCHIVED_HULLS
        .into_iter()
        .flat_map(archived_eft_modules)
        .copied()
}

pub(super) fn archived_module_support(hull: TypeId, id: TypeId) -> Option<&'static ModuleSupport> {
    archived_eft_modules(hull)
        .contains(&id)
        .then(|| find_module(id, true))
        .flatten()
}

pub(super) fn fitted_default_state(hull: TypeId, support: &ModuleSupport) -> ModuleState {
    // Pyfa's Port and Add Module command use activeStateLimit for these modules.
    if hull == MAGNATE && matches!(support.id, 10998 | 11640) {
        ModuleState::Online
    } else {
        support.default_state()
    }
}

fn uses_fitted_group_limits(hull: TypeId) -> bool {
    matches!(hull, MAGNATE | VEXOR)
}

pub(super) fn supports_rig(hull: TypeId, id: TypeId) -> bool {
    (hull == KESTREL && id == SMALL_CORE_DEFENSE_FIELD_EXTENDER_I)
        || (archived_eft_modules(hull).contains(&id) && is_local_rig(id))
}

// Combined Pyfa service.conversions.all, verified by the file matrix pilot.
static PORT_ALIASES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    include_str!("pyfa_port_aliases.tsv")
        .lines()
        .map(|line| line.split_once('\t').expect("verified Pyfa alias"))
        .collect()
});

pub(super) fn port_type_name(name: &str) -> &str {
    PORT_ALIASES.get(name).copied().unwrap_or(name)
}

// Python 3.12's Unicode 15.0 decimal digits (Nd) occur in groups of ten.
// The alternate DNA pilot checks each group against the pinned Python runtime.
pub(super) fn decimal_value(c: char) -> Option<u32> {
    if c.is_ascii() {
        return c.to_digit(10);
    }
    const ZEROES: &[u32] = &[
        0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6,
        0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
        0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0,
        0xff10, 0x104a0, 0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0,
        0x11650, 0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0, 0x11f50, 0x16a60,
        0x16ac0, 0x16b50, 0x1d7ce, 0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0,
        0x1e950, 0x1fbf0,
    ];
    let code = u32::from(c);
    let preceding = ZEROES.partition_point(|zero| *zero <= code);
    let digit = code - *ZEROES.get(preceding.checked_sub(1)?)?;
    (digit < 10).then_some(digit)
}

/// Match the line boundaries of Pyfa's `str.splitlines()` before parsing EFT.
pub(super) fn lines(raw: &str) -> impl Iterator<Item = &str> {
    let mut previous_cr = false;
    raw.split_inclusive(is_line_boundary)
        .filter_map(move |line| {
            let after_cr = std::mem::replace(&mut previous_cr, line.ends_with('\r'));
            if after_cr && line == "\n" {
                return None;
            }
            Some(line.trim_end_matches(is_line_boundary))
        })
}

pub(super) fn is_line_boundary(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{000b}' | '\u{000c}' | '\u{001c}'
            ..='\u{001e}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

pub(super) fn is_pyfa_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}

pub(super) fn first_content_line(raw: &str) -> Option<&str> {
    lines(raw)
        .map(|line| line.trim_matches(is_pyfa_whitespace))
        .find(|line| !line.is_empty())
}

pub(super) struct EftCatalog {
    // Name lookup is loaded once from the already verified database. This also
    // distinguishes an unknown name from known, unsupported equipment.
    names: HashMap<Arc<str>, TypeId>,
    // None marks collisions. A translated name alone must never pick one of several IDs.
    chinese_names: HashMap<Arc<str>, Option<TypeId>>,
    pub(super) locale: crate::Locale,
    compatible_charges: HashMap<TypeId, Vec<TypeId>>,
    fitting_restrictions: FittingRestrictions,
    export_items: HashMap<TypeId, ExportItem>,
    pub(super) xml_files: super::xml::FileRules,
    cache: Mutex<VecDeque<(Arc<str>, CachedImport)>>,
}

struct ExportItem {
    name: String,
    chinese_name: Option<Arc<str>>,
    multi_buy_order: usize,
}

struct SectionModule<'a> {
    line: usize,
    name: &'a str,
    slot: Slot,
    placement: Result<AdmittedModule<'a>, RejectedModule>,
}

enum SectionRow<'a> {
    Stub,
    Module(SectionModule<'a>),
    Counted {
        line: usize,
        type_id: TypeId,
        quantity: u32,
    },
}

#[derive(Clone, Copy)]
enum Hold {
    DroneBay,
    Cargo,
    Mixed,
}

struct CarriedRow {
    line: usize,
    type_id: TypeId,
    quantity: u32,
    hold: Hold,
}

struct AdmittedModule<'a> {
    type_id: TypeId,
    charge: Option<&'a str>,
    supported_charges: &'static [TypeId],
    state: ModuleState,
}

struct ImportPlacement {
    hull: TypeId,
    racks: [ImportRack; 5],
    hardpoints_used: [usize; 2],
    groups_fitted: HashMap<u32, usize>,
    has_drone_bay: bool,
    carried: Vec<CarriedRow>,
}

impl ImportPlacement {
    fn collect_carried(&mut self, fit: &mut Fit) -> Result<(), ImportIssue> {
        for row in self.carried.drain(..) {
            let in_bay = row.type_id == crate::refine_drones::HOBGOBLIN_I
                && match row.hold {
                    Hold::DroneBay => true,
                    Hold::Cargo => false,
                    Hold::Mixed => !self.has_drone_bay,
                };
            let count = if in_bay {
                if let Some(stack) = fit.drones.iter_mut().find(|s| s.type_id == row.type_id) {
                    &mut stack.quantity
                } else {
                    fit.drones.push(DroneStack {
                        mutation: None,
                        type_id: row.type_id,
                        quantity: 0,
                        active_quantity: 0,
                    });
                    &mut fit.drones.last_mut().unwrap().quantity
                }
            } else if let Some(stack) = fit.cargo.iter_mut().find(|s| s.type_id == row.type_id) {
                &mut stack.quantity
            } else {
                fit.cargo.push(CargoStack {
                    type_id: row.type_id,
                    quantity: 0,
                });
                &mut fit.cargo.last_mut().unwrap().quantity
            };
            *count = count.checked_add(row.quantity).ok_or_else(|| {
                issue(
                    "invalid_quantity",
                    row.line,
                    "The total stack quantity must fit in a u32.",
                )
            })?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct ImportRack {
    slots: Vec<Option<Module>>,
    fitted: usize,
}

impl ImportRack {
    fn leave_empty_on_refusal(&mut self, capacity: usize) {
        // Port leaves the original physical dummy in place for a refused row.
        if self.slots.len() < capacity {
            self.slots.push(None);
        }
    }

    fn normalize(
        &mut self,
        capacity: usize,
        limited_active_type: Option<TypeId>,
    ) -> Option<EftRackObservation> {
        let over_width = self.slots.len() > capacity;
        let active_limited_module = |module: &Module| {
            Some(module.type_id) == limited_active_type && module.state == Some(ModuleState::Active)
        };
        let adjust_active_states = limited_active_type.is_some()
            && self
                .slots
                .iter()
                .flatten()
                .filter(|module| active_limited_module(module))
                .nth(1)
                .is_some();
        if !over_width && !adjust_active_states {
            return None;
        }
        let observe = |slots: &[Option<Module>]| {
            slots
                .iter()
                .map(|module| module.as_ref().map(super::module_view))
                .chain(std::iter::repeat(None))
                .take(capacity.max(slots.len()))
                .collect()
        };
        let port = observe(&self.slots);
        // Pyfa fill counts fitted modules and dummies within the original rack.
        // Port's appended dummies carry a slot enum that fill skips by identity.
        let extra_fitted = self.slots.iter().skip(capacity).flatten().count();
        self.remove_empty_slots(extra_fitted);
        if adjust_active_states {
            // The last active instance retains its state when Pyfa loads the fit.
            for module in self
                .slots
                .iter_mut()
                .rev()
                .flatten()
                .filter(|module| active_limited_module(module))
                .skip(1)
            {
                module.state = Some(ModuleState::Online);
            }
        }
        let first_load = observe(&self.slots);

        // Keep surviving physical dummies and fitted modules. The suffix
        // contains the same appended entries after Pyfa removes physical dummies.
        let remaining_physical = capacity - extra_fitted;
        let mut index = 0;
        self.slots.retain(|row| {
            let keep = index < remaining_physical || row.is_some();
            index += 1;
            keep
        });
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if let Some(module) = slot {
                module.slot_index = Some(index as u32);
            }
        }
        Some(EftRackObservation { port, first_load })
    }

    fn remove_empty_slots(&mut self, mut count: usize) {
        if count != 0 {
            self.slots.retain(|row| {
                if row.is_none() && count != 0 {
                    count -= 1;
                    return false;
                }
                true
            });
        }
    }
}

pub(super) struct ImportedFit {
    pub(super) title: Arc<str>,
    pub(super) fit: Arc<Fit>,
    pub(super) issues: Vec<ImportIssue>,
    pub(super) rack_observations: Option<Arc<EftRackObservations>>,
    pub(super) tengu_subsystem_width: Option<usize>,
}

#[derive(Clone, Debug)]
pub(super) struct ImportIssue {
    pub(super) code: &'static str,
    pub(super) line: usize,
    pub(super) detail: String,
}

fn issue(code: &'static str, line: usize, detail: impl Into<String>) -> ImportIssue {
    ImportIssue {
        code,
        line,
        detail: detail.into(),
    }
}

fn load_compatible_charges(db: &Connection) -> Result<HashMap<TypeId, Vec<TypeId>>, CatalogError> {
    let modules: Vec<_> = MODULES
        .iter()
        .chain(APPLICATION_T2_MODULES)
        .map(|module| module.id)
        .chain(archived_module_type_ids())
        .collect();
    let parameters = vec!["?"; modules.len()].join(", ");
    // Port tests the charge before fitting the module, using its unmodified
    // capacity, charge size and charge groups. Read the matches once at startup.
    let mut query = db.prepare(&format!(
        "SELECT module_group.typeID, charge.typeID
         FROM dgmtypeattribs AS module_group
         JOIN dgmattribs AS group_attribute ON group_attribute.attributeID = module_group.attributeID
         JOIN invtypes AS charge ON charge.groupID = module_group.value
         LEFT JOIN dgmtypeattribs AS module_capacity
           ON module_capacity.typeID = module_group.typeID AND module_capacity.attributeID = 38
         LEFT JOIN dgmtypeattribs AS charge_volume
           ON charge_volume.typeID = charge.typeID AND charge_volume.attributeID = 161
         LEFT JOIN dgmtypeattribs AS module_size
           ON module_size.typeID = module_group.typeID AND module_size.attributeID = 128
         LEFT JOIN dgmtypeattribs AS charge_size
           ON charge_size.typeID = charge.typeID AND charge_size.attributeID = 128
         WHERE module_group.typeID IN ({parameters})
           AND group_attribute.attributeName IN ('chargeGroup0', 'chargeGroup1', 'chargeGroup2', 'chargeGroup3', 'chargeGroup4')
           AND module_group.value > 0
           AND (module_capacity.value IS NULL OR charge_volume.value IS NULL OR charge_volume.value <= module_capacity.value)
           AND (COALESCE(module_size.value, 0) <= 0 OR module_size.value = charge_size.value)"
    ))?;
    let mut matches = HashMap::<TypeId, Vec<TypeId>>::new();
    let mut rows = query.query(params_from_iter(modules))?;
    while let Some(row) = rows.next()? {
        matches.entry(row.get(0)?).or_default().push(row.get(1)?);
    }
    for charges in matches.values_mut() {
        charges.sort_unstable();
        charges.dedup();
    }
    Ok(matches)
}

impl EftCatalog {
    pub(super) fn compatible_charges(&self, module: TypeId) -> &[TypeId] {
        self.compatible_charges
            .get(&module)
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn from_verified(
        db: &Connection,
        index: &super::catalog_browse::BrowseIndex,
    ) -> Result<Self, CatalogError> {
        let names = index.item_names();
        let mut by_name = HashMap::with_capacity(names.size_hint().0);
        let mut chinese_names = HashMap::new();
        for (item, translation) in names {
            // Keep Pyfa's first-row rule for canonical English names.
            let id = item.type_id;
            by_name.entry(item.name.clone()).or_insert(id);
            if let Some(translation) = translation.filter(|name| !name.is_empty()) {
                chinese_names
                    .entry(Arc::<str>::from(translation))
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(id));
            }
        }
        // Detect a wrong or incomplete database before accepting any input.
        let mut find = db.prepare(
            "SELECT c.name, g.name, t.typeName FROM invtypes t
            JOIN invgroups g USING (groupID) JOIN invcategories c USING (categoryID)
            WHERE t.typeID = ?1",
        )?;
        let mut export_items = Vec::new();
        for id in super::xml::FILE_HULLS
            .into_iter()
            .chain([
                super::xml::HOBGOBLIN_I,
                super::CORE_SCANNER_PROBE_I,
                SMALL_CORE_DEFENSE_FIELD_EXTENDER_I,
                MJOLNIR_ROCKET,
                crate::refine_data::LARGE_SHIELD_EXTENDER_I,
            ])
            .chain(ARCHIVED_HULLS)
            .chain(std::iter::once(TENGU))
            .chain(crate::refine_tengu::SUBSYSTEMS.iter().map(|&(id, _)| id))
            .chain(archived_module_type_ids().flat_map(|id| {
                std::iter::once(id).chain(
                    find_module(id, true)
                        .into_iter()
                        .flat_map(|m| m.charges.iter().copied()),
                )
            }))
            .chain(super::purchase_plan::FACTION_BALLISTIC_CONTROLS)
            .chain(super::purchase_plan::SMALL_SYNCHRONIZERS)
            .chain(
                MODULES
                    .iter()
                    .flat_map(|m| std::iter::once(m.id).chain(m.charges.iter().copied())),
            )
        {
            let names: Option<(String, String, String)> = find
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .optional()?;
            export_items.push((names.ok_or(CatalogError::Missing(id))?, id));
        }
        // Pyfa groups by category, then group and item name. Keep only the resulting order.
        export_items.sort_unstable();
        let export_items = export_items
            .into_iter()
            .enumerate()
            .map(|(multi_buy_order, ((_, _, name), id))| {
                (
                    id,
                    ExportItem {
                        name,
                        // Keep exports round-trippable when a translation is absent or ambiguous.
                        chinese_name: index
                            .translated_type_name(id, index.locale.into())
                            .filter(|&zh| {
                                chinese_names.get(zh) == Some(&Some(id))
                                    && by_name
                                        .get(port_type_name(zh))
                                        .is_none_or(|&other| other == id)
                            })
                            .map(Arc::from),
                        multi_buy_order,
                    },
                )
            })
            .collect();
        Ok(Self {
            names: by_name,
            chinese_names,
            locale: index.locale,
            compatible_charges: load_compatible_charges(db)?,
            fitting_restrictions: FittingRestrictions::load(db, &EFT_HULLS)?,
            export_items,
            xml_files: super::xml::FileRules::load(db)?,
            cache: Mutex::new(VecDeque::new()),
        })
    }

    pub(super) fn export_name(&self, id: TypeId) -> &str {
        &self.export_items[&id].name
    }

    // EFT and MultiBuy are user-facing. ESI, XML and canonical formats keep export_name().
    pub(super) fn display_name(&self, id: TypeId) -> &str {
        let item = &self.export_items[&id];
        item.chinese_name.as_deref().unwrap_or(&item.name)
    }

    pub(super) fn multi_buy_order(&self, id: TypeId) -> usize {
        self.export_items[&id].multi_buy_order
    }

    pub(super) fn type_id(&self, name: &str) -> Option<TypeId> {
        self.names
            .get(name)
            .copied()
            .or_else(|| self.chinese_names.get(name).copied().flatten())
    }

    pub(super) fn ambiguous_name(&self, name: &str) -> bool {
        !self.names.contains_key(name) && self.chinese_names.get(name) == Some(&None)
    }

    fn eft_type(&self, name: &str, line: usize) -> Result<Option<TypeId>, ImportIssue> {
        let key = port_type_name(name);
        if self.ambiguous_name(key) {
            return Err(issue(
                "ambiguous_type",
                line,
                format!("“{name}”对应多个物品，请核对 type_id 后改用英文全名。"),
            ));
        }
        Ok(self.type_id(key))
    }

    fn separator(&self, ch: char) -> bool {
        ch == ',' || (self.locale == crate::Locale::ZhCn && ch == '，')
    }

    pub(super) fn fitted_group_limit(&self, fit: &Fit, type_id: TypeId) -> Option<usize> {
        if !uses_fitted_group_limits(fit.ship_type_id) {
            return None;
        }
        let (group, limit) = self.fitting_restrictions.group_limit(type_id)?;
        (fit.modules
            .iter()
            .filter(|module| self.fitting_restrictions.group(module.type_id) == Some(group))
            .count()
            >= limit)
            .then_some(limit)
    }

    pub(super) fn export(
        &self,
        fit: &Fit,
        admitted: &[(crate::Slot, &Module)],
        title: &str,
        loaded_charges: bool,
        cargo: &[CargoStack],
    ) -> String {
        let mut text = self.export_fitted_modules(
            fit.ship_type_id,
            admitted,
            title,
            loaded_charges,
            super::fleet::racks(fit.ship_type_id),
        );
        self.append_drones(&mut text, &fit.drones, true);
        self.append_cargo(&mut text, cargo, true);
        text
    }

    pub(super) fn export_saved_collection_fit(
        &self,
        fit: &Fit,
        title: &str,
        rack_rows: [usize; 4],
    ) -> String {
        let racks = super::KESTREL_RACKS.map(|(slot, _)| (slot, rack_rows[slot as usize]));
        let has_module_rows = rack_rows != [0; 4];
        if fit.ship_type_id == KESTREL {
            let mut modules: Vec<_> = fit
                .modules
                .iter()
                .map(|m| (super::module_slot(m), m))
                .collect();
            // Saved slot indices are rack-local. Pyfa EFT groups racks even when
            // the persisted positions interleave them.
            modules.sort_by_key(|(slot, module)| (std::cmp::Reverse(*slot), module.slot_index));
            let mut text = self.export_fitted_modules(KESTREL, &modules, title, true, &racks);
            self.append_cargo(&mut text, &fit.cargo, has_module_rows);
            return text;
        }
        let mut text = self.export_fitted_modules(fit.ship_type_id, &[], title, true, &racks);
        self.append_drones(&mut text, &fit.drones, has_module_rows);
        text
    }

    fn append_drones(&self, text: &mut String, drones: &[DroneStack], has_module_rows: bool) {
        if !drones.is_empty() {
            if has_module_rows {
                text.push_str("\n\n\n");
            }
            for (i, stack) in drones.iter().enumerate() {
                if i != 0 {
                    text.push('\n');
                }
                write!(
                    text,
                    "{} x{}",
                    self.display_name(stack.type_id),
                    stack.quantity
                )
                .unwrap();
            }
        }
    }

    fn append_cargo(&self, text: &mut String, cargo: &[CargoStack], has_module_rows: bool) {
        if cargo.is_empty() {
            return;
        }
        let mut stacks: Vec<_> = cargo.iter().collect();
        stacks.sort_by_key(|stack| self.multi_buy_order(stack.type_id));
        if has_module_rows {
            text.push_str("\n\n\n");
        }
        for (i, stack) in stacks.into_iter().enumerate() {
            if i != 0 {
                text.push('\n');
            }
            write!(
                text,
                "{} x{}",
                self.display_name(stack.type_id),
                stack.quantity
            )
            .unwrap();
        }
    }

    pub(super) fn export_fitted_modules(
        &self,
        hull: TypeId,
        admitted: &[(crate::Slot, &Module)],
        title: &str,
        loaded_charges: bool,
        racks: &[(crate::Slot, usize)],
    ) -> String {
        let mut sections = Vec::new();
        let mut modules = admitted.iter().peekable();
        for &(slot, capacity) in racks.iter().take(3).rev().chain(racks.iter().skip(3)) {
            if capacity == 0 {
                continue;
            }
            let label = match slot {
                crate::Slot::Low => "Low",
                crate::Slot::Med => "Med",
                crate::Slot::High => "High",
                crate::Slot::Rig => "Rig",
                crate::Slot::Subsystem => "Subsystem",
                crate::Slot::Service => "Service",
            };
            let mut rows = Vec::with_capacity(capacity);
            for index in 0..capacity {
                let module = modules
                    .next_if(|(rack, module)| {
                        *rack == slot && module.slot_index == Some(index as u32)
                    })
                    .map(|(_, module)| *module);
                let Some(module) = module else {
                    rows.push(format!("[Empty {label} slot]"));
                    continue;
                };
                let mut row = self.display_name(module.type_id).to_owned();
                if let Some(charge) = module.charge_type_id.filter(|_| loaded_charges) {
                    row.push_str(", ");
                    row.push_str(self.display_name(charge));
                }
                if module.state == Some(ModuleState::Offline) {
                    row.push_str(" /offline");
                }
                rows.push(row);
            }
            sections.push(rows.join("\n"));
        }
        format!(
            "[{}, {}]\n\n{}",
            self.display_name(hull),
            title,
            sections.join("\n\n")
        )
    }

    pub(super) fn import_cached(&self, raw: Arc<str>) -> Result<Arc<ImportedFit>, ImportIssue> {
        if raw.len() > super::MAX_EFT_BYTES {
            return self.import(&raw).map(Arc::new);
        }
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = cache
            .iter()
            .position(|(key, _)| key.as_ref() == raw.as_ref())
        {
            let entry = cache.remove(index).expect("cache entry exists");
            let result = entry.1.clone();
            cache.push_back(entry);
            return result;
        }
        let result = self.import(&raw).map(Arc::new);
        if cache.len() == MAX_CACHED_IMPORTS {
            cache.pop_front();
        }
        cache.push_back((raw, result.clone()));
        result
    }

    pub(super) fn import(&self, raw: &str) -> Result<ImportedFit, ImportIssue> {
        let mut lines = lines(raw)
            .enumerate()
            .map(|(i, line)| (i + 1, line.trim_matches(is_pyfa_whitespace)));
        let (header_line, header) = lines
            .by_ref()
            .find(|(_, line)| !line.is_empty())
            .ok_or_else(|| issue("invalid_header", 1, "Expected [ship, fit name]."))?;
        let header = header
            .strip_prefix('[')
            .and_then(|s| s.rsplit_once(']'))
            .map(|(s, _)| s)
            .ok_or_else(|| issue("invalid_header", header_line, "Expected [ship, fit name]."))?;
        let (ship, title) = header
            .split_once(|ch| self.separator(ch))
            .ok_or_else(|| issue("invalid_header", header_line, "Expected [ship, fit name]."))?;
        let (ship, title) = (
            ship.trim_matches(is_pyfa_whitespace),
            title.trim_matches(is_pyfa_whitespace),
        );
        if ship.is_empty() || title.is_empty() {
            return Err(issue(
                "invalid_header",
                header_line,
                "Enter a ship and fit name.",
            ));
        }
        let hull = match self.eft_type(ship, header_line)? {
            Some(id) if EFT_HULLS.contains(&id) => id,
            Some(_) => {
                return Err(issue(
                    "unsupported_ship",
                    header_line,
                    format!(
                        "Ship '{ship}' is outside the supported Kestrel, Caracal, Drake, Vulture, Magnate, Tempest, Vexor and Tengu EFT scope."
                    ),
                ));
            }
            None => {
                return Err(issue(
                    "unknown_ship",
                    header_line,
                    format!("The pinned catalog has no ship named '{ship}'."),
                ));
            }
        };

        let mut issues = Vec::new();
        let mut placement = ImportPlacement {
            hull,
            racks: Default::default(),
            hardpoints_used: [0; 2],
            groups_fitted: HashMap::new(),
            has_drone_bay: false,
            carried: Vec::new(),
        };
        let mut cargo: Vec<CargoStack> = Vec::new();
        let mut application_line = None;
        let mut section = Vec::new();
        let mut section_has_cargo = false;
        let mut section_has_lines = false;
        for (line_no, line) in lines.chain(std::iter::once((0, ""))) {
            if line.is_empty() {
                if !std::mem::take(&mut section_has_lines) {
                    continue;
                }
                application_line = application_line.or(self.flush_section(
                    &mut section,
                    &mut placement,
                    std::mem::take(&mut section_has_cargo),
                    &mut issues,
                )?);
                continue;
            }
            section_has_lines = true;
            if line == "[]" {
                continue;
            }
            if let Some((reference, _)) = line.strip_prefix('[').and_then(|s| s.split_once(']'))
                && !reference.is_empty()
                && reference.chars().all(char::is_numeric)
            {
                return Err(issue(
                    "unsupported_syntax",
                    line_no,
                    "Mutation data is outside the preview.",
                ));
            }
            if line.starts_with('[') && line.ends_with(']') {
                section.push(SectionRow::Stub);
                continue;
            }
            if line.contains('[') || line.contains(']') {
                return Err(issue(
                    "unsupported_syntax",
                    line_no,
                    "Mutation data and bracketed item suffixes are outside the preview.",
                ));
            }
            let (item, offline) = if let Some(s) = line
                .strip_suffix("/offline")
                .or_else(|| line.strip_suffix("/OFFLINE"))
            {
                (s, true)
            } else {
                (line, false)
            };
            if item.trim_matches(is_pyfa_whitespace).is_empty() {
                continue;
            }
            if item.contains('/') {
                return Err(issue(
                    "unsupported_syntax",
                    line_no,
                    format!("The item syntax '{line}' is outside the preview."),
                ));
            }
            let (name, charge) = match item.split_once(|ch| self.separator(ch)) {
                Some((name, charge)) if !charge.contains(|ch| self.separator(ch)) => {
                    (name, Some(charge))
                }
                Some(_) => {
                    return Err(issue(
                        "unsupported_syntax",
                        line_no,
                        format!("The item syntax '{line}' is outside the preview."),
                    ));
                }
                None => (item.trim_matches(is_pyfa_whitespace), None),
            };
            if let Some((base, amount)) =
                name.trim_end_matches(is_pyfa_whitespace).rsplit_once(" x")
                && !amount.is_empty()
                && amount.chars().all(char::is_numeric)
                && let Some(type_id) = self.eft_type(base, line_no)?
            {
                if hull == VEXOR {
                    if offline
                        || charge.is_some()
                        || !matches!(
                            type_id,
                            crate::refine_data::ANTIMATTER_CHARGE_M
                                | crate::refine_drones::HOBGOBLIN_I
                        )
                        || !amount.bytes().all(|c| c.is_ascii_digit())
                    {
                        return Err(issue(
                            "unsupported_item",
                            line_no,
                            "Use an ASCII quantity for Hobgoblin I or Antimatter Charge M.",
                        ));
                    }
                    let quantity = amount.parse().map_err(|_| {
                        issue(
                            "invalid_quantity",
                            line_no,
                            "The stack quantity must fit in a u32.",
                        )
                    })?;
                    section.push(SectionRow::Counted {
                        line: line_no,
                        type_id,
                        quantity,
                    });
                    continue;
                }
                if !matches!(hull, KESTREL | CARACAL) {
                    return Err(issue(
                        "unsupported_item",
                        line_no,
                        format!(
                            "The qualified {} EFT carries fitted equipment only.",
                            self.export_name(hull)
                        ),
                    ));
                }
                if offline
                    || charge.is_some()
                    || !amount.bytes().all(|digit| digit.is_ascii_digit())
                    || !super::ordinary_ammunition(hull, type_id)
                {
                    return Err(issue(
                        "unsupported_item",
                        line_no,
                        format!(
                            "Use a supported ammunition name followed by x and an ASCII decimal quantity for cargo. '{name}' is outside this scope."
                        ),
                    ));
                }
                let invalid_quantity = || {
                    issue(
                        "invalid_quantity",
                        line_no,
                        format!("The total cargo quantity for '{base}' must fit in a u32."),
                    )
                };
                let quantity: u32 = amount.parse().map_err(|_| invalid_quantity())?;
                if let Some(stack) = cargo.iter_mut().find(|stack| stack.type_id == type_id) {
                    stack.quantity = stack
                        .quantity
                        .checked_add(quantity)
                        .ok_or_else(invalid_quantity)?;
                } else {
                    cargo.push(CargoStack { type_id, quantity });
                }
                section_has_cargo = true;
                continue;
            }
            if name.is_empty() || charge == Some("") {
                continue;
            }
            let Some(id) = self.eft_type(name, line_no)? else {
                issues.push(issue("unknown_item", line_no, format!("The pinned catalog has no item named '{name}'. Its slot is empty when the rack can be identified.")));
                section.push(SectionRow::Stub);
                continue;
            };
            section.push(SectionRow::Module(
                self.section_module(hull, line_no, name, id, charge, offline)?,
            ));
        }
        if let Some(line_no) = application_line.filter(|_| !cargo.is_empty()) {
            return Err(issue(
                "unsupported_item",
                line_no,
                "EFT ammunition cargo is supported with ordinary Kestrel equipment. Remove the Application Profile launcher or the cargo.",
            ));
        }
        issues.sort_by_key(|issue| issue.line);
        let mut rack_observations = EftRackObservations::new();
        let mut modules = Vec::new();
        let [high, med, low, rig, subsystem] = std::mem::take(&mut placement.racks);
        for (slot, mut rack) in [
            (Slot::Low, low),
            (Slot::Med, med),
            (Slot::High, high),
            (Slot::Rig, rig),
        ] {
            let capacity = super::fleet::racks(hull)[slot as usize].1;
            let limited_active_type = match (hull, slot) {
                (DRAKE, Slot::Med) => Some(AFTERBURNER_10MN_II),
                (MAGNATE, Slot::Med) => Some(COMPACT_5MN_MICROWARPDRIVE),
                _ => None,
            };
            if let Some(observation) = rack.normalize(capacity, limited_active_type) {
                rack_observations.insert(slot, observation);
            }
            modules.extend(rack.slots.into_iter().flatten());
        }
        let tengu_subsystem_width = if hull == TENGU {
            // Port's subsystem dummies keep their enum type while fill counts the integer slot.
            let width = SUBSYSTEM_CAPACITY + subsystem.slots.len() - subsystem.fitted;
            if width > MAX_SUBSYSTEM_POSITIONS as usize {
                return Err(issue(
                    "unsupported_subsystem_layout",
                    1,
                    "The archived Tengu scope supports up to three subsystem gaps.",
                ));
            }
            modules.extend(subsystem.slots.into_iter().flatten());
            Some(width)
        } else {
            None
        };
        let mut fit = Fit::from_modules(hull, modules);
        fit.cargo = cargo;
        placement.collect_carried(&mut fit)?;
        if hull == TENGU
            && fit.modules.iter().any(|module| {
                matches!(
                    module.type_id,
                    crate::refine_tengu::ELECTRONIC_EFFICIENCY_GATE
                        | crate::refine_data::HEAVY_MISSILE_LAUNCHER_II
                )
            })
            && !crate::refine_tengu::supports_charged_assembly(&fit)
        {
            return Err(issue(
                "unsupported_fit_shape",
                header_line,
                "Use the charged Tengu from describe_environment with all four supported subsystems and one active Heavy Missile Launcher II loaded with Scourge Heavy Missile.",
            ));
        }
        if hull == VEXOR
            && let Some((_, detail)) = crate::refine_data::vexor_eft_scope_issue(&fit)
        {
            return Err(issue("unsupported_fit_shape", header_line, detail));
        }
        Ok(ImportedFit {
            title: title.into(),
            fit: Arc::new(fit),
            issues,
            rack_observations: (!rack_observations.is_empty()).then(|| Arc::new(rack_observations)),
            tengu_subsystem_width,
        })
    }

    fn section_module<'a>(
        &self,
        hull: TypeId,
        line: usize,
        name: &'a str,
        type_id: TypeId,
        charge: Option<&'a str>,
        offline: bool,
    ) -> Result<SectionModule<'a>, ImportIssue> {
        let tengu_launcher =
            hull == TENGU && type_id == crate::refine_data::HEAVY_MISSILE_LAUNCHER_II;
        if hull == TENGU && ((!tengu_launcher && subsystem_kind(type_id).is_none()) || offline) {
            return Err(issue(
                "unsupported_item",
                line,
                "Use only the qualified online Tengu subsystems in this archived EFT workflow.",
            ));
        }
        if let Some(rejected) = self
            .fitting_restrictions
            .rejected_module(hull, type_id, name)
        {
            return Ok(SectionModule {
                line,
                name,
                slot: rejected.slot,
                placement: Err(rejected),
            });
        }
        let support = if tengu_launcher {
            Some(&crate::refine_data::TENGU_CHARGED_LAUNCHER)
        } else if hull == CARACAL {
            super::ordinary_modules(hull).find(|spec| spec.id == type_id)
        } else if hull != KESTREL {
            archived_module_support(hull, type_id)
        } else {
            MODULES
                .iter()
                .chain(APPLICATION_T2_MODULES)
                .find(|support| support.id == type_id)
        };
        let (slot, default_state, supported_charges) = match support {
            Some(support) => (
                support.slot(),
                fitted_default_state(hull, support),
                super::editing_charges(hull, support),
            ),
            None if supports_rig(hull, type_id) => (Slot::Rig, ModuleState::Online, &[][..]),
            None if hull == TENGU => (Slot::Subsystem, ModuleState::Online, &[][..]),
            None => {
                let hull = self.export_name(hull);
                return Err(issue(
                    "unsupported_item",
                    line,
                    format!("Item '{name}' is outside the supported {hull} EFT equipment."),
                ));
            }
        };
        Ok(SectionModule {
            line,
            name,
            slot,
            placement: Ok(AdmittedModule {
                type_id,
                charge,
                supported_charges,
                state: if offline {
                    ModuleState::Offline
                } else {
                    default_state
                },
            }),
        })
    }

    fn flush_section(
        &self,
        section: &mut Vec<SectionRow<'_>>,
        placement: &mut ImportPlacement,
        has_cargo: bool,
        issues: &mut Vec<ImportIssue>,
    ) -> Result<Option<usize>, ImportIssue> {
        while matches!(section.last(), Some(SectionRow::Stub)) {
            section.pop();
        }
        let mut hold = Hold::Mixed;
        let mut has_counted = false;
        if placement.hull == VEXOR {
            // An actual section can be empty after Pyfa trims its trailing
            // placeholders. Its all-drone check still supplies a bay.
            if section.iter().all(|entry| {
                matches!(
                    entry,
                    SectionRow::Counted {
                        type_id: crate::refine_drones::HOBGOBLIN_I,
                        ..
                    }
                )
            }) {
                placement.has_drone_bay = true;
                hold = Hold::DroneBay;
            } else if section
                .iter()
                .all(|entry| matches!(entry, SectionRow::Counted { .. }))
            {
                hold = Hold::Cargo;
            }
            has_counted = section
                .iter()
                .any(|entry| matches!(entry, SectionRow::Counted { .. }));
        }
        let mut types = section.iter().filter_map(|entry| match entry {
            SectionRow::Module(row) => Some(row.slot),
            _ => None,
        });
        let first = types.next();
        // Pyfa retains rack stubs only in a pure module section.
        let stub_rack =
            first.filter(|&first| !has_cargo && !has_counted && types.all(|rack| rack == first));
        let mut application_line = None;
        for entry in section.drain(..) {
            if let SectionRow::Counted {
                line,
                type_id,
                quantity,
            } = entry
            {
                placement.carried.push(CarriedRow {
                    line,
                    type_id,
                    quantity,
                    hold,
                });
            } else if let SectionRow::Module(row) = entry {
                let rack_index = row.slot as usize;
                let capacity = if row.slot == Slot::Subsystem {
                    SUBSYSTEM_CAPACITY
                } else {
                    super::fleet::racks(placement.hull)[rack_index].1
                };
                let rack = &mut placement.racks[rack_index];
                if rack.fitted == capacity {
                    issues.push(issue(
                        "rack_full",
                        row.line,
                        format!(
                            "The rack already has {capacity} fitted modules. '{}' was omitted.",
                            row.name
                        ),
                    ));
                    continue;
                }
                let admitted = match row.placement {
                    Ok(admitted) => admitted,
                    Err(rejected) => {
                        issues.push(issue(rejected.code, row.line, rejected.detail));
                        rack.leave_empty_on_refusal(capacity);
                        continue;
                    }
                };
                if row.slot == Slot::Subsystem
                    && rack.slots.iter().flatten().any(|module| {
                        subsystem_kind(module.type_id) == subsystem_kind(admitted.type_id)
                    })
                {
                    return Err(issue(
                        "unsupported_subsystem_layout",
                        row.line,
                        "Select a single supported Tengu subsystem of each kind.",
                    ));
                }
                if uses_fitted_group_limits(placement.hull)
                    && let Some((group, limit)) =
                        self.fitting_restrictions.group_limit(admitted.type_id)
                    && placement.groups_fitted.get(&group).copied().unwrap_or(0) >= limit
                {
                    issues.push(issue(
                        "fitted_group_limit",
                        row.line,
                        format!(
                            "'{}' was omitted because the fit already has {limit} modules from its fitting group.",
                            row.name
                        ),
                    ));
                    rack.leave_empty_on_refusal(capacity);
                    continue;
                }
                if ARCHIVED_HULLS.contains(&placement.hull)
                    && let Some((kind, limit)) =
                        self.xml_files.hardpoint(placement.hull, admitted.type_id)
                {
                    if placement.hardpoints_used[kind] == limit {
                        issues.push(issue(
                            "hardpoint_limit",
                            row.line,
                            format!(
                                "'{}' was omitted because no matching hardpoint is free.",
                                row.name
                            ),
                        ));
                        rack.leave_empty_on_refusal(capacity);
                        continue;
                    }
                    placement.hardpoints_used[kind] += 1;
                }
                // An omitted module cannot supply a charge or change the import scope.
                let charge_type_id = self.import_charge(row.line, row.name, &admitted, issues)?;
                let type_id = admitted.type_id;
                if uses_fitted_group_limits(placement.hull)
                    && let Some(group) = self.fitting_restrictions.group(type_id)
                {
                    *placement.groups_fitted.entry(group).or_default() += 1;
                }
                if APPLICATION_T2_MODULES
                    .iter()
                    .any(|module| module.id == type_id)
                {
                    application_line.get_or_insert(row.line);
                }
                rack.slots.push(Some(Module {
                    type_id,
                    charge_type_id,
                    slot_index: Some(rack.slots.len() as u32),
                    state: Some(admitted.state),
                    range_m: None,
                    spool: None,
                    mutation: None,
                }));
                rack.fitted += 1;
            } else if let Some(rack) = stub_rack {
                placement.racks[rack as usize].slots.push(None);
            }
        }
        Ok(application_line)
    }

    fn import_charge(
        &self,
        line: usize,
        name: &str,
        module: &AdmittedModule<'_>,
        issues: &mut Vec<ImportIssue>,
    ) -> Result<Option<TypeId>, ImportIssue> {
        let Some(charge_name) = module
            .charge
            .map(|name| name.trim_matches(is_pyfa_whitespace))
        else {
            return Ok(None);
        };
        match self.eft_type(charge_name, line)? {
            None => issues.push(issue(
                "unknown_charge",
                line,
                format!("The pinned catalog has no charge named '{charge_name}'. The charge was omitted."),
            )),
            Some(charge) if module.supported_charges.contains(&charge) => return Ok(Some(charge)),
            Some(charge) if self.compatible_charges(module.type_id).binary_search(&charge).is_ok() => {
                return Err(issue(
                    "unsupported_charge",
                    line,
                    format!("Charge '{charge_name}' fits '{name}' and is outside the supported preview."),
                ));
            }
            Some(_) => issues.push(issue(
                "incompatible_charge",
                line,
                format!("Charge '{charge_name}' is incompatible with '{name}'. The module was imported unloaded."),
            )),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> EftCatalog {
        EftCatalog {
            export_items: HashMap::new(),
            chinese_names: HashMap::new(),
            locale: crate::Locale::En,
            compatible_charges: HashMap::new(),
            fitting_restrictions: Default::default(),
            xml_files: Default::default(),
            names: [
                ("Kestrel", KESTREL),
                ("Caracal", CARACAL),
                ("Mjolnir Rocket", MJOLNIR_ROCKET),
                ("Light Missile Launcher I", 499),
                ("Rocket Launcher I", 10629),
                ("Scourge Light Missile", 210),
                ("Scourge Rocket", 266),
                ("Hobgoblin I", 2454),
                ("Ballistic Control System I", 12274),
                ("Damage Control I", 2046),
                ("1MN Afterburner I", 439),
                ("Small Shield Booster I", 399),
                ("Cap Recharger I", 1195),
                ("Small Shield Extender I", 377),
            ]
            .into_iter()
            .map(|(name, id)| (Arc::from(name), id))
            .collect(),
            cache: Mutex::new(VecDeque::new()),
        }
    }

    #[test]
    fn accepted_fit_preserves_pyfa_rack_order() {
        let raw = include_str!("../../tests/fixtures/kestrel-insufficient-skills.eft");
        let imported = catalog().import(raw).unwrap();
        assert_eq!(
            imported
                .fit
                .modules
                .iter()
                .map(|m| (m.type_id, m.slot_index))
                .collect::<Vec<_>>(),
            vec![
                (12274, Some(0)),
                (2046, Some(1)),
                (439, Some(0)),
                (399, Some(1)),
                (1195, Some(2)),
                (377, Some(3)),
                (499, Some(0)),
                (499, Some(1)),
                (499, Some(2)),
                (499, Some(3))
            ]
        );
    }

    #[test]
    fn rocket_charges_follow_the_imported_hull_and_preserve_sparse_slots() {
        let mut catalog = catalog();
        catalog
            .compatible_charges
            .insert(10629, vec![266, MJOLNIR_ROCKET]);
        let raw = "[Caracal, Trial]\nRocket Launcher I\n[Empty High slot]\nRocket Launcher I, Mjolnir Rocket /offline\n\nMjolnir Rocket x7\nMjolnir Rocket x3";
        let imported = catalog.import(raw).unwrap();
        assert!(imported.issues.is_empty());
        let fit = &imported.fit;
        assert_eq!(fit.modules[0].charge_type_id, None);
        let offline = &fit.modules[1];
        assert_eq!(offline.slot_index, Some(2));
        assert_eq!(offline.state, Some(ModuleState::Offline));
        assert_eq!(offline.charge_type_id, Some(MJOLNIR_ROCKET));
        assert_eq!(fit.cargo.len(), 1);
        assert_eq!(
            (fit.cargo[0].type_id, fit.cargo[0].quantity),
            (MJOLNIR_ROCKET, 10)
        );
        for (hull, charge) in [("Kestrel", "Mjolnir Rocket"), ("Caracal", "Scourge Rocket")] {
            let raw = format!("[{hull}, Wrong]\nRocket Launcher I, {charge}");
            assert_eq!(
                catalog.import(&raw).err().unwrap().code,
                "unsupported_charge"
            );
        }
    }

    #[test]
    fn unknown_middle_slot_does_not_shift_the_next_launcher() {
        let raw = include_str!("../../tests/fixtures/kestrel-unknown-middle-slot.eft");
        let imported = catalog().import(raw).unwrap();
        assert_eq!(imported.issues.len(), 1);
        assert_eq!(imported.issues[0].line, 4);
        assert_eq!(
            imported
                .fit
                .modules
                .iter()
                .map(|m| (m.type_id, m.charge_type_id, m.slot_index))
                .collect::<Vec<_>>(),
            vec![(499, Some(210), Some(0)), (10629, Some(266), Some(2))]
        );
    }

    #[test]
    fn empty_brackets_do_not_create_a_rack_slot() {
        let imported = catalog()
            .import("[Kestrel, test]\nLight Missile Launcher I\n[]\nRocket Launcher I")
            .unwrap();
        assert_eq!(
            imported
                .fit
                .modules
                .iter()
                .map(|m| (m.type_id, m.slot_index))
                .collect::<Vec<_>>(),
            vec![(499, Some(0)), (10629, Some(1))]
        );
    }

    #[test]
    fn comma_boundaries_match_pyfa_slot_handling() {
        for line in ["Light Missile Launcher I,", ", Scourge Light Missile"] {
            let fit = catalog()
                .import(&format!("[Kestrel, test]\n{line}\nRocket Launcher I"))
                .unwrap();
            assert!(fit.issues.is_empty());
            assert_eq!(fit.fit.modules[0].slot_index, Some(0));
        }
        let fit = catalog().import("[Kestrel, test]\nLight Missile Launcher I ,Scourge Light Missile\nRocket Launcher I").unwrap();
        assert_eq!(fit.issues.len(), 1);
        assert_eq!(fit.fit.modules[0].slot_index, Some(1));
    }

    #[test]
    fn pyfa_whitespace_and_bare_offline_do_not_shift_slots() {
        let fit = catalog()
            .import("[Kestrel, \u{1f}A\u{1f}]\n/offline\n\u{1f}Rocket Launcher I\u{1f}")
            .unwrap();
        assert_eq!(&*fit.title, "A");
        assert!(fit.issues.is_empty());
        assert_eq!(fit.fit.modules[0].slot_index, Some(0));
    }

    #[test]
    fn quantity_items_are_not_misreported_as_unknown_modules() {
        let err = catalog()
            .import("[Kestrel, test]\n\nHobgoblin I x5")
            .err()
            .unwrap();
        assert_eq!(err.code, "unsupported_item");
        assert_eq!(err.line, 3);
    }

    #[test]
    fn numeric_mutation_headers_and_unicode_quantities_are_rejected() {
        for line in ["[123] suffix", "[4294967296]", "[٢] suffix"] {
            let err = catalog()
                .import(&format!("[Kestrel, test]\n{line}\nRocket Launcher I"))
                .err()
                .unwrap();
            assert_eq!(err.code, "unsupported_syntax");
        }
        let err = catalog()
            .import("[Kestrel, test]\nScourge Light Missile x٢")
            .err()
            .unwrap();
        assert_eq!(err.code, "unsupported_item");
        let fit = catalog()
            .import("[Kestrel, test]\n[+1]\nRocket Launcher I")
            .unwrap();
        assert_eq!(fit.fit.modules[0].slot_index, Some(1));
    }

    #[test]
    fn repeated_content_shares_fit_and_evicts_least_recently_used() {
        let catalog = catalog();
        let first = catalog
            .import_cached(Arc::from("[Kestrel, first]"))
            .unwrap();
        let again = catalog
            .import_cached(Arc::from(String::from("[Kestrel, first]")))
            .unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(Arc::ptr_eq(&first.fit, &again.fit));
        for i in 0..15 {
            catalog
                .import_cached(Arc::from(format!("[Kestrel, {i}]").as_str()))
                .unwrap();
        }
        catalog
            .import_cached(Arc::from("[Kestrel, first]"))
            .unwrap();
        catalog.import_cached(Arc::from("[Kestrel, new]")).unwrap();
        let cache = catalog.cache.lock().unwrap();
        assert_eq!(cache.len(), 16);
        assert!(
            cache
                .iter()
                .any(|(key, _)| key.as_ref() == "[Kestrel, first]")
        );
        assert!(!cache.iter().any(|(key, _)| key.as_ref() == "[Kestrel, 0]"));
    }

    #[test]
    fn rejected_input_is_cached_with_its_diagnostic() {
        let catalog = catalog();
        let first = catalog
            .import_cached(Arc::from("bad header"))
            .err()
            .unwrap();
        let second = catalog
            .import_cached(Arc::from("bad header"))
            .err()
            .unwrap();
        assert_eq!(
            (first.code, first.line, first.detail),
            (second.code, second.line, second.detail)
        );
        assert_eq!(catalog.cache.lock().unwrap().len(), 1);
    }

    #[test]
    fn concurrent_imports_share_one_cached_result() {
        let catalog = Arc::new(catalog());
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let catalog = Arc::clone(&catalog);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    catalog
                        .import_cached(Arc::from("[Kestrel, concurrent]"))
                        .unwrap()
                })
            })
            .collect();
        let results: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(
            results
                .iter()
                .all(|result| Arc::ptr_eq(&results[0], result))
        );
        assert_eq!(catalog.cache.lock().unwrap().len(), 1);
    }
}
