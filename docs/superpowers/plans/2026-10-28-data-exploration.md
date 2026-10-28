# Data Exploration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Per-column filters, table search and hide/pin columns, applied consistently to the table, statistics, export and copy.

**Architecture:** A stateless `ViewSpec { sort, filters, search, columns }` travels with every data read. The engine turns it into SQL (typed filters, quoted identifiers and literals), materializes one view cache per relation keyed by `(sort, filters, search)`, and applies `columns` as a projection. The frontend keeps a per-tab `ViewState` and derives the `ViewSpec` from it in a pure module `src/lib/view.ts`.

**Tech Stack:** Rust + `duckdb` crate, Tauri 2 commands, SvelteKit 2 / Svelte 5 runes, TypeScript, Vitest (new, for `view.ts` only).

**Spec:** `docs/superpowers/specs/2026-10-28-data-exploration-design.md`

## Global Constraints

- Branch `v3`; never merge or push. Commit after every task; messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Every identifier in generated SQL goes through `quote_ident`, every value through `quote_literal`; no SQL text comes from the frontend.
- Display text of a value is `display_expr(column)`: `CAST(col AS VARCHAR)`, or `'0x' || lower(hex(col))` for `Binary`. Filters `in`/`contains`, search and `select_list` all use it.
- `between` only for `Integer`, `Float`, `Decimal`, `Temporal` columns; otherwise `unsupported`.
- Unknown column in a filter or in `columns` → `not_found`. A `between` bound that does not cast → `unsupported` naming the column and value.
- Empty or whitespace-only search is ignored. Search covers visible columns (all when `columns` is null).
- `column_values`: default limit 100, ordered by count descending then value; excludes the column's own filter; `prefix` is a case-insensitive substring match on display text.
- Chip labels (exact): `price: 10–20`, `price: ≥ 10`, `price: ≤ 20`, `customer: 3 values`, `customer: customer_1` (one value), `name: contains "foo"`, `name: only NULL`, `name: no NULL`, search chip `"foo"`, `1 hidden column` / `2 hidden columns`.
- Popover precedence when building a filter: `contains` text > ticked values > range > NULL mode.
- Search requests fire 300 ms after the last keystroke; Ctrl+F focuses search, Esc clears it.
- Rust tests: `cd src-tauri && cargo test --lib`; frontend: `npm run check` (0 errors, 0 warnings) and `npm test`.
- Svelte stores follow the module-level `$state` pattern from `Claude.md`.

## Review Focus

