# DuckDB Engine Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace Polars with DuckDB behind a relation-based Tauri command API and move the frontend onto it.

**Architecture:** A Tauri-independent `Engine` (in `src-tauri/src/engine/`) owns one in-memory DuckDB database, a catalog of relations (file views and materialized query tables) and a registry of running queries. Each engine call uses its own `try_clone()` connection; thin `async` Tauri commands run it in `spawn_blocking`. The frontend talks to the backend only through `src/lib/engine.ts`.

**Tech Stack:** Rust, `duckdb` 1.20000 (bundled, parquet, json, chrono), Tauri 2, SvelteKit 2 / Svelte 5 runes, TypeScript.

**Spec:** `docs/superpowers/specs/2026-10-28-duckdb-engine-design.md`

## Global Constraints

- Branch `v3`. Commit after every task; messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Only engine: DuckDB. `polars`, `parquet` and `hex` crates and `src-tauri/src/data_loader/` are deleted by Task 7.
- Extension autoinstall and autoload are disabled; nothing may need network at runtime.
- `memory_limit` stays at DuckDB's default; `temp_directory` is `<app cache dir>/duckdb_tmp`.
- File relations: views in `main`. Query relations: tables in `results` plus a view `main."<name>"` over each. Sort caches: tables in `cache`. Never `TEMP` tables.
- The catalog `Mutex` is never held while DuckDB executes SQL.
- Every identifier in generated SQL goes through `quote_ident`, every path/string through `quote_literal`.
- Supported extensions (case-insensitive): `parquet`, `csv`, `tsv`, `json`, `jsonl`, `ndjson`.
- Statistics keys exactly: `null_values`, `min`, `max`, `mean`, `median`, `percentile_25`, `percentile_75`, `true_count`, `false_count`, `unique_values`.
- Histogram default 20 bins; clipboard TSV limit 200,000 rows.
- Rust tests: `cd src-tauri && cargo test engine::`; frontend: `npm run check`.
- Svelte stores follow the module-level `$state` pattern from `Claude.md`.

## Review Focus

- Saving over the file that is open as a source (Save As onto itself) must not corrupt it: export writes a temp file and renames. Test in Task 6.
- Column names with spaces, double quotes, reserved words (`select`) must work in sort, stats and histogram. Tests in Tasks 3 and 4.
- A source file deleted while its tab is open: `fetch_rows` returns an `EngineError`, never panics. Test in Task 1.
- Float columns containing NaN/±inf: stats serialize (NaN becomes JSON `null`), histogram ignores non-finite values. Test in Task 4.
- Closing a tab while its query runs: `cancel_query` then `close_relation` both succeed; cancelling an unknown or finished run is a no-op. Test in Task 5.

---

### Task 1: Engine core, catalog, file relations

**Files:**
- Create: `src-tauri/src/engine/error.rs`, `src-tauri/src/engine/catalog.rs`, `src-tauri/src/engine/test_support.rs`
- Modify: `src-tauri/src/engine/mod.rs` (replace the phase-0 comment), `src-tauri/src/engine/duckdb_engine.rs` (keep `duckdb_version`, its tests and `open_in_memory`)
- Modify: `src-tauri/Cargo.toml` (add `[dev-dependencies] tempfile = "3"`)

**Interfaces:**
- Produces (`error.rs`):
  - `#[derive(Debug, Clone, Serialize)] pub struct EngineError { pub kind: ErrorKind, pub message: String }`
  - `#[derive(Debug, Clone, Copy, PartialEq, Serialize)] #[serde(rename_all = "snake_case")] pub enum ErrorKind { Sql, Io, Unsupported, NotFound, Cancelled }`
  - `EngineError::new(kind, impl Into<String>)`; `From<duckdb::Error>` (message containing `Interrupted` → `Cancelled`, else `Sql`); `From<std::io::Error>` → `Io`; `pub type EngineResult<T> = Result<T, EngineError>`
