<script lang="ts">
    import {cancelQuery, closeRelation, errorMessage, isEngineError, runQuery} from '$lib/engine'
    import {emptyViewState, pruneViewState} from '$lib/view'
    import {dataStore} from '$lib/stores/dataStore.svelte'
    import {tooltipStore} from '$lib/stores/tooltipStore.svelte'
    import SqlEditor from '$lib/components/SqlEditor.svelte'
    import {onMount} from 'svelte'
    import {type} from '@tauri-apps/plugin-os'

    let {visible = false} = $props<{ visible?: boolean }>()
    let isMacOS = $state(false)

    onMount(() => {
        isMacOS = type() === 'macos'
        return dataStore.onQueryRequest(runSql)
    })

    const keywordCompletions = [
        'all',
        'and',
        'as',
        'asc',
        'avg',
        'between',
        'by',
        'case',
        'cast',
        'contains',
        'count',
        'cross',
        'dense_rank',
        'desc',
        'distinct',
        'else',
        'end',
        'ends_with',
        'extract',
        'from',
        'full',
        'group',
        'having',
        'in',
        'inner',
        'is',
        'join',
        'lag',
        'lead',
        'left',
        'like',
        'limit',
        'max',
        'min',
        'natural',
        'not',
        'null',
        'offset',
        'on',
        'or',
        'order',
        'outer',
        'over',
        'partition',
        'rank',
        'recursive',
        'regexp_like',
        'replace',
        'right',
        'row_number',
        'select',
        'starts_with',
        'sum',
        'then',
        'union',
        'using',
        'when',
        'where',
        'with',
    ].map((k) => ({label: k.toUpperCase(), type: 'keyword'}))

    function getTableAndColumnCompletions(sql: string) {
        const tableCompletions: { label: string; type: string }[] = []
        const columnNamesSet = new Set<string>()
        const tableToColumns: Record<string, string[]> = {}
        const aliasToTable: Record<string, string> = {}

        dataStore.relationTables()
            .forEach((table) => {
                const name = table.name
                tableCompletions.push({label: name, type: 'class'})

                const cols = table.columns.map((c) => c.name)
                tableToColumns[name] = cols
                cols.forEach((c) => {
                    columnNamesSet.add(c)
                })
            })

        // Very basic alias extraction: FROM table AS alias or FROM table alias
        // Matches: FROM/JOIN <tableName> (AS)? <alias>
        const aliasRegex =
            /\b(?:FROM|JOIN)\s+([A-Za-z0-9_]+)\s+(?:AS\s+)?([A-Za-z0-9_]+)/gi
        let match
        while ((match = aliasRegex.exec(sql)) !== null) {
            const tableName = match[1]
            const alias = match[2]

            // Skip if alias is a keyword
            if (
                [
                    'WHERE',
                    'GROUP',
                    'ORDER',
                    'LIMIT',
                    'OFFSET',
                    'JOIN',
                    'LEFT',
                    'RIGHT',
                    'INNER',
                    'FULL',
                    'ON',
                ].includes(alias.toUpperCase())
            ) {
                continue
            }

            // Only if tableName is one of our known tables
            if (tableToColumns[tableName]) {
                aliasToTable[alias] = tableName
            }
        }

        const columnCompletions = Array.from(columnNamesSet).map((name) => ({
            label: name,
            type: 'variable',
        }))

        return {tableCompletions, columnCompletions, tableToColumns, aliasToTable}
    }

    const completionsData = $derived(getTableAndColumnCompletions(dataStore.currentQuery || ''))
    const {tableCompletions, columnCompletions, tableToColumns, aliasToTable} =
        $derived(completionsData)

    function getAllCompletions() {
        return (keywordCompletions as any).concat(
            tableCompletions,
            columnCompletions
        )
    }

    const isRunning = $derived(!!dataStore.activeSession?.runId)

    async function runSql() {
        const session = dataStore.activeSession
        if (!session || session.runId) return
        const q = (dataStore.currentQuery || '').trim()
        if (!q) return

        // SQL run from a file tab opens a new results tab; editor and result
        // tabs show their own result.
        const isFileTab = !session.isQueryEditor && !session.isQueryResult
        const label = isFileTab ? dataStore.nextQueryResultsName() : session.name
        const target =
            !isFileTab && session.queryRelationId ? {id: session.queryRelationId} : {name: label}
        const runId = crypto.randomUUID()
        session.runId = runId
        dataStore.setLoading(true, session.id, true)

        // The tab may be closed while the query runs; then drop a result it
        // created instead of bringing the tab back.
        const isOpen = () => dataStore.sessions.some((s) => s.id === session.id)
        try {
            const info = await runQuery(q, runId, target)
            if (!isOpen()) {
                if (!target.id) await closeRelation(info.id).catch(() => {})
                return
            }
            // A re-run keeps the tab's filters and column choices that still
            // apply; its sort is reset.
            const data = isFileTab
                ? await dataStore.firstPage(info, [], emptyViewState())
                : await dataStore.firstPageForTab(session.id, info, [], pruneViewState(session.view, info.columns))
            if (!isOpen()) {
                if (!target.id) await closeRelation(info.id).catch(() => {})
                return
            }
            dataStore.setLoading(false, session.id, true)
            if (!data) return
            if (isFileTab) {
                dataStore.addQuerySession(q, data, undefined, label)
            } else {
                session.sortStates = []
                session.view = data.view
                dataStore.addQuerySession(q, data, session.id, label)
            }
        } catch (error) {
            if (isEngineError(error) && error.kind === 'cancelled') {
                dataStore.setLoading(false, session.id, true)
            } else {
                console.error('QueryView: SQL execution failed', error)
                dataStore.setError(errorMessage(error), session.id)
                dataStore.setLoading(false, session.id, true)
            }
        } finally {
            session.runId = null
        }
    }

    async function stopSql() {
        const runId = dataStore.activeSession?.runId
        if (runId) {
            await cancelQuery(runId).catch((e) => console.error('Failed to cancel query:', e))
        }
    }

    async function clearSql() {
        dataStore.setQuery(null)
        dataStore.clearError()
        // When clearing SQL, we just want to clear the queryData in the store,
        // not fetch raw data again into the rawData slot which might be confusing.
        const session = dataStore.activeSession
        if (session) {
            session.queryData = null
        }
    }
