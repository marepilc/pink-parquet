//! What a Parquet file is made of, for the inspector's Schema and Row groups tabs.

use super::catalog::{quote_literal, RelationKind};
use super::error::{EngineError, EngineResult, ErrorKind};
use super::metadata::is_parquet;
use super::Engine;
use duckdb::Connection;
use serde::Serialize;

/// Key-value values longer than this are cut.
const KEY_VALUE_LIMIT: usize = 4096;

#[derive(Debug, Serialize)]
pub struct ParquetFile {
    pub created_by: Option<String>,
    pub format_version: Option<i64>,
    pub num_rows: u64,
    pub num_row_groups: u64,
    pub size: u64,
}

#[derive(Debug, Serialize)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
    /// Characters in the whole value.
    pub length: u64,
}

/// One leaf column, summed over the row groups.
#[derive(Debug, Serialize)]
pub struct ParquetColumn {
    pub path: String,
    pub physical_type: Option<String>,
    pub logical_type: Option<String>,
    pub compression: String,
    pub encodings: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
}

#[derive(Debug, Serialize)]
pub struct RowGroupColumn {
    pub path: String,
    pub min: Option<String>,
    pub max: Option<String>,
    pub null_count: Option<u64>,
    pub compressed_size: u64,
    pub compression: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RowGroup {
    pub id: u64,
    pub num_rows: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub columns: Vec<RowGroupColumn>,
}

#[derive(Debug, Serialize)]
pub struct ParquetDetails {
    pub file: ParquetFile,
    pub key_value: Vec<KeyValue>,
    pub columns: Vec<ParquetColumn>,
    pub row_groups: Vec<RowGroup>,
}

struct SchemaNode {
    name: String,
    children: i64,
    physical_type: Option<String>,
    logical_type: Option<String>,
}

/// Adds the leaves under the next `count` nodes, in file order. Paths come
/// from the schema tree because `path_in_schema` cannot tell a comma in a
/// name from its separator, and it needs at least one row group.
fn collect_leaves(
    nodes: &mut impl Iterator<Item = SchemaNode>,
    count: i64,
    prefix: &str,
    leaves: &mut Vec<ParquetColumn>,
) {
    for _ in 0..count {
        let Some(node) = nodes.next() else { return };
        let path = if prefix.is_empty() { node.name } else { format!("{prefix}.{}", node.name) };
        if node.children > 0 {
            collect_leaves(nodes, node.children, &path, leaves);
        } else {
            leaves.push(ParquetColumn {
                path,
                physical_type: node.physical_type,
                logical_type: node.logical_type,
                compression: String::new(),
                encodings: String::new(),
                compressed_size: 0,
                uncompressed_size: 0,
            });
        }
    }
}

fn read_leaves(conn: &Connection, source: &str) -> EngineResult<Vec<ParquetColumn>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT name, coalesce(num_children, 0), type, coalesce(logical_type, converted_type) \
         FROM parquet_schema({source}) ORDER BY column_id"
    ))?;
    let nodes = stmt
        .query_map([], |row| {
            Ok(SchemaNode {
                name: row.get(0)?,
                children: row.get(1)?,
                physical_type: row.get(2)?,
                logical_type: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut nodes = nodes.into_iter();
    let mut leaves = Vec::new();
    if let Some(root) = nodes.next() {
        collect_leaves(&mut nodes, root.children, "", &mut leaves);
    }
    Ok(leaves)
}

/// Appends each `", "`-separated item of `items` to `list` unless it is there.
fn add_distinct(list: &mut String, items: &str) {
    for item in items.split(", ").filter(|i| !i.is_empty()) {
        if !list.split(", ").any(|known| known == item) {
            if !list.is_empty() {
                list.push_str(", ");
            }
            list.push_str(item);
        }
    }
}

/// Row groups in file order; also fills in the leaves' per-column summaries.
fn read_row_groups(
    conn: &Connection,
    source: &str,
    leaves: &mut [ParquetColumn],
) -> EngineResult<Vec<RowGroup>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT row_group_id, row_group_num_rows, column_id, \
                coalesce(stats_min_value, stats_min), coalesce(stats_max_value, stats_max), \
                stats_null_count, total_compressed_size, total_uncompressed_size, \
                compression, encodings \
         FROM parquet_metadata({source}) ORDER BY row_group_id, column_id"
    ))?;
    let mut rows = stmt.query([])?;
    let mut groups: Vec<RowGroup> = Vec::new();
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)? as u64;
        let leaf_index = row.get::<_, i64>(2)? as usize;
        let null_count: Option<i64> = row.get(5)?;
        let compressed = row.get::<_, i64>(6)? as u64;
        let uncompressed = row.get::<_, i64>(7)? as u64;
        let compression: Option<String> = row.get(8)?;
        let encodings: Option<String> = row.get(9)?;

        if groups.last().is_none_or(|g| g.id != id) {
            groups.push(RowGroup {
                id,
                num_rows: row.get::<_, i64>(1)? as u64,
                compressed_size: 0,
                uncompressed_size: 0,
                columns: Vec::new(),
            });
        }
        let Some(leaf) = leaves.get_mut(leaf_index) else { continue };
        leaf.compressed_size += compressed;
        leaf.uncompressed_size += uncompressed;
        add_distinct(&mut leaf.compression, compression.as_deref().unwrap_or(""));
        add_distinct(&mut leaf.encodings, encodings.as_deref().unwrap_or(""));

        let group = groups.last_mut().expect("pushed above");
        group.compressed_size += compressed;
        group.uncompressed_size += uncompressed;
        group.columns.push(RowGroupColumn {
            path: leaf.path.clone(),
            min: row.get(3)?,
            max: row.get(4)?,
            null_count: null_count.map(|n| n as u64),
            compressed_size: compressed,
            compression,
        });
    }
    Ok(groups)
}

