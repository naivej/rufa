//! Read inventory data once for fitting, translation lookup, Market,
//! Item Stats and skills. Merge by ID range, independent of worker order.

use super::{
    BOOSTER_GROUP, BrowseIndex, CatalogIndexes, CatalogItem, CatalogNames, IMPLANT_CATEGORY,
    LANGUAGES, MARKET, MISSING_META_LEVEL, MarketTree, ReplacementIndex, ShipGroups, SkillEdges,
    Translation, effective_group, market_publication,
};
use crate::preview::{
    item_text::{ItemText, Table, TextBuilder},
    ship_groups::RaceIndex,
};
use crate::{
    TypeId,
    catalog::{Attributes, CatalogError, VerifiedDb},
    refine_cargo::InventoryType,
};
use rusqlite::Connection;
use std::{collections::HashMap, sync::Arc};

const BOOSTER_SLOT: u16 = 1087;
const IMPLANT_SLOT: u16 = 331;

// Keep each language independently accessible after closing the verified
// database. LazyLock drops the compressed bytes once a block is expanded.
// A row keeps a stable address even if several readers inspect it at once.
type NameText = std::sync::LazyLock<Box<str>, Box<dyn FnOnce() -> Box<str> + Send + Sync>>;
pub(super) type NameBlock = [NameText; LANGUAGES];

#[derive(Default)]
struct NameBuilder {
    blocks: Vec<NameBlock>,
    pending: [String; LANGUAGES],
}

impl NameBuilder {
    fn append(&mut self, language: usize, name: &str) -> Result<Translation, CatalogError> {
        let len =
            u16::try_from(name.len()).map_err(|_| CatalogError::Capacity("localized name"))?;
        if self.pending[language].len() + name.len() > usize::from(u16::MAX) {
            self.flush();
        }
        let block = u16::try_from(self.blocks.len())
            .map_err(|_| CatalogError::Capacity("localized name blocks"))?;
        let text = &mut self.pending[language];
        let start = text.len() as u16;
        text.push_str(name);
        Ok(Translation::Text { block, start, len })
    }

    fn flush(&mut self) {
        use lz4_flex::block::{compress_prepend_size, decompress_size_prepended};
        self.blocks.push(std::array::from_fn(|i| {
            let text = &mut self.pending[i];
            let packed = compress_prepend_size(text.as_bytes()).into_boxed_slice();
            text.clear();
            NameText::new(Box::new(move || {
                let bytes = decompress_size_prepended(&packed).expect("snapshot names");
                String::from_utf8(bytes)
                    .expect("UTF-8 snapshot names")
                    .into_boxed_str()
            }))
        }));
    }
}

struct Types {
    inventory: Vec<InventoryType>,
    items: Vec<CatalogItem>,
    meta_levels: Vec<u8>,
    icon_ids: Vec<u16>,
    localized_names: Vec<[Translation; LANGUAGES]>,
    localized_text: Vec<NameBlock>,
    replacements: Vec<(u32, String)>,
    skills: SkillEdges,
    races: RaceIndex,
    descriptions: Table,
}
impl Types {
    fn load(db: &Connection, range: [u32; 2]) -> Result<Self, CatalogError> {
        let mut descriptions = TextBuilder::default();
        let mut query = db.prepare(
            "SELECT t.typeID, g.categoryID, t.groupID, COALESCE(t.published, 0), t.typeName,
                t.marketGroupID, t.metaGroupID, t.variationParentTypeID, t.typeName_fr,
                t.typeName_ja, t.typeName_ko, t.typeName_ru, t.typeName_zh, t.replacements,
                t.metaLevel, t.iconID, t.reqskills, CASE WHEN g.categoryID=16 THEN t.requiredfor END,
                t.typeDescription, t.typeDescription_fr,t.typeDescription_ja,t.typeDescription_ko,t.typeDescription_ru,t.typeDescription_zh,
                 t.factionID, t.raceID
             FROM invtypes t JOIN invgroups g USING(groupID) WHERE t.typeID BETWEEN ? AND ?
             ORDER BY t.typeID",
        )?;
        let mut rows = query.query(range)?;
        let mut items = Vec::new();
        let mut meta_levels = Vec::new();
        let mut icon_ids = Vec::new();
        let mut skills = SkillEdges::default();
        let mut races = RaceIndex::default();
        let mut inventory = Vec::new();
        let mut localized_names = Vec::new();
        let mut names = NameBuilder::default();
        let mut replacement_rows = Vec::new();
        while let Some(row) = rows.next()? {
            let kind = InventoryType::read(row)?;
            inventory.push(kind);
            let text = |column: usize| {
                row.get_ref(column)?
                    .as_str_or_null()
                    .map_err(rusqlite::Error::from)
            };
            let name = text(4)?;
            // Fitting sees all types. Browsing requires an English name, but
            // pilot validation still needs the edges of any unnamed skill.
            if name.is_some() || kind.category == 16 {
                skills.insert(kind.id, kind.category == 16, text(16)?, text(17)?)?;
                if matches!(kind.category, 6 | 16 | 65) {
                    races.insert(kind.id, kind.category.into(), row.get(24)?, row.get(25)?);
                }
            }
            let Some(name) = name else { continue };
            let item = CatalogItem {
                type_id: kind.id,
                name: Arc::from(name),
                group_id: kind.group.into(),
                category_id: kind.category.into(),
                published: kind.published,
                market_group_id: row.get(5)?,
                meta_group_id: row.get(6)?,
                variation_parent_type_id: row.get(7)?,
            };
            let replacements = row.get::<_, Option<String>>(13)?;
            let meta_level = row.get::<_, Option<u8>>(14)?;
            let icon_id = row.get::<_, Option<u16>>(15)?;
            descriptions.append(row, 18)?;
            if let Some(text) = replacements.filter(|text| !text.is_empty()) {
                replacement_rows.push((item.type_id, text));
            }
            let mut labels = [Translation::Missing; LANGUAGES];
            for (language, label) in labels.iter_mut().enumerate() {
                let Some(name) = text(8 + language)? else {
                    continue;
                };
                *label = if name == item.name.as_ref() {
                    Translation::English
                } else {
                    names.append(language, name)?
                };
            }
            localized_names.push(labels);
            items.push(item);
            icon_ids.push(icon_id.unwrap_or(0));
            if meta_level == Some(MISSING_META_LEVEL) {
                return Err(CatalogError::Refine(
                    "Catalog Meta Level uses the reserved missing value".into(),
                ));
            }
            meta_levels.push(meta_level.unwrap_or(MISSING_META_LEVEL));
        }
        names.flush();
        Ok(Self {
            inventory,
            items,
            meta_levels,
            icon_ids,
            localized_names,
            localized_text: names.blocks,
            replacements: replacement_rows,
            skills,
            races,
            descriptions: descriptions.finish(),
        })
    }
}

