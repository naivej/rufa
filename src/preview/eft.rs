//! Bounded EFT import for the qualified Kestrel preview slice.
//!
//! Section and stub handling follows Pyfa v2.70.0 `service/port/eft.py`.
//! The qualified slice accepts the supported Kestrel equipment.
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use rusqlite::{Connection, OptionalExtension};

use crate::{
    Fit, Module, ModuleState, TypeId,
    catalog::CatalogError,
    refine_data::{APPLICATION_T2_MODULES, KESTREL, MODULES},
};

pub(super) const MAX_CACHED_IMPORTS: usize = 16;
type CachedImport = Result<Arc<ImportedFit>, ImportIssue>;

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

fn is_line_boundary(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{000b}' | '\u{000c}' | '\u{001c}'
            ..='\u{001e}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

pub(super) struct EftCatalog {
    // Name lookup is loaded once from the already verified database. This also
    // distinguishes an unknown name from known, unsupported equipment.
    names: HashMap<String, TypeId>,
    cache: Mutex<VecDeque<(Arc<str>, CachedImport)>>,
}

pub(super) struct ImportedFit {
    pub(super) title: Arc<str>,
    pub(super) fit: Arc<Fit>,
    pub(super) issues: Vec<ImportIssue>,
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

impl EftCatalog {
    pub(super) fn from_verified(db: &Connection) -> Result<Self, CatalogError> {
        let mut stmt =
            db.prepare("SELECT typeName, typeID FROM invtypes WHERE typeName IS NOT NULL")?;
        let names = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<HashMap<String, TypeId>, _>>()?;
        // Detect a wrong or incomplete database before accepting any input.
        let mut find = db.prepare("SELECT typeName FROM invtypes WHERE typeID = ?1")?;
        for id in std::iter::once(KESTREL).chain(
            MODULES
                .iter()
                .flat_map(|m| std::iter::once(m.id).chain(m.charges.iter().copied())),
        ) {
            let name: Option<String> = find.query_row([id], |row| row.get(0)).optional()?;
            if name.is_none() {
                return Err(CatalogError::Missing(id));
            }
        }
        Ok(Self {
            names,
            cache: Mutex::new(VecDeque::new()),
        })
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
        let mut lines = lines(raw).enumerate().map(|(i, line)| (i + 1, line.trim()));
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
            .split_once(',')
            .ok_or_else(|| issue("invalid_header", header_line, "Expected [ship, fit name]."))?;
        let (ship, title) = (ship.trim(), title.trim());
        if ship.is_empty() || title.is_empty() {
            return Err(issue(
                "invalid_header",
                header_line,
                "Enter a ship and fit name.",
            ));
        }
        match self.names.get(ship) {
            Some(&KESTREL) => {}
            Some(_) => {
                return Err(issue(
                    "unsupported_ship",
                    header_line,
                    format!("Ship '{ship}' is outside the supported Kestrel preview."),
                ));
            }
            None => {
                return Err(issue(
                    "unknown_ship",
                    header_line,
                    format!("The pinned catalog has no ship named '{ship}'."),
                ));
            }
        }

        let mut issues = Vec::new();
        let mut racks: [Vec<Option<Module>>; 3] = Default::default();
        let mut section: Vec<Option<(usize, Module)>> = Vec::new();
        for (line_no, line) in lines.chain(std::iter::once((0, ""))) {
            if line.is_empty() {
                flush_section(&mut section, &mut racks)?;
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                if line[1..line.len() - 1].parse::<u32>().is_ok() {
                    return Err(issue(
                        "unsupported_syntax",
                        line_no,
                        "Mutation data is outside the preview.",
                    ));
                }
                section.push(None);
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
                (s.trim_end(), true)
            } else {
                (line, false)
            };
            if item.contains('/') {
                return Err(issue(
                    "unsupported_syntax",
                    line_no,
                    format!("The item syntax '{line}' is outside the preview."),
                ));
            }
            let (name, charge) = match item.split_once(',') {
                Some((name, charge)) if !charge.contains(',') => (name.trim(), Some(charge.trim())),
                Some(_) => {
                    return Err(issue(
                        "unsupported_syntax",
                        line_no,
                        format!("The item syntax '{line}' is outside the preview."),
                    ));
                }
                None => (item.trim(), None),
            };
            if let Some((base, amount)) = name.rsplit_once(" x")
                && !amount.is_empty()
                && amount.bytes().all(|b| b.is_ascii_digit())
                && self.names.contains_key(base)
            {
                return Err(issue(
                    "unsupported_item",
                    line_no,
                    format!("Quantity item '{base}' is outside the supported preview."),
                ));
            }
            let Some(&id) = self.names.get(name) else {
                issues.push(issue("unknown_item", line_no, format!("The pinned catalog has no item named '{name}'. Its slot is empty when the rack can be identified.")));
                section.push(None);
                continue;
            };
            let Some(support) = MODULES
                .iter()
                .chain(APPLICATION_T2_MODULES)
                .find(|m| m.id == id)
            else {
                return Err(issue(
                    "unsupported_item",
                    line_no,
                    format!("Item '{name}' is outside the supported preview equipment."),
                ));
            };
            let charge_type_id = match charge {
                None => None,
                Some(charge_name) => match self.names.get(charge_name) {
                    None => {
                        issues.push(issue(
                            "unknown_charge",
                            line_no,
                            format!("The pinned catalog has no charge named '{charge_name}'. The charge was omitted."),
                        ));
                        None
                    }
                    Some(id) if support.charges.contains(id) => Some(*id),
                    Some(_) => {
                        return Err(issue(
                            "unsupported_charge",
                            line_no,
                            format!(
                                "Charge '{charge_name}' for '{name}' is outside the supported preview."
                            ),
                        ));
                    }
                },
            };
            let state = if offline {
                ModuleState::Offline
            } else {
                support.default_state()
            };
            section.push(Some((
                line_no,
                Module {
                    type_id: id,
                    charge_type_id,
                    slot_index: None,
                    state: Some(state),
                    range_m: None,
                    spool: None,
                    mutation: None,
                },
            )));
        }
        let modules = racks
            .into_iter()
            .rev()
            .flat_map(|rack| rack.into_iter().flatten())
            .collect();
        Ok(ImportedFit {
            title: title.into(),
            fit: Arc::new(Fit::from_modules(KESTREL, modules)),
            issues,
        })
    }
}

fn rack_index(id: TypeId) -> usize {
    MODULES
        .iter()
        .chain(APPLICATION_T2_MODULES)
        .find(|m| m.id == id)
        .expect("supported module")
        .slot() as usize
}

fn flush_section(
    section: &mut Vec<Option<(usize, Module)>>,
    racks: &mut [Vec<Option<Module>>; 3],
) -> Result<(), ImportIssue> {
    while section.last().is_some_and(Option::is_none) {
        section.pop();
    }
    let mut types = section.iter().flatten().map(|(_, m)| rack_index(m.type_id));
    let first = types.next();
    let same_rack = first.is_some() && types.all(|rack| Some(rack) == first);
    for entry in section.drain(..) {
        match entry {
            None if same_rack => racks[first.unwrap()].push(None),
            Some((line, mut module)) => {
                let rack = rack_index(module.type_id);
                let index = racks[rack].len();
                let capacity = super::KESTREL_RACKS[rack].1;
                if index >= capacity {
                    return Err(issue(
                        "unsupported_slot",
                        line,
                        "This rack exceeds the Kestrel slot count. Remove excess equipment.",
                    ));
                }
                module.slot_index = Some(index as u32);
                racks[rack].push(Some(module));
            }
            None => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> EftCatalog {
        EftCatalog {
            names: [
                ("Kestrel", KESTREL),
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
            .map(|(name, id)| (name.to_owned(), id))
            .collect(),
            cache: Mutex::new(VecDeque::new()),
        }
    }

    fn legacy_fixture(name: &str) -> String {
        let fixtures = std::env::var_os("RUFA_FIXTURES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures")
            });
        std::fs::read_to_string(fixtures.join("inputs/legacy-eft/inputs").join(name))
            .expect("read pinned legacy EFT fixture")
    }

    #[test]
    fn accepted_fit_preserves_pyfa_rack_order() {
        let raw = legacy_fixture("kestrel-insufficient-skills.eft");
        let imported = catalog().import(&raw).unwrap();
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
    fn unknown_middle_slot_does_not_shift_the_next_launcher() {
        let raw = legacy_fixture("kestrel-unknown-middle-slot.eft");
        let imported = catalog().import(&raw).unwrap();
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
    fn quantity_items_are_not_misreported_as_unknown_modules() {
        let err = catalog()
            .import("[Kestrel, test]\n\nHobgoblin I x5")
            .err()
            .unwrap();
        assert_eq!(err.code, "unsupported_item");
        assert_eq!(err.line, 3);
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
