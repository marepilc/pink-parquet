import {describe, expect, it} from 'vitest'
import {formatBytes, formatRatio} from './format'

describe('formatBytes', () => {
    it('picks the unit', () => {
        expect(formatBytes(0)).toBe('0 B')
        expect(formatBytes(512)).toBe('512 B')
        expect(formatBytes(1536)).toBe('1.5 KB')
        expect(formatBytes(1048576)).toBe('1 MB')
    })
})

describe('formatRatio', () => {
    it('divides uncompressed by compressed', () => {
        expect(formatRatio(100, 320)).toBe('3.2×')
    })

    it('has no ratio for nothing compressed', () => {
        expect(formatRatio(0, 5)).toBe('–')
    })
})
