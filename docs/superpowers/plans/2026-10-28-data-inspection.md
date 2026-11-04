# Data Inspection Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A right-hand inspector panel (row tree, Parquet schema, row groups) and a Top values section in the column statistics.

**Architecture:** Two new engine commands: `row_detail` reads one row of the current view (display text plus `to_json` for nested columns) through `with_view_source`; `parquet_details` reads DuckDB's Parquet metadata table functions. The frontend turns JSON into a tree with a lossless parser in pure, Vitest-tested modules (`json.ts`, `rowTree.ts`); Svelte components render the panel. Top values reuse `column_values`.

**Tech Stack:** Rust + `duckdb` crate 1.20000, Tauri 2, SvelteKit 2 / Svelte 5 runes, TypeScript, Vitest 5.

**Spec:** `docs/superpowers/specs/2026-10-28-data-inspection-design.md`

## Global Constraints

- Branch `v3`; never merge or push. Commit after every task; messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Identifiers through `quote_ident`, values through `quote_literal`; reads of view data go through `Engine::with_view_source` (never hold a cache table name outside it).
- Parquet leaf paths: `path_in_schema` with `", "` replaced by `"."` (e.g. `info.a`, `tags.list.element`).
- Leaf k of `parquet_metadata.column_id` is the k-th row of `parquet_schema` with `num_children IS NULL`, ordered by `parquet_schema.column_id`.
- Statistics: `coalesce(stats_min_value, stats_min)` and `coalesce(stats_max_value, stats_max)`; missing is `null`, never 0.
- Key-value metadata: `coalesce(try(decode(x)), x::VARCHAR)` for key and value; value cut to 4,096 characters, `length` is the full character length.
- Copy paths follow DuckDB SQL: struct field `st.a`, list element 1-based `l[1]`, top-level MAP key `m['k']`; a name that is not `^[A-Za-z_][A-Za-z0-9_]*$` is double-quoted with `"` doubled.
- Tree summaries (exact): `[1 item]`, `[3 items]`, `{1 field}`, `{2 fields}`; arrays show the first 200 children then a node `… 9,800 more`.
- Panel: default width 380px, min 280px, max 60% of the window; tabs `Row`, `Schema`, `Row groups` (last only for Parquet file data); placeholder `Select a row to inspect it`; header `Row 1,234 of 12,340`.
- Top values: limit 10; `Other: N` when the view has more rows than the listed counts; `All values are unique` when every listed count is 1.
- Rust tests: `cd src-tauri && cargo test --lib` and `cargo clippy --all-targets` (no warnings); frontend: `npm test`, `npm run check` (0 errors, 0 warnings).

## Review Focus

- Selection after a view change, sort change, file reload or query re-run: cleared, panel shows the placeholder, never a different row at the same index. Checked in Task 4 (the store clears it in `setView`, the sort setter, `firstPageForTab`, `setData` and `addQuerySession`) and Task 8 manual pass.
- Huge nested values (a list of 10,000 items): the tree caps children at 200 and renders branches only when expanded. Test in Task 3 (`caps long arrays`).
- Parquet groups with missing statistics (all-NULL column in a group): min/max `null`, shown empty, not `0`. Test in Task 2 (`parquet_details_null_stats`).
- Arrow-down past the loaded rows: the next page loads and the selection lands on the next row, no jump to the top. Task 4 step and Task 8 manual pass.
- Text with newlines, tabs or quotes: shown wrapped and copied exactly. Test in Task 3 (`copy text is exact`).

---

### Task 1: `row_detail` engine command

**Files:**
- Create: `src-tauri/src/engine/inspect.rs`
- Modify: `src-tauri/src/engine/mod.rs` (`pub mod inspect;`), `src-tauri/src/commands/data.rs`, `src-tauri/src/lib.rs` (register), `src/lib/engine.ts`

