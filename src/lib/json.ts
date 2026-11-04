// JSON parser that keeps numbers as text, so integers above 2^53 and long
// decimals keep every digit. Also takes the NaN and Infinity DuckDB writes.

export type JsonValue =
    | {type: 'null'}
    | {type: 'boolean'; value: boolean}
    | {type: 'number'; text: string}
    | {type: 'string'; value: string}
    | {type: 'array'; items: JsonValue[]}
    | {type: 'object'; entries: [string, JsonValue][]}

const LITERALS: [string, JsonValue][] = [
    ['null', {type: 'null'}],
    ['true', {type: 'boolean', value: true}],
    ['false', {type: 'boolean', value: false}],
]

const NUMBER = /-?(?:Infinity|(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?)|NaN/y
const ESCAPES: Record<string, string> = {
    '"': '"',
    '\\': '\\',
    '/': '/',
    b: '\b',
    f: '\f',
    n: '\n',
    r: '\r',
    t: '\t',
}

export function parseJson(text: string): JsonValue {
    let at = 0

    const fail = (): never => {
        throw new SyntaxError(`Invalid JSON at position ${at}`)
    }

    const skipSpace = () => {
        while (' \t\n\r'.includes(text[at] ?? '-')) at++
    }

    const parseString = (): string => {
        at++
        let out = ''
        while (true) {
            const start = at
            while (at < text.length && text[at] !== '"' && text[at] !== '\\') at++
            out += text.slice(start, at)
            if (at >= text.length) fail()
            if (text[at++] === '"') return out
            const escape = text[at++]
            if (escape === 'u') {
                const hex = text.slice(at, at + 4)
                if (!/^[0-9a-fA-F]{4}$/.test(hex)) fail()
                out += String.fromCharCode(parseInt(hex, 16))
                at += 4
            } else if (escape in ESCAPES) {
                out += ESCAPES[escape]
            } else {
                fail()
            }
        }
    }

    const parseValue = (): JsonValue => {
        skipSpace()
        const ch = text[at]
        if (ch === '{') {
            at++
            const entries: [string, JsonValue][] = []
            skipSpace()
            if (text[at] === '}') {
                at++
                return {type: 'object', entries}
            }
            while (true) {
                skipSpace()
                if (text[at] !== '"') fail()
                const key = parseString()
                skipSpace()
                if (text[at++] !== ':') fail()
                entries.push([key, parseValue()])
                skipSpace()
                const next = text[at++]
                if (next === '}') return {type: 'object', entries}
                if (next !== ',') fail()
            }
        }
        if (ch === '[') {
            at++
            const items: JsonValue[] = []
            skipSpace()
            if (text[at] === ']') {
                at++
                return {type: 'array', items}
            }
            while (true) {
                items.push(parseValue())
                skipSpace()
                const next = text[at++]
                if (next === ']') return {type: 'array', items}
                if (next !== ',') fail()
            }
        }
        if (ch === '"') return {type: 'string', value: parseString()}
        for (const [word, value] of LITERALS) {
            if (text.startsWith(word, at)) {
                at += word.length
                return value
            }
        }
        NUMBER.lastIndex = at
        const match = NUMBER.exec(text)
        if (!match) return fail()
        at += match[0].length
        return {type: 'number', text: match[0]}
    }

    const value = parseValue()
    skipSpace()
    if (at < text.length) fail()
    return value
}

/** Compact JSON text; numbers come out exactly as they were written. */
export function stringifyJson(value: JsonValue): string {
    switch (value.type) {
        case 'null':
            return 'null'
        case 'boolean':
            return String(value.value)
        case 'number':
            return value.text
        case 'string':
            return JSON.stringify(value.value)
        case 'array':
            return `[${value.items.map(stringifyJson).join(',')}]`
        case 'object':
            return `{${value.entries.map(([k, v]) => `${JSON.stringify(k)}:${stringifyJson(v)}`).join(',')}}`
    }
}
