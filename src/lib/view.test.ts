import {describe, expect, it} from 'vitest'
import type {ColumnInfo, Filter} from '$lib/engine'
import {
    addValueFilter,
    buildViewSpec,
    chipLabel,
    displayColumns,
    draftFromFilter,
    emptyViewState,
    filterFromDraft,
    hiddenChipLabel,
    isFiltered,
    narrowedSummary,
    pruneViewState,
    searchChipLabel,
    splitMatches,
    type FilterDraft,
    type ViewState,
} from './view'

const col = (name: string, kind: ColumnInfo['kind'] = 'string'): ColumnInfo => ({name, dtype: 'VARCHAR', kind})
const columns = [col('id', 'integer'), col('price', 'float'), col('customer'), col('day', 'temporal')]

function state(patch: Partial<ViewState>): ViewState {
    return {...emptyViewState(), ...patch}
}

function draft(patch: Partial<FilterDraft>): FilterDraft {
    return {...draftFromFilter(), ...patch}
}

describe('chip labels', () => {
    it('labels every filter kind', () => {
        expect(chipLabel({column: 'price', op: 'between', min: '10', max: '20'})).toBe('price: 10–20')
        expect(chipLabel({column: 'price', op: 'between', min: '10'})).toBe('price: ≥ 10')
        expect(chipLabel({column: 'price', op: 'between', max: '20'})).toBe('price: ≤ 20')
        expect(chipLabel({column: 'customer', op: 'in', values: ['a', 'b', null]})).toBe('customer: 3 values')
        expect(chipLabel({column: 'customer', op: 'in', values: ['customer_1']})).toBe('customer: customer_1')
        expect(chipLabel({column: 'customer', op: 'in', values: [null]})).toBe('customer: NULL')
        expect(chipLabel({column: 'name', op: 'contains', text: 'foo'})).toBe('name: contains "foo"')
        expect(chipLabel({column: 'name', op: 'is_null'})).toBe('name: only NULL')
        expect(chipLabel({column: 'name', op: 'not_null'})).toBe('name: no NULL')
    })

    it('labels search and hidden columns', () => {
        expect(searchChipLabel('foo')).toBe('"foo"')
        expect(hiddenChipLabel(1)).toBe('1 hidden column')
        expect(hiddenChipLabel(2)).toBe('2 hidden columns')
    })
})

describe('displayColumns', () => {
    it('removes hidden columns and moves pinned ones first in original order', () => {
        const shown = displayColumns(columns, state({hidden: ['price'], pinned: ['day', 'customer']}))
        expect(shown.map((c) => c.name)).toEqual(['customer', 'day', 'id'])
    })

    it('keeps all columns by default', () => {
        expect(displayColumns(columns, emptyViewState())).toEqual(columns)
    })
})

describe('buildViewSpec', () => {
    const sort = [{column: 'id', ascending: false}]

    it('sends null columns when nothing is hidden or pinned', () => {
        const filters: Filter[] = [{column: 'id', op: 'is_null'}]
        expect(buildViewSpec(columns, sort, state({filters, search: '  '}))).toEqual({
            sort,
            filters,
            search: null,
            columns: null,
        })
    })

    it('sends display order and the trimmed search', () => {
        const spec = buildViewSpec(columns, [], state({search: ' foo ', hidden: ['id'], pinned: ['day']}))
        expect(spec.search).toBe('foo')
        expect(spec.columns).toEqual(['day', 'price', 'customer'])
    })
})

describe('pruneViewState', () => {
    it('drops entries for columns that no longer exist', () => {
        const pruned = pruneViewState(
            state({
                filters: [
                    {column: 'gone', op: 'is_null'},
                    {column: 'id', op: 'not_null'},
                ],
                search: 'x',
                hidden: ['gone', 'price'],
                pinned: ['gone', 'day'],
            }),
            columns,
        )
        expect(pruned).toEqual(
            state({filters: [{column: 'id', op: 'not_null'}], search: 'x', hidden: ['price'], pinned: ['day']}),
        )
    })
})

describe('pruneViewState after a type change', () => {
    it('drops range filters on columns that are no longer numeric or temporal', () => {
        const filters: Filter[] = [
            {column: 'customer', op: 'between', min: '1'},
            {column: 'price', op: 'between', max: '5'},
            {column: 'customer', op: 'contains', text: 'a'},
        ]
        expect(pruneViewState(state({filters}), columns).filters).toEqual([filters[1], filters[2]])
    })

    it('shows all columns when every remaining column would be hidden', () => {
        const pruned = pruneViewState(state({hidden: ['id', 'price', 'customer', 'day']}), columns)
        expect(pruned.hidden).toEqual([])
    })
})

describe('isFiltered', () => {
    it('is true for filters or a non-blank search', () => {
        expect(isFiltered(emptyViewState())).toBe(false)
        expect(isFiltered(state({search: '  ', hidden: ['id']}))).toBe(false)
        expect(isFiltered(state({search: 'a'}))).toBe(true)
        expect(isFiltered(state({filters: [{column: 'id', op: 'is_null'}]}))).toBe(true)
    })
})