**Interfaces:**
- Consumes: `Engine::with_view_source`, `view::projection`, `view::display_expr`, `ViewSpec`, `ColumnKind`.
- Produces (Rust): `#[derive(Debug, Serialize, PartialEq)] pub struct FieldDetail { pub name: String, pub dtype: String, pub kind: ColumnKind, pub text: Option<String>, pub json: Option<String>, pub hidden: bool }`, `#[derive(Debug, Serialize)] pub struct RowDetail { pub index: u64, pub fields: Vec<FieldDetail> }`, `pub fn Engine::row_detail(&self, id: &str, view: &ViewSpec, index: u64) -> EngineResult<RowDetail>`. `ColumnKind` gains `PartialEq` if missing.
- Produces (command / TS): `row_detail { id, view, index }`; TS `interface FieldDetail { name; dtype; kind: ColumnKind; text: string | null; json: string | null; hidden: boolean }`, `interface RowDetail { index: number; fields: FieldDetail[] }`, `rowDetail(id, view, index): Promise<RowDetail>`.

- [ ] **Step 1: Write failing tests** in `inspect.rs`, fixture (Parquet): `SELECT range AS i, 'v' || (range % 3) AS s, {'a': range, 'b': [range, NULL]} AS st, [range, range + 1] AS l, MAP {'k': range} AS m, CASE WHEN range % 2 = 0 THEN NULL ELSE {'x': 1} END AS maybe, encode('x') AS bin, 9007199254740993::BIGINT + range AS big, range AS "odd ""name""" FROM range(10)`:
  - `row_detail_follows_view`: view `s in ["v1"]`, sort `i desc` → index 0 has `i` text `"7"`, index 2 `"1"`, index 3 → `NotFound`.
  - `row_detail_order_and_hidden`: `columns: ["s","i"]` → names `[s, i, st, l, m, maybe, bin, big, odd "name"]`, `hidden` false for the first two and true for the rest; with `columns: None` none hidden.
  - `row_detail_json`: index 1, plain view → `st.json == {"a":1,"b":[1,null]}`, `l.json == [1,2]`, `m.json == {"k":1}`, `maybe.json == {"x":1}`, `i.json == None`, `bin.text == "0x78"`, `big.text == "9007199254740994"`; index 0 → `maybe.text == None && maybe.json == None`.
  - `row_detail_after_file_change`: rewrite the file with `SELECT 42 AS i`, `invalidate_path` → index 0 `i` text `"42"`.
- [ ] **Step 2: Run** `cd src-tauri && cargo test --lib engine::inspect` — Expected: compile errors.
- [ ] **Step 3: Implement** `row_detail`: order = `projection(view, columns)` then the remaining relation columns (hidden). Inside `with_view_source`, one `SELECT` with, per field, `display_expr(c)` and for `Nested` also `to_json(col)::VARCHAR`, `LIMIT 1 OFFSET index`; no row → `NotFound` ("Row {index} is outside the view").
- [ ] **Step 4: Command and TS wrapper**; `npm run check` → 0/0.
- [ ] **Step 5: Verify** `cd src-tauri && cargo test --lib && cargo clippy --all-targets` — Expected: pass, no warnings.
- [ ] **Step 6: Commit** — `"Engine: row_detail for the row inspector"`.

---

### Task 2: `parquet_details` engine command

**Files:**
- Create: `src-tauri/src/engine/parquet_details.rs`
- Modify: `src-tauri/src/engine/mod.rs`, `src-tauri/src/commands/data.rs`, `src-tauri/src/lib.rs`, `src/lib/engine.ts`

**Interfaces:**
- Produces (Rust, all `#[derive(Debug, Serialize)]`): `ParquetFile { created_by: Option<String>, format_version: Option<i64>, num_rows: u64, num_row_groups: u64, size: u64 }`, `KeyValue { key: String, value: String, length: u64 }`, `ParquetColumn { path: String, physical_type: Option<String>, logical_type: Option<String> /* coalesce(logical_type, converted_type) */, compression: String /* distinct codecs joined ", " */, encodings: String, compressed_size: u64, uncompressed_size: u64 }`, `RowGroupColumn { path, min: Option<String>, max: Option<String>, null_count: Option<u64>, compressed_size: u64, compression: Option<String> }`, `RowGroup { id: u64, num_rows: u64, compressed_size: u64, uncompressed_size: u64, columns: Vec<RowGroupColumn> }`, `ParquetDetails { file, key_value: Vec<KeyValue>, columns: Vec<ParquetColumn>, row_groups: Vec<RowGroup> }`; `pub fn Engine::parquet_details(&self, id: &str) -> EngineResult<ParquetDetails>`.
- Produces (command / TS): `parquet_details { id }`; TS interfaces mirroring the Rust ones (snake_case fields) and `parquetDetails(id)`.

