# DuckDB engine: replace Polars behind a relation-based API

Date: 2026-10-28
Branch: `v3`
Status: approved design, pending implementation plan

## Goal

Make DuckDB the only query engine in Pink Parquet and replace the current
file-path based command API with a relation-based one. This is the foundation
for the later v3 steps: more data sources (Delta, Postgres via DuckDB
extensions), a dialect-aware SQL editor and charts.

### Success criteria

- Feature parity with today: browse Parquet/CSV (plus JSON), sort, infinite
  scroll, SQL across open files and over earlier query results, column
  statistics, histogram, save as Parquet/CSV, copy table to clipboard, reload
  on file change.
- Files are no longer loaded into memory as a whole; pages are read from DuckDB
  on demand.
- Long queries do not block the UI or paging in other tabs, and can be
  cancelled.
- `polars`, the `parquet` crate and `src-tauri/src/data_loader/` are removed.
- The SQL dialect changes from Polars SQL to DuckDB SQL. This is accepted.

### Out of scope

- Marking query results stale when a source file changes (needs dependency
  tracking).
- Delta, Postgres and other non-file sources.
- Statements that do not return rows (`COPY`, `CREATE`, `INSERT`, ...) in
  `run_query`; they return an `unsupported` error.
- Cancelling anything other than `run_query` (e.g. building a sort cache).
- Redesigning the frontend session model; only its data plumbing changes.

## Decisions

| Topic | Decision |
|---|---|
| API | Replace the 11 data commands with a relation-based API. |
| Query results | Materialized as tables when the query runs. |
| File sources | Parquet: a view over `read_parquet`. CSV/TSV/JSON: loaded into a table on open (paging a view would re-parse the text file for every page); reloaded on the next read after the file changes. |
| Polars | Removed entirely in this step, no fallback. |
| Concurrency | One shared in-memory database; each command uses its own `try_clone()` connection inside `spawn_blocking`; `async` Tauri commands. |

## Architecture

### Backend modules (`src-tauri/src/engine/`)