/// A disjoint scan of all type rows, kept in ascending type ID order.
pub(in crate::preview) struct Inventory(Vec<Types>);

impl Inventory {
    pub(in crate::preview) fn load(
        db: &VerifiedDb,
    ) -> Result<(Vec<InventoryType>, Self), CatalogError> {
        // Leave room for the independent database digest, attribute and
        // reference readers. Do not grow the per-reader memory budget with
        // the number of hardware threads on a workstation.
        let count = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .saturating_sub(3)
            .clamp(1, 6) as u32;
        let max: TypeId = db.query_row("SELECT max(typeID) FROM invtypes", [], |r| r.get(0))?;
        // Rows vary greatly in text size and some ID ranges are sparse. Let
        // each reader take another range as soon as it finishes the last one.
        let width = max.div_ceil(count * 4).max(1);
        let next = std::sync::atomic::AtomicU32::new(0);
        let scan = |reader: &VerifiedDb| -> Result<Vec<_>, CatalogError> {
            let mut parts = Vec::new();
            loop {
                let step = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if step >= count * 4 {
                    return Ok(parts);
                }
                let start = if step == 0 { 0 } else { step * width + 1 };
                let end = (step + 1).saturating_mul(width);
                parts.push((step, Types::load(reader, [start, end])?));
            }
        };
        let mut parts = std::thread::scope(|scope| -> Result<_, CatalogError> {
            let mut jobs = Vec::new();
            for _ in 1..count {
                let reader = db.reader()?;
                jobs.push(
                    std::thread::Builder::new()
                        .name("rufa-inventory".into())
                        .spawn_scoped(scope, move || scan(&reader))?,
                );
            }
            let mut parts = scan(db)?;
            for job in jobs {
                parts.extend(job.join().map_err(|_| {
                    CatalogError::Refine("catalog inventory preparation stopped".into())
                })??);
            }
            Ok(parts)
        })?;
        parts.sort_unstable_by_key(|(position, _)| *position);
        let mut parts: Vec<_> = parts.into_iter().map(|(_, part)| part).collect();
        // Refine consumes the full set, including any unnamed rows.
        let mut inventory = Vec::with_capacity(parts.iter().map(|part| part.inventory.len()).sum());
        for part in &mut parts {
            inventory.append(&mut part.inventory);
        }
        Ok((inventory, Self(parts)))
    }

