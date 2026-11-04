# Pink Parquet - Svelte Edition

This is an improved version of the [pink-parquet](https://github.com/marepilc/pink-parquet) application, rebuilt with modern technologies.

## Tech Stack

- **Frontend**: SvelteKit 2.49.2 with Svelte 5.0 (using runes)
- **Backend**: Tauri 2 with Rust
- **Build Tool**: Vite 7.2.7
- **Styling**: Tailwind CSS 4.1.18
- **Data Processing**: DuckDB (bundled via the `duckdb` crate; Parquet, CSV/TSV, JSON/NDJSON)
- **TypeScript**: ~5.6.2

## Reference Application

Original application: [pink-parquet](https://github.com/marepilc/pink-parquet) (Vue + Tauri)

## Current Features

- ✅ Custom title bar with window controls on Windows (minimize, maximize, close)
- ✅ Native system title bar on macOS and Linux for better OS integration
- ✅ File upload via file dialog or drag-and-drop
- ✅ Parquet, CSV and JSON reading using DuckDB
- ✅ Basic data display (file info, columns, data preview)
- ✅ Footer with file path and close button
- ✅ Reactive state management using Svelte 5 runes

## Planned Features

### Data Table Component

- Replace current data preview with a full-featured table component
- Table should be similar to the reference repository implementation
- Initial load: 100 rows
- Infinite scroll: load additional batches as user scrolls
- Efficient rendering for large datasets

### SQL Query Support

- Add SQL query functionality for Parquet files
- SQL runs on DuckDB (DuckDB dialect); results are materialized as tables in the `results` schema
- Query editor component in the UI
- Display query results in the same table component

## Architecture Notes

### Stores Pattern (Svelte 5 Runes)

Use **module-level `$state` variables** for reactive stores in `.svelte.ts` files:

```typescript
// ✅ Correct pattern
let data = $state<DataType | null>(null)

export const store = {
  get data() {
    return data
  },
  setData(newData: DataType) {
    data = newData
  },
}
```

**Do NOT use** class-based `$state` with getters - this breaks reactivity:

```typescript
// ❌ Incorrect - reactivity doesn't work
class Store {
  #data = $state<DataType | null>(null)
  get data() {
    return this.#data
  }
}
```

### File Structure

```
src/
├── lib/
│   ├── components/
│   │   ├── TitleBar.svelte          - Custom window controls
│   │   ├── FileUpload.svelte        - File selection/drag-drop
│   │   ├── DataView.svelte          - Data display (to be replaced with table)
│   │   └── Footer.svelte            - File path display
│   └── stores/
│       ├── fileStore.svelte.ts      - File state management
│       └── dataStore.svelte.ts      - Parquet data state
└── routes/
    └── +page.svelte                 - Main page with conditional rendering

src-tauri/
└── src/
    └── lib.rs                       - Rust backend with read_parquet command
```

## Development Status

### Completed

1. ✅ Custom title bar with styled window controls (circular buttons with pulse effects)
2. ✅ File upload component with drag-and-drop support
3. ✅ File reading on Rust backend using DuckDB (`src-tauri/src/engine/`)
4. ✅ Basic data display with file info, columns, and preview
5. ✅ Reactive state management using Svelte 5 runes

### Next Steps

1. Implement table component with infinite scroll (100 rows initial, batch loading)
2. Add SQL query functionality
3. Improve table performance for large datasets
4. Add column sorting, filtering
5. Add data type indicators and column statistics

## Data Engine

- `src-tauri/src/engine/` holds a Tauri-independent `Engine` over one in-memory DuckDB database. Open files are views in `main`, query results are tables in `results` (plus a view in `main`), view caches are tables in `cache`.
- The frontend reaches it only through `src/lib/engine.ts` (relation-based commands: `open_file`, `run_query`, `fetch_rows`, ...). Design: `docs/superpowers/specs/2026-10-28-duckdb-engine-design.md`.
- Never validate user SQL with `Connection::prepare`: with several statements duckdb-rs executes all but the last. `query.rs` parses with `json_serialize_sql` first.
- Every data read (`fetch_rows`, `count_rows`, stats, histogram, `column_values`, export, copy) takes a `ViewSpec { sort, filters, search, columns }` (`engine/view.rs`). Filters are typed; the backend builds the SQL, quoting identifiers and values. One view cache per relation, keyed by sort, filters and search. Design: `docs/superpowers/specs/2026-10-28-data-exploration-design.md`.
- The frontend keeps a per-tab `ViewState` (filters, search, hidden, pinned) in the session; `src/lib/view.ts` holds the pure helpers (ViewSpec building, chip labels, pruning, filter drafts). Change it with `dataStore.setView(sessionId, state)`, which makes the table reload.
- The inspector reads through `row_detail` (one row of the current view, `engine/inspect.rs`) and `parquet_details` (Parquet metadata table functions, `engine/parquet_details.rs`). Nested values arrive as `to_json` text, which `src/lib/json.ts` parses keeping numbers as text; DuckDB writes bare `NaN` and `Infinity`, so the parser accepts them. Inside nested values a FLOAT reads as its DOUBLE value and a small DECIMAL loses trailing zeros; that is `to_json`, not the parser. Design: `docs/superpowers/specs/2026-10-28-data-inspection-design.md`.
- Inspector state: `selectedRow` and `inspectorTab` per tab, `inspectorOpen` and `inspectorWidth` app-wide, all in `dataStore`. A selection is a position in the view, so the store clears it whenever the rows may have changed (`setView`, sort, `firstPageForTab`, `setData`, `addQuerySession`).
- Frontend tests: `npm test` (Vitest, `src/**/*.test.ts`, pure modules only) and `npm run check`.
- Backend tests: `cd src-tauri && cargo test`. Sample data for manual testing: `PP_SAMPLE_DIR=<dir> cargo test make_sample_data -- --ignored`.
