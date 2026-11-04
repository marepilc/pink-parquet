const MARGIN = 16

/** Positions a fixed popover below `anchor` (or above it when there is no room), inside the viewport. */
export function placePopover(el: HTMLElement, anchor: HTMLElement, gap = 6) {
    const a = anchor.getBoundingClientRect()
    const p = el.getBoundingClientRect()
    const left = Math.max(MARGIN, Math.min(a.left, window.innerWidth - p.width - MARGIN))
    let top = a.bottom + gap
    if (top + p.height > window.innerHeight - MARGIN) {
        top = Math.max(MARGIN, a.top - p.height - gap)
    }
    el.style.left = `${left}px`
    el.style.top = `${top}px`
}

/**
 * Where a popover of `height` goes around an anchor: below when it fits,
 * otherwise on the side with more room, scrolling if it still does not fit.
 */
export function placeVertically(
    anchorTop: number,
    anchorBottom: number,
    height: number,
    viewHeight: number,
    gap = 8,
): {top: number; maxHeight: number} {
    const below = viewHeight - anchorBottom - gap - MARGIN
    const above = anchorTop - gap - MARGIN
    if (height <= below || below >= above) return {top: anchorBottom + gap, maxHeight: below}
    return {top: anchorTop - gap - Math.min(height, above), maxHeight: above}
}
