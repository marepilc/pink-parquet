// Reads one key at a time. While a read runs only the newest request waits,
// so holding an arrow key neither piles up backend work nor starves the panel:
// every finished read is handed over, and the next one starts right after.

export type ReadOutcome<V> = {value: V} | {error: unknown}

export function latestReader<K, V>(read: (key: K) => Promise<V>, onDone: (key: K, outcome: ReadOutcome<V>) => void) {
    let running = false
    let waiting: {key: K} | null = null

    function start(key: K) {
        running = true
        read(key)
            .then(
                (value) => onDone(key, {value}),
                (error) => onDone(key, {error}),
            )
            .finally(() => {
                running = false
                if (!waiting) return
                const next = waiting.key
                waiting = null
                start(next)
            })
    }

    return {
        request(key: K) {
            if (running) waiting = {key}
            else start(key)
        },
        clear() {
            waiting = null
        },
    }
}