- [ ] **Step 1: Write failing tests**, fixture written with `write_fixture_with(path, "SELECT range AS i, {'a': range, 'b': 'x'} AS info, CASE WHEN range < 2048 THEN NULL ELSE range END AS n FROM range(5000)", "(FORMAT parquet, ROW_GROUP_SIZE 2048, KV_METADATA {k: 'v', big: '<5,000 x>'})")`:
  - `parquet_details_file`: `num_rows 5000`, `num_row_groups 3`, `created_by` contains `"DuckDB"`, `size` equals the file length on disk.
  - `parquet_details_columns`: paths `["i", "info.a", "info.b", "n"]`; `i.physical_type == "INT64"`, `info.b.physical_type == "BYTE_ARRAY"`, `info.b.logical_type` is `Some`; `compressed_size > 0`.
  - `parquet_details_row_groups`: `num_rows [2048, 2048, 904]`; group 0 column `i`: min `"0"`, max `"2047"`, `null_count Some(0)`.
  - `parquet_details_null_stats`: group 0 column `n`: `min None`, `max None`, `null_count Some(2048)`; group 1 `n` min `"2048"`.
  - `parquet_details_key_value`: `k` → value `"v"`, length 1; `big` → value of 4,096 characters, length 5000.
  - `parquet_details_unsupported`: CSV file relation and a query result → `Unsupported`.
- [ ] **Step 2: Run** `cd src-tauri && cargo test --lib engine::parquet_details` — Expected: compile errors.
- [ ] **Step 3: Implement** with the four table functions per Global Constraints; per-column summaries aggregate `parquet_metadata` grouped by leaf. Use `rel.path` (re-read through `fresh_relation`).
- [ ] **Step 4: Command and TS wrapper**; `npm run check` → 0/0.
- [ ] **Step 5: Verify** `cd src-tauri && cargo test --lib && cargo clippy --all-targets` — Expected: pass, no warnings.
- [ ] **Step 6: Commit** — `"Engine: parquet_details for schema and row groups"`.

---

### Task 3: Lossless JSON parser and row tree

**Files:**
- Create: `src/lib/json.ts`, `src/lib/json.test.ts`, `src/lib/rowTree.ts`, `src/lib/rowTree.test.ts`, `src/lib/format.ts`, `src/lib/format.test.ts`
- Modify: `src/lib/components/StatusBar.svelte` (use `formatBytes`)

