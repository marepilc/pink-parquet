import {describe, expect, it} from 'vitest'
import {latestReader} from './latestRead'

function setup() {
    const started: string[] = []
    const finishers = new Map<string, {resolve: (v: string) => void; reject: (e: unknown) => void}>()
    const done: [string, unknown][] = []
    const reader = latestReader<string, string>(
        (key) => {
            started.push(key)
            return new Promise((resolve, reject) => finishers.set(key, {resolve, reject}))
        },
        (key, outcome) => done.push([key, outcome]),
    )
    const flush = async () => {
        for (let i = 0; i < 5; i++) await Promise.resolve()
    }
    return {reader, started, finishers, done, flush}
}

describe('latestReader', () => {
    it('starts a request at once', () => {
        const {reader, started} = setup()
        reader.request('a')
        expect(started).toEqual(['a'])
    })

    it('keeps only the newest request while one runs', async () => {
        const {reader, started, finishers, flush} = setup()
        reader.request('a')
        reader.request('b')
        reader.request('c')
        expect(started).toEqual(['a'])
        finishers.get('a')!.resolve('A')
        await flush()
        expect(started).toEqual(['a', 'c'])
    })

    it('hands over every result, so a burst of requests still shows progress', async () => {
        const {reader, finishers, done, flush} = setup()
        reader.request('a')
        reader.request('b')
        finishers.get('a')!.resolve('A')
        await flush()
        expect(done).toEqual([['a', {value: 'A'}]])
        finishers.get('b')!.resolve('B')
        await flush()
        expect(done).toEqual([
            ['a', {value: 'A'}],
            ['b', {value: 'B'}],
        ])
    })

    it('hands over errors and carries on', async () => {
        const {reader, started, finishers, done, flush} = setup()
        reader.request('a')
        reader.request('b')
        finishers.get('a')!.reject('boom')
        await flush()
        expect(done).toEqual([['a', {error: 'boom'}]])
        expect(started).toEqual(['a', 'b'])
    })

    it('forgets the waiting request on clear', async () => {
        const {reader, started, finishers, flush} = setup()
        reader.request('a')
        reader.request('b')
        reader.clear()
        finishers.get('a')!.resolve('A')
        await flush()
        expect(started).toEqual(['a'])
    })
})
