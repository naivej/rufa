//! Compare the complete public Item Stats view with an independent SQLite
//! cursor. Missing translations, empty text and a duplicate English name
//! must all survive an inventory scan in any order.
#![cfg(feature = "mcp-preview")]

use rufa::preview::{CatalogRow, Preview};
use rusqlite::{Connection, OpenFlags};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "requires the pinned Pyfa eve.db"]
async fn every_named_type_preserves_all_six_descriptions_traits_and_translations() {
    let db = std::path::PathBuf::from(std::env::var_os("RUFA_EVE_DB").unwrap());
    let catalog = Preview::open(&db).unwrap();
    let oracle = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut query = oracle
        .prepare(
            "SELECT typeID,typeName,typeName_fr,typeName_ja,typeName_ko,typeName_ru,typeName_zh,
                typeDescription,typeDescription_fr,typeDescription_ja,typeDescription_ko,
                typeDescription_ru,typeDescription_zh,
                traitText,traitText_fr,traitText_ja,traitText_ko,traitText_ru,traitText_zh
         FROM invtypes JOIN invgroups USING (groupID) LEFT JOIN invtraits USING (typeID)
         WHERE typeName IS NOT NULL ORDER BY typeID DESC",
        )
        .unwrap();
    let mut rows = query.query([]).unwrap();
    let token = CancellationToken::new();
    let mut count = 0;
    while let Some(row) = rows.next().unwrap() {
        let id: u32 = row.get(0).unwrap();
        let column = |index: usize| row.get_ref(index).unwrap().as_str_or_null().unwrap();
        for (i, language) in ["en", "fr", "ja", "ko", "ru", "zh"].iter().enumerate() {
            let request = serde_json::from_value(json!({
                "type_id":id, "game_data_language":language,
                "include_description":true, "include_traits":true
            }))
            .unwrap();
            let actual = catalog
                .inspect_catalog_item(request, token.clone())
                .await
                .unwrap();
            assert_eq!(actual.item.type_id, id);
            assert_eq!(Some(actual.item.name.as_ref()), column(1), "{id}");
            let names = actual.localized_names;
            let labels = [names.fr, names.ja, names.ko, names.ru, names.zh];
            for (index, label) in labels.iter().enumerate() {
                assert_eq!(label.as_deref(), column(2 + index), "{id} name {index}");
            }
            assert_eq!(
                actual.values.description.as_deref(),
                column(7 + i).filter(|v| !v.is_empty()),
                "{id} {language} description"
            );
            assert_eq!(
                actual.values.traits.as_deref(),
                column(13 + i),
                "{id} {language} traits"
            );
        }
        count += 1;
    }
    assert!(count > 28_000, "incomplete catalog ({count} named types)");
}

#[test]
#[ignore = "requires the pinned Pyfa eve.db"]
fn catalog_batches_preserve_pyfa_display_names_and_optional_text_in_every_language() {
    let db = std::path::PathBuf::from(std::env::var_os("RUFA_EVE_DB").unwrap());
    let catalog = Preview::open(&db).unwrap();
    let oracle = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let token = CancellationToken::new();
    for language in ["en", "fr", "ja", "ko", "ru", "zh"] {
        let suffix = if language == "en" {
            String::new()
        } else {
            format!("_{language}")
        };
        let mut query=oracle.prepare(&format!(
            "SELECT typeID, COALESCE(typeName{suffix},typeName), typeDescription{suffix}, traitText{suffix}
             FROM invtypes JOIN invgroups USING (groupID) LEFT JOIN invtraits USING (typeID)
             WHERE typeName IS NOT NULL ORDER BY typeID"
        )).unwrap();
        let mut rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, u32>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .unwrap();
        let mut count = 0;
        loop {
            let batch = rows
                .by_ref()
                .take(128)
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            if batch.is_empty() {
                break;
            }
            let ids: Vec<_> = batch.iter().map(|row| row.0).collect();
            let request = serde_json::from_value(json!({
                "type_ids":ids,"game_data_language":language,"include_description":true,"include_traits":true
            })).unwrap();
            let results = catalog.inspect_catalog_items(request, &token).unwrap();
            assert_eq!(results.items.len(), batch.len());
            for (result, (id, name, description, traits)) in results.items.iter().zip(batch) {
                let CatalogRow::Found(item) = result else {
                    panic!("missing item {id} in {language}")
                };
                assert_eq!(item.type_id, id);
                assert_eq!(item.name.as_ref(), name, "{id} {language}");
                assert_eq!(
                    item.values.description.as_deref(),
                    description.as_deref().filter(|s| !s.is_empty()),
                    "{id} {language}"
                );
                assert_eq!(
                    item.values.traits.as_deref(),
                    traits.as_deref(),
                    "{id} {language}"
                );
                count += 1;
            }
        }
        assert!(count > 28_000, "incomplete catalog ({count} named types)");
    }
}
