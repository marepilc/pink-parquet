import {describe, expect, it} from 'vitest'
import {formatBytes, formatRatio, logicalTypeLabel} from './format'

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

describe('logicalTypeLabel', () => {
    it('shortens decimals', () => {
        expect(logicalTypeLabel('DecimalType(scale=2, precision=10)')).toBe('DECIMAL(10,2)')
    })

    it('names the time unit that is set', () => {
        const text = 'TimestampType(isAdjustedToUTC=0, unit=TimeUnit(MILLIS=<null>, MICROS=MicroSeconds(), NANOS=<null>))'
        expect(logicalTypeLabel(text)).toBe('TIMESTAMP(MICROS)')
        const utc = 'TimestampType(isAdjustedToUTC=1, unit=TimeUnit(MILLIS=MilliSeconds(), MICROS=<null>, NANOS=<null>))'
        expect(logicalTypeLabel(utc)).toBe('TIMESTAMP(MILLIS, UTC)')
        expect(logicalTypeLabel('TimeType(isAdjustedToUTC=0, unit=TimeUnit(MILLIS=<null>, MICROS=MicroSeconds(), NANOS=<null>))')).toBe(
            'TIME(MICROS)',
        )
    })

    it('drops empty parameter lists', () => {
        expect(logicalTypeLabel('UUIDType()')).toBe('UUID')
    })

    it('leaves converted types and anything else as they are', () => {
        expect(logicalTypeLabel('UTF8')).toBe('UTF8')
        expect(logicalTypeLabel('INT_64')).toBe('INT_64')
        expect(logicalTypeLabel('SomethingNew(a=1)')).toBe('SomethingNew(a=1)')
    })
})