| File | Responsibility |
|---|---|
| `mod.rs` | `Engine`: base connection, relation catalog, registry of running queries (`runId -> Arc<InterruptHandle>`). Initialization: disable extension autoinstall/autoload, set `temp_directory` to the app cache dir, keep DuckDB's default `memory_limit` (80% of RAM), create schemas `results` and `cache`. |
| `catalog.rs` | Register/remove relations, allocate ids (`f1`, `q3`), derive unique safe SQL names (logic of today's `table_name_from_path`, `_2` suffix on collision), quote identifiers and string literals. |
| `fetch.rs` | Read a page of rows with optional sort; values are rendered as text by DuckDB itself (`CAST(col AS VARCHAR)`), except binary which becomes lowercase `0x…` hex; NULL stays `None`. |
| `stats.rs` | Column statistics and histogram computed in SQL. |
| `metadata.rs` | File metadata: size and dates from `fs`; row groups and compression from DuckDB `parquet_metadata()`. |
| `export.rs` | `COPY … TO` Parquet/CSV; TSV text for the clipboard. |

Tauri commands move to `src-tauri/src/commands/data.rs`: a thin layer that
calls `Engine` inside `tauri::async_runtime::spawn_blocking`. `lib.rs` keeps
window controls, settings and the file watcher; the Polars cache and data logic
are removed from it. `Engine` is stored in Tauri managed state.

`Engine` has no Tauri dependency so it can be unit-tested directly.

### Relation model

Every open file and every query result is a relation:

```
RelationInfo {
  id: string,              // "f1", "q3"; stable for the life of the relation
  name: string,            // SQL name, unique, usable unquoted when possible
  kind: "file" | "query",
  columns: ColumnInfo[],
  row_count: number,
  null_count: number | null, // total NULL cells; status bar
  file_meta?: FileMeta     // files only
}

ColumnInfo {
  name: string,
  dtype: string,           // DuckDB type name for display, e.g. DECIMAL(18,2)
  kind: "integer" | "float" | "decimal" | "string" | "boolean"
      | "temporal" | "binary" | "nested" | "other"
}

FileMeta {
  path, file_name, size, created?, modified?,
  row_groups?, compression?   // Parquet only
}
```

- A Parquet file is a view `main."<name>"` over `read_parquet`; a CSV/TSV/
  JSON/NDJSON file is a table `main."<name>"` loaded from its reader. Other
  extensions return `unsupported`. Names that are reserved DuckDB keywords get
  a trailing `_`.
- A query result is a table `results."<name>"` created with
  `CREATE OR REPLACE TABLE results."<name>" AS <sql>`, plus a view
  `main."<name>"` over it so SQL can use `FROM <name>` without a schema prefix.
- Re-running a query editor tab replaces its table and keeps its id.
- The trailing semicolon of user SQL is stripped before wrapping. More than one
  statement, or a statement that cannot be wrapped in `CREATE TABLE AS`, returns
  `unsupported`.
- `row_count` for files is `count(*)` over the view (cheap for Parquet; a full
  scan for CSV/JSON).
- `null_count` for Parquet comes from `parquet_metadata()` null statistics when
  every column chunk has them; otherwise it is computed with SQL.

### Commands

| Command | Behaviour |
|---|---|
| `open_file(path) -> RelationInfo` | Register a file relation. |
| `run_query(sql, run_id, target?: {id?, name?}) -> RelationInfo` | Create or replace a query result. `target.id` re-runs an existing query relation; `target.name` is the preferred SQL name for a new one. |
| `cancel_query(run_id)` | Interrupt a running `run_query`; no-op if it already finished. |
| `describe_relation(id) -> RelationInfo` | Refresh info, e.g. after a file change. |
| `rename_relation(id, name) -> RelationInfo` | Rename; the returned name is final after sanitizing and de-duplication. |
| `close_relation(id)` | Drop the relation and its sort cache. |
| `fetch_rows(id, offset, limit, sort) -> (string \| null)[][]` | Page of rows. |
| `relation_stats(id) -> Record<column, Record<key, value>>` | Statistics for all columns. |
| `column_histogram(id, column, bins?) -> HistogramData` | Histogram of one numeric column (default 20 bins). |
| `export_relation(id, path, format?, sort)` | Write `parquet`, `csv`, `tsv` or `json` (format from the extension when omitted), respecting the current sort. Writes to a temporary file next to `path` and renames it, so saving over an open source file is safe. |
| `copy_relation_tsv(id, sort) -> string` | TSV with header (fields with tabs, line breaks or quotes are quoted); refuses above 200,000 rows with a clear error. |
| `reset_engine()` | Drop every relation; called when the frontend starts. |
| `take_open_files() -> string[]` | Files the OS asked to open before the frontend listened (replaces the delayed `open-file` event at startup). |

`engine_version` stays as is.

Statistics keep today's keys so the stats popover does not change:
`null_values` for every column; `min`, `max`, `mean`, `median`,
`percentile_25`, `percentile_75` (linear interpolation, i.e. `quantile_cont`)
for integer and float columns; `true_count`, `false_count` for booleans;
nothing extra for temporal columns; `unique_values` (distinct non-NULL
values) for every other kind (string, decimal, binary, nested, other). A
column whose aggregate DuckDB cannot compute gets `null_values` only; it never
fails the whole call. `HistogramData` keeps `{ bins, counts, min, max }` with the current
edge cases (a constant column gives one bin; NULLs are skipped).

### Sorting and paging

`ORDER BY … LIMIT/OFFSET` over a large file would sort the whole file for
every page. Instead:

- On the first `fetch_rows` for a relation with a sort that differs from its
  cached one, the engine creates `cache."<id>_sorted"` with
  `CREATE OR REPLACE TABLE … AS SELECT * FROM <relation> ORDER BY …`.
  Each relation has at most one sort cache.
- Later pages with the same sort read from the cache table.
- The cache is dropped when the sort changes, the relation is closed, the query
  is re-run, or the source file changes.
- Without a sort, pages read directly from the relation; insertion order is
  stable with DuckDB's default `preserve_insertion_order`.

### Concurrency and cancellation

- `Engine` holds the base `Connection`; each command takes `try_clone()`
  (cheap, same database) and runs in `spawn_blocking`, so commands run in
  parallel and never block the UI thread.
- Query results and sort caches are regular tables in the `results` and
  `cache` schemas, not `TEMP` tables, because DuckDB temp tables are visible
  only to the connection that created them.
- The catalog (`HashMap<id, Relation>`) sits behind a `Mutex` that is never
  held while DuckDB executes a query.
- `run_query` registers the connection's `InterruptHandle` under `run_id`
  before executing and removes it afterwards. `cancel_query` calls
  `interrupt()` on it; the interrupted query returns `cancelled`.
- Large results spill to `temp_directory` instead of exhausting RAM.

### File watcher

- Watches every supported format, not only `.parquet`.
- On a change the watcher asks `Engine` to drop the sort caches of relations
  with that path, then emits `file-changed` with the affected relation ids.
- The frontend calls `describe_relation` (columns or row count may have
  changed) and reloads the table.

### Errors

Commands return `EngineError { kind, message }` with
`kind` in `sql | io | unsupported | not_found | cancelled`.

- DuckDB error messages (with position information) are passed through as-is.
- `cancelled` is not shown as an error; the tab returns to its previous state.

## Frontend

- New `src/lib/engine.ts`: types (`RelationInfo`, `ColumnInfo`,
  `Row = (string | null)[]`, `EngineError`) and one wrapper per command. All
  data `invoke` calls go through it.
- `dataStore`:
  - `FileSession` gets `fileRelationId` (from `open_file`, for tabs with a
    path) and `queryRelationId` (from `run_query`, for editor and result tabs
    and for a file tab with SQL applied; today's `rawData`/`queryData` split).
  - `ParquetData` becomes `{ info: RelationInfo, rows: Row[] }`.
  - `getTableNames`, `getQueryResults` and passing `allFiles` are removed.
  - The tab label may differ from the SQL name (e.g. "query1 results"); the SQL
    name comes from `info.name`. Renaming a tab calls `rename_relation`.
  - Closing a tab calls `close_relation`, and `cancel_query` first if a query
    is running.
- `DataTable`:
  - `reloadData` and `loadMoreRows` call `fetchRows(relationId, offset,
    BATCH_SIZE, sort)`. Sorting now also works on query results.
  - Statistics and histogram use `relation_stats` / `column_histogram`.
  - Icons and numeric alignment use `ColumnInfo.kind` instead of substring
    matching on `dtype`.
  - NULL renders as a dimmed `NULL`.
- `QueryView`: generates a `run_id`, calls `runQuery`; while it runs, the Run
  button becomes Stop and calls `cancelQuery`.
- `+layout.svelte`: `file-changed` handler works with relation ids.

## Testing

Rust unit tests against `Engine` with fixtures generated in a temp directory:

- open Parquet, CSV and JSON; unsupported extension;
- paging with and without sort; sort cache creation and invalidation;
- query materialization and chaining (`FROM query1`), re-run keeps id;
- rename, close, name collisions and quoting (spaces, quotes, unicode, leading
  digit);
- statistics keys and values per type; histogram including a constant column
  and an all-NULL column;
- value formatting: lists, structs, maps, binary, intervals, dates/timestamps,
  NULL;
- cancellation: long query on another thread, `cancel_query`, expect
  `cancelled`;
- export roundtrip for Parquet and CSV; TSV row limit;
- non-row statements and multiple statements return `unsupported`.

Frontend: there is no test runner, so `npm run check` plus a manual pass in the
running app: open files, sort, scroll, SQL over several files and over a result,
Stop, statistics, histogram, save, copy, modify a file on disk.

CI: the existing build-check workflow confirms the build on all release targets
after Polars is removed.
