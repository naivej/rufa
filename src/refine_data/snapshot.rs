//! Verified, immutable rows shared by all of a session's Refine sources.
//! Keep the data needed to prepare each source, not the SQLite image. The
//! different skill sets, synthetic items and effect mappings stay separate.
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use rusqlite::Connection;

use super::{AttributeRow, EffectRow, EffectTiming};
use crate::refine_cargo::{InventoryType, LocalTypeCatalog};
use crate::{
    CatalogError, TypeId,
    catalog::{Attributes, VerifiedDb},
    refine_drones::mutation::Rolls,
    refine_scrambler::ScramblerData,
};

struct Effect {
    assistance: bool,
    offensive: bool,
    resist: Option<i32>,
}

#[cfg(feature = "mcp-preview")]
pub(crate) struct ChargeType {
    pub id: TypeId,
    pub name: String,
    pub group: u16,
    pub meta: Option<i64>,
}

pub(crate) struct Snapshot {
    #[cfg(feature = "mcp-preview")]
    pub(crate) charges: Vec<ChargeType>,
    pub(crate) types: Arc<LocalTypeCatalog>,
    pub(crate) attributes: Arc<Attributes>,
    pub(crate) drone_rolls: &'static Rolls,
    pub(crate) scrambler: ScramblerData,
    #[cfg(feature = "mcp-preview")]
    pub(crate) bombing: crate::refine_bombing::Catalog,
    pub(super) drones: Vec<TypeId>,
    pub(super) groups: Vec<(i32, i32)>,
    pub(super) definitions: Vec<AttributeRow>,
    effects: HashMap<i32, Effect>,
    item_effects: Box<[(TypeId, i32)]>,
}

// The catalog can index the shared attributes as soon as scanning ends,
// while the engine reads its remaining tables on the attribute connection.
pub(crate) struct Scanned {
    db: VerifiedDb,
    inventory: Vec<InventoryType>,
    item_effects: Box<[(TypeId, i32)]>,
    pub(crate) attributes: Arc<Attributes>,
}

impl Scanned {
    pub(crate) fn assemble(self) -> Result<Snapshot, CatalogError> {
        Snapshot::assemble(&self.db, self.attributes, self.inventory, self.item_effects)
    }
}

impl Snapshot {
    pub(crate) fn load(db: &VerifiedDb) -> Result<Self, CatalogError> {
        let (rows, ()) = Self::scan(db, |db| Ok((InventoryType::load(db, None)?, ())))?;
        rows.assemble()
    }

    /// Read the ordered type rows once for fitting, browsing and skills.
    pub(crate) fn scan<T>(
        db: &VerifiedDb,
        read: impl FnOnce(&VerifiedDb) -> Result<(Vec<InventoryType>, T), CatalogError>,
    ) -> Result<(Scanned, T), CatalogError> {
        let reader = db.reader()?;
        std::thread::scope(|scope| {
            let attributes = std::thread::Builder::new()
                .name("rufa-attributes".into())
                .spawn_scoped(scope, move || {
                    let table = Attributes::load(&reader, None)?;
                    // Both ordered scans can finish while the inventory reads
                    // the larger localized rows. Reuse this verified connection.
                    let effects = Self::read_item_effects(&reader)?;
                    Ok::<_, CatalogError>((reader, table, effects))
                })?;
            let (inventory, index) = read(db)?;
            let (db, attributes, item_effects) = attributes
                .join()
                .map_err(|_| CatalogError::Refine("attribute preparation stopped".into()))??;
            Ok((
                Scanned {
                    db,
                    attributes: Arc::new(attributes),
                    inventory,
                    item_effects,
                },
                index,
            ))
        })
    }

    // Only the initial evaluator is reachable in a one-shot preview. Load
    // that selection plus the skill category, including indirect prerequisites.
    pub(super) fn preview(
        db: &Connection,
        mut ids: BTreeSet<TypeId>,
    ) -> Result<Self, CatalogError> {
        let mut skills = db.prepare(
            "SELECT typeID FROM invtypes JOIN invgroups USING(groupID) WHERE categoryID=16",
        )?;
        for id in skills.query_map([], |row| row.get::<_, TypeId>(0))? {
            ids.insert(id?);
        }
        let attributes = Attributes::load(db, Some(&ids))?;
        Self::assemble(
            db,
            Arc::new(attributes),
            InventoryType::load(db, Some(&ids))?,
            Self::read_item_effects(db)?,
        )
    }

