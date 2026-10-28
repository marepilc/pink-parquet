# Data exploration without SQL: filters, search, column management

Date: 2026-10-28
Branch: `v3`
Status: approved design, pending implementation plan
Builds on: `docs/superpowers/specs/2026-10-28-duckdb-engine-design.md`

## Goal

Let people narrow down and shape a table without writing SQL: per-column
filters, a table-wide search, and hiding and pinning columns. This is the
first of four feature groups agreed for v3 (then data inspection, file
workflow, SQL workflow), each with its own spec.

### Success criteria

- A column filter is set from a popover whose controls fit the column type,
  and active filters show as removable chips above the table.
- Ctrl+F searches all visible columns and works as a filter over the whole
  relation, not only the loaded rows; matches are highlighted.
- Columns can be hidden, shown and pinned to the left.
- Everything the user sees applies everywhere: Save As, Copy table,
  statistics and histogram use the filtered rows and the visible columns in
  display order.
- Works on file tabs and result tabs; state is per tab and not persisted.

### Out of scope

- Reordering columns (other than pinned columns moving to the front).
- OR between different columns, or nested filter groups.
- Persisting filters, hidden or pinned columns across restarts.
- Showing the filter as SQL or turning it into a query tab.

## Decisions

| Topic | Decision |
|---|---|
| Filter UX | Type-aware popover per column, chips above the table. |
| Scope of filters | Table, statistics, histogram, Save As and Copy table. |
| Search | Acts as a filter (rows where any visible column contains the text) with highlighting. |
| Column management | Hide, show, pin to the left; hidden columns are not exported or copied. |
| Engine API | A stateless `ViewSpec` passed with every data read; filters are typed, the backend builds the SQL. |

## Engine

### ViewSpec

```
ViewSpec {
  sort:    SortKey[]
  filters: Filter[]          // combined with AND
  search:  string | null
  columns: string[] | null   // visible columns in display order; null = all
}

Filter = { column, op, ... }
  between  { min?: string, max?: string }   // inclusive bounds
  in       { values: (string | null)[] }    // OR; null matches NULL
  contains { text: string }                 // case-insensitive
  is_null
  not_null
```

Rules:

- `in`, `contains` and `search` compare the value as the table displays it.
  A shared `display_expr(column)` gives `CAST(col AS VARCHAR)`, or
  `'0x' || lower(hex(col))` for binary columns. `select_list` uses the same
  function, so picking a value from the list matches exactly what is shown,
  including lists, structs and dates.
- `between` casts its bounds to the column type: `col >= CAST('<min>' AS
  <dtype>)`. A bound that does not cast returns `unsupported` with a message
  naming the column and the value. `between` is accepted for integer, float,
  decimal and temporal columns only.
- `contains` and `search` use `contains(lower(display), lower('<text>'))`.
  `search` is an OR over the visible columns (all columns when `columns` is
  null). An empty or whitespace-only search is ignored.
- `columns` is a projection applied when reading, exporting and copying. It
  does not change the view cache. Statistics cover visible columns only.
- Identifiers go through `quote_ident`, values through `quote_literal`. A
  filter or `columns` entry naming an unknown column returns `not_found`.

### View cache

The sort cache becomes a view cache:

- With no sort, filters or search, reads go to the relation directly.
- Otherwise the engine materializes `cache."<id>_vN"` as
  `SELECT * FROM <relation> WHERE <filters and search> ORDER BY <sort>`. The
  cache key is `(sort, filters, search)`. Each relation has at most one view
  cache; the generation check (`install_sort_cache`, renamed
  `install_view_cache`) is unchanged.
- The filtered row count is `count(*)` over the view source.

### Commands

| Command | Change |
|---|---|
| `fetch_rows(id, offset, limit, view)` | `sort` replaced by `view`. |
| `count_rows(id, view) -> number` | New. Rows after filters and search. |
| `relation_stats(id, view)` | Statistics of the visible columns over the filtered rows. |
| `column_histogram(id, column, bins?, view)` | Histogram over the filtered rows. |
| `column_values(id, column, view, prefix?, limit?) -> {value: string \| null, count: number}[]` | New. Most frequent display values for the filter popover, ordered by count descending, then value. Applies search and the filters of other columns, not the column's own filter. `prefix` keeps values whose display text contains it (case-insensitive). Default limit 100. Not cached. |
| `export_relation(id, path, format?, view)` | Filtered rows, visible columns, display order. |
| `copy_relation_tsv(id, view)` | Same; the 200,000-row limit applies to the filtered rows. |