    pub(in crate::preview) fn index(
        self,
        db: &Connection,
        traits: Table,
        attributes: &Attributes,
    ) -> Result<CatalogIndexes, CatalogError> {
        let count = self.0.iter().map(|part| part.items.len()).sum();
        let blocks = self
            .0
            .iter()
            .map(|part| part.localized_text.len())
            .sum::<usize>();
        u16::try_from(blocks).map_err(|_| CatalogError::Capacity("localized name blocks"))?;
        let mut items = Vec::with_capacity(count);
        let mut meta_levels = Vec::with_capacity(count);
        let mut icon_ids = Vec::with_capacity(count);
        let mut localized_names = Vec::with_capacity(count);
        let mut localized_text = Vec::with_capacity(blocks);
        let mut replacement_rows = Vec::new();
        let mut skills = SkillEdges::default();
        let mut races = RaceIndex::default();
        let mut descriptions = Vec::new();
        for mut part in self.0 {
            // Rebase each reader's block IDs without copying any text.
            let base = localized_text.len() as u16;
            for label in part.localized_names.iter_mut().flatten() {
                if let Translation::Text { block, .. } = label {
                    *block += base;
                }
            }
            localized_names.extend(part.localized_names);
            localized_text.extend(part.localized_text);
            items.extend(part.items);
            meta_levels.extend(part.meta_levels);
            icon_ids.extend(part.icon_ids);
            skills.extend(part.skills);
            races.extend(part.races);
            replacement_rows.extend(part.replacements);
            descriptions.push(part.descriptions);
        }
        let text = ItemText::new(descriptions, traits);
        let mut implant_slots = HashMap::new();
        let mut booster_slots = HashMap::new();
        let mut cargo_container_capacities = HashMap::new();
        let mut ship_indices = Vec::new();
        let mut skills_by_name = Vec::new();
        let mut variation_groups: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut command_burst_ids = Vec::new();
        for (index, item) in items.iter().enumerate() {
            // Reuse the same attributes as fitting and Item Compare.
            let id = item.type_id;
            if item.group_id == BOOSTER_GROUP {
                if let Some(slot) = attributes.value(id, BOOSTER_SLOT) {
                    booster_slots.insert(id, slot);
                }
            } else if item.category_id == IMPLANT_CATEGORY
                && let Some(slot) = attributes.value(id, IMPLANT_SLOT)
            {
                implant_slots.insert(id, slot as i64);
            }
            // BaseName appends capacity for cargo, secure, audit-log and freight containers.
            if matches!(item.group_id, 12 | 340 | 448 | 649)
                && let Some(capacity) = attributes.value(id, 38).filter(|&v| v != 0.0)
            {
                cargo_container_capacities.insert(id, capacity);
            }
            // Pyfa's Command Fits menu uses the raw Command Burst group.
            if item.group_id == 1770 {
                command_burst_ids.push(i64::from(item.type_id));
            }
            if matches!(item.category_id, 18 | 20 | 87) {
                variation_groups
                    .entry(item.group_id)
                    .or_default()
                    .push(item.type_id);
            }
            if matches!(item.category_id, 6 | 65) {
                ship_indices.push(index);
            }
            if item.category_id == 16 {
                skills_by_name.push(index);
            }
        }
        // The pinned Character Editor query scans skill groups, then type IDs, before LIMIT 100.
        let mut skills_by_group = skills_by_name.clone();
        skills_by_group
            .sort_unstable_by_key(|&index| (items[index].group_id, items[index].type_id));
        skills_by_name.sort_unstable_by(|&left, &right| items[left].name.cmp(&items[right].name));
        let mut variation_edges: Vec<_> = items
            .iter()
            .filter_map(|item| {
                item.variation_parent_type_id
                    .map(|parent| (parent, item.type_id))
            })
            .collect();
        variation_edges.sort_unstable();
        let market_tree = MarketTree::load(
            db,
            &items,
            &MARKET.market_roots,
            &MARKET.market_group_validity,
            &MARKET.market_groups,
        )?;
        let ship_groups = ShipGroups::load(
            db,
            ship_indices
                .iter()
                .map(|&index| &items[index])
                .filter(|item| market_publication(item, false))
                .map(|item| (effective_group(item).0, item)),
            races.finish(&skills),
        )?;
        let browse = BrowseIndex {
            market_search: Default::default(),
            raw_search: Default::default(),
            names: Arc::new(CatalogNames::new(items, localized_text, localized_names)),
            meta_levels: meta_levels.into_boxed_slice(),
            ship_indices,
            skills_by_name: skills_by_name.into_boxed_slice(),
            skills_by_group: skills_by_group.into_boxed_slice(),
            ship_groups,
            market_tree,
            category_names: db
                .prepare("SELECT categoryID, name FROM invcategories")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?,
            market_icon_ids: icon_ids.into_boxed_slice(),
            replacements: ReplacementIndex::load(db, replacement_rows)?,
            variation_edges,
            variation_groups,
            implant_slots,
            booster_slots,
            cargo_container_capacities,
            command_burst_ids,
        };
        let skills = skills.finish(db, &browse)?;
        Ok(CatalogIndexes {
            browse,
            skills,
            text,
        })
    }
}
