//! Query relations: user SQL materialized into `results` tables.

use super::catalog::{quote_ident, unique_name, Relation, RelationKind};
use super::error::{EngineError, EngineResult, ErrorKind};
use super::{Engine, RelationInfo};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct QueryTarget {
    pub id: Option<String>,
    pub name: Option<String>,
}

fn unsupported(message: &str) -> EngineError {
    EngineError::new(ErrorKind::Unsupported, message)
}

const ROWS_ONLY: &str = "Only queries that return rows can be run here";

/// Parses `sql` without executing anything and checks that it is exactly
/// one SELECT-like statement. `Connection::prepare` cannot be used for this:
/// with several statements it executes all but the last.
fn check_single_select(conn: &duckdb::Connection, sql: &str) -> EngineResult<()> {
    let json: String = conn.query_row("SELECT json_serialize_sql(?::VARCHAR)", [sql], |row| {
        row.get(0)
    })?;
    let parsed: serde_json::Value = serde_json::from_str(&json)
        .map_err(|e| EngineError::new(ErrorKind::Sql, e.to_string()))?;
    if parsed["error"].as_bool() == Some(true) {
        let message = parsed["error_message"].as_str().unwrap_or("Invalid SQL");
        return Err(match parsed["error_type"].as_str() {
            Some("parser") => EngineError::new(ErrorKind::Sql, format!("Parser Error: {message}")),
            _ => unsupported(ROWS_ONLY),
        });
    }
    match parsed["statements"].as_array().map(Vec::len) {
        Some(1) => Ok(()),
        Some(0) | None => Err(EngineError::new(ErrorKind::Sql, "Empty query")),
        Some(_) => Err(unsupported("Run one statement at a time")),
    }
}

impl Engine {
    pub fn run_query(
        &self,
        sql: &str,
        run_id: &str,
        target: Option<QueryTarget>,
    ) -> EngineResult<RelationInfo> {
        let sql = sql.trim().trim_end_matches(|c: char| c == ';' || c.is_whitespace());
        let conn = self.conn()?;

        check_single_select(&conn, sql)?;
        // Bind the user's SQL on its own first, so error positions refer to
        // what the user wrote rather than to the wrapping statement. It is a
        // single statement here, so preparing it executes nothing.
        conn.prepare(sql)?;

        let target = target.unwrap_or_default();
        let (rel, is_new) = match target.id {
            Some(id) => {
                let rel = self.relation(&id)?;
                if rel.kind != RelationKind::Query {
                    return Err(unsupported("Only query results can be re-run"));
                }
                (rel, false)
            }
            None => {
                let base = self.base_name(&conn, target.name.as_deref().unwrap_or("query"))?;
                let mut catalog = self.catalog.lock().unwrap();
                let rel = Relation {
                    id: catalog.alloc_id(RelationKind::Query),
                    name: unique_name(&base, &catalog.names()),
                    kind: RelationKind::Query,
                    path: None,
                    view_cache: None,
                    columns: None,
                    generation: 0,
                    materialized: false,
                    stale: false,
                };
                // Reserve the name while the query runs.
                catalog.insert(rel.clone());
                (rel, true)
            }
        };

        {
            let mut running = self.running.lock().unwrap();
            if self.cancelled.lock().unwrap().remove(run_id) {
                drop(running);
                if is_new {
                    self.catalog.lock().unwrap().remove(&rel.id);
                }
                return Err(EngineError::new(ErrorKind::Cancelled, "Query cancelled"));
            }
            running.insert(run_id.to_string(), conn.interrupt_handle());
        }
        let created = conn.execute_batch(&format!(
            "CREATE OR REPLACE TABLE {} AS {sql}",
            rel.qualified()
        ));
        self.running.lock().unwrap().remove(run_id);

        if let Err(err) = created {
            if is_new {
                self.catalog.lock().unwrap().remove(&rel.id);
            }
            let err = EngineError::from(err);
            if err.kind == ErrorKind::Sql && err.message.contains("Parser Error") {
                return Err(unsupported(ROWS_ONLY));
            }
            return Err(err);
        }

        let name = quote_ident(&rel.name);
        conn.execute_batch(&format!(
            "CREATE OR REPLACE VIEW main.{name} AS SELECT * FROM {}",
            rel.qualified()
        ))?;
        let old_cache = self.catalog.lock().unwrap().get_mut(&rel.id).and_then(|r| {
            r.generation += 1;
            r.columns = None;
            r.view_cache.take()
        });
        if let Some((_, table)) = old_cache {
            conn.execute_batch(&format!("DROP TABLE IF EXISTS cache.{}", quote_ident(&table)))?;
        }
        let info = self.describe_relation(&rel.id);
        // A cancel that arrived after execution finished: drop a new result
        // (the frontend has given up on it); a re-run has already replaced
        // the old result, so it is kept.
        if self.cancelled.lock().unwrap().remove(run_id) && is_new {
            self.close_relation(&rel.id)?;
            return Err(EngineError::new(ErrorKind::Cancelled, "Query cancelled"));
        }
        info
    }

