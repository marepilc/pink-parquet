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
