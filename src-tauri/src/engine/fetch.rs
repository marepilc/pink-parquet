//! Row paging with a per-relation view cache.

use super::catalog::{quote_ident, Relation, SortKey};
use super::error::EngineResult;
use super::view::{check_bounds, display_expr, projection, where_sql, ViewSpec};
use super::{ColumnInfo, Engine};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

static NEXT_CACHE: AtomicU64 = AtomicU64::new(1);

/// Select list that renders every column as text. DuckDB's own VARCHAR cast
/// covers nested and temporal types; binary becomes lowercase `0x` hex.
pub(crate) fn select_list(columns: &[ColumnInfo]) -> String {
    columns
        .iter()
        .map(|c| format!("{} AS {}", display_expr(c), quote_ident(&c.name)))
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

/// `SELECT *` over the relation narrowed and ordered by the view.
fn view_select(rel: &Relation, columns: &[ColumnInfo], key: &ViewSpec) -> EngineResult<String> {
    let mut sql = format!("SELECT * FROM {}", rel.qualified());
    if let Some(cond) = where_sql(key, columns, None)? {
        sql.push_str(&format!(" WHERE {cond}"));
    }
    if !key.sort.is_empty() {
        sql.push_str(&format!(" ORDER BY {}", order_by(&key.sort)));
    }
    Ok(sql)
}

impl Engine {
    /// Runs `read` with what to read the view's rows from, in order: the
    /// relation itself for a plain view, otherwise its view cache table.
    /// The cache cannot be replaced or dropped while `read` runs.
    pub(crate) fn with_view_source<T>(
        &self,
        rel: &Relation,
        columns: &[ColumnInfo],
        view: &ViewSpec,
        read: impl FnOnce(&str) -> EngineResult<T>,
    ) -> EngineResult<T> {
        let key = view.cache_key();
        projection(view, columns)?;
        let select = view_select(rel, columns, &key)?;
        if key.is_plain() {
            return read(&rel.qualified());
        }

        let lock = self.cache_lock(&rel.id);
        // Another read may replace the cache between our build and our read;
        // then build again, a few times at most.
        for _ in 0..3 {
            {
                let _reading = lock.read().unwrap();
                if let Some(table) = self.cached_table(rel, &key) {
                    return read(&format!("cache.{}", quote_ident(&table)));
                }
            }
            let _building = lock.write().unwrap();
            if self.cached_table(rel, &key).is_some() {
                continue;
            }
            let conn = self.conn()?;
            check_bounds(&conn, &key, columns)?;
            let table = format!("{}_v{}", rel.id, NEXT_CACHE.fetch_add(1, Ordering::Relaxed));
            conn.execute_batch(&format!("CREATE TABLE cache.{} AS {select}", quote_ident(&table)))?;
            if !self.install_view_cache(rel, &key, &table)? {
                // The data changed while the cache was built.
                break;
            }
        }
        read(&format!("({select})"))
    }

    /// The relation's cache table for `key`, if it is built and current.
    fn cached_table(&self, rel: &Relation, key: &ViewSpec) -> Option<String> {
        let catalog = self.catalog.lock().unwrap();
        let r = catalog.get(&rel.id)?;
        match &r.view_cache {
            Some((cached, table)) if r.generation == rel.generation && cached == key => {
                Some(table.clone())
            }
            _ => None,
        }
    }

    pub(crate) fn cache_lock(&self, id: &str) -> Arc<RwLock<()>> {
        self.cache_locks.lock().unwrap().entry(id.to_string()).or_default().clone()
    }

    /// Drops a cache table once no read of the relation uses it.
    pub(crate) fn drop_cache_table(&self, id: &str, table: &str) -> EngineResult<()> {
        let lock = self.cache_lock(id);
        let _building = lock.write().unwrap();
        self.conn()?
            .execute_batch(&format!("DROP TABLE IF EXISTS cache.{}", quote_ident(table)))?;
        Ok(())
    }

    /// Stores `table` as the relation's view cache and drops the previous one.
    /// The caller holds the relation's cache lock for writing.
    /// If the relation was closed or its data changed since `rel` was taken,
    /// `table` is stale: it is dropped instead and `false` is returned.
    pub(crate) fn install_view_cache(
        &self,
        rel: &Relation,
        key: &ViewSpec,
        table: &str,
    ) -> EngineResult<bool> {
        let (installed, drop) = {
            let mut catalog = self.catalog.lock().unwrap();
            match catalog.get_mut(&rel.id) {
                Some(r) if r.generation == rel.generation => {
                    let old = r.view_cache.replace((key.clone(), table.to_string()));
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
        view: &ViewSpec,
    ) -> EngineResult<Vec<Vec<Option<String>>>> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.columns(&conn, &rel)?;
        let visible = projection(view, &columns)?;
        self.with_view_source(&rel, &columns, view, |source| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {} FROM {source} LIMIT {limit} OFFSET {offset}",
                select_list(&visible)
            ))?;
            let width = visible.len();
            let rows = stmt.query_map([], |row| {
                (0..width).map(|i| row.get::<_, Option<String>>(i)).collect()
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Rows left after the view's filters and search.
    pub fn count_rows(&self, id: &str, view: &ViewSpec) -> EngineResult<u64> {
        let rel = self.fresh_relation(id)?;
        let conn = self.conn()?;
        let columns = self.columns(&conn, &rel)?;
        self.with_view_source(&rel, &columns, view, |source| {
            let n: i64 =
                conn.query_row(&format!("SELECT count(*) FROM {source}"), [], |r| r.get(0))?;
            Ok(n as u64)
        })
    }

    /// Drops the view caches of file relations reading `path` and returns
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
                    if let Some((_, table)) = rel.view_cache.take() {
                        dropped.push((rel.id.clone(), table));
                    }
                }
            }
        }
        for (id, table) in dropped {
            let _ = self.drop_cache_table(&id, &table);
        }
        ids.sort();
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::super::catalog::SortKey;
    use super::super::view::{Filter, FilterOp, ViewSpec};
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
        let rows = engine.fetch_rows(&id, 200, 100, &ViewSpec::default()).unwrap();
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0][0].as_deref(), Some("200"));
    }

    #[test]
    fn view_cache_reused_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(&engine, dir.path(), "SELECT range AS i FROM range(250)");
        let desc = [key("i", false)];

        let first = engine.fetch_rows(&id, 0, 100, &ViewSpec::sorted(&desc)).unwrap();
        assert_eq!(first[0][0].as_deref(), Some("249"));
        let second = engine.fetch_rows(&id, 100, 100, &ViewSpec::sorted(&desc)).unwrap();
        assert_eq!(second[0][0].as_deref(), Some("149"));

        let old_table = engine.relation(&id).unwrap().view_cache.unwrap().1;
        assert_eq!(cache_tables(&engine), std::slice::from_ref(&old_table));

        let asc = [key("i", true)];
        assert_eq!(engine.fetch_rows(&id, 0, 1, &ViewSpec::sorted(&asc)).unwrap()[0][0].as_deref(), Some("0"));
        let new_table = engine.relation(&id).unwrap().view_cache.unwrap().1;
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
            .fetch_rows(&id, 0, 10, &ViewSpec::sorted(&[key("select", true), key("my \"col\" x", false)]))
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
        let rows = engine.fetch_rows(&id, 0, 10, &ViewSpec::default()).unwrap();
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
        engine.fetch_rows(&id, 0, 10, &ViewSpec::sorted(&[key("i", false)])).unwrap();
        assert_eq!(engine.invalidate_path(&path), std::slice::from_ref(&id));
        assert!(engine.relation(&id).unwrap().view_cache.is_none());
        assert!(cache_tables(&engine).is_empty());
    }

    #[test]
    fn stale_view_cache_is_not_installed() {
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
        let installed = engine.install_view_cache(&before, &ViewSpec::sorted(&[key("i", false)]), "stale").unwrap();
        assert!(!installed);
        assert!(engine.relation(&q.id).unwrap().view_cache.is_none());
        assert!(cache_tables(&engine).is_empty());
        let rows = engine.fetch_rows(&q.id, 0, 10, &ViewSpec::sorted(&[key("i", false)])).unwrap();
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
        assert_eq!(engine.fetch_rows(&id, 0, 10, &ViewSpec::default()).unwrap()[0].len(), 2);
    }

    #[test]
    fn unknown_id_not_found() {
        let engine = Engine::new(None).unwrap();
        let err = engine.fetch_rows("f99", 0, 10, &ViewSpec::default()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
    }

    fn s_in(value: &str) -> ViewSpec {
        ViewSpec {
            filters: vec![Filter {
                column: "s".into(),
                op: FilterOp::In { values: vec![Some(value.to_string())] },
            }],
            ..Default::default()
        }
    }

    #[test]
    fn filtered_view_cache_reused_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let (id, _) = open(&engine, dir.path(), "SELECT range AS i, 'v' || (range % 3) AS s FROM range(9)");
        assert_eq!(engine.count_rows(&id, &s_in("v0")).unwrap(), 3);
        let table = engine.relation(&id).unwrap().view_cache.unwrap().1;
        // Hiding columns does not change the cache.
        let hidden = ViewSpec { columns: Some(vec!["i".into()]), ..s_in("v0") };
        assert_eq!(engine.fetch_rows(&id, 0, 10, &hidden).unwrap().len(), 3);
        assert_eq!(cache_tables(&engine), std::slice::from_ref(&table));

        assert_eq!(engine.count_rows(&id, &s_in("v1")).unwrap(), 3);
        let new_table = engine.relation(&id).unwrap().view_cache.unwrap().1;
        assert_ne!(new_table, table);
        assert_eq!(cache_tables(&engine), [new_table]);

        // A plain view reads the relation and keeps the cache.
        assert_eq!(engine.count_rows(&id, &ViewSpec::default()).unwrap(), 9);
    }

    #[test]
    fn view_cache_invalidated_by_file_change() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let sql = |n: u32| format!("SELECT range AS i, 'v' || (range % 3) AS s FROM range({n})");
        let (id, path) = open(&engine, dir.path(), &sql(10));
        assert_eq!(engine.count_rows(&id, &s_in("v0")).unwrap(), 4);

        write_fixture(dir.path(), "t.parquet", &sql(20));
        engine.invalidate_path(&path);
        assert_eq!(engine.count_rows(&id, &s_in("v0")).unwrap(), 7);
        let rows = engine.fetch_rows(&id, 6, 10, &s_in("v0")).unwrap();
        assert_eq!(rows[0][0].as_deref(), Some("18"));
    }

    #[test]
    fn concurrent_reads_of_a_new_view_share_one_cache() {
        let dir = tempfile::tempdir().unwrap();
        let engine = std::sync::Arc::new(Engine::new(None).unwrap());
        let (id, _) = open(&engine, dir.path(), "SELECT range AS i, 'v' || (range % 50) AS s FROM range(200000)");
        for n in 0..20 {
            let view = s_in(&format!("v{n}"));
            let threads: Vec<_> = (0..4)
                .map(|t| {
                    let (engine, id, view) = (engine.clone(), id.clone(), view.clone());
                    std::thread::spawn(move || {
                        if t % 2 == 0 {
                            engine.count_rows(&id, &view).map(|c| c as usize)
                        } else {
                            engine.fetch_rows(&id, 0, 100, &view).map(|r| r.len())
                        }
                    })
                })
                .collect();
            for t in threads {
                t.join().unwrap().unwrap();
            }
        }
        assert_eq!(cache_tables(&engine).len(), 1);
    }

    #[test]
    fn cache_stays_while_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let engine = std::sync::Arc::new(Engine::new(None).unwrap());
        let (id, _) = open(&engine, dir.path(), "SELECT range AS i, 'v' || (range % 3) AS s FROM range(30)");
        let rel = engine.relation(&id).unwrap();
        let columns = engine.relation(&id).unwrap().columns.unwrap();
        let count = engine
            .with_view_source(&rel, &columns, &s_in("v0"), |source| {
                // Meanwhile another read switches the view, replacing the cache.
                let other = {
                    let (engine, id) = (engine.clone(), id.clone());
                    std::thread::spawn(move || engine.count_rows(&id, &s_in("v1")).unwrap())
                };
                std::thread::sleep(std::time::Duration::from_millis(200));
                let n: i64 = engine
                    .conn()?
                    .query_row(&format!("SELECT count(*) FROM {source}"), [], |r| r.get(0))?;
                Ok((n, other))
            });
        let (n, other) = count.unwrap();
        assert_eq!(n, 10);
        assert_eq!(other.join().unwrap(), 10);
    }
}
