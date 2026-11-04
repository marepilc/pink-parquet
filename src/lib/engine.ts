import {invoke} from '@tauri-apps/api/core'

// Typed wrappers for the backend data engine. All data-related invoke calls
// go through this module.

export type ColumnKind =
    | 'integer'
    | 'float'
    | 'decimal'
    | 'string'
    | 'boolean'
    | 'temporal'
    | 'binary'
    | 'nested'
    | 'other'

export interface ColumnInfo {
    name: string
    dtype: string
    kind: ColumnKind
}

export interface FileMeta {
    path: string
    file_name: string
    size: number
    created: string | null
    modified: string | null
    row_groups: number | null
    compression: string | null
}

export interface RelationInfo {
    id: string
    name: string
    kind: 'file' | 'query'
    columns: ColumnInfo[]
    row_count: number
    null_count: number | null
    file_meta: FileMeta | null
}

export type Row = (string | null)[]

export interface SortKey {
    column: string
    ascending: boolean
}

export type Filter =
    | {column: string; op: 'between'; min?: string; max?: string}
    | {column: string; op: 'in'; values: (string | null)[]}
    | {column: string; op: 'contains'; text: string}
    | {column: string; op: 'is_null'}
    | {column: string; op: 'not_null'}

/** What a data read shows: order, filters (AND), search and visible columns. */
export interface ViewSpec {
    sort: SortKey[]
    filters: Filter[]
    search: string | null
    columns: string[] | null
}

export interface EngineError {
    kind: 'sql' | 'io' | 'unsupported' | 'not_found' | 'cancelled'
    message: string
}

export interface QueryTarget {
    id?: string
    name?: string
}

export interface HistogramData {
    bins: number[]
    counts: number[]
    min: number
    max: number
}

export type ColumnStats = Record<string, number>

export interface FileChangedPayload {
    path: string
    relation_ids: string[]
}

export const SUPPORTED_EXTENSIONS = ['parquet', 'csv', 'tsv', 'json', 'jsonl', 'ndjson']

export function isSupportedDataFile(path: string): boolean {
    const ext = path.split('.').pop()?.toLowerCase() || ''
    return SUPPORTED_EXTENSIONS.includes(ext)
}

export function isEngineError(e: unknown): e is EngineError {
    return typeof e === 'object' && e !== null && 'kind' in e && 'message' in e
}

export function errorMessage(e: unknown): string {
    return isEngineError(e) ? e.message : String(e)
}

export function openFile(path: string) {
    return invoke<RelationInfo>('open_file', {path})
}

export function runQuery(sql: string, runId: string, target?: QueryTarget) {
    return invoke<RelationInfo>('run_query', {sql, runId, target: target ?? null})
}

export function cancelQuery(runId: string) {
    return invoke<void>('cancel_query', {runId})
}

export function describeRelation(id: string) {
    return invoke<RelationInfo>('describe_relation', {id})
}

export function renameRelation(id: string, name: string) {
    return invoke<RelationInfo>('rename_relation', {id, name})
}

export function closeRelation(id: string) {
    return invoke<void>('close_relation', {id})
}

export function fetchRows(id: string, offset: number, limit: number, view: ViewSpec) {
    return invoke<Row[]>('fetch_rows', {id, offset, limit, view})
}

/** Rows left after the view's filters and search. */
export function countRows(id: string, view: ViewSpec) {
    return invoke<number>('count_rows', {id, view})
}

/** Statistics of the view's visible columns over its rows. */
export function relationStats(id: string, view: ViewSpec) {
    return invoke<Record<string, ColumnStats>>('relation_stats', {id, view})
}

export function columnHistogram(id: string, column: string, bins: number | undefined, view: ViewSpec) {
    return invoke<HistogramData>('column_histogram', {id, column, bins: bins ?? null, view})
}

export interface ValueCount {
    value: string | null
    count: number
}

/** Most frequent display values of a column, ignoring the column's own filter. */
export function columnValues(id: string, column: string, view: ViewSpec, prefix?: string, limit?: number) {
    return invoke<ValueCount[]>('column_values', {id, column, view, prefix: prefix ?? null, limit: limit ?? null})
}

export interface FieldDetail {
    name: string
    dtype: string
    kind: ColumnKind
    /** As the table shows it; null is NULL. */
    text: string | null
    /** `to_json` text of a nested value. */
    json: string | null
    hidden: boolean
}

export interface RowDetail {
    index: number
    fields: FieldDetail[]
}

/** The row at `index` of the view: visible columns in display order, then the hidden ones. */
export function rowDetail(id: string, view: ViewSpec, index: number) {
    return invoke<RowDetail>('row_detail', {id, view, index})
}

export interface ParquetFile {
    created_by: string | null
    format_version: number | null
    num_rows: number
    num_row_groups: number
    size: number
}

export interface KeyValue {
    key: string
    /** Cut to 4,096 characters; `length` is the whole value's. */
    value: string
    length: number
}

export interface ParquetColumn {
    path: string
    physical_type: string | null
    logical_type: string | null
    compression: string
    encodings: string
    compressed_size: number
    uncompressed_size: number
}

export interface RowGroupColumn {
    path: string
    min: string | null
    max: string | null
    null_count: number | null
    compressed_size: number
    compression: string | null
}

export interface RowGroup {
    id: number
    num_rows: number
    compressed_size: number
    uncompressed_size: number
    columns: RowGroupColumn[]
}

export interface ParquetDetails {
    file: ParquetFile
    key_value: KeyValue[]
    columns: ParquetColumn[]
    row_groups: RowGroup[]
}

/** Schema, file metadata and row groups of a Parquet file relation. */
export function parquetDetails(id: string) {
    return invoke<ParquetDetails>('parquet_details', {id})
}

export const EXPORT_EXTENSIONS = ['parquet', 'csv', 'tsv', 'json']

/** Writes the view's rows and visible columns to `path`; the format follows the file extension. */
export function exportRelation(id: string, path: string, view: ViewSpec) {
    return invoke<void>('export_relation', {id, path, format: null, view})
}

/** Files the OS asked to open before the frontend was listening. */
export function takeOpenFiles() {
    return invoke<string[]>('take_open_files')
}

export function copyRelationTsv(id: string, view: ViewSpec) {
    return invoke<string>('copy_relation_tsv', {id, view})
}

/** Drops every relation; called once when the frontend starts. */
export function resetEngine() {
    return invoke<void>('reset_engine')
}