**Interfaces:**
- Consumes: TS `FieldDetail`.
- Produces (`json.ts`): `type JsonValue = {type: 'null'} | {type: 'boolean'; value: boolean} | {type: 'number'; text: string} | {type: 'string'; value: string} | {type: 'array'; items: JsonValue[]} | {type: 'object'; entries: [string, JsonValue][]}`; `parseJson(text: string): JsonValue` (throws `SyntaxError`); `stringifyJson(value: JsonValue): string` (compact, numbers verbatim).
- Produces (`rowTree.ts`): `interface TreeNode { key: string; path: string; type: string /* dtype at top level, JSON type below */; kind: JsonValue['type']; text: string | null /* leaf value, null for NULL and branches */; summary: string | null; children: TreeNode[]; more: number /* children not shown */; hidden: boolean; copyText: string }`; `rowTree(fields: FieldDetail[]): TreeNode[]`; `quoteName(name: string): string`.
- Produces (`format.ts`): `formatBytes(bytes: number): string` (same output as StatusBar's current `formatFileSize`), `formatRatio(compressed: number, uncompressed: number): string` (`"3.2×"`, `"–"` when compressed is 0).

- [ ] **Step 1: Write failing tests:**
  - `json.test.ts`: `parseJson('9007199254740993')` → `{type:'number', text:'9007199254740993'}`; `-1.5e-3` kept verbatim; strings with `\n`, `\"`, `\\`, `é` and a surrogate pair decode; `{}` and `[]`; key order kept; malformed (`{"a":}`, `[1,`, trailing text) throws; `stringifyJson(parseJson(x)) === x` for `{"a":[1,null,true],"b":"q\""}`.
  - `rowTree.test.ts`: top-level leaf (`i` → `text '1'`, `path 'i'`); NULL field → `text null`, `kind 'null'`; struct → summary `{2 fields}`, child paths `st.a`, `st.b`, `st.b[1]`; list summary `[1 item]`/`[3 items]`; top-level MAP (dtype starts with `MAP`) → child path `m['k']`, key with `'` doubled; odd name `odd "name"` → path `"odd ""name"""`; hidden fields keep `hidden: true`; `caps long arrays`: 10,000 items → 200 children, `more 9800`; `copy text is exact`: leaf string `a\tb\n"c"` → copyText identical, branch copyText equals its JSON.
  - `format.test.ts`: `formatBytes(0) '0 B'`, `1536 → '1.5 KB'`; `formatRatio(100, 320) '3.2×'`, `formatRatio(0, 5) '–'`.
- [ ] **Step 2: Run** `npm test` — Expected: FAIL (modules missing).
- [ ] **Step 3: Implement** the three modules; StatusBar uses `formatBytes`.
- [ ] **Step 4: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 5: Commit** — `"Lossless JSON parser, row tree and byte formatting"`.

---

### Task 4: Inspector state and row selection

**Files:**
- Modify: `src/lib/stores/dataStore.svelte.ts`, `src/lib/components/DataTable.svelte`, `src/lib/components/query/QueryView.svelte`

**Interfaces:**
- Produces (store): `FileSession.selectedRow: number | null`, `FileSession.inspectorTab: 'row' | 'schema' | 'row_groups'`; app-wide `inspectorOpen: boolean` (default false) and `inspectorWidth: number` (default 380) with getters/setters; `selectRow(sessionId: string, index: number | null)`; `toggleInspector(open?: boolean)`.
- Selection is cleared (set to null) by: `setView`, sort changes in DataTable, `loadParquetFile` reloads, query re-runs (QueryView), `addQuerySession` on an existing session.

- [ ] **Step 1: Store fields and methods** above; sessions start with `selectedRow: null`, `inspectorTab: 'row'`; add the clears listed above.
- [ ] **Step 2: Selection in DataTable**: click on a row selects it (`selected` class: accent-tinted background plus a 3px accent bar on the first cell); double-click selects and opens the inspector; the scroll container gets `tabindex="0"`. ↑/↓ while it has focus move the selection (clamped to `0..totalRows-1`); moving onto the last loaded row while more exist calls `loadMoreRows` and waits for it before moving; the selected row is kept fully visible below the sticky header (adjust `scrollTop` by hand, not `scrollIntoView`).
- [ ] **Step 3: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 4: Commit** — `"Row selection and inspector state"`.

---

### Task 5: Inspector panel and Row tab

**Files:**
- Create: `src/lib/components/inspector/InspectorPanel.svelte`, `src/lib/components/inspector/RowTree.svelte`
- Modify: `src/lib/components/DataTable.svelte` (layout: toolbar on top, then a row with the scroll container and the panel), `src/lib/components/TableToolbar.svelte` (Inspector toggle button)

**Interfaces:**
- Consumes: `rowDetail`, `rowTree`, `TreeNode`, store inspector state, `dtypeIcon`.
- Produces: `InspectorPanel` (no props; reads the active session); `RowTree` props `{ nodes: TreeNode[]; expanded: Set<string>; onToggle: (path: string) => void }`.

- [ ] **Step 1: Layout and panel shell**: Inspector button in the toolbar left of Columns (`aria-pressed`); panel with a left-edge drag handle (clamp per Global Constraints), tabs (Row groups only when the shown data is a file relation whose path ends in `.parquet`), Esc while focus is inside closes it.
- [ ] **Step 2: Row tab**: header `Row {n} of {total}`; fetch `rowDetail(relationId, dataStore.viewSpec(), selectedRow)` when the selection, the shown data or the tab changes; drop stale responses (request counter); placeholder when nothing is selected; errors shown in the panel.
- [ ] **Step 3: RowTree**: one line per node (chevron for branches, type icon at top level via `dtypeIcon`, key, value or summary in mono font, `NULL` styled like `.null-cell`); children rendered only when expanded; expanded paths kept in a per-panel `Set` so they survive moving between rows; `… N more` line; hidden fields dimmed with a `hidden` label; long text wraps (`white-space: pre-wrap; overflow-wrap: anywhere`); context menu with "Copy value" (`copyText`) and "Copy path" (`path`).
- [ ] **Step 4: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 5: Commit** — `"Inspector panel with row tree"`.

---

### Task 6: Schema and Row groups tabs

**Files:**
- Create: `src/lib/components/inspector/SchemaView.svelte`, `src/lib/components/inspector/RowGroupsView.svelte`
- Modify: `src/lib/components/inspector/InspectorPanel.svelte`

**Interfaces:**
- Consumes: `parquetDetails`, `formatBytes`, `formatRatio`, `dtypeIcon`, `RelationInfo.columns`.
- Produces: `SchemaView` props `{ info: RelationInfo; details: ParquetDetails | null }`; `RowGroupsView` props `{ details: ParquetDetails }`.

- [ ] **Step 1: Loading**: InspectorPanel fetches `parquetDetails` when the Schema or Row groups tab opens for Parquet data, caches it per relation id and refetches when the shown data's `info` object changes (file reload); loading and error states in the panel.
- [ ] **Step 2: SchemaView**: Parquet → table of leaf columns (path, physical/logical type, compression, encodings, compressed/uncompressed size, ratio), then file metadata (created by, format version, rows, row groups, size), then key-value entries as `<details>` (cut values note `showing 4,096 of N characters`). Other data → name, DuckDB type, kind with type icons.
- [ ] **Step 3: RowGroupsView**: one `<details>` per group (`#0 · 2,048 rows · 1.2 MB → 3.4 MB`); open → table path, min, max, NULLs, size, compression; null statistics shown as an empty cell.
- [ ] **Step 4: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 5: Commit** — `"Schema and row group tabs"`.

---

### Task 7: Top values in the stats popover

**Files:**
- Modify: `src/lib/view.ts`, `src/lib/view.test.ts`, `src/lib/components/DataTable.svelte`

**Interfaces:**
- Consumes: `columnValues`, `dataStore.viewSpec`, `dataStore.totalRows`, `dataStore.setView`.
- Produces (`view.ts`): `addValueFilter(state: ViewState, column: string, value: string | null): ViewState` — appends to an existing `in` filter on the column (no duplicates), otherwise replaces the column's filter with `in [value]`.

- [ ] **Step 1: Write failing tests** for `addValueFilter`: no filter → `in [v]`; existing `in [a]` → `in [a, v]`; value already present → unchanged; existing `between` → replaced by `in [v]`; `null` value works.
- [ ] **Step 2: Run** `npm test` — Expected: FAIL.
- [ ] **Step 3: Implement** `addValueFilter`; in the stats popover load `columnValues(relationId, column, viewSpec, undefined, 10)` with the statistics; render the Top values section per Global Constraints (bar width relative to the largest count, percent of `totalRows`); click → `setView(addValueFilter(...))` and close the popover.
- [ ] **Step 4: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 5: Commit** — `"Top values in column statistics"`.

---

### Task 8: Manual verification and docs

**Files:**
- Modify: `Claude.md` (Data Engine section: `row_detail`, `parquet_details`, inspector state)

- [ ] **Step 1: Manual pass** with `npm run tauri dev` on `big.parquet` and a CSV, keyboard-driven where possible and with the user's clicks for pointer-only steps: select a row, ↑/↓ across the 100-row page boundary, expand `info` and `tags`, copy a path and a value, Schema and Row groups tabs (Parquet and CSV), selection cleared after search/sort/file change, Top values click adds a filter.
- [ ] **Step 2: Fix** anything that fails (with a test where testable), update `Claude.md`.
- [ ] **Step 3: Commit** — `"Docs for the inspector"`.
