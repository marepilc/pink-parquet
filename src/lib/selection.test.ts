import {describe, expect, it} from 'vitest'
import {nextRow, revealDelta} from './selection'

describe('nextRow', () => {
    it('moves by the delta', () => {
        expect(nextRow(5, 1, 10)).toBe(6)
        expect(nextRow(5, -1, 10)).toBe(4)
    })

    it('stays inside the view', () => {
        expect(nextRow(0, -1, 10)).toBe(0)
        expect(nextRow(9, 1, 10)).toBe(9)
    })

    it('starts at the first row', () => {
        expect(nextRow(null, 1, 10)).toBe(0)
        expect(nextRow(null, -1, 10)).toBe(0)
    })

    it('starts at the first visible row when given one', () => {
        expect(nextRow(null, 1, 10, 4)).toBe(4)
        expect(nextRow(null, -1, 10, 4)).toBe(4)
        expect(nextRow(null, 1, 10, 25)).toBe(9)
    })

    it('has nothing to select in an empty view', () => {
        expect(nextRow(null, 1, 0)).toBeNull()
    })
})

describe('revealDelta', () => {
    const HEADER = 48
    const VIEW = 400

    it('leaves a visible row alone', () => {
        expect(revealDelta(100, 130, HEADER, VIEW)).toBe(0)
        expect(revealDelta(HEADER, HEADER + 30, HEADER, VIEW)).toBe(0)
        expect(revealDelta(370, VIEW, HEADER, VIEW)).toBe(0)
    })

    it('scrolls up to a row under the header', () => {
        expect(revealDelta(30, 60, HEADER, VIEW)).toBe(-18)
    })

    it('scrolls down to a row past the bottom', () => {
        expect(revealDelta(390, 420, HEADER, VIEW)).toBe(20)
    })
})
