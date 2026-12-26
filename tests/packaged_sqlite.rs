use rusqlite::Connection;

#[test]
#[ignore = "uses the SQLite build settings from tools/check_native.py"]
fn packaged_sqlite_excludes_unused_virtual_tables() {
    let db = Connection::open_in_memory().unwrap();
    let mut query = db.prepare("SELECT name FROM pragma_module_list").unwrap();
    let modules = query
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for name in ["fts3", "fts4", "fts5", "rtree", "rtree_i32", "dbstat"] {
        assert!(
            !modules.iter().any(|m| m == name),
            "{name} linked into package"
        );
    }
}
