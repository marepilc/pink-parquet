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

/// Writes sample files for manual testing into `$PP_SAMPLE_DIR`:
/// `PP_SAMPLE_DIR=/some/dir cargo test make_sample_data -- --ignored`
#[test]
#[ignore]
fn make_sample_data() {
    let dir = PathBuf::from(std::env::var("PP_SAMPLE_DIR").expect("set PP_SAMPLE_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let big = "SELECT range AS id, range * 0.5 AS price, \
        CASE WHEN range % 1000 = 0 THEN 'nan'::DOUBLE ELSE random() END AS score, \
        'customer_' || (range % 5000) AS customer, DATE '2020-01-01' + (range % 2000)::INTEGER AS day, \
        [range % 3, range % 7] AS tags, {'a': range % 10, 'b': 'x'} AS info, \
        CASE WHEN range % 17 = 0 THEN NULL ELSE encode('bin' || range % 9) END AS raw \
        FROM range(1000000)";
    write_fixture(&dir, "big.parquet", big);
    write_fixture(&dir, "big.csv", &format!("SELECT id, price, customer, day FROM ({big}) LIMIT 200000"));
    write_fixture(&dir, "customers.json", "SELECT 'customer_' || range AS customer, range % 4 AS tier FROM range(5000)");
}