`RelationInfo.row_count` stays the total; the filtered count comes from
`count_rows`.

## Frontend

### Table toolbar

A slim bar above the table on data tabs:

- Search field ("Search… Ctrl+F"). Ctrl+F focuses it; Esc clears it and
  leaves the field. Requests are sent 300 ms after the last keystroke.
  Matches in cells are wrapped in `<mark>` (case-insensitive).
- Chips for active filters (`price: 10–20`, `customer: 3 values`,
  `contains "foo"`, `only NULL`), the search (`"foo"`), and hidden columns
  (`2 hidden columns`). Clicking a filter chip opens that column's filter
  popover; clicking the hidden-columns chip opens the Columns panel; ✕
  removes. "Clear all" appears when there is more than one chip.
- "Columns" button on the right.

The status bar shows `12,340 of 1,000,000 rows` when filtered, and
`loaded X of Y` with Y the filtered count.

### Filter popover

A funnel icon on the right of the header's type row, shown on header hover
and always (accent colour) when the column has a filter. Clicking it opens
the popover (native Popover API, like the stats popover); clicking the rest
of the header still opens statistics.

| Column kind | Controls |
|---|---|
| integer, float, decimal | "from" / "to" inputs, validated as numbers in the frontend. |
| temporal | "from" / "to": `type="date"` for `DATE`, text otherwise; backend errors appear under the field. |
| string, nested, binary, other | "contains" input plus the value list from `column_values` with counts, a filter box for the list, select all / none, and a "showing the 100 most frequent" note when truncated. |
| boolean | `true` / `false` / `NULL` checkboxes with counts. |
| all | NULL mode: all / only NULL / no NULL. |

"Apply" (or Enter) and "Clear". One filter per column: applying replaces it.
How the popover maps to `Filter`:

- range set → `between`; NULL mode "no NULL" with a range is implied (`between`
  excludes NULL).
- values ticked → `in` (with `null` when NULL is ticked).
- "contains" text → `contains` (takes precedence over the value list if both
  are set; the list is a quick way to build `in`).
- NULL mode alone → `is_null` / `not_null`.

### Header context menu

Adds "Filter…", "Hide column", and "Pin to left" / "Unpin". "Copy Column
Name" and "Copy Header Row" stay; the header row copies visible columns only.

### Columns panel

Popover from the toolbar: a search box, then every column with its type icon,
a visibility checkbox and a pin toggle; "Show all" at the top.

### Pinning

Pinned columns move to the front in their original relative order and get
`position: sticky` with a left offset equal to the widths of the pinned
columns before them; the last pinned column has a right-edge shadow. Export
and copy use the same order.

### State

Each session gets `view: { filters, search, hidden, pinned }` next to
`sortStates`. Any change scrolls to the top and requests the first page and
`count_rows` together. After a file reload or a query re-run, filters,
hidden and pinned entries for columns that no longer exist are dropped (as
sort keys already are). The stats popover shows "(filtered)" when the view
has filters or a search.

### Code layout

- `src/lib/view.ts` (pure TypeScript): build a `ViewSpec` from a session,
  chip labels, pruning against current columns, display order with pins,
  popover state ↔ `Filter` mapping.
- `src/lib/components/TableToolbar.svelte`: search, chips, Columns button.
- `src/lib/components/FilterPopover.svelte`.
- `src/lib/components/ColumnsPanel.svelte`.
- `DataTable.svelte` only gains the funnel icon, pinning and highlighting.

## Testing

Rust, against `Engine`:

- each operator on each column kind (integer, float, decimal, date,
  timestamp, string, boolean, list via `in`, NULL);
- AND across filters, OR inside `in`, `in` with `null`;
- search over visible columns, including binary (`0x…`) and nested values;
  empty search ignored;
- `between` with a bound that does not cast; `between` on a string column;
  unknown column;
- `column_values` ignoring the column's own filter, honouring `prefix`,
  limit and ordering;
- view cache created, reused for the same key, replaced for a new key,
  invalidated by generation;
- `count_rows`, stats and histogram over a filtered view;
- export and TSV with filters, hidden columns and pinned order;
- odd column names (spaces, quotes, `select`) in every operator.

Frontend: add Vitest for `src/lib/view.ts` only (chip labels, pruning,
display order, popover ↔ `Filter` mapping, `ViewSpec` building). Components
are checked with `npm run check` and a manual pass on the sample files.
