// Number formatting shared by the status bar and the inspector.

export function formatBytes(bytes: number): string {
    if (bytes === 0) return '0 B'
    const k = 1024
    const sizes = ['B', 'KB', 'MB', 'GB', 'TB']
    const i = Math.floor(Math.log(bytes) / Math.log(k))
    return parseFloat((bytes / Math.pow(k, i)).toFixed(1)) + ' ' + sizes[i]
}

/** How many times smaller the compressed data is. */
export function formatRatio(compressed: number, uncompressed: number): string {
    if (compressed === 0) return '–'
    return `${(uncompressed / compressed).toFixed(1)}×`
}