    fn read_item_effects(db: &Connection) -> Result<Box<[(TypeId, i32)]>, CatalogError> {
        Ok(db
            .prepare("SELECT typeID,effectID FROM dgmtypeeffects ORDER BY typeID,effectID")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    fn assemble(
        db: &Connection,
        attributes: Arc<Attributes>,
        inventory: Vec<InventoryType>,
        item_effects: Box<[(TypeId, i32)]>,
    ) -> Result<Self, CatalogError> {
        let types = Arc::new(LocalTypeCatalog::from_inventory(
            db,
            &attributes,
            inventory,
        )?);
        let groups = db
            .prepare("SELECT groupID,categoryID FROM invgroups WHERE categoryID IS NOT NULL ORDER BY groupID")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let definitions = db
            .prepare(
                "SELECT attributeID,attributeName,defaultValue,highIsGood,minAttributeID,maxAttributeID
                 FROM dgmattribs ORDER BY attributeID",
            )?
            .query_map([], |r| {
                Ok(AttributeRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    default: r.get(2)?,
                    high_is_good: r.get(3)?,
                    min: r.get(4)?,
                    max: r.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let effects = db
            .prepare("SELECT effectID,isAssistance,isOffensive,resistanceID FROM dgmeffects")?
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    Effect {
                        assistance: row.get::<_, Option<bool>>(1)?.unwrap_or(false),
                        offensive: row.get::<_, Option<bool>>(2)?.unwrap_or(false),
                        resist: row.get(3)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mutated: HashSet<TypeId> = db
            .prepare("SELECT resultingTypeID FROM mutaplasmids")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let drones = types
            .identities()
            .filter_map(|(id, category)| (category == 18 && !mutated.contains(&id)).then_some(id))
            .collect();
        Ok(Self {
            types,
            attributes,
            groups,
            definitions,
            effects,
            item_effects,
            drones,
            #[cfg(feature = "mcp-preview")]
            charges: db
                .prepare(
                    "SELECT typeID, typeName, groupID, metaGroupID FROM invtypes
                 WHERE published=1 AND groupID IN (384,394,653) ORDER BY typeName",
                )?
                .query_map([], |r| {
                    Ok(ChargeType {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        group: r.get(2)?,
                        meta: r.get(3)?,
                    })
                })?
                .collect::<Result<_, _>>()?,
            drone_rolls: Rolls::load(db)?,
            scrambler: ScramblerData::load(db)?,
            #[cfg(feature = "mcp-preview")]
            bombing: crate::refine_bombing::Catalog::load(db)?,
        })
    }

    #[cfg(feature = "mcp-preview")]
    pub(crate) fn attribute_names(&self) -> impl Iterator<Item = (i32, &str)> {
        self.definitions
            .iter()
            .map(|row| (row.id, row.name.as_str()))
    }

    pub(crate) fn item_effects(&self, id: TypeId) -> impl Iterator<Item = i32> + '_ {
        let start = self.item_effects.partition_point(|row| row.0 < id);
        self.item_effects[start..]
            .iter()
            .take_while(move |row| row.0 == id)
            .map(|row| row.1)
    }

    pub(super) fn effect(&self, timing: &EffectTiming) -> Result<EffectRow, CatalogError> {
        let id = timing.id;
        let effect = self
            .effects
            .get(&id)
            .ok_or_else(|| CatalogError::Refine(format!("Missing effect {id} in eve.db")))?;
        Ok(EffectRow {
            id,
            assistance: effect.assistance,
            offensive: effect.offensive,
            resist: effect.resist,
            category: timing.category,
            cap: timing.capacitor,
            duration: timing.duration,
            optimal: timing.optimal,
            falloff: timing.falloff,
            tracking: timing.tracking,
        })
    }
}