- Produces (`catalog.rs`):
  - `pub fn quote_ident(s: &str) -> String` (`"` + doubled `"` + `"`), `pub fn quote_literal(s: &str) -> String` (`'` + doubled `'` + `'`)
  - `pub fn sanitize_name(raw: &str) -> String` — same rules as `table_name_from_path` in today's `lib.rs` (non-ASCII-alphanumeric → `_`, leading digit gets `_` prefix, empty → `table`), applied to the given string (not a path)
  - `pub fn unique_name(base: &str, taken: &[String]) -> String` — `base`, then `base_2`, `base_3`…; comparison is case-insensitive
  - `#[derive(Clone, Copy, PartialEq, Serialize)] #[serde(rename_all = "snake_case")] pub enum RelationKind { File, Query }`
  - `#[derive(Clone)] pub struct Relation { pub id: String, pub name: String, pub kind: RelationKind, pub path: Option<String>, pub sort_cache: Option<(Vec<SortKey>, String)> }` with `pub fn qualified(&self) -> String` (`main."name"` for files, `results."name"` for queries)
  - `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] pub struct SortKey { pub column: String, pub ascending: bool }`
  - `#[derive(Default)] pub struct Catalog` with `relations: HashMap<String, Relation>`, `next_file: u32`, `next_query: u32`; methods `alloc_id(kind) -> String` (`f1`, `f2`…, `q1`…), `names(&self) -> Vec<String>`, `get/insert/remove`, `find_by_path(&str) -> Option<&Relation>`
- Produces (`mod.rs`):
  - `pub struct Engine { base: Mutex<Connection>, catalog: Mutex<Catalog>, running: Mutex<HashMap<String, Arc<duckdb::InterruptHandle>>> }`
  - `pub fn Engine::new(temp_dir: Option<&Path>) -> EngineResult<Engine>`
  - `fn conn(&self) -> EngineResult<Connection>` (locks `base` only for `try_clone`), `fn relation(&self, id: &str) -> EngineResult<Relation>` (`NotFound` if missing)
  - `#[derive(Clone, Serialize)] pub struct ColumnInfo { pub name: String, pub dtype: String, pub kind: ColumnKind }`
  - `#[derive(Clone, Copy, PartialEq, Debug, Serialize)] #[serde(rename_all = "snake_case")] pub enum ColumnKind { Integer, Float, Decimal, String, Boolean, Temporal, Binary, Nested, Other }`; `pub fn column_kind(duckdb_type: &str) -> ColumnKind`
  - `#[derive(Clone, Serialize)] pub struct RelationInfo { pub id: String, pub name: String, pub kind: RelationKind, pub columns: Vec<ColumnInfo>, pub row_count: u64, pub null_count: Option<u64>, pub file_meta: Option<FileMeta> }` (`FileMeta` defined in Task 2; in this task `file_meta` and `null_count` are always `None` — declare `pub struct FileMeta {}` placeholder in `metadata.rs` so the field type exists)
  - `pub fn is_supported_path(path: &str) -> bool`
  - `pub fn Engine::open_file(&self, path: &str) -> EngineResult<RelationInfo>`
  - `pub fn Engine::describe_relation(&self, id: &str) -> EngineResult<RelationInfo>`
  - `pub fn Engine::rename_relation(&self, id: &str, name: &str) -> EngineResult<RelationInfo>`
  - `pub fn Engine::close_relation(&self, id: &str) -> EngineResult<()>`
- Produces (`test_support.rs`, `#[cfg(test)]`): `pub fn write_fixture(dir: &Path, file_name: &str, select_sql: &str) -> PathBuf` — writes `COPY (<select_sql>) TO '<dir/file_name>'` with format from the extension (parquet / csv with header / json array for `.json` / newline-delimited for `.jsonl`).

- [ ] **Step 1: Write failing tests** in `catalog.rs` and `mod.rs` test modules:
  - `sanitize_name("2024 sales-Q1")` → `"_2024_sales_Q1"`; `sanitize_name("")` → `"table"`; `unique_name("Sales", &["sales".into(), "sales_2".into()])` → `"Sales_3"`; `quote_ident("a\"b")` → `"\"a\"\"b\""`; `quote_literal("it's")` → `"'it''s'"`.
  - `column_kind`: `BIGINT`→Integer, `UHUGEINT`→Integer, `DOUBLE`→Float, `DECIMAL(18,2)`→Decimal, `VARCHAR`→String, `UUID`→String, `ENUM('a', 'b')`→String, `BOOLEAN`→Boolean, `DATE`/`TIMESTAMP WITH TIME ZONE`/`INTERVAL`→Temporal, `BLOB`→Binary, `VARCHAR[]`/`INTEGER[3]`/`STRUCT(a INTEGER)`/`MAP(VARCHAR, INTEGER)`→Nested (nested check runs before scalar checks), `GEOMETRY`→Other.
  - `opens_parquet_csv_json`: fixtures `t.parquet`, `t.csv`, `t.json`, `t.jsonl` from `SELECT range AS i, 'x' || range AS s FROM range(10)`; each `open_file` gives `kind == File`, `row_count == 10`, columns `i` (`kind` Integer) and `s` (String), name `t`, `t_2`, `t_3`, `t_4`, ids `f1`…`f4`.
  - `rejects_unsupported_extension`: `open_file("x.xlsx")` → `ErrorKind::Unsupported`; missing `.parquet` path → `ErrorKind::Io`.
  - `reopening_same_path_returns_existing`: second `open_file` of the same path returns the same `id`.
  - `rename_and_close`: rename `f1` to `"my table"` → name `my_table`, and `SELECT count(*) FROM my_table` on `engine.conn()` works; `close_relation` → later `describe_relation` gives `NotFound` and the view is gone.
  - `deleted_file_errors`: open a parquet fixture, delete the file, `describe_relation` returns `Err` (no panic).

