//! File metadata and NULL counts for relation info.

use super::catalog::{quote_literal, Relation, RelationKind};
use super::error::EngineResult;
use super::{ColumnInfo, ColumnKind};
use duckdb::Connection;
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct FileMeta {
    pub path: String,
    pub file_name: String,
    pub size: u64,
    pub created: Option<String>,
    pub modified: Option<String>,
    pub row_groups: Option<u64>,
    pub compression: Option<String>,
}

fn format_time(time: std::io::Result<std::time::SystemTime>) -> Option<String> {
    time.ok().map(|t| {
        chrono::DateTime::<chrono::Local>::from(t)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    })
}

pub(crate) fn is_parquet(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".parquet")
}

pub fn file_meta(conn: &Connection, path: &str) -> EngineResult<FileMeta> {
    let fs_meta = std::fs::metadata(path)?;
    let file_name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();

    let (row_groups, compression) = if is_parquet(path) {
        let p = quote_literal(path);
        let row_groups: i64 = conn.query_row(
            &format!("SELECT count(DISTINCT row_group_id) FROM parquet_metadata({p})"),
            [],
            |row| row.get(0),
        )?;
        let compression: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT compression FROM parquet_metadata({p}) \
                     WHERE row_group_id = 0 AND column_id = 0"
                ),
                [],
                |row| row.get(0),
            )
            .ok();
        (Some(row_groups as u64), compression)
    } else {
        (None, None)
    };

    Ok(FileMeta {
        path: path.to_string(),
        file_name,
        size: fs_meta.len(),
        created: format_time(fs_meta.created()),
        modified: format_time(fs_meta.modified()),
        row_groups,
        compression,
    })
}

/// Total number of NULL cells in the relation.
pub fn null_count(conn: &Connection, rel: &Relation, columns: &[ColumnInfo]) -> EngineResult<u64> {
    if columns.is_empty() {
        return Ok(0);
    }
    if let (RelationKind::File, Some(path)) = (rel.kind, rel.path.as_deref()) {
        let has_nested = columns.iter().any(|c| c.kind == ColumnKind::Nested);
        if is_parquet(path) && !has_nested {
            let (sum, missing): (Option<i64>, i64) = conn.query_row(
                &format!(
                    "SELECT sum(stats_null_count)::BIGINT, count(*) - count(stats_null_count) \
                     FROM parquet_metadata({})",
                    quote_literal(path)
                ),
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if missing == 0 {
                return Ok(sum.unwrap_or(0) as u64);
            }
        }
    }
    let terms: Vec<String> = columns
        .iter()
        .map(|c| format!("(count(*) - count({}))", super::catalog::quote_ident(&c.name)))
        .collect();
    let total: i64 = conn.query_row(
        &format!("SELECT ({})::BIGINT FROM {}", terms.join(" + "), rel.qualified()),
        [],
        |row| row.get(0),
    )?;
    Ok(total as u64)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{write_fixture, write_fixture_with};
    use super::super::Engine;
    use super::*;

    #[test]
    fn parquet_meta() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.parquet");
        write_fixture_with(
            &path,
            "SELECT range AS i FROM range(5000)",
            "(FORMAT parquet, COMPRESSION zstd, ROW_GROUP_SIZE 2048)",
        );
        let conn = duckdb::Connection::open_in_memory().unwrap();
        let meta = file_meta(&conn, &path.to_string_lossy()).unwrap();
        assert_eq!(meta.row_groups, Some(3));
        assert_eq!(meta.compression.as_deref(), Some("ZSTD"));
        assert!(meta.size > 0);
        assert_eq!(meta.file_name, "t.parquet");
        assert!(meta.modified.is_some());
    }

    #[test]
    fn csv_meta() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.csv", "SELECT 1 AS a");
        let conn = duckdb::Connection::open_in_memory().unwrap();
        let meta = file_meta(&conn, &path.to_string_lossy()).unwrap();
        assert_eq!(meta.row_groups, None);
        assert_eq!(meta.compression, None);
    }

    #[test]
    fn null_count_matches_sql() {
        let sql = "SELECT CASE WHEN range % 3 = 0 THEN NULL ELSE range END AS a, \
                   CASE WHEN range % 5 = 0 THEN NULL ELSE 'x' END AS b FROM range(30)";
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        for file in ["t.parquet", "t.csv"] {
            let path = write_fixture(dir.path(), file, sql);
            let info = engine.open_file(&path.to_string_lossy()).unwrap();
            assert_eq!(info.null_count, Some(16), "{file}");
            assert!(info.file_meta.is_some(), "{file}");
        }
    }
}
