//! Row paging with a per-relation sort cache.

use super::catalog::{quote_ident, Relation, SortKey};
use super::error::EngineResult;
use super::{ColumnInfo, ColumnKind, Engine};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_CACHE: AtomicU64 = AtomicU64::new(1);

/// Select list that renders every column as text. DuckDB's own VARCHAR cast
/// covers nested and temporal types; binary becomes lowercase `0x` hex.
pub(crate) fn select_list(columns: &[ColumnInfo]) -> String {
    columns
        .iter()
        .map(|c| {
            let col = quote_ident(&c.name);
            if c.kind == ColumnKind::Binary {
                format!("'0x' || lower(hex({col})) AS {col}")
            } else {
                format!("CAST({col} AS VARCHAR) AS {col}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn order_by(sort: &[SortKey]) -> String {
    sort.iter()
        .map(|k| {
            let dir = if k.ascending { "ASC" } else { "DESC" };
            format!("{} {dir}", quote_ident(&k.column))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Engine {
    /// Qualified name to read the relation from in the given order: the
    /// relation itself when unsorted, otherwise its sort cache table.
    pub(crate) fn sorted_source(&self, rel: &Relation, sort: &[SortKey]) -> EngineResult<String> {
        if sort.is_empty() {
            return Ok(rel.qualified());
        }
        if let Some((cached_sort, table)) = &rel.sort_cache {
            if cached_sort == sort {
                return Ok(format!("cache.{}", quote_ident(table)));
            }
        }

        let table = format!("{}_s{}", rel.id, NEXT_CACHE.fetch_add(1, Ordering::Relaxed));
        let conn = self.conn()?;
        conn.execute_batch(&format!(
            "CREATE TABLE cache.{} AS SELECT * FROM {} ORDER BY {}",
            quote_ident(&table),
            rel.qualified(),
            order_by(sort)
        ))?;
        if self.install_sort_cache(rel, sort, &table)? {
            return Ok(format!("cache.{}", quote_ident(&table)));
        }
        // The data changed while the cache was built: read it fresh, sorted.
        Ok(format!("(SELECT * FROM {} ORDER BY {})", rel.qualified(), order_by(sort)))
    }

    /// Stores `table` as the relation's sort cache and drops the previous one.
    /// If the relation was closed or its data changed since `rel` was taken,
    /// `table` is stale: it is dropped instead and `false` is returned.
    pub(crate) fn install_sort_cache(
        &self,
        rel: &Relation,
        sort: &[SortKey],
        table: &str,
    ) -> EngineResult<bool> {
        let (installed, drop) = {
            let mut catalog = self.catalog.lock().unwrap();
            match catalog.get_mut(&rel.id) {
                Some(r) if r.generation == rel.generation => {
                    let old = r.sort_cache.replace((sort.to_vec(), table.to_string()));
                    (true, old.map(|(_, t)| t))
                }
                _ => (false, Some(table.to_string())),
            }
        };
        if let Some(old) = drop {
            self.conn()?
                .execute_batch(&format!("DROP TABLE IF EXISTS cache.{}", quote_ident(&old)))?;
        }
        Ok(installed)
    }

    pub fn fetch_rows(
        &self,
        id: &str,
        offset: u64,
        limit: u64,
        sort: &[SortKey],
    ) -> EngineResult<Vec<Vec<Option<String>>>> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.columns(&conn, &rel)?;
        let source = self.sorted_source(&rel, sort)?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM {source} LIMIT {limit} OFFSET {offset}",
            select_list(&columns)
        ))?;
        let width = columns.len();
        let rows = stmt.query_map([], |row| {
            (0..width).map(|i| row.get::<_, Option<String>>(i)).collect()
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Drops the sort caches of file relations reading `path` and returns
    /// their ids.
    pub fn invalidate_path(&self, path: &str) -> Vec<String> {
        let mut ids = Vec::new();
        let mut dropped = Vec::new();
        {
            let mut catalog = self.catalog.lock().unwrap();
            for rel in catalog.relations_mut() {
                if rel.path.as_deref() == Some(path) {
                    ids.push(rel.id.clone());
                    rel.generation += 1;
                    rel.columns = None;
                    rel.stale = rel.materialized;
                    if let Some((_, table)) = rel.sort_cache.take() {
                        dropped.push(table);
                    }
                }
            }
        }
        if let Ok(conn) = self.conn() {
            for table in dropped {
                let _ = conn.execute_batch(&format!(
                    "DROP TABLE IF EXISTS cache.{}",
                    quote_ident(&table)
                ));
            }
        }
        ids.sort();
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::super::catalog::SortKey;
    use super::super::error::ErrorKind;
    use super::super::test_support::write_fixture;
    use super::super::Engine;

    fn key(column: &str, ascending: bool) -> SortKey {
        SortKey { column: column.to_string(), ascending }
    }

    fn open(engine: &Engine, dir: &std::path::Path, sql: &str) -> (String, String) {
        let path = write_fixture(dir, "t.parquet", sql);
        let path = path.to_string_lossy().to_string();
        (engine.open_file(&path).unwrap().id, path)
    }

    fn cache_tables(engine: &Engine) -> Vec<String> {
        let conn = engine.conn().unwrap();
        let mut stmt = conn
            .prepare("SELECT table_name FROM duckdb_tables() WHERE schema_name = 'cache'")
            .unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    }

    #[test]
    fn pages_without_sort() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(&engine, dir.path(), "SELECT range AS i FROM range(250)");
        let rows = engine.fetch_rows(&id, 200, 100, &[]).unwrap();
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0][0].as_deref(), Some("200"));
    }

    #[test]
    fn sorted_pages_use_cache() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(&engine, dir.path(), "SELECT range AS i FROM range(250)");
        let desc = [key("i", false)];

        let first = engine.fetch_rows(&id, 0, 100, &desc).unwrap();
        assert_eq!(first[0][0].as_deref(), Some("249"));
        let second = engine.fetch_rows(&id, 100, 100, &desc).unwrap();
        assert_eq!(second[0][0].as_deref(), Some("149"));

        let old_table = engine.relation(&id).unwrap().sort_cache.unwrap().1;
        assert_eq!(cache_tables(&engine), std::slice::from_ref(&old_table));

        let asc = [key("i", true)];
        assert_eq!(engine.fetch_rows(&id, 0, 1, &asc).unwrap()[0][0].as_deref(), Some("0"));
        let new_table = engine.relation(&id).unwrap().sort_cache.unwrap().1;
        assert_ne!(new_table, old_table);
        assert_eq!(cache_tables(&engine), [new_table]);
    }

    #[test]
    fn multi_column_sort_and_weird_names() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(
            &engine,
            dir.path(),
            r#"SELECT range % 2 AS "select", range AS "my ""col"" x" FROM range(6)"#,
        );
        let rows = engine
            .fetch_rows(&id, 0, 10, &[key("select", true), key("my \"col\" x", false)])
            .unwrap();
        assert_eq!(rows[0], [Some("0".to_string()), Some("4".to_string())]);
    }

    #[test]
    fn formats_values() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(
            &engine,
            dir.path(),
            r"SELECT NULL::INTEGER AS n, [1, 2]::INTEGER[] AS l, {'a': 1} AS st,
                     '\xAA\x01'::BLOB AS b, DATE '2024-01-02' AS d, true AS bo",
        );
        let rows = engine.fetch_rows(&id, 0, 10, &[]).unwrap();
        let expected: Vec<Option<String>> = [
            None,
            Some("[1, 2]"),
            Some("{'a': 1}"),
            Some("0xaa01"),
            Some("2024-01-02"),
            Some("true"),
        ]
        .iter()
        .map(|v| v.map(str::to_string))
        .collect();
        assert_eq!(rows, [expected]);
    }

    #[test]
    fn invalidate_path_drops_cache() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, path) = open(&engine, dir.path(), "SELECT range AS i FROM range(5)");
        engine.fetch_rows(&id, 0, 10, &[key("i", false)]).unwrap();
        assert_eq!(engine.invalidate_path(&path), std::slice::from_ref(&id));
        assert!(engine.relation(&id).unwrap().sort_cache.is_none());
        assert!(cache_tables(&engine).is_empty());
    }

    #[test]
    fn stale_sort_cache_is_not_installed() {
        let engine = Engine::new(None).unwrap();
        let q = engine.run_query("SELECT range AS i FROM range(5)", "r1", None).unwrap();
        // A sort cache built from the data before a re-run finished...
        let before = engine.relation(&q.id).unwrap();
        let conn = engine.conn().unwrap();
        conn.execute_batch("CREATE TABLE cache.stale AS SELECT * FROM results.query ORDER BY i DESC")
            .unwrap();
        let target = Some(super::super::query::QueryTarget { id: Some(q.id.clone()), name: None });
        engine.run_query("SELECT 42 AS i", "r2", target).unwrap();

        // ...must not be installed once the relation has moved on.
        let installed = engine.install_sort_cache(&before, &[key("i", false)], "stale").unwrap();
        assert!(!installed);
        assert!(engine.relation(&q.id).unwrap().sort_cache.is_none());
        assert!(cache_tables(&engine).is_empty());
        let rows = engine.fetch_rows(&q.id, 0, 10, &[key("i", false)]).unwrap();
        assert_eq!(rows, [[Some("42".to_string())]]);
    }

    #[test]
    fn caches_columns_until_invalidated() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let path = write_fixture(dir.path(), "t.csv", "SELECT 1 AS a");
        let path = path.to_string_lossy().to_string();
        let id = engine.open_file(&path).unwrap().id;
        assert!(engine.relation(&id).unwrap().columns.is_some());

        write_fixture(dir.path(), "t.csv", "SELECT 1 AS a, 2 AS b");
        engine.invalidate_path(&path);
        assert!(engine.relation(&id).unwrap().columns.is_none());
        assert_eq!(engine.fetch_rows(&id, 0, 10, &[]).unwrap()[0].len(), 2);
    }

    #[test]
    fn unknown_id_not_found() {
        let engine = Engine::new(None).unwrap();
        let err = engine.fetch_rows("f99", 0, 10, &[]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
    }
}