- [ ] **Step 2: Run** `cd src-tauri && cargo test engine::` — expected: compile errors / failures for the new items.

- [ ] **Step 3: Implement.** `Engine::new` runs `SET autoinstall_known_extensions=false; SET autoload_known_extensions=false; CREATE SCHEMA IF NOT EXISTS results; CREATE SCHEMA IF NOT EXISTS cache;` and, when given, `SET temp_directory=<literal>` (create the dir first). Reader per extension: `read_parquet(p)`, `read_csv_auto(p)`, `read_csv_auto(p, delim='\t')`, `read_json_auto(p)`, `read_json_auto(p, format='newline_delimited')`. `open_file` checks support and existence first, allocates id and `unique_name(sanitize_name(file_stem))` under the catalog lock, releases it, then `CREATE VIEW main.<name> AS SELECT * FROM <reader>`, then inserts. `describe_relation`: `DESCRIBE SELECT * FROM <qualified>` (`column_name`, `column_type`) plus `SELECT count(*)`. Rename: `ALTER VIEW … RENAME TO …` for files (query relations are handled in Task 5). Close: `DROP VIEW/TABLE IF EXISTS` for the relation and its sort cache table.

- [ ] **Step 4: Run** `cd src-tauri && cargo test engine::` — expected: all pass, including the existing `duckdb_engine` tests.

- [ ] **Step 5: Commit** — `git add src-tauri && git commit -m "Add DuckDB engine core with file relations"`.

---

### Task 2: File metadata and null count

**Files:**
- Create: `src-tauri/src/engine/metadata.rs` (replace the Task 1 placeholder)
- Modify: `src-tauri/src/engine/mod.rs` (`describe_relation` fills `file_meta` and `null_count`)

