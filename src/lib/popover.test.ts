import {describe, expect, it} from 'vitest'
import {placeVertically} from './popover'

describe('placeVertically', () => {
    const VIEW = 1000

    it('goes below when it fits', () => {
        expect(placeVertically(100, 150, 300, VIEW)).toEqual({top: 158, maxHeight: 826})
    })

    it('goes above when only that side has room', () => {
        expect(placeVertically(800, 850, 500, VIEW)).toEqual({top: 292, maxHeight: 776})
    })

    it('takes the larger side and scrolls when it fits nowhere', () => {
        expect(placeVertically(700, 750, 900, VIEW)).toEqual({top: 16, maxHeight: 676})
        expect(placeVertically(100, 150, 900, VIEW)).toEqual({top: 158, maxHeight: 826})
    })
})
