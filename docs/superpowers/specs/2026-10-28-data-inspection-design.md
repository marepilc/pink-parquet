# Data inspection: row inspector, top values, Parquet schema and row groups

Date: 2026-10-28
Branch: `v3`
Status: approved design, pending implementation plan
Builds on: `docs/superpowers/specs/2026-10-28-data-exploration-design.md`

## Goal

Let people look inside the data and the file: a whole row with nested values
expanded, the most frequent values of a column, and what a Parquet file is
made of (schema, encodings, sizes, row groups and their statistics). This is
the second of four feature groups for v3 (after exploration; file workflow
and SQL workflow follow).

### Success criteria

- Selecting a row shows all of its columns in a side panel, with lists,
  structs and maps as an expandable tree whose values and paths can be
  copied. Large integers and decimals keep every digit.
- Arrow keys move through rows while the panel follows.
- The column statistics popover lists the 10 most frequent values of the
  current view, and clicking one filters on it.
- On a Parquet tab the panel shows the physical schema, file metadata,
  key-value metadata and per-row-group statistics.

### Out of scope

- Editing values.
- Showing Parquet page-level detail (page indexes, bloom filters).
- Metadata for formats other than Parquet beyond names and DuckDB types.

## Decisions

| Topic | Decision |
|---|---|
| Row detail placement | Panel on the right of the table, open while browsing rows. |
| Nested values | Tree with expand/collapse, copy value, copy path. |
| Row data source | Engine returns each field's display text plus `to_json` text for nested columns; the frontend parses JSON losslessly (numbers kept as text). |
| Top values | 10 most frequent in the stats popover, with count, percent and bar; click filters. |
| Parquet details | Tabs in the same panel: Row, Schema, Row groups. |

## Engine

### `row_detail(id, view, index) -> RowDetail`

```
RowDetail { index: number, fields: FieldDetail[] }
FieldDetail {
  name, dtype, kind,
  text: string | null      // as the table shows it (display_expr)
  json: string | null      // to_json(col) for nested columns, else null
  hidden: boolean
}
```

- `index` is the 0-based position in the view (after filters, search and
  sort), the same position the table shows. It is read from the view source,
  so it uses the view cache.
- Fields come in display order (the view's `columns`, pinned first), then
  the hidden columns, flagged `hidden`. All columns are returned.
- `json` is set for `nested` columns only; NULL values have `text` and `json`
  null.
- An index at or past the end of the view returns `not_found`.
- `to_json` is DuckDB's: inside nested values a FLOAT is written as its DOUBLE
  value (`1.1` becomes `1.100000023841858`) and a DECIMAL of up to 15 digits
  loses trailing zeros (`1.10` becomes `1.1`). Top-level columns are not
  affected; they show the display text.

### `parquet_details(id) -> ParquetDetails`

Only for file relations whose path ends in `.parquet`; anything else returns
`unsupported`. Read once when the Schema or Row groups tab opens.

```
ParquetDetails {
  file: { created_by, format_version, num_rows, num_row_groups, size }
  key_value: { key, value, length }[]   // value cut to 4,096 characters; length is the full length
  columns: {                             // one per Parquet leaf column
    path,                                // e.g. "info.a"
    physical_type, logical_type,
    compression, encodings,
    compressed_size, uncompressed_size   // summed over row groups
  }[]
  row_groups: {
    id, num_rows, compressed_size, uncompressed_size,
    columns: { path, min, max, null_count, compressed_size, compression }[]
  }[]
}
```

- Built from DuckDB's `parquet_file_metadata`, `parquet_kv_metadata`,
  `parquet_schema` and `parquet_metadata` table functions.
- Statistics the file does not have are `null`, not zero.

### Top values

No new command: the frontend calls `column_values(id, column, view, null, 10)`
and computes "Other" as `rows in view − sum of the 10 counts`.

## Frontend

### Inspector panel

- `InspectorPanel.svelte` sits to the right of the table. It is opened and
  closed with an "Inspector" button in the table toolbar (next to "Columns"),
  opened by double-clicking a row, and closed with Esc while focus is in it.
- Width is set by dragging its left edge: default 380px, minimum 280px,
  maximum 60% of the window. Open/closed and width are app-wide; the
  selected row and the active tab are per tab.
- Tabs: **Row**, **Schema**, **Row groups** (the last only for Parquet).

### Row selection

- Clicking a row selects it (accent background and a left bar). ↑/↓ move
  the selection while the table has focus; the table scrolls to keep it in
  view and loads more rows when needed.
- Any view change (filter, search, sort, hide/pin) clears the selection.

### Row tab

- Header: `Row 1,234 of 12,340` (1-based, view count).
- Tree: top-level nodes are the columns, with type icon, name and value.
  Lists show `[3 items]`, structs and maps `{2 fields}`, and expand with a
  chevron. Nested nodes show their JSON type. Long text wraps. NULL looks as
  in the table.
- Context menu on a node: "Copy value" (JSON text for branches) and
  "Copy path" (`info.a`, `tags[1]`, `"odd name"[0]`; names that are not plain
  identifiers are double-quoted).
- Hidden columns come last, dimmed, labelled "hidden".
- Nothing selected: "Select a row to inspect it".

### Schema tab

- Parquet: table of leaf columns (path, physical and logical type,
  compression, encodings, compressed/uncompressed size and ratio), then file
  metadata, then key-value metadata as collapsible entries (cut values show
  their full length).
- Other relations: name, DuckDB type and kind from `RelationInfo.columns`.

### Row groups tab

- One line per row group: id, rows, compressed and uncompressed size.
  Expanding a group shows a table of its columns: min, max, NULL count,
  size, compression.

### Top values

- "Top values" section in the stats popover, under the statistics: up to 10
  values with count, percent of the view and a bar, then "Other: N" when
  there are more.
- Clicking a value sets an `in` filter on it, or adds it to the column's
  existing `in` filter.
- When every listed value has count 1: "All values are unique" instead of
  the list.

### Code layout

- Engine: `src-tauri/src/engine/inspect.rs` (`row_detail`),
  `src-tauri/src/engine/parquet_details.rs` (`parquet_details`), two commands
  in `commands/data.rs`.
- Pure TypeScript with Vitest: `src/lib/json.ts` (lossless JSON parser that
  keeps numbers as text), `src/lib/rowTree.ts` (fields to tree nodes,
  summaries, copy paths).
- Components: `InspectorPanel.svelte`, `RowTree.svelte`, `SchemaView.svelte`,
  `RowGroupsView.svelte`; `DataTable.svelte` gains selection, keyboard
  navigation and the Top values section.
- State: panel open/width in the store; `selectedRow` and `inspectorTab` on
  the session next to `view`.

## Testing

Rust, against `Engine`:

- `row_detail`: index in a filtered and sorted view; display order with
  hidden columns last; JSON for list, struct, map and a list inside a
  struct; NULL at top level and inside a struct; binary as `0x…`; odd column
  names; index out of range → `not_found`; new data after the file changes.
- `parquet_details`: fixture with several row groups (≥ 2,048 rows each);
  nested column split into leaves; per-group min/max/NULL count;
  key-value metadata including a value over the cut length; `unsupported`
  for CSV and query results.

Vitest:

- `json.ts`: integers above 2^53, fractions, exponents, escapes and Unicode
  in strings, empty objects and arrays, malformed input.
- `rowTree.ts`: summaries, copy paths with odd names and indexes, hidden
  columns last.

Manual pass on `big.parquet`: select rows, arrow keys, expand `info` and
`tags`, copy path, Schema and Row groups tabs, Top values with a click.