**Interfaces:**
- Consumes: `Engine`, `Relation`, `quote_literal`, `quote_ident` from Task 1.
- Produces:
  - `#[derive(Clone, Serialize)] pub struct FileMeta { pub path: String, pub file_name: String, pub size: u64, pub created: Option<String>, pub modified: Option<String>, pub row_groups: Option<u64>, pub compression: Option<String> }` — dates formatted `%Y-%m-%d %H:%M:%S` in local time (as today's `extract_metadata`).
  - `pub fn file_meta(conn: &Connection, path: &str) -> EngineResult<FileMeta>`
  - `pub fn null_count(conn: &Connection, rel: &Relation, columns: &[ColumnInfo]) -> EngineResult<u64>`

- [ ] **Step 1: Write failing tests** in `metadata.rs`:
  - `parquet_meta`: fixture written with `(FORMAT parquet, COMPRESSION zstd, ROW_GROUP_SIZE 100)` over `range(250)` → `row_groups == Some(3)`, `compression == Some("ZSTD")`, `size > 0`, `file_name == "t.parquet"`, `modified.is_some()`.
  - `csv_meta`: CSV fixture → `row_groups == None`, `compression == None`.
  - `null_count_matches_sql`: parquet with `SELECT CASE WHEN range % 3 = 0 THEN NULL ELSE range END AS a, CASE WHEN range % 5 = 0 THEN NULL ELSE 'x' END AS b FROM range(30)` → `describe_relation(..).null_count == Some(16)`; same data as CSV → `Some(16)`.

- [ ] **Step 2: Run** `cd src-tauri && cargo test engine::metadata` — expected: FAIL.

- [ ] **Step 3: Implement.** Parquet `row_groups`: `SELECT count(DISTINCT row_group_id) FROM parquet_metadata(p)`; `compression`: value for `row_group_id = 0 AND column_id = 0`. `null_count` for a Parquet file relation: `SELECT sum(stats_null_count), count(*) - count(stats_null_count) FROM parquet_metadata(p)` — use the sum only when the second value is 0 and the file has no `Nested` columns; otherwise one SQL pass: `SELECT <sum of (count(*) - count(col))> FROM <qualified>` (zero columns → 0).

- [ ] **Step 4: Run** `cd src-tauri && cargo test engine::` — expected: PASS.

- [ ] **Step 5: Commit** — `"Add file metadata and null counts to relation info"`.

---

### Task 3: Paging, sort cache, path invalidation

**Files:**
- Create: `src-tauri/src/engine/fetch.rs`

**Interfaces:**
- Consumes: Task 1 items.
- Produces:
  - `pub fn Engine::fetch_rows(&self, id: &str, offset: u64, limit: u64, sort: &[SortKey]) -> EngineResult<Vec<Vec<Option<String>>>>`
  - `pub(crate) fn Engine::sorted_source(&self, rel: &Relation, sort: &[SortKey]) -> EngineResult<String>` — qualified name to read from: the relation itself when `sort` is empty, else the sort cache table (creating it if needed)
  - `pub(crate) fn select_list(columns: &[ColumnInfo]) -> String` — `CAST(<col> AS VARCHAR) AS <col>` per column, `'0x' || lower(hex(<col>)) AS <col>` for `Binary`
  - `pub fn Engine::invalidate_path(&self, path: &str) -> Vec<String>` — drops sort caches of file relations with that path, returns their ids

- [ ] **Step 1: Write failing tests** in `fetch.rs`:
  - `pages_without_sort`: parquet `range(250)` → `fetch_rows(id, 200, 100, &[])` has 50 rows, first `Some("200")`.
  - `sorted_pages_use_cache`: sort `[{column:"i", ascending:false}]` → first row `"249"`; second page `offset 100` starts with `"149"`; `catalog.get(id).sort_cache` is `Some`; a different sort replaces it and the previous cache table no longer exists in `duckdb_tables()`.
  - `multi_column_sort_and_weird_names`: fixture `SELECT range % 2 AS "select", range AS "my ""col"" x" FROM range(6)`; sort `[select asc, my "col" x desc]` → first row `["0", "4"]`.
  - `formats_values`: fixture with `NULL::INTEGER AS n`, `[1, 2]::INTEGER[] AS l`, `{'a': 1} AS st`, `'\xAA\x01'::BLOB AS b`, `DATE '2024-01-02' AS d`, `true AS bo` (Parquet fixture) → `[None, Some("[1, 2]"), Some("{'a': 1}"), Some("0xaa01"), Some("2024-01-02"), Some("true")]`.
  - `invalidate_path_drops_cache`: after a sorted fetch, `invalidate_path(path)` returns `vec![id]` and `sort_cache` is `None`.
  - `unknown_id_not_found`: `fetch_rows("f99", ..)` → `NotFound`.

- [ ] **Step 2: Run** `cd src-tauri && cargo test engine::fetch` — expected: FAIL.

- [ ] **Step 3: Implement.** Without sort: `SELECT <select_list> FROM <qualified> LIMIT ? OFFSET ?`. With sort: if `rel.sort_cache` matches, read its table; else create `cache.<quote_ident(format!("{id}_s{n}"))>` (`n` increments per relation) with `CREATE TABLE … AS SELECT * FROM <qualified> ORDER BY <col> ASC|DESC, …`, store it in the catalog, then drop the previous cache table. Columns come from `describe_relation`.

- [ ] **Step 4: Run** `cd src-tauri && cargo test engine::` — expected: PASS.

- [ ] **Step 5: Commit** — `"Add row paging with sort cache"`.

---

### Task 4: Statistics and histogram

**Files:**
- Create: `src-tauri/src/engine/stats.rs`

**Interfaces:**
- Consumes: `Engine::relation`, `describe_relation`, `ColumnKind`, `quote_ident`.
- Produces:
  - `pub fn Engine::relation_stats(&self, id: &str) -> EngineResult<HashMap<String, HashMap<String, serde_json::Value>>>`
  - `#[derive(Serialize)] pub struct HistogramData { pub bins: Vec<f64>, pub counts: Vec<u64>, pub min: f64, pub max: f64 }`
  - `pub fn Engine::column_histogram(&self, id: &str, column: &str, bins: Option<u32>) -> EngineResult<HistogramData>`

- [ ] **Step 1: Write failing tests** in `stats.rs`, fixture `SELECT range AS i, range * 0.5 AS f, range % 2 = 0 AS b, 'v' || (range % 3) AS s, DATE '2024-01-01' + range::INTEGER AS d, CASE WHEN range < 2 THEN NULL ELSE range END AS n, {'k': range} AS st, MAP {'k': range} AS m FROM range(10)`:
  - `i`: `null_values 0, min 0.0, max 9.0, mean 4.5, median 4.5, percentile_25 2.25, percentile_75 6.75`.
  - `b`: `true_count 5, false_count 5`; `s`: `unique_values 3`; `d`: keys exactly `{"null_values"}`; `n`: `null_values 2`, `min 2.0`.
  - `m` (MAP): call succeeds and `m` has at least `null_values`.
  - `float_special_values`: column `[1.0, 'nan'::DOUBLE, 'inf'::DOUBLE, 3.0]` → `relation_stats` succeeds and serializes with `serde_json::to_string`; `column_histogram` gives `min 1.0, max 3.0`, counts summing to 2.
  - `histogram_basic`: `column_histogram(id, "i", Some(3))` → `bins [0.0, 3.0, 6.0, 9.0]`, `counts [3, 3, 4]`.
  - `histogram_constant`: all-5 column → `bins [5.0, 5.0]`, `counts [n]`.
  - `histogram_all_null` → `ErrorKind::Unsupported`; `histogram_string_column` → `ErrorKind::Unsupported`; column named `"select"` works.

- [ ] **Step 2: Run** `cd src-tauri && cargo test engine::stats` — expected: FAIL.

- [ ] **Step 3: Implement.** One aggregate query for all columns per kind (Integer/Float: `min/max/avg/quantile_cont(c, 0.5|0.25|0.75)` cast to DOUBLE; Boolean: `count_if(c)`, `count_if(NOT c)`; Temporal: nothing; others: `count(DISTINCT c)`; all: `count(*) - count(c)`). If that query fails, retry column by column and, for a column whose query fails, keep only `null_values`. Omit keys whose value is NULL. Histogram: numeric kinds only (Integer/Float/Decimal); values `c::DOUBLE` filtered by `isfinite`; bucket `least(floor((v - min) / width)::BIGINT, bins - 1)` with `GROUP BY`.

- [ ] **Step 4: Run** `cd src-tauri && cargo test engine::` — expected: PASS.

- [ ] **Step 5: Commit** — `"Add SQL-based column statistics and histogram"`.

---

### Task 5: Query relations and cancellation

**Files:**
- Create: `src-tauri/src/engine/query.rs`
- Modify: `src-tauri/src/engine/mod.rs` (`rename_relation`, `close_relation` handle `Query`)

**Interfaces:**
- Consumes: Task 1 and Task 3 items.
- Produces:
  - `#[derive(Debug, Clone, Default, Deserialize)] pub struct QueryTarget { pub id: Option<String>, pub name: Option<String> }`
  - `pub fn Engine::run_query(&self, sql: &str, run_id: &str, target: Option<QueryTarget>) -> EngineResult<RelationInfo>`
  - `pub fn Engine::cancel_query(&self, run_id: &str) -> EngineResult<()>`

- [ ] **Step 1: Write failing tests** in `query.rs`:
  - `materializes_and_chains`: open fixture `sales` (`range(10)`), `run_query("SELECT i * 2 AS x FROM sales;", "r1", Some(name "query1"))` → `kind Query`, `id "q1"`, `name "query1"`, `row_count 10`; `run_query("SELECT sum(x) AS s FROM query1", "r2", None)` → name `query`, `fetch_rows` gives `[["90"]]`.
  - `rerun_keeps_id`: re-run `q1` with `target id "q1"` and `SELECT 1 AS y` → same id and name, columns `[y]`, sort cache cleared.
  - `failed_rerun_keeps_old_result`: re-run `q1` with invalid SQL → `ErrorKind::Sql` and `q1` still has 10 rows.
  - `error_positions_refer_to_user_sql`: `SELEC 1` → `Sql` error whose message does not contain `CREATE`.
  - `unsupported_statements`: `CREATE TABLE z AS SELECT 1` and `SELECT 1; SELECT 2` → `ErrorKind::Unsupported`; table `z` does not exist afterwards.
  - `rename_and_close_query`: rename `q1` to `"top rows"` → `SELECT * FROM top_rows` works and `results.top_rows` exists; `close_relation("q1")` drops both table and view.
  - `cancel_running_query`: on a thread run `SELECT count(*) FROM range(10000000000) a, range(10) b` with `run_id "slow"`; poll until `running` contains `"slow"`, call `cancel_query("slow")`; the thread's result is `ErrorKind::Cancelled`; then `close_relation` on any created relation succeeds.
  - `cancel_unknown_is_noop`: `cancel_query("nope")` → `Ok(())`.
  - `formats_interval`: `run_query("SELECT INTERVAL 1 DAY AS iv", …)` then `fetch_rows` → `[[Some("1 day")]]`.

- [ ] **Step 2: Run** `cd src-tauri && cargo test engine::query` — expected: FAIL.

- [ ] **Step 3: Implement.** Trim whitespace and trailing `;`. `conn.prepare(sql)` on the user SQL first: an error mentioning multiple statements → `Unsupported`, any other error → that error (so positions match the user's text). Then insert the connection's `interrupt_handle()` into `running[run_id]`, execute `CREATE OR REPLACE TABLE results.<name> AS <sql>` and `CREATE OR REPLACE VIEW main.<name> AS SELECT * FROM results.<name>`, and remove `run_id` from `running` on every exit path. A parser error from the wrapped statement → `Unsupported` with message `Only queries that return rows can be run here`. New relations: id from `alloc_id(Query)`, name `unique_name(sanitize_name(target.name or "query"))`. Rename for queries: `ALTER TABLE results.<old> RENAME TO <new>`, drop old view, create new view.

- [ ] **Step 4: Run** `cd src-tauri && cargo test engine::` — expected: PASS.

- [ ] **Step 5: Commit** — `"Add materialized query relations with cancellation"`.

---

### Task 6: Export and clipboard

**Files:**
- Create: `src-tauri/src/engine/export.rs`

**Interfaces:**
- Consumes: `sorted_source`, `select_list`, `describe_relation`.
- Produces:
  - `#[derive(Clone, Copy, Deserialize)] #[serde(rename_all = "snake_case")] pub enum ExportFormat { Parquet, Csv }`
  - `pub fn Engine::export_relation(&self, id: &str, path: &str, format: ExportFormat, sort: &[SortKey]) -> EngineResult<()>`
  - `pub fn Engine::copy_relation_tsv(&self, id: &str, sort: &[SortKey]) -> EngineResult<String>`
  - `pub const TSV_ROW_LIMIT: u64 = 200_000;`

- [ ] **Step 1: Write failing tests** in `export.rs`:
  - `export_roundtrip`: export a query relation sorted `i desc` to `out.parquet` and `out.csv` in a new subdirectory; opening each gives 10 rows and first row `"9"`.
  - `export_over_open_source`: open `t.parquet`, export it sorted desc to the same path → succeeds, `describe_relation` still shows 10 rows, first fetched row `"9"`, and no `*.tmp*` file is left in the directory.
  - `tsv_copy`: `range(3)` with a NULL in row 1 → `"i\ts\n0\tx0\n\tx1\n2\tx2"` (NULL becomes empty; header first).
  - `tsv_limit`: `range(200001)` → `ErrorKind::Unsupported` with message containing `200,000`.

- [ ] **Step 2: Run** `cd src-tauri && cargo test engine::export` — expected: FAIL.

- [ ] **Step 3: Implement.** `create_dir_all(parent)`; `COPY (SELECT * FROM <sorted_source>) TO '<path>.tmp-<run>' (FORMAT parquet | FORMAT csv, HEADER true)`, then `std::fs::rename` onto `path`, then `invalidate_path(path)`. TSV message: `Table has {n} rows; copying is limited to 200,000 rows. Use Save instead.`

- [ ] **Step 4: Run** `cd src-tauri && cargo test engine::` — expected: PASS.

- [ ] **Step 5: Commit** — `"Add relation export and TSV copy"`.

---

### Task 7: Tauri commands, watcher, Polars removal

**Files:**
- Create: `src-tauri/src/commands/mod.rs`, `src-tauri/src/commands/data.rs`
- Modify: `src-tauri/src/lib.rs` (remove `AppState.cache`, `CacheEntry`, all Polars code and old data commands; keep settings, window, watcher, `engine_version`, `read_text_file`)
- Modify: `src-tauri/Cargo.toml` (remove `polars`, `parquet`, `hex`)
- Delete: `src-tauri/src/data_loader/`

**Interfaces:**
- Consumes: every `Engine` method above, `is_supported_path`.
- Produces (Tauri command names and JS argument names, used by Task 8):
  - `open_file { path }`, `run_query { sql, runId, target? }`, `cancel_query { runId }`, `describe_relation { id }`, `rename_relation { id, name }`, `close_relation { id }`, `fetch_rows { id, offset, limit, sort }`, `relation_stats { id }`, `column_histogram { id, column, bins? }`, `export_relation { id, path, format, sort }`, `copy_relation_tsv { id, sort }`. Errors serialize as `{ kind, message }`.
  - Event `file-changed` with payload `{ path: string, relation_ids: string[] }`.

- [ ] **Step 1: Implement `commands/data.rs`.** Each command is `#[tauri::command] async fn name(engine: State<'_, Arc<Engine>>, …) -> Result<T, EngineError>` that clones the `Arc` and runs the engine call in `tauri::async_runtime::spawn_blocking`; a join error becomes `EngineError::new(ErrorKind::Io, …)`. In `setup`, build `Engine::new(Some(&app.path().app_cache_dir()?.join("duckdb_tmp")))` and `app.manage(Arc::new(engine))`; an init failure aborts startup with the error message.

- [ ] **Step 2: Rework the watcher and file association.** `start_watching` drops the `.parquet`-only restriction; on modify/create it calls `engine.invalidate_path(&path)` and emits `file-changed` with `{ path, relation_ids }`. Replace the `.parquet`/`.csv` checks in `run` (single instance, Windows args, macOS `Opened`) with `engine::is_supported_path`.

- [ ] **Step 3: Remove Polars.** Delete `data_loader/`, the old commands from `generate_handler!`, and the three crates; register the new commands.

- [ ] **Step 4: Verify** `cd src-tauri && cargo build && cargo test && cargo clippy --all-targets` — expected: build and tests pass, no clippy warnings in `src/engine/` or `src/commands/`; `grep -rn "polars\|data_loader" src-tauri/src src-tauri/Cargo.toml` prints nothing.

- [ ] **Step 5: Commit** — `"Expose engine via Tauri commands and remove Polars"`.

---

### Task 8: Frontend on the relation API

**Files:**
- Create: `src/lib/engine.ts`
- Modify: `src/lib/stores/dataStore.svelte.ts`, `src/lib/fileActions.ts`, `src/routes/+layout.svelte`, `src/lib/components/DataTable.svelte`, `src/lib/components/query/QueryView.svelte`, `src/lib/components/StatusBar.svelte`, `src/lib/components/DataView.svelte`, `src/lib/components/Tab.svelte`, `src/lib/components/Tabs.svelte`

**Interfaces:**
- Consumes: Task 7 commands and event.
- Produces (`engine.ts`):
  - Types `ColumnKind`, `ColumnInfo { name; dtype; kind }`, `FileMeta`, `RelationInfo { id; name; kind: 'file' | 'query'; columns; row_count; null_count: number | null; file_meta: FileMeta | null }`, `Row = (string | null)[]`, `SortKey { column; ascending }`, `EngineError { kind: 'sql' | 'io' | 'unsupported' | 'not_found' | 'cancelled'; message }`, `QueryTarget { id?: string; name?: string }`, `HistogramData`, `FileChangedPayload { path; relation_ids }`.
  - `SUPPORTED_EXTENSIONS = ['parquet', 'csv', 'tsv', 'json', 'jsonl', 'ndjson']`, `isSupportedDataFile(path): boolean`, `isEngineError(e): e is EngineError`, `errorMessage(e: unknown): string`.
  - One async wrapper per command: `openFile`, `runQuery(sql, runId, target?)`, `cancelQuery`, `describeRelation`, `renameRelation`, `closeRelation`, `fetchRows(id, offset, limit, sort)`, `relationStats`, `columnHistogram(id, column, bins?)`, `exportRelation(id, path, format: 'parquet' | 'csv', sort)`, `copyRelationTsv(id, sort)`.
- Produces (`dataStore`):
  - `ParquetData` and `MetadataInfo` replaced by `TableData { info: RelationInfo; rows: Row[] }`; `FileSession` gains `fileRelationId: string | null`, `queryRelationId: string | null`, `runId: string | null`.
  - `displayRelationId(session): string | null` = `session.isQueryResult || usesSqlStorage(session) ? session.queryRelationId : session.fileRelationId`.
  - `nextQueryResultsName(): string` (the `query{n} results` loop extracted from `addQuerySession`); `addQuerySession(query, data, sessionId?, name?)`.
  - `totalRows` from `info.row_count`; `metadata` getter replaced by `fileMeta` (`data?.info.file_meta`) and `nullCount` (`data?.info.null_count`).
  - Removed: `getTableNames`, `getQueryResults`.

- [ ] **Step 1: Write `engine.ts`** with the types and wrappers above (camelCase `invoke` args per Task 7).

- [ ] **Step 2: Rework `dataStore`.** `loadParquetFile(path, forceReload)`: existing session without `forceReload` → activate; with `forceReload` and a `fileRelationId` → `describeRelation`; otherwise `openFile`. Then `fetchRows(id, 0, 100, session.sortStates)`, `setData({ info, rows })`, `start_watching` for every supported file. `removeSession`: `cancelQuery(runId)` if set, then `closeRelation` for both relation ids (errors logged, not thrown), `stop_watching` when no other session uses the path. `renameSession` becomes async: after setting the label it calls `renameRelation` on `isQueryResult || isQueryEditor ? queryRelationId : fileRelationId` when non-null and stores the returned info.

- [ ] **Step 3: Rework callers.**
  - `QueryView.runSql`: `label = session.isQueryEditor || session.isQueryResult ? session.name : dataStore.nextQueryResultsName()`; `target = session.queryRelationId ? { id } : { name: label }`; `runId = crypto.randomUUID()` stored on the session; then `runQuery` → `fetchRows(info.id, 0, 100, [])` → `addQuerySession(q, data, session.id, label)` and set `queryRelationId`. While `runId` is set, the Run button shows Stop and calls `cancelQuery`. A `cancelled` error clears loading without `setError`. Completions use each session's relation `info.name` and `info.columns`.
  - `DataTable`: `reloadData`/`loadMoreRows` use `fetchRows(displayRelationId, offset, BATCH_SIZE, sortStates)` for both files and queries (sorting enabled for query results); the `execute_sql` branches go away. Stats use `relationStats` / `columnHistogram(id, name, 20)` on `displayRelationId` (drop the `activeSession.path` guard). `dtypeIcon`, `isNumericColumn` and the integer check at the old line 1062 use `column.kind`. A `null` cell renders `<span class="null-cell">NULL</span>` styled with `color: var(--text-dim); font-style: italic`. Copy uses `copyRelationTsv`.
  - `StatusBar` uses `fileMeta` / `nullCount` / `totalRows`; `DataView` uses `info.row_count` and `info.columns.length`.
  - `fileActions.saveActiveAs`: `exportRelation(displayRelationId, path, csv ? 'csv' : 'parquet', sortStates)`; open dialog filter uses `SUPPORTED_EXTENSIONS`.
  - `+layout.svelte`: `isDataFile` uses `isSupportedDataFile`, `isValidFileType` also accepts `.sql`; the `file-changed` listener reloads sessions whose `fileRelationId` is in `relation_ids`.
  - Every `catch` that shows an error uses `errorMessage(e)`.

- [ ] **Step 4: Verify** `npm run check` — expected: 0 errors; `grep -rn "execute_sql\|get_data\|get_more\|get_statistics\|save_parquet\|copy_full_table" src` prints nothing.

- [ ] **Step 5: Commit** — `"Move frontend to the relation-based engine API"`.

---

### Task 9: End-to-end verification and docs

**Files:**
- Modify: `Claude.md` (tech stack and SQL notes: DuckDB instead of Polars)

- [ ] **Step 1: Prepare sample data** with an ignored test `make_sample_data` in `engine/test_support.rs` that writes into the directory named by env var `PP_SAMPLE_DIR` (`PP_SAMPLE_DIR=<scratchpad> cargo test make_sample_data -- --ignored`): a Parquet file of ≥1,000,000 rows with int, float (with NaN), string, date, list, struct and blob columns; the same data as CSV; a small JSON file.

- [ ] **Step 2: Manual pass** with `npm run tauri dev` (use the `run` skill): open all three files; scroll to the end of the large file; sort by two columns and scroll; run SQL joining two files, then a query over that result tab by name; run `SELECT count(*) FROM range(10000000000) a, range(10) b` and press Stop; open stats and histogram on a file tab and on a result tab; Save As Parquet over the open source file; copy a small table; modify a watched file on disk and see the tab refresh. Record anything that fails and fix it before continuing.

- [ ] **Step 3: Update `Claude.md`** and commit — `"Update docs for the DuckDB engine"`.

- [ ] **Step 4: Push** `git push` and confirm the Build check workflow passes on all targets with `gh run watch`.
