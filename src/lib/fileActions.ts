import {ask, message, open, save} from '@tauri-apps/plugin-dialog'
import {goto} from '$app/navigation'
import {dataStore} from '$lib/stores/dataStore.svelte'
import {errorMessage, EXPORT_EXTENSIONS, exportRelation, SUPPORTED_EXTENSIONS} from '$lib/engine'
import {narrowedSummary} from '$lib/view'

export async function loadDataFile(filePath: string, forceReload: boolean = false) {
    await dataStore.loadParquetFile(filePath, forceReload, goto)
}

export async function openDataFiles() {
    try {
        const files = await open({
            multiple: true,
            filters: [
                {
                    name: 'Data Files',
                    extensions: SUPPORTED_EXTENSIONS,
                },
            ],
        })

        if (files && Array.isArray(files)) {
            for (const file of files) {
                await loadDataFile(file)
            }
        } else if (files) {
            await loadDataFile(files as string)
        }
    } catch (error) {
        console.error('Error opening file:', error)
    }
}

/** What Save As leaves out of the shown data because of filters, search or hidden columns. */
function savedSubset(): string | null {
    const data = dataStore.data
    const session = dataStore.activeSession
    if (!data || !session) return null
    const total = data.info.columns.length
    const hidden = data.info.columns.filter((c) => session.view.hidden.includes(c.name)).length
    return narrowedSummary(dataStore.totalRows, dataStore.unfilteredRows, total - hidden, total)
}

// Suggests "<original dir>/<session name>.parquet" ("<name>-filtered.parquet" while the
// view leaves data out), or untitled.parquet for SQL results
function defaultSavePath(): string | undefined {
    if (dataStore.isSqlTabActive) {
        return 'untitled.parquet'
    }

    const activeSession = dataStore.sessions.find((s) => s.id === dataStore.activeSessionId)
    if (!activeSession) return undefined

    let name = activeSession.name
    if (name.toLowerCase().endsWith('.csv')) {
        name = name.substring(0, name.length - 4)
    }
    if (savedSubset()) {
        name = `${name.replace(/\.parquet$/i, '')}-filtered`
    }
    if (!name.toLowerCase().endsWith('.parquet')) {
        name = `${name}.parquet`
    }

    const originalPath = activeSession.path ?? ''
    const pathSeparator = originalPath.includes('/') ? '/' : '\\'
    const lastSeparatorIndex = originalPath.lastIndexOf(pathSeparator)
    if (lastSeparatorIndex < 0) return name

    return originalPath.substring(0, lastSeparatorIndex + 1) + name
}

export async function saveActiveAs() {
    const relationId = dataStore.displayRelationId()
    if (!dataStore.data || !relationId) return

    try {
        const filePath = await save({
            defaultPath: defaultSavePath(),
            filters: [
                {name: 'Parquet', extensions: ['parquet']},
                {name: 'CSV', extensions: ['csv']},
                {name: 'TSV', extensions: ['tsv']},
                {name: 'JSON', extensions: ['json']},
            ],
        })

        if (filePath) {
            // Some file dialogs do not add the extension of the chosen filter
            const ext = filePath.split('.').pop()?.toLowerCase() || ''
            const target = EXPORT_EXTENSIONS.includes(ext) ? filePath : `${filePath}.parquet`

            // Writing a filtered view over its own source loses the rest of the file.
            const subset = savedSubset()
            if (subset && target === dataStore.activeSession?.path) {
                const fileName = target.split(/[\\/]/).pop()
                const confirmed = await ask(
                    `Only ${subset} will be saved, replacing ${fileName}. The rest of the data in the file will be lost.`,
                    {title: 'Save as', kind: 'warning', okLabel: 'Replace', cancelLabel: 'Cancel'},
                )
                if (!confirmed) return
            }
            await exportRelation(relationId, target, dataStore.viewSpec())

            // If the saved file is already open in any session, reload that session
            const existingSession = dataStore.sessions.find((s) => s.path === target)
            if (existingSession) {
                await loadDataFile(target, true)
            }
        }
    } catch (error) {
        console.error('Error saving file:', errorMessage(error))
        await message(errorMessage(error), {title: 'Save as', kind: 'error'})
    }
}