    /// Interrupts a running `run_query`; a no-op for unknown or finished runs.
    pub fn cancel_query(&self, run_id: &str) -> EngineResult<()> {
        let running = self.running.lock().unwrap();
        match running.get(run_id) {
            Some(handle) => handle.interrupt(),
            None => {
                self.cancelled.lock().unwrap().insert(run_id.to_string());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::catalog::{RelationKind, SortKey};
    use super::super::error::ErrorKind;
    use super::super::test_support::write_fixture;
    use super::super::Engine;
    use super::*;
    use std::sync::Arc;

    fn named(name: &str) -> Option<QueryTarget> {
        Some(QueryTarget { id: None, name: Some(name.to_string()) })
    }

    fn by_id(id: &str) -> Option<QueryTarget> {
        Some(QueryTarget { id: Some(id.to_string()), name: None })
    }

    fn with_sales() -> (tempfile::TempDir, Engine) {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "sales.parquet", "SELECT range AS i FROM range(10)");
        let engine = Engine::new(None).unwrap();
        engine.open_file(&path.to_string_lossy()).unwrap();
        (dir, engine)
    }

    fn one(engine: &Engine, id: &str) -> Vec<Vec<Option<String>>> {
        engine.fetch_rows(id, 0, 100, &super::super::view::ViewSpec::default()).unwrap()
    }

    #[test]
    fn materializes_and_chains() {
        let (_dir, engine) = with_sales();
        let q1 = engine
            .run_query("SELECT i * 2 AS x FROM sales;", "r1", named("query1"))
            .unwrap();
        assert!(q1.kind == RelationKind::Query);
        assert_eq!((q1.id.as_str(), q1.name.as_str(), q1.row_count), ("q1", "query1", 10));

        let q2 = engine.run_query("SELECT sum(x) AS s FROM query1", "r2", None).unwrap();
        assert_eq!(q2.name, "query");
        assert_eq!(one(&engine, &q2.id), [[Some("90".to_string())]]);
    }

    #[test]
    fn rerun_keeps_id() {
        let (_dir, engine) = with_sales();
        let q1 = engine.run_query("SELECT i FROM sales", "r1", named("query1")).unwrap();
        engine
            .fetch_rows(&q1.id, 0, 10, &super::super::view::ViewSpec::sorted(&[SortKey { column: "i".into(), ascending: false }]))
            .unwrap();

        let again = engine.run_query("SELECT 1 AS y", "r2", by_id("q1")).unwrap();
        assert_eq!((again.id.as_str(), again.name.as_str()), ("q1", "query1"));
        let cols: Vec<_> = again.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(cols, ["y"]);
        assert!(engine.relation("q1").unwrap().view_cache.is_none());
        assert_eq!(one(&engine, "q1"), [[Some("1".to_string())]]);
    }

    #[test]
    fn failed_rerun_keeps_old_result() {
        let (_dir, engine) = with_sales();
        engine.run_query("SELECT i FROM sales", "r1", named("query1")).unwrap();
        let err = engine.run_query("SELECT nope FROM sales", "r2", by_id("q1")).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Sql);
        assert_eq!(engine.describe_relation("q1").unwrap().row_count, 10);
    }

    #[test]
    fn error_positions_refer_to_user_sql() {
        let (_dir, engine) = with_sales();
        let err = engine.run_query("SELEC 1", "r1", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Sql);
        assert!(!err.message.contains("CREATE"), "{}", err.message);
    }

    #[test]
    fn unsupported_statements() {
        let (_dir, engine) = with_sales();
        for sql in ["CREATE TABLE z AS SELECT 1", "SELECT 1; SELECT 2"] {
            let err = engine.run_query(sql, "r", None).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Unsupported, "{sql}: {}", err.message);
        }
        let conn = engine.conn().unwrap();
        assert!(conn.execute_batch("SELECT * FROM z").is_err());
    }