describe('filter drafts', () => {
    const roundTrip: Filter[] = [
        {column: 'c', op: 'between', min: '1', max: '2'},
        {column: 'c', op: 'between', min: '1'},
        {column: 'c', op: 'in', values: ['a', null]},
        {column: 'c', op: 'contains', text: 'foo'},
        {column: 'c', op: 'is_null'},
        {column: 'c', op: 'not_null'},
    ]

    it.each(roundTrip)('round-trips $op', (filter) => {
        expect(filterFromDraft('c', draftFromFilter(filter))).toEqual(filter)
    })

    it('starts empty and an empty draft clears the filter', () => {
        expect(draftFromFilter()).toEqual({min: '', max: '', values: null, contains: '', nullMode: 'all'})
        expect(filterFromDraft('c', draftFromFilter())).toBeNull()
    })

    it('prefers contains, then values, then range, then NULL mode', () => {
        const full = draft({min: '1', values: ['a'], contains: 'x', nullMode: 'only'})
        expect(filterFromDraft('c', full)).toEqual({column: 'c', op: 'contains', text: 'x'})
        expect(filterFromDraft('c', {...full, contains: ''})).toEqual({column: 'c', op: 'in', values: ['a']})
        expect(filterFromDraft('c', {...full, contains: '', values: null})).toEqual({
            column: 'c',
            op: 'between',
            min: '1',
        })
        expect(filterFromDraft('c', draft({nullMode: 'none'}))).toEqual({column: 'c', op: 'not_null'})
    })

    it('ignores a whitespace-only contains text but keeps spaces in a real one', () => {
        expect(filterFromDraft('c', draft({contains: '   '}))).toBeNull()
        expect(filterFromDraft('c', draft({contains: ' a b'}))).toEqual({column: 'c', op: 'contains', text: ' a b'})
    })

    it('trims range bounds and drops blank ones', () => {
        expect(filterFromDraft('c', draft({min: ' ', max: ' 5 '}))).toEqual({column: 'c', op: 'between', max: '5'})
    })
})

describe('splitMatches', () => {
    it('splits case-insensitively', () => {
        expect(splitMatches('Customer_12', 'cust')).toEqual([
            {text: 'Cust', match: true},
            {text: 'omer_12', match: false},
        ])
        expect(splitMatches('aXa', 'a')).toEqual([
            {text: 'a', match: true},
            {text: 'X', match: false},
            {text: 'a', match: true},
        ])
    })

    it('returns one plain part for a blank term', () => {
        expect(splitMatches('abc', '  ')).toEqual([{text: 'abc', match: false}])
    })
})

describe('narrowedSummary', () => {
    it('describes what a view leaves out', () => {
        expect(narrowedSummary(12340, 1000000, 5, 8)).toBe('12,340 of 1,000,000 rows and 5 of 8 columns')
        expect(narrowedSummary(12340, 1000000, 8, 8)).toBe('12,340 of 1,000,000 rows')
        expect(narrowedSummary(10, 10, 5, 8)).toBe('5 of 8 columns')
        expect(narrowedSummary(10, 10, 8, 8)).toBeNull()
    })
})

describe('addValueFilter', () => {
    it('starts an in filter', () => {
        const next = addValueFilter(emptyViewState(), 'customer', 'a')
        expect(next.filters).toEqual([{column: 'customer', op: 'in', values: ['a']}])
    })

    it('adds to an existing in filter', () => {
        const start = state({filters: [{column: 'customer', op: 'in', values: ['a']}]})
        expect(addValueFilter(start, 'customer', 'b').filters).toEqual([
            {column: 'customer', op: 'in', values: ['a', 'b']},
        ])
    })

    it('leaves a value that is already there', () => {
        const start = state({filters: [{column: 'customer', op: 'in', values: ['a', null]}]})
        expect(addValueFilter(start, 'customer', 'a')).toBe(start)
        expect(addValueFilter(start, 'customer', null)).toBe(start)
    })

    it('replaces another kind of filter on the column', () => {
        const start = state({filters: [{column: 'price', op: 'between', min: '1', max: '2'}]})
        expect(addValueFilter(start, 'price', '5').filters).toEqual([{column: 'price', op: 'in', values: ['5']}])
    })

    it('takes a NULL value', () => {
        expect(addValueFilter(emptyViewState(), 'customer', null).filters).toEqual([
            {column: 'customer', op: 'in', values: [null]},
        ])
    })

    it('keeps the other filters and their order', () => {
        const other: Filter = {column: 'id', op: 'not_null'}
        const start = state({filters: [{column: 'customer', op: 'is_null'}, other]})
        expect(addValueFilter(start, 'customer', 'a').filters).toEqual([
            {column: 'customer', op: 'in', values: ['a']},
            other,
        ])
    })
})
