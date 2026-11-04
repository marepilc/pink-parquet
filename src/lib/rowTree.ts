// Turns a row's fields into the tree the inspector shows.

import type {ColumnKind, FieldDetail} from './engine'
import {parseJson, stringifyJson, type JsonValue} from './json'

/** Children rendered per branch; the rest are counted in `more`. */
const MAX_CHILDREN = 200

/** From `duckdb_keywords()`: these cannot be used unquoted as column names. */
const RESERVED_WORDS = new Set(
    `all analyse analyze and any array as asc asymmetric both case cast check collate column constraint create
    default deferrable desc describe distinct do else end except false fetch for foreign from group having in
    initially intersect into lambda lateral leading limit not null offset on only or order pivot pivot_longer
    pivot_wider placing primary qualify references returning select show some summarize symmetric table then to
    trailing true union unique unpivot using variadic when where window with`.split(/\s+/),
)

export interface TreeNode {
    key: string
    /** Where the value is, in DuckDB SQL. */
    path: string
    /** The DuckDB type at top level, the JSON type below. */
    type: string
    kind: JsonValue['type']
    /** The column's kind at top level, for its icon; null below. */
    columnKind: ColumnKind | null
    /** Leaf value; null for NULL and for branches. */
    text: string | null
    summary: string | null
    children: TreeNode[]
    /** Children not shown. */
    more: number
    hidden: boolean
    copyText: string
}

type NodeBase = Pick<TreeNode, 'key' | 'path' | 'type' | 'columnKind' | 'hidden'>

/** The name as written in SQL: double-quoted unless it is a plain, unreserved identifier. */
export function quoteName(name: string): string {
    const plain = /^[A-Za-z_][A-Za-z0-9_]*$/.test(name) && !RESERVED_WORDS.has(name.toLowerCase())
    return plain ? name : `"${name.replaceAll('"', '""')}"`
}

function counted(count: number, singular: string): string {
    return `${count.toLocaleString()} ${singular}${count === 1 ? '' : 's'}`
}

function leafText(value: JsonValue): string | null {
    switch (value.type) {
        case 'boolean':
            return String(value.value)
        case 'number':
            return value.text
        case 'string':
            return value.value
        default:
            return null
    }
}

function childNodes(
    value: Extract<JsonValue, {type: 'array' | 'object'}>,
    base: NodeBase,
    childPath: (key: string) => string,
): TreeNode[] {
    const entries: [string, JsonValue, string][] =
        value.type === 'array'
            ? value.items.slice(0, MAX_CHILDREN).map((item, i) => [String(i + 1), item, `${base.path}[${i + 1}]`])
            : value.entries.slice(0, MAX_CHILDREN).map(([key, item]) => [key, item, childPath(key)])
    return entries.map(([key, item, path]) =>
        valueNode(item, {key, path, type: item.type, columnKind: null, hidden: base.hidden}),
    )
}

/** Children and copy text are built when first asked for: most branches stay closed. */
function branchNode(
    value: Extract<JsonValue, {type: 'array' | 'object'}>,
    base: NodeBase,
    childPath: (key: string) => string,
): TreeNode {
    const count = value.type === 'array' ? value.items.length : value.entries.length
    let children: TreeNode[] | null = null
    let copyText: string | null = null
    return {
        ...base,
        kind: value.type,
        text: null,
        summary: value.type === 'array' ? `[${counted(count, 'item')}]` : `{${counted(count, 'field')}}`,
        more: Math.max(0, count - MAX_CHILDREN),
        get children() {
            children ??= childNodes(value, base, childPath)
            return children
        },
        get copyText() {
            copyText ??= stringifyJson(value)
            return copyText
        },
    }
}

function valueNode(value: JsonValue, base: NodeBase): TreeNode {
    if (value.type === 'array' || value.type === 'object') {
        return branchNode(value, base, (key) => `${base.path}.${quoteName(key)}`)
    }
    return leafNode(base, value.type, leafText(value))
}

function leafNode(base: NodeBase, kind: JsonValue['type'], text: string | null): TreeNode {
    return {...base, kind, text, summary: null, children: [], more: 0, copyText: text ?? 'NULL'}
}

function leafKind(kind: ColumnKind): JsonValue['type'] {
    if (kind === 'integer' || kind === 'float' || kind === 'decimal') return 'number'
    return kind === 'boolean' ? 'boolean' : 'string'
}

function fieldNode(field: FieldDetail): TreeNode {
    const path = quoteName(field.name)
    const base = {key: field.name, path, type: field.dtype, columnKind: field.kind, hidden: field.hidden}
    if (field.text === null) return leafNode(base, 'null', null)
    if (field.json !== null) {
        let value: JsonValue | null = null
        try {
            value = parseJson(field.json)
        } catch {
            // Fall back to the text the table shows.
        }
        if (value?.type === 'object' && /^MAP\b/i.test(field.dtype)) {
            return branchNode(value, base, (key) => `${path}['${key.replaceAll("'", "''")}']`)
        }
        if (value) return valueNode(value, base)
        return leafNode(base, 'string', field.text)
    }
    return leafNode(base, leafKind(field.kind), field.text)
}

export function rowTree(fields: FieldDetail[]): TreeNode[] {
    return fields.map(fieldNode)
}
