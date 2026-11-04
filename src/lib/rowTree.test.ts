import {afterEach, describe, expect, it, vi} from 'vitest'
import type {ColumnKind, FieldDetail} from './engine'
import {quoteName, rowTree} from './rowTree'

function field(name: string, patch: Partial<FieldDetail> = {}): FieldDetail {
    return {name, dtype: 'BIGINT', kind: 'integer', text: '1', json: null, hidden: false, ...patch}
}

function nested(name: string, json: string, dtype = 'STRUCT(a BIGINT)'): FieldDetail {
    return field(name, {dtype, kind: 'nested', text: json, json})
}

describe('quoteName', () => {
    it('leaves plain identifiers', () => {
        expect(quoteName('abc_1')).toBe('abc_1')
        expect(quoteName('_x')).toBe('_x')
    })

    it('quotes DuckDB reserved words', () => {
        expect(quoteName('order')).toBe('"order"')
        expect(quoteName('ORDER')).toBe('"ORDER"')
        expect(quoteName('table')).toBe('"table"')
        expect(quoteName('orders')).toBe('orders')
    })

    it('quotes anything else', () => {
        expect(quoteName('a b')).toBe('"a b"')
        expect(quoteName('1a')).toBe('"1a"')
        expect(quoteName('')).toBe('""')
        expect(quoteName('odd "name"')).toBe('"odd ""name"""')
        expect(quoteName('é')).toBe('"é"')
    })
})

