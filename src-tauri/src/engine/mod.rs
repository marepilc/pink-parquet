//! Query engine behind the v3 data-source layer.
//!
//! `Engine` owns one in-memory DuckDB database. Every open file is a view in
//! `main`; every query result is a table in `results` (with a view in `main`
//! so SQL can use it unqualified); view caches are tables in `cache`.

pub mod catalog;
pub mod duckdb_engine;
pub mod error;
pub mod export;
pub mod fetch;
pub mod metadata;
pub mod query;
pub mod stats;
pub mod view;
#[cfg(test)]
pub mod test_support;

pub use duckdb_engine::duckdb_version;

use catalog::{quote_ident, quote_literal, sanitize_name, unique_name, Catalog, Relation, RelationKind};
use duckdb::{Connection, InterruptHandle};
use error::{EngineError, EngineResult, ErrorKind};
use metadata::FileMeta;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnKind {
    Integer,
    Float,
    Decimal,
    String,
    Boolean,
    Temporal,
    Binary,
    Nested,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct ColumnInfo {
    pub name: String,
    pub dtype: String,
    pub kind: ColumnKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelationInfo {
    pub id: String,
    pub name: String,
    pub kind: RelationKind,
    pub columns: Vec<ColumnInfo>,
    pub row_count: u64,
    pub null_count: Option<u64>,
    pub file_meta: Option<FileMeta>,
}

/// Classifies a DuckDB type name for the UI.
pub fn column_kind(duckdb_type: &str) -> ColumnKind {
    let t = duckdb_type.trim().to_ascii_uppercase();
    if t.ends_with(']')
        || t.starts_with("STRUCT")
        || t.starts_with("MAP")
        || t.starts_with("UNION")
    {
        return ColumnKind::Nested;
    }
    if t.starts_with("DECIMAL") || t.starts_with("NUMERIC") {
        return ColumnKind::Decimal;
    }
    if t.starts_with("ENUM") {
        return ColumnKind::String;
    }
    match t.as_str() {
        "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "HUGEINT" | "UTINYINT"
        | "USMALLINT" | "UINTEGER" | "UBIGINT" | "UHUGEINT" => ColumnKind::Integer,
        "FLOAT" | "DOUBLE" => ColumnKind::Float,
        "VARCHAR" | "UUID" | "JSON" => ColumnKind::String,
        "BOOLEAN" => ColumnKind::Boolean,
        "BLOB" | "BIT" => ColumnKind::Binary,
        _ if t == "DATE" || t == "INTERVAL" || t.starts_with("TIME") => ColumnKind::Temporal,
        _ => ColumnKind::Other,
    }
}

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// SQL table function call that reads the file, if its format is supported.
fn reader_sql(path: &str) -> Option<String> {
    let p = quote_literal(path);
    Some(match extension(path).as_str() {
        "parquet" => format!("read_parquet({p})"),
        "csv" => format!("read_csv_auto({p})"),
        "tsv" => format!("read_csv_auto({p}, delim='\t')"),
        "json" => format!("read_json_auto({p})"),
        "jsonl" | "ndjson" => format!("read_json_auto({p}, format='newline_delimited')"),
        _ => return None,
    })
}

pub fn is_supported_path(path: &str) -> bool {
    reader_sql(path).is_some()
}

pub struct Engine {
    base: Mutex<Connection>,
    catalog: Mutex<Catalog>,
    running: Mutex<HashMap<String, Arc<InterruptHandle>>>,
    /// Runs cancelled while not executing (before start or while their
    /// result was being described). Lock order: `running`, then this.
    cancelled: Mutex<HashSet<String>>,
    /// Per-relation locks held while a view cache is built, so concurrent
    /// reads of a new view build it once instead of dropping each other's.
    cache_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Engine {
    pub fn new(temp_dir: Option<&Path>) -> EngineResult<Engine> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "SET autoinstall_known_extensions = false;
             SET autoload_known_extensions = false;
             CREATE SCHEMA IF NOT EXISTS results;
             CREATE SCHEMA IF NOT EXISTS cache;",
        )?;
        if let Some(dir) = temp_dir {
            std::fs::create_dir_all(dir)?;
            conn.execute_batch(&format!(
                "SET temp_directory = {}",
                quote_literal(&dir.to_string_lossy())
            ))?;
        }
        Ok(Engine {
            base: Mutex::new(conn),
            catalog: Mutex::new(Catalog::default()),
            running: Mutex::new(HashMap::new()),
            cancelled: Mutex::new(HashSet::new()),
            cache_locks: Mutex::new(HashMap::new()),
        })
    }

    /// `sanitize_name(raw)`, with `_` appended when DuckDB reserves it as a
    /// keyword, so the name works unquoted in SQL.
    pub(crate) fn base_name(&self, conn: &Connection, raw: &str) -> EngineResult<String> {
        let name = sanitize_name(raw);
        let reserved: i64 = conn.query_row(
            "SELECT count(*) FROM duckdb_keywords() \
             WHERE keyword_name = lower(?) AND keyword_category = 'reserved'",
            [&name],
            |row| row.get(0),
        )?;
        Ok(if reserved > 0 { format!("{name}_") } else { name })
    }

    /// A new connection to the shared database.
    pub(crate) fn conn(&self) -> EngineResult<Connection> {
        Ok(self.base.lock().unwrap().try_clone()?)
    }

    pub(crate) fn relation(&self, id: &str) -> EngineResult<Relation> {
        self.catalog
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| EngineError::new(ErrorKind::NotFound, format!("Relation {id} not found")))
    }

    /// The relation's columns, from the catalog cache when available.
    pub(crate) fn columns(&self, conn: &Connection, rel: &Relation) -> EngineResult<Vec<ColumnInfo>> {
        if let Some(columns) = &rel.columns {
            return Ok(columns.clone());
        }
        let columns = self.describe_columns(conn, rel)?;
        self.store_columns(rel, &columns);
        Ok(columns)
    }

    fn store_columns(&self, rel: &Relation, columns: &[ColumnInfo]) {
        if let Some(r) = self.catalog.lock().unwrap().get_mut(&rel.id) {
            if r.generation == rel.generation {
                r.columns = Some(columns.to_vec());
            }
        }
    }

    fn describe_columns(&self, conn: &Connection, rel: &Relation) -> EngineResult<Vec<ColumnInfo>> {
        let mut stmt = conn.prepare(&format!("DESCRIBE SELECT * FROM {}", rel.qualified()))?;
        let rows = stmt.query_map([], |row| {
            let name: String = row.get("column_name")?;
            let dtype: String = row.get("column_type")?;
            Ok((name, dtype))
        })?;
        let mut columns = Vec::new();
        for row in rows {
            let (name, dtype) = row?;
            let kind = column_kind(&dtype);
            columns.push(ColumnInfo { name, dtype, kind });
        }
        Ok(columns)
    }

    pub fn open_file(&self, path: &str) -> EngineResult<RelationInfo> {
        let reader = reader_sql(path).ok_or_else(|| {
            EngineError::new(
                ErrorKind::Unsupported,
                format!("Unsupported file type: {path}"),
            )
        })?;
        if !Path::new(path).is_file() {
            return Err(EngineError::new(ErrorKind::Io, format!("File not found: {path}")));
        }
        let existing = self.catalog.lock().unwrap().find_by_path(path).map(|r| r.id.clone());
        if let Some(id) = existing {
            return self.describe_relation(&id);
        }

        let conn = self.conn()?;
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("table");
        let base = self.base_name(&conn, stem)?;
        let relation = {
            let mut catalog = self.catalog.lock().unwrap();
            let name = unique_name(&base, &catalog.names());
            let relation = Relation {
                id: catalog.alloc_id(RelationKind::File),
                name,
                kind: RelationKind::File,
                path: Some(path.to_string()),
                view_cache: None,
                columns: None,
                generation: 0,
                materialized: extension(path) != "parquet",
                stale: false,
            };
            // Reserve the name before releasing the lock.
            catalog.insert(relation.clone());
            relation
        };

        let created = conn.execute_batch(&format!(
            "CREATE {} {} AS SELECT * FROM {reader}",
            relation.file_object(),
            relation.qualified()
        ));
        if let Err(err) = created {
            self.catalog.lock().unwrap().remove(&relation.id);
            return Err(err.into());
        }
        self.describe_relation(&relation.id)
    }

    /// The relation, after reloading a materialized file that changed.
    pub(crate) fn fresh_relation(&self, id: &str) -> EngineResult<Relation> {
        let rel = self.relation(id)?;
        if !rel.stale {
            return Ok(rel);
        }
        let path = rel.path.as_deref().unwrap_or_default();
        let reader = reader_sql(path)
            .ok_or_else(|| EngineError::new(ErrorKind::Unsupported, "Unsupported file type"))?;
        self.conn()?.execute_batch(&format!(
            "CREATE OR REPLACE TABLE {} AS SELECT * FROM {reader}",
            rel.qualified()
        ))?;
        if let Some(r) = self.catalog.lock().unwrap().get_mut(id) {
            if r.generation == rel.generation {
                r.stale = false;
            }
        }
        self.relation(id)
    }

    pub fn describe_relation(&self, id: &str) -> EngineResult<RelationInfo> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.describe_columns(&conn, &rel)?;
        self.store_columns(&rel, &columns);
        let row_count: i64 = conn.query_row(
            &format!("SELECT count(*) FROM {}", rel.qualified()),
            [],
            |row| row.get(0),
        )?;
        let null_count = Some(metadata::null_count(&conn, &rel, &columns)?);
        let file_meta = match &rel.path {
            Some(path) => Some(metadata::file_meta(&conn, path)?),
            None => None,
        };
        Ok(RelationInfo {
            id: rel.id,
            name: rel.name,
            kind: rel.kind,
            columns,
            row_count: row_count as u64,
            null_count,
            file_meta,
        })
    }

    pub fn rename_relation(&self, id: &str, name: &str) -> EngineResult<RelationInfo> {
        let rel = self.relation(id)?;
        let conn = self.conn()?;
        let base = self.base_name(&conn, name)?;
        let new_name = {
            let mut catalog = self.catalog.lock().unwrap();
            let others: Vec<String> = catalog
                .names()
                .into_iter()
                .filter(|n| !n.eq_ignore_ascii_case(&rel.name))
                .collect();
            let new_name = unique_name(&base, &others);
            // Hold the name so a concurrent open or query cannot take it.
            catalog.reserve(&new_name);
            new_name
        };
        let renamed = if new_name == rel.name {
            Ok(())
        } else {
            let new_ident = quote_ident(&new_name);
            let statements = match rel.kind {
                RelationKind::File => format!(
                    "ALTER {} {} RENAME TO {new_ident};",
                    rel.file_object(),
                    rel.qualified()
                ),
                RelationKind::Query => format!(
                    "ALTER TABLE {} RENAME TO {new_ident};
                     DROP VIEW IF EXISTS main.{};
                     CREATE VIEW main.{new_ident} AS SELECT * FROM results.{new_ident};",
                    rel.qualified(),
                    quote_ident(&rel.name),
                ),
            };
            conn.execute_batch(&format!("BEGIN TRANSACTION; {statements} COMMIT;"))
                .map_err(|err| {
                    let _ = conn.execute_batch("ROLLBACK");
                    EngineError::from(err)
                })
        };
        {
            let mut catalog = self.catalog.lock().unwrap();
            catalog.release(&new_name);
            if renamed.is_ok() {
                if let Some(r) = catalog.get_mut(id) {
                    r.name = new_name;
                }
            }
        }
        renamed?;
        self.describe_relation(id)
    }

    /// Drops every relation and interrupts running queries. Called when the
    /// frontend starts, so relations from a previous page load do not linger.
    pub fn reset(&self) -> EngineResult<()> {
        for handle in self.running.lock().unwrap().values() {
            handle.interrupt();
        }
        let ids = self.catalog.lock().unwrap().ids();
        for id in ids {
            self.close_relation(&id)?;
        }
        *self.catalog.lock().unwrap() = Catalog::default();
        self.cache_locks.lock().unwrap().clear();
        Ok(())
    }

    pub fn close_relation(&self, id: &str) -> EngineResult<()> {
        let rel = self.relation(id)?;
        let conn = self.conn()?;
        let mut sql = match rel.kind {
            RelationKind::File => {
                format!("DROP {} IF EXISTS {};", rel.file_object(), rel.qualified())
            }
            RelationKind::Query => format!(
                "DROP VIEW IF EXISTS main.{name}; DROP TABLE IF EXISTS {};",
                rel.qualified(),
                name = quote_ident(&rel.name)
            ),
        };
        if let Some((_, table)) = &rel.view_cache {
            sql.push_str(&format!("DROP TABLE IF EXISTS cache.{};", quote_ident(table)));
        }
        conn.execute_batch(&sql)?;
        self.catalog.lock().unwrap().remove(id);
        self.cache_locks.lock().unwrap().remove(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::catalog::RelationKind;
    use super::error::ErrorKind;
    use super::test_support::write_fixture;
    use super::*;

    const ROWS: &str = "SELECT range AS i, 'x' || range AS s FROM range(10)";

    fn engine() -> Engine {
        Engine::new(None).unwrap()
    }

    #[test]
    fn maps_column_kinds() {
        use ColumnKind::*;
        let cases = [
            ("BIGINT", Integer),
            ("UHUGEINT", Integer),
            ("DOUBLE", Float),
            ("DECIMAL(18,2)", Decimal),
            ("VARCHAR", String),
            ("UUID", String),
            ("ENUM('a', 'b')", String),
            ("BOOLEAN", Boolean),
            ("DATE", Temporal),
            ("TIMESTAMP WITH TIME ZONE", Temporal),
            ("INTERVAL", Temporal),
            ("BLOB", Binary),
            ("VARCHAR[]", Nested),
            ("INTEGER[3]", Nested),
            ("STRUCT(a INTEGER)", Nested),
            ("MAP(VARCHAR, INTEGER)", Nested),
            ("GEOMETRY", Other),
        ];
        for (ty, kind) in cases {
            assert_eq!(column_kind(ty), kind, "{ty}");
        }
    }

    #[test]
    fn opens_parquet_csv_json() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine();
        let files = ["t.parquet", "t.csv", "t.json", "t.jsonl"];
        let expected = [("f1", "t"), ("f2", "t_2"), ("f3", "t_3"), ("f4", "t_4")];
        for (file, (id, name)) in files.iter().zip(expected) {
            let path = write_fixture(dir.path(), file, ROWS);
            let info = engine.open_file(&path.to_string_lossy()).unwrap();
            assert_eq!(info.id, id, "{file}");
            assert_eq!(info.name, name, "{file}");
            assert!(info.kind == RelationKind::File);
            assert_eq!(info.row_count, 10, "{file}");
            let cols: Vec<_> = info.columns.iter().map(|c| (c.name.as_str(), c.kind)).collect();
            assert_eq!(cols, [("i", ColumnKind::Integer), ("s", ColumnKind::String)], "{file}");
        }
    }

    #[test]
    fn rejects_unsupported_extension() {
        let engine = engine();
        assert_eq!(engine.open_file("x.xlsx").unwrap_err().kind, ErrorKind::Unsupported);
        assert_eq!(
            engine.open_file("/nonexistent/missing.parquet").unwrap_err().kind,
            ErrorKind::Io
        );
    }

    #[test]
    fn reopening_same_path_returns_existing() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", ROWS);
        let engine = engine();
        let a = engine.open_file(&path.to_string_lossy()).unwrap();
        let b = engine.open_file(&path.to_string_lossy()).unwrap();
        assert_eq!(a.id, b.id);
    }

    #[test]
    fn rename_and_close() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", ROWS);
        let engine = engine();
        let info = engine.open_file(&path.to_string_lossy()).unwrap();

        let renamed = engine.rename_relation(&info.id, "my table").unwrap();
        assert_eq!(renamed.name, "my_table");
        let conn = engine.conn().unwrap();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM my_table", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 10);

        engine.close_relation(&info.id).unwrap();
        assert_eq!(
            engine.describe_relation(&info.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert!(conn.execute_batch("SELECT * FROM my_table").is_err());
    }

    #[test]
    fn reserved_words_and_unicode_names() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine();
        let path = write_fixture(dir.path(), "select.parquet", ROWS);
        let info = engine.open_file(&path.to_string_lossy()).unwrap();
        assert_eq!(info.name, "select_");
        let renamed = engine.rename_relation(&info.id, "from").unwrap();
        assert_eq!(renamed.name, "from_");

        let path = write_fixture(dir.path(), "zażółć 2024.parquet", ROWS);
        let info = engine.open_file(&path.to_string_lossy()).unwrap();
        assert_eq!(info.name, "za_____2024");
        let conn = engine.conn().unwrap();
        conn.execute_batch("SELECT * FROM from_; SELECT * FROM za_____2024").unwrap();
    }

    #[test]
    fn fetch_on_deleted_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", ROWS);
        let engine = engine();
        let info = engine.open_file(&path.to_string_lossy()).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(engine.fetch_rows(&info.id, 0, 10, &super::view::ViewSpec::default()).is_err());
    }

    #[test]
    fn text_files_are_materialized_and_refreshed() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine();
        let path = write_fixture(dir.path(), "t.csv", "SELECT range AS i FROM range(5)");
        let path = path.to_string_lossy().to_string();
        let info = engine.open_file(&path).unwrap();
        let conn = engine.conn().unwrap();
        let tables: i64 = conn
            .query_row("SELECT count(*) FROM duckdb_tables() WHERE table_name = 't'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tables, 1, "CSV should be loaded into a table");

        write_fixture(dir.path(), "t.csv", "SELECT range AS i FROM range(7)");
        engine.invalidate_path(&path);
        assert_eq!(engine.describe_relation(&info.id).unwrap().row_count, 7);
        assert_eq!(engine.fetch_rows(&info.id, 6, 10, &super::view::ViewSpec::default()).unwrap()[0][0].as_deref(), Some("6"));

        let renamed = engine.rename_relation(&info.id, "u").unwrap();
        assert_eq!(renamed.row_count, 7);
        engine.close_relation(&info.id).unwrap();
        assert!(conn.execute_batch("SELECT * FROM u").is_err());
    }

    #[test]
    fn supported_paths() {
        assert!(is_supported_path("/a/B.PARQUET"));
        assert!(is_supported_path("x.ndjson"));
        assert!(!is_supported_path("x.sql"));
    }

    #[test]
    fn reset_drops_everything() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", ROWS);
        let engine = engine();
        let f = engine.open_file(&path.to_string_lossy()).unwrap();
        engine.run_query("SELECT * FROM t", "r", Some(query::QueryTarget { id: None, name: Some("query1".into()) })).unwrap();
        engine.fetch_rows(&f.id, 0, 10, &view::ViewSpec::sorted(&[catalog::SortKey { column: "i".into(), ascending: false }])).unwrap();

        engine.reset().unwrap();
        assert!(engine.catalog.lock().unwrap().names().is_empty());
        let conn = engine.conn().unwrap();
        let leftovers: i64 = conn
            .query_row(
                "SELECT (SELECT count(*) FROM duckdb_tables() WHERE NOT internal) + \
                        (SELECT count(*) FROM duckdb_views() WHERE NOT internal)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(leftovers, 0);
        let q = engine.run_query("SELECT 1", "r2", Some(query::QueryTarget { id: None, name: Some("query1".into()) })).unwrap();
        assert_eq!(q.name, "query1");
    }

    #[test]
    fn deleted_file_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", ROWS);
        let engine = engine();
        let info = engine.open_file(&path.to_string_lossy()).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(engine.describe_relation(&info.id).is_err());
    }
}