</script>

<div class="query-container">
    <div class="query-content">
        <div class="editor-wrapper">
            <SqlEditor
                    value={dataStore.currentQuery || ''}
                    onChange={(v) => {
          dataStore.currentQuery = v
        }}
                    placeholder="Enter SQL query here"
                    tableName={tableCompletions.map((t) => t.label)}
                    columns={columnCompletions}
                    {tableToColumns}
                    {aliasToTable}
                    onRun={runSql}
                    completions={getAllCompletions()}
                    {visible}
                    bind:height={dataStore.sqlEditorHeight}
            />
        </div>
        <div class="button-group">
            <button
                    class="run-button"
                    onclick={isRunning ? stopSql : runSql}
                    onmouseenter={(e) => tooltipStore.show(e.currentTarget, isRunning ? 'Stop the running query' : `Run SQL (F5, Shift+Enter)`, e.clientX, e.clientY)}
                    onmousemove={() => {
                        if (tooltipStore.visible) {
                            tooltipStore.hide()
                        }
                    }}
                    onmouseleave={() => tooltipStore.hide()}
            >{isRunning ? 'Stop' : 'Run'}
            </button>
            <button
                    class="clear-button"
                    onclick={clearSql}
                    onmouseenter={(e) => tooltipStore.show(e.currentTarget, "Clear SQL", e.clientX, e.clientY)}
                    onmousemove={() => {
                        if (tooltipStore.visible) {
                            tooltipStore.hide()
                        }
                    }}
                    onmouseleave={() => tooltipStore.hide()}
            >Clear
            </button>
        </div>
    </div>
</div>

<style>
    .query-container {
        flex-shrink: 0;
        background: var(--surface-2);
        border-bottom: 1px solid var(--surface-4);
        border-bottom: 1px solid oklch(from var(--surface-4) l c h / 0.6);
        padding: 0.75rem;
    }

    .query-content {
        display: flex;
        align-items: flex-start;
        gap: 0.75rem;
    }

    .editor-wrapper {
        flex: 1;
        display: flex;
        flex-direction: column;
        gap: 0.5rem;
    }

    .button-group {
        display: flex;
        flex-direction: column;
        flex-shrink: 0;
        gap: 0.5rem;
    }

    .run-button {
        padding: 0.5rem 1rem;
        font-size: var(--text-sm);
        font-weight: 600;
        color: white;
        background: var(--accent);
        border: 1px solid var(--accent);
        border: 1px solid oklch(from var(--accent) calc(l * 0.8) c h);
        border-radius: 0.25rem;
        cursor: pointer;
        transition: all 0.2s ease;
    }

    .run-button:hover {
        filter: brightness(1.1);
        background: oklch(from var(--accent) calc(l * 0.9) c h);
    }

    .run-button:active {
        transform: scale(0.98);
    }

    .clear-button {
        padding: 0.25rem 0.5rem;
        font-size: var(--text-xs);
        color: var(--ink-3);
        background: transparent;
        border: 1px solid var(--surface-5);
        border-radius: 0.25rem;
        cursor: pointer;
        transition: all 0.2s ease;
    }

    .clear-button:hover {
        color: var(--ink-4);
        background: var(--surface-3);
        border-color: var(--surface-6);
    }
</style>

