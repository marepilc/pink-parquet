import type {ColumnInfo} from '$lib/engine'
import DtypeIntIcon from '$lib/components/icons/DtypeInt.svelte'
import DtypeFloatIcon from '$lib/components/icons/DtypeFloat.svelte'
import DtypeStringIcon from '$lib/components/icons/DtypeString.svelte'
import DtypeBoolIcon from '$lib/components/icons/DtypeBool.svelte'
import DtypeDateIcon from '$lib/components/icons/DtypeDate.svelte'
import DtypeBinaryIcon from '$lib/components/icons/DtypeBinary.svelte'
import DtypeNullIcon from '$lib/components/icons/DtypeNull.svelte'
import DtypeDatetimeIcon from '$lib/components/icons/DtypeDatetime.svelte'
import DtypeDurationIcon from '$lib/components/icons/DtypeDuration.svelte'
import DtypeEnumIcon from '$lib/components/icons/DtypeEnum.svelte'
import DtypeListIcon from '$lib/components/icons/DtypeList.svelte'
import DtypeArrayIcon from '$lib/components/icons/DtypeArray.svelte'
import DtypeStructIcon from '$lib/components/icons/DtypeStruct.svelte'
import DtypeTimeIcon from '$lib/components/icons/DtypeTime.svelte'
import DtypeCalendarIcon from '$lib/components/icons/DtypeCalendar.svelte'

/** Icon component for a column type. */
export function dtypeIcon(column: ColumnInfo) {
    const t = column.dtype.toUpperCase()
    switch (column.kind) {
        case 'integer':
            return DtypeIntIcon
        case 'float':
        case 'decimal':
            return DtypeFloatIcon
        case 'boolean':
            return DtypeBoolIcon
        case 'binary':
            return DtypeBinaryIcon
        case 'string':
            return t.startsWith('ENUM') ? DtypeEnumIcon : DtypeStringIcon
        case 'temporal':
            if (t === 'DATE') return DtypeDateIcon
            if (t === 'INTERVAL') return DtypeDurationIcon
            if (t.startsWith('TIMESTAMP')) return DtypeDatetimeIcon
            if (t.startsWith('TIME')) return DtypeTimeIcon
            return DtypeCalendarIcon
        case 'nested':
            if (t.startsWith('STRUCT') || t.startsWith('MAP') || t.startsWith('UNION'))
                return DtypeStructIcon
            return /\[\d+\]$/.test(t) ? DtypeArrayIcon : DtypeListIcon
        default:
            return t === '"NULL"' || t === 'NULL' ? DtypeNullIcon : DtypeStringIcon
    }
}
