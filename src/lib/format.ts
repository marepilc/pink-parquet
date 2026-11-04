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

/** A Parquet logical type, shorter than the text DuckDB reports for it. */
export function logicalTypeLabel(text: string): string {
    const decimal = /^DecimalType\(scale=(\d+), precision=(\d+)\)$/.exec(text)
    if (decimal) return `DECIMAL(${decimal[2]},${decimal[1]})`
    const time = /^(Timestamp|Time)Type\(isAdjustedToUTC=(\d), unit=TimeUnit\((.*)\)\)$/.exec(text)
    const unit = time && /(MILLIS|MICROS|NANOS)=(?!<null>)/.exec(time[3])
    if (time && unit) return `${time[1].toUpperCase()}(${unit[1]}${time[2] === '1' ? ', UTC' : ''})`
    const bare = /^(\w+)Type\(\)$/.exec(text)
    return bare ? bare[1].toUpperCase() : text
}
