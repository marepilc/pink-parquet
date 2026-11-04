// Row selection moves in the table.

/** The row an arrow key lands on; null when the view has no rows. */
export function nextRow(current: number | null, delta: number, total: number): number | null {
    if (total <= 0) return null
    if (current === null) return 0
    return Math.max(0, Math.min(total - 1, current + delta))
}

/**
 * How far to scroll so a row is fully visible below the sticky header. `top`
 * and `bottom` are relative to the top of the scroll viewport.
 */
export function revealDelta(top: number, bottom: number, headerHeight: number, viewHeight: number): number {
    if (top < headerHeight) return top - headerHeight
    if (bottom > viewHeight) return bottom - viewHeight
    return 0
}