describe('rowTree', () => {
    it('makes a leaf of a plain column', () => {
        const [node] = rowTree([field('i')])
        expect(node).toMatchObject({
            key: 'i',
            path: 'i',
            type: 'BIGINT',
            kind: 'number',
            text: '1',
            summary: null,
            children: [],
            more: 0,
            hidden: false,
            copyText: '1',
        })
    })

    it.each<[ColumnKind, string]>([
        ['integer', 'number'],
        ['float', 'number'],
        ['decimal', 'number'],
        ['boolean', 'boolean'],
        ['string', 'string'],
        ['temporal', 'string'],
        ['binary', 'string'],
        ['other', 'string'],
    ])('gives a %s column the kind %s', (kind, expected) => {
        expect(rowTree([field('c', {kind})])[0].kind).toBe(expected)
    })

    it('keeps the column kind at top level only', () => {
        const [plain, st] = rowTree([field('i'), nested('st', '{"a":1}')])
        expect(plain.columnKind).toBe('integer')
        expect(st.columnKind).toBe('nested')
        expect(st.children[0].columnKind).toBeNull()
    })

    it('marks NULL columns', () => {
        const [plain, branch] = rowTree([
            field('i', {text: null}),
            field('st', {dtype: 'STRUCT(a BIGINT)', kind: 'nested', text: null, json: null}),
        ])
        expect(plain).toMatchObject({kind: 'null', text: null, summary: null, children: []})
        expect(branch).toMatchObject({kind: 'null', text: null, summary: null, children: []})
    })

    it('builds struct and list paths', () => {
        const [st] = rowTree([nested('st', '{"a":1,"b":[5,null]}')])
        expect(st.summary).toBe('{2 fields}')
        expect(st.type).toBe('STRUCT(a BIGINT)')
        expect(st.kind).toBe('object')
        expect(st.text).toBeNull()
        const [a, b] = st.children
        expect(a).toMatchObject({key: 'a', path: 'st.a', type: 'number', kind: 'number', text: '1'})
        expect(b).toMatchObject({key: 'b', path: 'st.b', type: 'array', kind: 'array', summary: '[2 items]'})
        expect(b.children[0]).toMatchObject({key: '1', path: 'st.b[1]', text: '5'})
        expect(b.children[1]).toMatchObject({key: '2', path: 'st.b[2]', kind: 'null', text: null})
    })

    it('summarizes by count', () => {
        const [one, three, none, single, empty] = rowTree([
            nested('a', '[1]', 'BIGINT[]'),
            nested('b', '[1,2,3]', 'BIGINT[]'),
            nested('c', '[]', 'BIGINT[]'),
            nested('d', '{"x":1}'),
            nested('e', '{}'),
        ])
        expect(one.summary).toBe('[1 item]')
        expect(three.summary).toBe('[3 items]')
        expect(none.summary).toBe('[0 items]')
        expect(single.summary).toBe('{1 field}')
        expect(empty.summary).toBe('{0 fields}')
    })

    it('uses key syntax for a top-level MAP', () => {
        const [m] = rowTree([nested('m', '{"k":1,"it\'s":2}', 'MAP(VARCHAR, BIGINT)')])
        expect(m.children[0].path).toBe("m['k']")
        expect(m.children[1].path).toBe("m['it''s']")
    })

    it('keeps field syntax below a list of maps', () => {
        const [l] = rowTree([nested('l', '[{"k":1}]', 'MAP(VARCHAR, BIGINT)[]')])
        expect(l.children[0].children[0].path).toBe('l[1].k')
    })

    it('quotes odd names in paths', () => {
        const [odd, st] = rowTree([field('odd "name"'), nested('st', '{"a b":1}')])
        expect(odd.path).toBe('"odd ""name"""')
        expect(st.children[0].path).toBe('st."a b"')
    })

    it('keeps the hidden flag', () => {
        const [shown, hidden] = rowTree([field('a'), nested('b', '[1]', 'BIGINT[]')].map((f, i) => ({...f, hidden: i === 1})))
        expect(shown.hidden).toBe(false)
        expect(hidden.hidden).toBe(true)
        expect(hidden.children[0].hidden).toBe(true)
    })

    it('caps long arrays', () => {
        const items = Array.from({length: 10000}, (_, i) => i)
        const [node] = rowTree([nested('l', JSON.stringify(items), 'BIGINT[]')])
        expect(node.summary).toBe(`[${(10000).toLocaleString()} items]`)
        expect(node.children).toHaveLength(200)
        expect(node.more).toBe(9800)
        expect(node.children[199].path).toBe('l[200]')
    })

    it('caps large maps', () => {
        const entries = Object.fromEntries(Array.from({length: 300}, (_, i) => [`k${i}`, i]))
        const [node] = rowTree([nested('m', JSON.stringify(entries), 'MAP(VARCHAR, BIGINT)')])
        expect(node.children).toHaveLength(200)
        expect(node.more).toBe(100)
    })

    it('copy text is exact', () => {
        const value = 'a\tb\n"c"'
        const [plain, st] = rowTree([
            field('s', {dtype: 'VARCHAR', kind: 'string', text: value}),
            nested('st', JSON.stringify({s: value, n: 9, l: [1, null]})),
        ])
        expect(plain.copyText).toBe(value)
        expect(st.copyText).toBe(JSON.stringify({s: value, n: 9, l: [1, null]}))
        expect(st.children[0].copyText).toBe(value)
        expect(st.children[2].copyText).toBe('[1,null]')
    })

    describe('on a large value', () => {
        afterEach(() => vi.restoreAllMocks())

        it('builds copy text only when asked', () => {
            const stringify = vi.spyOn(JSON, 'stringify')
            const [node] = rowTree([nested('l', '[["a"],["b"]]', 'VARCHAR[][]')])
            expect(stringify).not.toHaveBeenCalled()
            expect(node.copyText).toBe('[["a"],["b"]]')
        })

        it('builds children only when asked, once', () => {
            const parse = rowTree([nested('l', '[[1]]', 'BIGINT[][]')])[0]
            expect(parse.children).toBe(parse.children)
        })
    })

    it('keeps big numbers in nested values', () => {
        const [st] = rowTree([nested('st', '{"big":9007199254740993}')])
        expect(st.children[0].text).toBe('9007199254740993')
        expect(st.copyText).toBe('{"big":9007199254740993}')
    })

    it('shows the display text when the JSON cannot be parsed', () => {
        const [node] = rowTree([field('st', {dtype: 'STRUCT(a BIGINT)', kind: 'nested', text: '{a: 1}', json: '{a: 1}'})])
        expect(node).toMatchObject({kind: 'string', text: '{a: 1}', summary: null, children: [], copyText: '{a: 1}'})
    })
})
