//! Fixture helpers shared by the engine tests.

use super::catalog::quote_literal;
use std::path::{Path, PathBuf};

/// Writes the result of `select_sql` to `dir/file_name`, using the file
/// extension to pick the format.
pub fn write_fixture(dir: &Path, file_name: &str, select_sql: &str) -> PathBuf {
    let path = dir.join(file_name);
    let options = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "parquet" => "(FORMAT parquet)",
        "csv" => "(FORMAT csv, HEADER true)",
        "tsv" => "(FORMAT csv, HEADER true, DELIMITER '\t')",
        "json" => "(FORMAT json, ARRAY true)",
        "jsonl" | "ndjson" => "(FORMAT json)",
        other => panic!("unsupported fixture extension: {other}"),
    };
    write_fixture_with(&path, select_sql, options);
    path
}

/// Writes the result of `select_sql` to `path` with explicit COPY options.
pub fn write_fixture_with(path: &Path, select_sql: &str, options: &str) {
    let conn = duckdb::Connection::open_in_memory().unwrap();
    let target = quote_literal(&path.to_string_lossy());
    conn.execute_batch(&format!("COPY ({select_sql}) TO {target} {options}"))
        .unwrap();
}