- A filter on a column the user then hides: it must keep filtering (filters are independent of `columns`), and its chip stays. Test in Task 1 (`filter_on_hidden_column`).
- Search text containing `'`, `%`, `_` or `\`: matched literally, not as SQL or LIKE syntax. Test in Task 1 (`search_special_characters`).
- Re-running a query whose new columns no longer include a filtered, hidden or pinned column: the view is pruned instead of failing. Test in Task 4 (`pruneViewState`).
- Filter that matches zero rows: table shows the empty state, count 0, stats/histogram return without error. Test in Task 2 (`stats_on_empty_view`).
- Filters on a file tab whose file changes on disk: the view cache is dropped by generation and the filtered result is recomputed. Test in Task 1 (`view_cache_invalidated_by_file_change`).

---

### Task 1: ViewSpec, filter SQL, view cache, paging and count

**Files:**
- Create: `src-tauri/src/engine/view.rs`
- Modify: `src-tauri/src/engine/mod.rs` (`pub mod view;`), `src-tauri/src/engine/catalog.rs` (`sort_cache` → `view_cache`), `src-tauri/src/engine/fetch.rs` (view source, `fetch_rows`, `count_rows`; move `select_list`'s per-column expression into `display_expr`), `src-tauri/src/engine/query.rs` and `export.rs` (field rename only; export/copy keep `&[SortKey]` until Task 3 by wrapping it with `ViewSpec::sorted`), `src-tauri/src/commands/data.rs`, `src-tauri/src/lib.rs` (register `count_rows`)
- Modify: `src/lib/engine.ts`, `src/lib/stores/dataStore.svelte.ts`, `src/lib/components/DataTable.svelte` (pass a sort-only view)

**Interfaces:**
- Produces (Rust, `view.rs`):
  - `#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)] pub struct ViewSpec { #[serde(default)] pub sort: Vec<SortKey>, #[serde(default)] pub filters: Vec<Filter>, #[serde(default)] pub search: Option<String>, #[serde(default)] pub columns: Option<Vec<String>> }`
  - `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] pub struct Filter { pub column: String, #[serde(flatten)] pub op: FilterOp }`
  - `#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(tag = "op", rename_all = "snake_case")] pub enum FilterOp { Between { #[serde(default)] min: Option<String>, #[serde(default)] max: Option<String> }, In { values: Vec<Option<String>> }, Contains { text: String }, IsNull, NotNull }`
  - `impl ViewSpec { pub fn sorted(sort: &[SortKey]) -> Self; pub(crate) fn cache_key(&self) -> ViewSpec /* columns: None, search trimmed, empty → None */; pub(crate) fn is_plain(&self) -> bool /* key has no sort, filters, search */ }`
  - `pub(crate) fn display_expr(column: &ColumnInfo) -> String`
  - `pub(crate) fn projection(view: &ViewSpec, columns: &[ColumnInfo]) -> EngineResult<Vec<ColumnInfo>>` — visible columns in `view.columns` order, all when `None`
  - `pub(crate) fn where_sql(view: &ViewSpec, columns: &[ColumnInfo], skip_column: Option<&str>) -> EngineResult<Option<String>>` — AND of filters (skipping `skip_column`'s filter) and search; `None` when empty
- Produces (Rust, `fetch.rs`): `pub(crate) fn Engine::view_source(&self, rel: &Relation, columns: &[ColumnInfo], view: &ViewSpec) -> EngineResult<String>`, `pub(crate) fn Engine::install_view_cache(&self, rel: &Relation, key: &ViewSpec, table: &str) -> EngineResult<bool>`, `pub fn Engine::fetch_rows(&self, id: &str, offset: u64, limit: u64, view: &ViewSpec) -> EngineResult<Vec<Vec<Option<String>>>>`, `pub fn Engine::count_rows(&self, id: &str, view: &ViewSpec) -> EngineResult<u64>`. `Relation.view_cache: Option<(ViewSpec, String)>`.
- Produces (commands): `fetch_rows { id, offset, limit, view }`, `count_rows { id, view }`.
- Produces (TS, `engine.ts`): `type Filter` (union matching the JSON: `{column, op: 'between', min?, max?} | {column, op: 'in', values} | {column, op: 'contains', text} | {column, op: 'is_null'} | {column, op: 'not_null'}`), `interface ViewSpec { sort: SortKey[]; filters: Filter[]; search: string | null; columns: string[] | null }`, `sortedView(sort: SortKey[]): ViewSpec`, `fetchRows(id, offset, limit, view: ViewSpec)`, `countRows(id, view): Promise<number>`.

- [ ] **Step 1: Write failing tests** in `view.rs` and `fetch.rs` using fixture `SELECT range AS i, range * 0.5 AS f, (range * 1.5)::DECIMAL(10,2) AS d, DATE '2024-01-01' + range::INTEGER AS day, TIMESTAMP '2024-01-01 00:00:00' + to_hours(range) AS ts, 'v' || (range % 3) AS s, range % 2 = 0 AS b, [range, range + 1] AS l, CASE WHEN range % 4 = 0 THEN NULL ELSE range END AS n, encode('x' || range) AS bin, range AS "select", range AS "odd ""name"" x" FROM range(10)` (Parquet). Each test builds a `ViewSpec` and checks `count_rows` and/or the `i` values of `fetch_rows`:
  - `between_numeric`: `i between 3..5` → `[3,4,5]`; only `min 8` → `[8,9]`; `f between 1.0..2.0` → `[2,3,4]`; `d between 3..4.5` → `[2,3]`.
  - `between_temporal`: `day between 2024-01-03..2024-01-04` → `[2,3]`; `ts min "2024-01-01 08:00:00"` → `[8,9]`.
  - `between_rejects`: `s between a..b` → `Unsupported`; `i between abc..` → `Unsupported` whose message contains `i` and `abc`.
  - `in_values_and_null`: `s in ["v0","v2"]` → 7 rows; `b in ["true"]` → 5; `l in ["[2, 3]"]` → `[2]`; `n in [null, "1"]` → `[0,1,4,8]`.
  - `contains_case_insensitive`: `s contains "V1"` → `[1,4,7]`.
  - `null_ops`: `n is_null` → `[0,4,8]`; `n not_null` → 7 rows.
  - `filters_are_anded`: `s in ["v0"]` and `i between 3..` → `[3,6,9]`.
  - `search_visible_columns`: search `"v2"` → `[2,5,8]`; with `columns: ["i","f"]` → 0 rows; search `"0x7835"` (hex of `x5`) → `[5]`; search `"  "` → 10 rows.
  - `search_special_characters`: fixture row `'it''s 50% _off\'`; searches `"it's"`, `"50%"`, `"_off"`, `"\"` each match exactly that row and `"%"` alone does not match every row.
  - `filter_on_hidden_column`: `s in ["v0"]` with `columns: ["i"]` → 4 rows, each row has 1 value.
  - `projection_order_and_unknown`: `columns: ["s","i"]` → rows `[s, i]`; `columns: ["nope"]` → `NotFound`; filter on `"nope"` → `NotFound`.
  - `odd_names_in_filters`: `"select" between 2..3` and `"odd ""name"" x" in ["4"]` work.
  - `view_cache_reused_and_replaced`: same key twice → one cache table; different filter → old table dropped (extend the existing `sorted_pages_use_cache` / `stale_sort_cache_is_not_installed` tests to `ViewSpec`).
  - `view_cache_invalidated_by_file_change`: filtered fetch, rewrite the file with 20 rows, `invalidate_path`, `count_rows` for the same view reflects the new data.
  - Existing callers of `fetch_rows(.., &[SortKey])` in tests switch to `&ViewSpec::sorted(..)`.

- [ ] **Step 2: Run** `cd src-tauri && cargo test --lib engine::` — Expected: compile errors for the new items.

- [ ] **Step 3: Implement** `view.rs` and the `fetch.rs` changes. `filter_sql` per op: `between` → `col >= CAST(<lit> AS <dtype>)` / `<=` (validate the cast with `SELECT TRY_CAST(<lit> AS <dtype>) IS NOT NULL` first, so the error names the column and value); `in` → `(<display> IN (<lits>) OR col IS NULL)` with the `IS NULL` part only when `null` is listed (no `IN ()` when only `null`); `contains` → `contains(lower(<display>), lower(<lit>))`; `is_null` / `not_null`. Search → `(contains(lower(<display c1>), lower(<lit>)) OR …)`. `view_source` materializes `cache."<id>_vN"` with `SELECT * FROM <relation> [WHERE …] [ORDER BY …]` when `!key.is_plain()`. `fetch_rows` selects `select_list(projection)` from the view source; `count_rows` is `count(*)` over it. Rename `sort_cache` → `view_cache` everywhere.

- [ ] **Step 4: Frontend keeps working.** In `engine.ts` add the types and `sortedView`, change `fetchRows` to take a `ViewSpec`, add `countRows`. Every existing `fetchRows(…, sort)` call passes `sortedView(sort)`.

- [ ] **Step 5: Verify** `cd src-tauri && cargo test --lib && cargo clippy --all-targets` — Expected: all pass, no warnings; `npm run check` — Expected: 0 errors, 0 warnings.

- [ ] **Step 6: Commit** — `"Engine: typed view filters, search, projection and view cache"`.

---

### Task 2: Statistics, histogram and value list over a view

**Files:**
- Modify: `src-tauri/src/engine/stats.rs`, `src-tauri/src/commands/data.rs`, `src-tauri/src/lib.rs` (register `column_values`), `src/lib/engine.ts`, `src/lib/components/DataTable.svelte` (stats calls pass `sortedView(sortStates)` for now)

**Interfaces:**
- Consumes: `ViewSpec`, `view_source`, `projection`, `where_sql`, `display_expr` from Task 1.
- Produces (Rust): `relation_stats(&self, id, view: &ViewSpec)`, `column_histogram(&self, id, column, bins, view: &ViewSpec)`, `#[derive(Debug, Serialize, PartialEq)] pub struct ValueCount { pub value: Option<String>, pub count: u64 }`, `pub fn column_values(&self, id: &str, column: &str, view: &ViewSpec, prefix: Option<&str>, limit: Option<u32>) -> EngineResult<Vec<ValueCount>>`.
- Produces (commands / TS): `relation_stats { id, view }`, `column_histogram { id, column, bins?, view }`, `column_values { id, column, view, prefix?, limit? }`; TS `relationStats(id, view)`, `columnHistogram(id, column, bins, view)`, `interface ValueCount { value: string | null; count: number }`, `columnValues(id, column, view, prefix?, limit?)`.

- [ ] **Step 1: Write failing tests** in `stats.rs` (fixture from Task 1 plus the existing ones):
  - `stats_over_filtered_view`: view `i between 0..3`, `columns: ["i","s"]` → keys of the result are exactly `i`, `s`; `i.max == 3.0`, `i.mean == 1.5`.
  - `histogram_over_filtered_view`: `i` with `s in ["v0"]`, 3 bins → `min 0.0, max 9.0`, counts sum 4.
  - `stats_on_empty_view`: `i between 100..` → stats succeed with `null_values 0` and no `min`; histogram → `Unsupported` (no non-null values); `count_rows` 0.
  - `column_values_ignores_own_filter`: view `s in ["v0"]` and `i between 0..5` → `column_values("s")` returns `v0, v1, v2` counted over `i ≤ 5` (`v0: 2, v1: 2, v2: 2`), ordered by count desc then value.
  - `column_values_prefix_limit_null`: `prefix "V1"` → only `v1`; `limit 2` → 2 entries; column `n` includes `{value: None, count: 3}`.
  - `column_values_respects_search`: search `"v2"` → `column_values("i")` has 3 entries.

- [ ] **Step 2: Run** `cd src-tauri && cargo test --lib engine::stats` — Expected: compile errors / failures.

- [ ] **Step 3: Implement.** Stats and histogram read from `view_source` and only the projected columns. `column_values`: `SELECT <display> AS v, count(*) AS c FROM <relation> [WHERE where_sql(view, cols, Some(column)) AND (prefix)] GROUP BY v ORDER BY c DESC, v NULLS LAST LIMIT <n>` — `prefix` adds `contains(lower(<display>), lower(<lit>))`.

- [ ] **Step 4: Frontend keeps working**: update the TS wrappers and DataTable's stats calls; `npm run check` → 0/0.

- [ ] **Step 5: Verify** `cd src-tauri && cargo test --lib && cargo clippy --all-targets` — Expected: pass, no warnings.

- [ ] **Step 6: Commit** — `"Engine: stats, histogram and value list over a view"`.

---

### Task 3: Export and copy over a view

**Files:**
- Modify: `src-tauri/src/engine/export.rs`, `src-tauri/src/commands/data.rs`, `src/lib/engine.ts`, `src/lib/fileActions.ts`, `src/lib/components/DataTable.svelte`

**Interfaces:**
- Produces (Rust): `export_relation(&self, id, path, format, view: &ViewSpec)`, `copy_relation_tsv(&self, id, view: &ViewSpec)`.
- Produces (commands / TS): `export_relation { id, path, format, view }`, `copy_relation_tsv { id, view }`; TS `exportRelation(id, path, view)`, `copyRelationTsv(id, view)`.

- [ ] **Step 1: Write failing tests** in `export.rs`:
  - `export_filtered_projected`: view `s in ["v1"]`, `columns: ["s","i"]`, sort `i desc` → exported Parquet reopened has columns `[s, i]`, 3 rows, first row `["v1","7"]`; same for CSV.
  - `tsv_filtered_projected`: same view → `"s\ti\nv1\t7\nv1\t4\nv1\t1"`.
  - `tsv_limit_counts_filtered_rows`: `range(300000)` with `i between ..9` → succeeds (10 rows).

- [ ] **Step 2: Run** `cd src-tauri && cargo test --lib engine::export` — Expected: FAIL.

- [ ] **Step 3: Implement**: `COPY (SELECT <projected cols, quoted, raw values> FROM <view_source>) TO …`; TSV uses `select_list(projection)` and the row count from `count_rows`.

- [ ] **Step 4: Frontend keeps working**: wrappers and callers pass `sortedView(sortStates)`; `npm run check` → 0/0.

- [ ] **Step 5: Verify** `cd src-tauri && cargo test --lib && cargo clippy --all-targets` — Expected: pass, no warnings.

- [ ] **Step 6: Commit** — `"Engine: export and copy follow the view"`.

---

### Task 4: View state module, Vitest, store wiring and filtered counts

**Files:**
- Create: `src/lib/view.ts`, `src/lib/view.test.ts`
- Modify: `package.json` (`vitest` dev dependency, `"test": "vitest run"`), `vite.config.js` (`test: { include: ['src/**/*.test.ts'] }` with `/// <reference types="vitest/config" />`), `src/lib/stores/dataStore.svelte.ts`, `src/lib/components/DataTable.svelte`, `src/lib/components/StatusBar.svelte`, `src/lib/components/query/QueryView.svelte`, `src/lib/fileActions.ts`

**Interfaces:**
- Consumes: TS `Filter`, `ViewSpec`, `SortKey`, `ColumnInfo`, `countRows`.
- Produces (`view.ts`):
  - `interface ViewState { filters: Filter[]; search: string; hidden: string[]; pinned: string[] }`, `emptyViewState(): ViewState`
  - `displayColumns(columns: ColumnInfo[], state: ViewState): ColumnInfo[]` — hidden removed, pinned first in original order
  - `buildViewSpec(columns: ColumnInfo[], sort: SortKey[], state: ViewState): ViewSpec` — `search` trimmed or null; `columns` null when nothing hidden or pinned, else display order names
  - `pruneViewState(state: ViewState, columns: ColumnInfo[]): ViewState`
  - `isFiltered(state: ViewState): boolean` — filters or non-blank search
  - `chipLabel(filter: Filter): string` (exact labels from Global Constraints), `hiddenChipLabel(n: number): string`, `searchChipLabel(text: string): string`
  - `interface FilterDraft { min: string; max: string; values: (string | null)[] | null; contains: string; nullMode: 'all' | 'only' | 'none' }`, `draftFromFilter(filter?: Filter): FilterDraft`, `filterFromDraft(column: string, draft: FilterDraft): Filter | null`
  - `splitMatches(text: string, term: string): { text: string; match: boolean }[]` — case-insensitive; blank term → one non-match part
- Produces (`dataStore`): `FileSession.view: ViewState`; `TableData.filteredCount: number | null`; getters `totalRows` (filtered count when set, else `info.row_count`), `unfilteredRows`, `viewSpec(session?)`; `setView(sessionId, state)` which stores the state and bumps `dataTag`.

- [ ] **Step 1: Install Vitest and write failing tests.** `npm install -D vitest@5`; config as above. `view.test.ts` covers: every chip label in Global Constraints (including `≥`/`≤` one-sided ranges and singular/plural hidden); `displayColumns` with hidden + pinned; `buildViewSpec` (`columns` null vs ordered, blank search → null); `pruneViewState` drops filters/hidden/pinned on missing columns; `isFiltered`; `draftFromFilter`/`filterFromDraft` round-trip for each op and the precedence rule (contains > values > range > NULL mode; all-default draft → `null`); `splitMatches("Customer_12", "cust")` → `[{Cust, true}, {omer_12, false}]`, and blank term.

- [ ] **Step 2: Run** `npm test` — Expected: FAIL (module missing).

- [ ] **Step 3: Implement `view.ts`.**

- [ ] **Step 4: Run** `npm test` — Expected: PASS.

- [ ] **Step 5: Wire the store.** Sessions start with `emptyViewState()`. Every data read (`fetchRows`, stats, histogram, export, copy) uses `dataStore.viewSpec(session)` instead of `sortedView`. `DataTable.reloadData` requests the first page and `countRows` together (count only when `isFiltered`), storing `filteredCount`. After `describeRelation` on file reload and after a query re-run, `session.view = pruneViewState(...)` (sort keys stay pruned as today; re-runs still reset sort). StatusBar shows `"{totalRows} of {unfilteredRows} rows"` when filtered, else today's text; `loaded X of {totalRows}`.

- [ ] **Step 6: Verify** `npm test && npm run check` — Expected: tests pass; 0 errors, 0 warnings.

- [ ] **Step 7: Commit** — `"Frontend: per-tab view state, Vitest and filtered counts"`.

---

### Task 5: Toolbar with search and chips

**Files:**
- Create: `src/lib/components/TableToolbar.svelte`
- Modify: `src/lib/components/DataView.svelte` or the component that renders `DataTable` for a tab (place the toolbar directly above the table), `src/lib/components/DataTable.svelte` (highlight), `src/routes/+layout.svelte` (Ctrl+F)

**Interfaces:**
- Consumes: `ViewState`, `chipLabel`, `hiddenChipLabel`, `searchChipLabel`, `splitMatches`, `dataStore.setView`.
- Produces: `TableToolbar` props `{ onEditFilter: (column: string) => void; onOpenColumns: () => void }`; exported `focusSearch()`; DataTable exposes `openFilter(column: string)` and `openColumns()` for the toolbar to call.

- [ ] **Step 1: Implement the toolbar**: search input (300 ms debounce, Esc clears and blurs), chips for filters, search and hidden columns with ✕, "Clear all" when more than one chip, "Columns" button on the right. Ctrl+F in `+layout.svelte` calls `focusSearch()` when a data tab is active.
- [ ] **Step 2: Highlight** matches in data cells with `splitMatches`, wrapping matches in `<mark>` styled with the accent at low opacity.
- [ ] **Step 3: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 4: Commit** — `"Table toolbar with search and filter chips"`.

---

### Task 6: Filter popover

**Files:**
- Create: `src/lib/components/FilterPopover.svelte`
- Modify: `src/lib/components/DataTable.svelte` (funnel icon in the header type row, header context menu "Filter…")

**Interfaces:**
- Consumes: `FilterDraft`, `draftFromFilter`, `filterFromDraft`, `columnValues`, `dataStore.viewSpec`, `dataStore.setView`.
- Produces: `FilterPopover` props `{ column: ColumnInfo; anchor: HTMLElement; onClose: () => void }`.

- [ ] **Step 1: Implement** the popover per the spec's control table: numeric from/to (number validation, Apply disabled while invalid), temporal from/to (`type="date"` for `DATE`), value list from `columnValues` with list filter box (`prefix`, 250 ms debounce), counts, select all/none, "showing the 100 most frequent" when 100 are returned, boolean list, NULL mode radios, Apply (Enter) / Clear. Backend `unsupported` errors from applying show under the fields and keep the popover open. Apply with zero ticked values is disabled.
- [ ] **Step 2: Header**: funnel icon shown on header hover and always (accent) when filtered; click opens the popover without opening stats; context menu gains "Filter…".
- [ ] **Step 3: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 4: Commit** — `"Column filter popover"`.

---

### Task 7: Columns panel, hide and pin

**Files:**
- Create: `src/lib/components/ColumnsPanel.svelte`
- Modify: `src/lib/components/DataTable.svelte`, `src/lib/stores/dataStore.svelte.ts` (`columnWidths` keyed by column name)

**Interfaces:**
- Consumes: `displayColumns`, `ViewState`, `dataStore.setView`.
- Produces: `ColumnsPanel` props `{ anchor: HTMLElement; onClose: () => void }`; `FileSession.columnWidths: Record<string, number>`.

- [ ] **Step 1: Key column widths by name** instead of index (hiding and pinning change indices); existing resize and auto-measure keep working.
- [ ] **Step 2: Columns panel**: search box, "Show all", rows with type icon, visibility checkbox, pin toggle.
- [ ] **Step 3: Header context menu**: "Hide column", "Pin to left" / "Unpin"; "Copy Header Row" copies visible columns in display order.
- [ ] **Step 4: Pinned columns**: rendered first via `displayColumns`; header and body cells get `position: sticky`, `left` = sum of widths of earlier pinned columns, opaque background, and a right shadow on the last pinned column.
- [ ] **Step 5: Verify** `npm test && npm run check` — Expected: pass, 0/0.
- [ ] **Step 6: Commit** — `"Columns panel with hide and pin"`.

---

### Task 8: Manual verification and docs

**Files:**
- Modify: `Claude.md` (Data Engine section: `ViewSpec`, `npm test`)

- [ ] **Step 1: Manual pass** with `npm run tauri dev` on the sample files (`PP_SAMPLE_DIR=… cargo test make_sample_data -- --ignored`), driven by screenshots plus the user's clicks where pointer input is needed: numeric range on `price`, value list on `customer` with list search, date range on `day`, NULL mode on `raw`, two filters together, search with highlight, hide two columns, pin `id` and scroll horizontally, stats popover shows "(filtered)", Save As CSV and Copy table contain only filtered rows and visible columns, re-run a query that drops a filtered column, modify the file on disk with filters active.
- [ ] **Step 2: Fix** anything that fails (each with a test where the code is testable), then update `Claude.md`.
- [ ] **Step 3: Commit** — `"Docs for view filters and Vitest"`.
