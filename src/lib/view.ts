import type {ColumnInfo, Filter, SortKey, ViewSpec} from '$lib/engine'

// Per-tab view state (filters, search, hidden and pinned columns) and the
// pure helpers that turn it into a ViewSpec and into UI labels.

export interface ViewState {
    filters: Filter[]
    search: string
    hidden: string[]
    pinned: string[]
}

export function emptyViewState(): ViewState {
    return {filters: [], search: '', hidden: [], pinned: []}
}

/** Visible columns: hidden ones removed, pinned ones first, both in original order. */
export function displayColumns(columns: ColumnInfo[], state: ViewState): ColumnInfo[] {
    const visible = columns.filter((c) => !state.hidden.includes(c.name))
    const pinned = visible.filter((c) => state.pinned.includes(c.name))
    if (pinned.length === 0) return visible
    return [...pinned, ...visible.filter((c) => !state.pinned.includes(c.name))]
}

export function buildViewSpec(columns: ColumnInfo[], sort: SortKey[], state: ViewState): ViewSpec {
    const search = state.search.trim()
    const reshaped = state.hidden.length > 0 || state.pinned.length > 0
    return {
        sort,
        filters: state.filters,
        search: search || null,
        columns: reshaped ? displayColumns(columns, state).map((c) => c.name) : null,
    }
}

/**
 * Adds a value to the column's `in` filter; any other filter on the column is
 * replaced. Returns `state` itself when the value is already there.
 */
export function addValueFilter(state: ViewState, column: string, value: string | null): ViewState {
    const existing = state.filters.find((f) => f.column === column)
    if (existing?.op === 'in' && existing.values.includes(value)) return state
    const values = existing?.op === 'in' ? [...existing.values, value] : [value]
    const next: Filter = {column, op: 'in', values}
    return {
        ...state,
        filters: existing ? state.filters.map((f) => (f === existing ? next : f)) : [...state.filters, next],
    }
}

const RANGE_KINDS: ColumnInfo['kind'][] = ['integer', 'float', 'decimal', 'temporal']

/** Whether a column takes a from/to range filter. */
export function isRangeKind(column: ColumnInfo): boolean {
    return RANGE_KINDS.includes(column.kind)
}

/**
 * Fits the view to new columns: drops entries for columns that no longer
 * exist, range filters on columns that are no longer numeric or temporal,
 * and a hidden list that would hide every column.
 */
export function pruneViewState(state: ViewState, columns: ColumnInfo[]): ViewState {
    const byName = new Map(columns.map((c) => [c.name, c]))
    const hidden = state.hidden.filter((n) => byName.has(n))
    return {
        filters: state.filters.filter((f) => {
            const column = byName.get(f.column)
            return column !== undefined && (f.op !== 'between' || isRangeKind(column))
        }),
        search: state.search,
        hidden: hidden.length < columns.length ? hidden : [],
        pinned: state.pinned.filter((n) => byName.has(n)),
    }
}

/** True when the rows are narrowed (filters or search), not just reshaped. */
export function isFiltered(state: ViewState): boolean {
    return state.filters.length > 0 || state.search.trim() !== ''
}

/** "12,340 of 1,000,000 rows and 5 of 8 columns", or null when nothing is left out. */
export function narrowedSummary(
    rows: number,
    totalRows: number,
    columns: number,
    totalColumns: number,
): string | null {
    const n = (v: number) => v.toLocaleString('en-US')
    const parts: string[] = []
    if (rows < totalRows) parts.push(`${n(rows)} of ${n(totalRows)} rows`)
    if (columns < totalColumns) parts.push(`${n(columns)} of ${n(totalColumns)} columns`)
    return parts.length > 0 ? parts.join(' and ') : null
}

export function chipLabel(filter: Filter): string {
    const name = filter.column
    switch (filter.op) {
        case 'between':
            if (filter.min !== undefined && filter.max !== undefined) return `${name}: ${filter.min}–${filter.max}`
            if (filter.min !== undefined) return `${name}: ≥ ${filter.min}`
            return `${name}: ≤ ${filter.max ?? ''}`
        case 'in':
            if (filter.values.length === 1) return `${name}: ${filter.values[0] ?? 'NULL'}`
            return `${name}: ${filter.values.length} values`
        case 'contains':
            return `${name}: contains "${filter.text}"`
        case 'is_null':
            return `${name}: only NULL`
        case 'not_null':
            return `${name}: no NULL`
    }
}

export function hiddenChipLabel(n: number): string {
    return n === 1 ? '1 hidden column' : `${n} hidden columns`
}

export function searchChipLabel(text: string): string {
    return `"${text.trim()}"`
}

/** Editable state of the filter popover. `values: null` means no value list selection. */
export interface FilterDraft {
    min: string
    max: string
    values: (string | null)[] | null
    contains: string
    nullMode: 'all' | 'only' | 'none'
}

export function draftFromFilter(filter?: Filter): FilterDraft {
    const draft: FilterDraft = {min: '', max: '', values: null, contains: '', nullMode: 'all'}
    switch (filter?.op) {
        case 'between':
            draft.min = filter.min ?? ''
            draft.max = filter.max ?? ''
            break
        case 'in':
            draft.values = [...filter.values]
            break
        case 'contains':
            draft.contains = filter.text
            break
        case 'is_null':
            draft.nullMode = 'only'
            break
        case 'not_null':
            draft.nullMode = 'none'
            break
    }
    return draft
}

/**
 * The filter a draft stands for, or null when it filters nothing.
 * Precedence: contains text, then ticked values, then range, then NULL mode.
 */
export function filterFromDraft(column: string, draft: FilterDraft): Filter | null {
    if (draft.contains.trim() !== '') return {column, op: 'contains', text: draft.contains}
    if (draft.values !== null) return {column, op: 'in', values: [...draft.values]}
    const min = draft.min.trim()
    const max = draft.max.trim()
    if (min || max) {
        return {column, op: 'between', ...(min ? {min} : {}), ...(max ? {max} : {})}
    }
    if (draft.nullMode === 'only') return {column, op: 'is_null'}
    if (draft.nullMode === 'none') return {column, op: 'not_null'}
    return null
}

/** Splits `text` into parts that do and do not contain `term` (case-insensitive). */
export function splitMatches(text: string, term: string): {text: string; match: boolean}[] {
    const needle = term.trim().toLowerCase()
    if (!needle) return [{text, match: false}]
    const haystack = text.toLowerCase()
    // Lower-casing can change the length of some characters; offsets would drift.
    if (haystack.length !== text.length) return [{text, match: false}]
    const parts: {text: string; match: boolean}[] = []
    let at = 0
    for (let i = haystack.indexOf(needle); i !== -1; i = haystack.indexOf(needle, at)) {
        if (i > at) parts.push({text: text.slice(at, i), match: false})
        parts.push({text: text.slice(i, i + needle.length), match: true})
        at = i + needle.length
    }
    if (at < text.length) parts.push({text: text.slice(at), match: false})
    return parts
}
