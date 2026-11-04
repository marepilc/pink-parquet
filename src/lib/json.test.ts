import {describe, expect, it} from 'vitest'
import {parseJson, stringifyJson} from './json'

describe('parseJson', () => {
    it('keeps numbers as written', () => {
        expect(parseJson('9007199254740993')).toEqual({type: 'number', text: '9007199254740993'})
        expect(parseJson('-1.5e-3')).toEqual({type: 'number', text: '-1.5e-3'})
        expect(parseJson('12345678901234567890123.123456789')).toEqual({
            type: 'number',
            text: '12345678901234567890123.123456789',
        })
    })

    it('accepts the non-finite numbers DuckDB writes', () => {
        const parsed = parseJson('[NaN,Infinity,-Infinity]')
        expect(parsed).toEqual({
            type: 'array',
            items: [
                {type: 'number', text: 'NaN'},
                {type: 'number', text: 'Infinity'},
                {type: 'number', text: '-Infinity'},
            ],
        })
    })

    it('decodes strings', () => {
        expect(parseJson('"a\\nb\\t\\"c\\"\\\\"')).toEqual({type: 'string', value: 'a\nb\t"c"\\'})
        expect(parseJson('"\\u00e9"')).toEqual({type: 'string', value: 'é'})
        expect(parseJson('"é"')).toEqual({type: 'string', value: 'é'})
        expect(parseJson('"\\ud83d\\ude00"')).toEqual({type: 'string', value: '😀'})
        expect(parseJson('"\\/\\b\\f\\r"')).toEqual({type: 'string', value: '/\b\f\r'})
    })

    it('parses literals and empty containers', () => {
        expect(parseJson('null')).toEqual({type: 'null'})
        expect(parseJson('true')).toEqual({type: 'boolean', value: true})
        expect(parseJson('false')).toEqual({type: 'boolean', value: false})
        expect(parseJson('{}')).toEqual({type: 'object', entries: []})
        expect(parseJson('[]')).toEqual({type: 'array', items: []})
        expect(parseJson(' [ 1 , { "a" : null } ] ')).toEqual({
            type: 'array',
            items: [
                {type: 'number', text: '1'},
                {type: 'object', entries: [['a', {type: 'null'}]]},
            ],
        })
    })

    it('keeps key order', () => {
        const parsed = parseJson('{"b":1,"a":2,"1":3}')
        if (parsed.type !== 'object') throw new Error('expected an object')
        expect(parsed.entries.map(([k]) => k)).toEqual(['b', 'a', '1'])
    })

    it.each(['', '{"a":}', '[1,', '[1,]', '{"a":1,}', '{a:1}', '1 2', '"open', '01', '1.', 'nul', '"\\x"', '"\\u12"'])(
        'throws on %s',
        (text) => {
            expect(() => parseJson(text)).toThrow(SyntaxError)
        },
    )
})

describe('stringifyJson', () => {
    it('round-trips compact JSON', () => {
        const text = '{"a":[1,null,true],"b":"q\\""}'
        expect(stringifyJson(parseJson(text))).toBe(text)
    })

    it('writes numbers verbatim', () => {
        const text = '[9007199254740993,1.50,-1e3,NaN]'
        expect(stringifyJson(parseJson(text))).toBe(text)
    })
})