    #[test]
    fn never_executes_earlier_statements() {
        let (_dir, engine) = with_sales();
        let conn = engine.conn().unwrap();
        conn.execute_batch("CREATE TABLE keep AS SELECT 1 AS a").unwrap();
        for sql in ["DROP TABLE keep; SELECT 1", "SELECT 1; DROP TABLE keep"] {
            let err = engine.run_query(sql, "r", None).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Unsupported, "{sql}: {}", err.message);
        }
        conn.execute_batch("SELECT * FROM keep").unwrap();
    }

    #[test]
    fn binder_errors_refer_to_user_sql() {
        let (_dir, engine) = with_sales();
        let err = engine.run_query("SELECT nope FROM sales", "r", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Sql);
        assert!(err.message.contains("nope"), "{}", err.message);
        assert!(!err.message.contains("CREATE"), "{}", err.message);
    }

    #[test]
    fn rename_and_close_query() {
        let (_dir, engine) = with_sales();
        engine.run_query("SELECT i FROM sales", "r1", named("query1")).unwrap();
        let renamed = engine.rename_relation("q1", "top rows").unwrap();
        assert_eq!(renamed.name, "top_rows");
        let conn = engine.conn().unwrap();
        conn.execute_batch("SELECT * FROM top_rows; SELECT * FROM results.top_rows").unwrap();
        assert!(conn.execute_batch("SELECT * FROM query1").is_err());

        engine.close_relation("q1").unwrap();
        assert!(conn.execute_batch("SELECT * FROM top_rows").is_err());
        assert!(conn.execute_batch("SELECT * FROM results.top_rows").is_err());
    }

    #[test]
    fn cancel_running_query() {
        let engine = Arc::new(Engine::new(None).unwrap());
        let worker = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                engine.run_query(
                    "SELECT count(*) AS n FROM range(10000000000) a, range(10) b WHERE a.range + b.range > 0",
                    "slow",
                    None,
                )
            })
        };
        while !engine.running.lock().unwrap().contains_key("slow") {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        engine.cancel_query("slow").unwrap();
        let err = worker.join().unwrap().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Cancelled, "{}", err.message);
        assert!(engine.running.lock().unwrap().is_empty());
        assert!(engine.catalog.lock().unwrap().names().is_empty());
    }

    #[test]
    fn cancel_before_start_is_honoured() {
        let engine = Engine::new(None).unwrap();
        // The frontend may cancel before the backend has registered the run.
        engine.cancel_query("early").unwrap();
        let err = engine.run_query("SELECT 1 AS a", "early", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Cancelled);
        assert!(engine.catalog.lock().unwrap().names().is_empty());
        // The cancellation is used up: the same id can run again.
        engine.run_query("SELECT 1 AS a", "early", None).unwrap();
    }

    #[test]
    fn close_after_cancelled_rerun() {
        let engine = Arc::new(Engine::new(None).unwrap());
        let q = engine.run_query("SELECT 1 AS a", "r1", named("query1")).unwrap();
        let worker = {
            let engine = engine.clone();
            let id = q.id.clone();
            std::thread::spawn(move || {
                engine.run_query(
                    "SELECT count(*) AS n FROM range(10000000000) a, range(10) b WHERE a.range + b.range > 0",
                    "slow",
                    by_id(&id),
                )
            })
        };
        while !engine.running.lock().unwrap().contains_key("slow") {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.cancel_query("slow").unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err().kind, ErrorKind::Cancelled);
        assert_eq!(engine.describe_relation(&q.id).unwrap().row_count, 1);
        engine.close_relation(&q.id).unwrap();
        assert!(engine.catalog.lock().unwrap().names().is_empty());
    }

    #[test]
    fn cancel_unknown_is_noop() {
        let engine = Engine::new(None).unwrap();
        engine.cancel_query("nope").unwrap();
    }

    #[test]
    fn formats_interval() {
        let engine = Engine::new(None).unwrap();
        let q = engine.run_query("SELECT INTERVAL 1 DAY AS iv", "r", None).unwrap();
        assert_eq!(one(&engine, &q.id), [[Some("1 day".to_string())]]);
    }
}