fn read_key_value(conn: &Connection, source: &str) -> EngineResult<Vec<KeyValue>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT coalesce(try(decode(key)), key::VARCHAR) AS k, \
                coalesce(try(decode(value)), value::VARCHAR) AS v, \
                left(v, {KEY_VALUE_LIMIT}), length(v) \
         FROM parquet_kv_metadata({source})"
    ))?;
    let entries = stmt.query_map([], |row| {
        Ok(KeyValue {
            key: row.get(0)?,
            value: row.get(2)?,
            length: row.get::<_, i64>(3)? as u64,
        })
    })?;
    Ok(entries.collect::<Result<_, _>>()?)
}

impl Engine {
    /// Metadata of a Parquet file relation, read from the file each time.
    pub fn parquet_details(&self, id: &str) -> EngineResult<ParquetDetails> {
        let rel = self.fresh_relation(id)?;
        let path = match (rel.kind, rel.path.as_deref()) {
            (RelationKind::File, Some(path)) if is_parquet(path) => path,
            _ => {
                return Err(EngineError::new(
                    ErrorKind::Unsupported,
                    "Parquet details are only available for Parquet files",
                ))
            }
        };
        let conn = self.conn()?;
        let source = quote_literal(path);
        let file = conn.query_row(
            &format!(
                "SELECT created_by, format_version, num_rows, num_row_groups, file_size_bytes \
                 FROM parquet_file_metadata({source})"
            ),
            [],
            |row| {
                Ok(ParquetFile {
                    created_by: row.get(0)?,
                    format_version: row.get(1)?,
                    num_rows: row.get::<_, i64>(2)? as u64,
                    num_row_groups: row.get::<_, i64>(3)? as u64,
                    size: row.get(4)?,
                })
            },
        )?;
        let mut columns = read_leaves(&conn, &source)?;
        let row_groups = read_row_groups(&conn, &source, &mut columns)?;
        let key_value = read_key_value(&conn, &source)?;
        Ok(ParquetDetails { file, key_value, columns, row_groups })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::error::ErrorKind;
    use crate::engine::test_support::{write_fixture, write_fixture_with};
    use crate::engine::Engine;
    use std::path::{Path, PathBuf};

    fn fixture(dir: &Path) -> PathBuf {
        let path = dir.join("t.parquet");
        let big = "x".repeat(5000);
        write_fixture_with(
            &path,
            "SELECT range AS i, {'a': range, 'b': 'x'} AS info, \
             CASE WHEN range < 2048 THEN NULL ELSE range END AS n FROM range(5000)",
            &format!("(FORMAT parquet, ROW_GROUP_SIZE 2048, KV_METADATA {{k: 'v', big: '{big}'}})"),
        );
        path
    }

    fn details(path: &Path) -> ParquetDetails {
        let engine = Engine::new(None).unwrap();
        let id = engine.open_file(&path.to_string_lossy()).unwrap().id;
        engine.parquet_details(&id).unwrap()
    }

    fn group_column<'a>(d: &'a ParquetDetails, group: usize, path: &str) -> &'a RowGroupColumn {
        d.row_groups[group].columns.iter().find(|c| c.path == path).unwrap()
    }

    #[test]
    fn parquet_details_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path());
        let d = details(&path);
        assert_eq!(d.file.num_rows, 5000);
        assert_eq!(d.file.num_row_groups, 3);
        assert!(d.file.created_by.as_deref().unwrap().contains("DuckDB"));
        assert_eq!(d.file.size, std::fs::metadata(&path).unwrap().len());
    }

    #[test]
    fn parquet_details_columns() {
        let dir = tempfile::tempdir().unwrap();
        let d = details(&fixture(dir.path()));
        let paths: Vec<&str> = d.columns.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["i", "info.a", "info.b", "n"]);
        assert_eq!(d.columns[0].physical_type.as_deref(), Some("INT64"));
        assert_eq!(d.columns[2].physical_type.as_deref(), Some("BYTE_ARRAY"));
        assert!(d.columns[2].logical_type.is_some());
        assert!(d.columns[0].compressed_size > 0);
        assert!(d.columns[0].uncompressed_size > 0);
        assert_eq!(d.columns[0].compression, "SNAPPY");
        assert!(!d.columns[0].encodings.is_empty());
        // Summed over the row groups.
        let sum: u64 = d.row_groups.iter().map(|g| group_column_size(g, "i")).sum();
        assert_eq!(d.columns[0].compressed_size, sum);
    }

    fn group_column_size(group: &RowGroup, path: &str) -> u64 {
        group.columns.iter().find(|c| c.path == path).unwrap().compressed_size
    }

    #[test]
    fn parquet_details_row_groups() {
        let dir = tempfile::tempdir().unwrap();
        let d = details(&fixture(dir.path()));
        let rows: Vec<u64> = d.row_groups.iter().map(|g| g.num_rows).collect();
        assert_eq!(rows, [2048, 2048, 904]);
        assert_eq!(d.row_groups[1].id, 1);
        let i = group_column(&d, 0, "i");
        assert_eq!(i.min.as_deref(), Some("0"));
        assert_eq!(i.max.as_deref(), Some("2047"));
        assert_eq!(i.null_count, Some(0));
        let total: u64 = d.row_groups[0].columns.iter().map(|c| c.compressed_size).sum();
        assert_eq!(d.row_groups[0].compressed_size, total);
    }

    #[test]
    fn parquet_details_null_stats() {
        let dir = tempfile::tempdir().unwrap();
        let d = details(&fixture(dir.path()));
        let n = group_column(&d, 0, "n");
        assert_eq!(n.min, None);
        assert_eq!(n.max, None);
        assert_eq!(n.null_count, Some(2048));
        assert_eq!(group_column(&d, 1, "n").min.as_deref(), Some("2048"));
    }

    #[test]
    fn parquet_details_key_value() {
        let dir = tempfile::tempdir().unwrap();
        let d = details(&fixture(dir.path()));
        let k = d.key_value.iter().find(|e| e.key == "k").unwrap();
        assert_eq!((k.value.as_str(), k.length), ("v", 1));
        let big = d.key_value.iter().find(|e| e.key == "big").unwrap();
        assert_eq!(big.value.chars().count(), 4096);
        assert_eq!(big.length, 5000);
    }

    #[test]
    fn parquet_details_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(None).unwrap();
        let csv = write_fixture(dir.path(), "t.csv", "SELECT 1 AS i");
        let id = engine.open_file(&csv.to_string_lossy()).unwrap().id;
        assert_eq!(engine.parquet_details(&id).unwrap_err().kind, ErrorKind::Unsupported);
        let query = engine.run_query("SELECT 1 AS i", "run", None).unwrap();
        assert_eq!(engine.parquet_details(&query.id).unwrap_err().kind, ErrorKind::Unsupported);
    }

    #[test]
    fn parquet_details_lists_columns_without_row_groups() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "empty.parquet", "SELECT 1 AS i, {'a': 1} AS s WHERE false");
        let d = details(&path);
        let paths: Vec<&str> = d.columns.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["i", "s.a"]);
        assert_eq!(d.file.num_rows, 0);
    }

    #[test]
    fn parquet_details_keeps_commas_in_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_fixture(dir.path(), "t.parquet", r#"SELECT 1 AS "a, b", {'c, d': 1} AS s"#);
        let d = details(&path);
        let paths: Vec<&str> = d.columns.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["a, b", "s.c, d"]);
        assert_eq!(d.row_groups[0].columns[1].path, "s.c, d");
    }
}
