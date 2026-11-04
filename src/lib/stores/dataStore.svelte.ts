import {invoke} from '@tauri-apps/api/core'
import {message} from '@tauri-apps/plugin-dialog'
import {
    cancelQuery,
    closeRelation,
    countRows,
    describeRelation,
    fetchRows,
    isEngineError,
    isSupportedDataFile,
    openFile,
    renameRelation,
    type ColumnInfo,
    type RelationInfo,
    type Row,
    type SortKey,
    type ViewSpec,
    errorMessage,
} from '$lib/engine'
import {buildViewSpec, emptyViewState, isFiltered, pruneViewState, type ViewState} from '$lib/view'

export interface TableData {
    info: RelationInfo
    rows: Row[]
    /** Rows after filters and search; null when the view does not narrow rows. */
    filteredCount: number | null
    /** View the rows were read with; the table renders headers from it. */
    view: ViewState
}

export type SortState = SortKey

const FIRST_PAGE = 100

export type InspectorTab = 'row' | 'schema' | 'row_groups'

export interface FileSession {
    id: string
    path: string | null
    name: string
    rawData: TableData | null
    queryData: TableData | null
    fileRelationId: string | null
    queryRelationId: string | null
    runId: string | null
    loadingRaw: boolean
    loadingQuery: boolean
    loadingMoreRaw: boolean
    loadingMoreQuery: boolean
    error: string | null
    baseColumns: ColumnInfo[] | null
    /** Column widths by column name, so hiding and pinning keep them. */
    columnWidths: Record<string, number>
    sortStates: SortState[]
    view: ViewState
    /** Position in the view of the row the inspector shows. */
    selectedRow: number | null
    inspectorTab: InspectorTab
    tableLayout: 'auto' | 'fixed'
    lastMeasuredColumnsJson: string | null
    dataTag: number // Used to trigger updates without deep proxying rawData/queryData
    isQueryResult: boolean
    isQueryEditor: boolean
    sqlQuery: string | null
    lastSuccessfulQuery: string | null
    originalName: string | null
}

let sessions = $state<FileSession[]>([])
let activeSessionId = $state<string | null>(null)
let isSqlTabActive = $state(false)
let showSqlEditor = $state(false)
let appVersion = $state<string>('0.0.0')
let latestVersion = $state<string | null>(null)
let updateCount = $state<number>(0)
let checkingUpdates = $state<boolean>(false)
let updateCheckError = $state<string | null>(null)
let updateSeen = $state<boolean>(false)
let sqlEditorHeight = $state<number>(0)
let inspectorOpen = $state(false)
let inspectorWidth = $state(380)
const queryListeners = new Set<() => void>()
const viewListeners = new Set<(sessionId: string) => void>()

// Latest read per tab: a read superseded by a newer one of the same tab is dropped.
const readGenerations = new Map<string, number>()

/** First page of `info` in the given view, with the filtered count when the view narrows rows. */
async function firstPage(info: RelationInfo, sort: SortKey[], view: ViewState): Promise<TableData> {
    const spec = buildViewSpec(info.columns, sort, view)
    const [rows, filteredCount] = await Promise.all([
        fetchRows(info.id, 0, FIRST_PAGE, spec),
        isFiltered(view) ? countRows(info.id, spec) : Promise.resolve(null),
    ])
    return {info, rows, filteredCount, view}
}

function isEmptyView(view: ViewState): boolean {
    return !isFiltered(view) && view.hidden.length === 0 && view.pinned.length === 0
}

export const dataStore = {
    usesSqlStorage(session?: FileSession | null, isSqlOverride?: boolean) {
        if (!session) return false
        if (session.isQueryResult) return false
        return isSqlOverride !== undefined ? isSqlOverride : isSqlTabActive
    },
    get sessions() {
        return sessions
    },
    get activeSession() {
        return sessions.find((s) => s.id === activeSessionId) || null
    },
    get activeSessionId() {
        return activeSessionId
    },
    set activeSessionId(id: string | null) {
        activeSessionId = id
        // Don't automatically hide SQL tab when switching sessions
        // Users should be able to switch between files while staying in SQL mode
    },
    get isSqlTabActive() {
        return isSqlTabActive
    },
    set isSqlTabActive(value: boolean) {
        isSqlTabActive = value
    },
    get showSqlEditor() {
        return showSqlEditor
    },
    set showSqlEditor(value: boolean) {
        showSqlEditor = value
    },
    onQueryRequest(cb: () => void) {
        queryListeners.add(cb)
        return () => queryListeners.delete(cb)
    },
    triggerQuery() {
        queryListeners.forEach((cb) => cb())
    },
    get data() {
        const session = this.activeSession
        if (!session) return null

        // Access dataTag and isSqlTabActive to create a dependency on data updates and view switches
        // while keeping the actual data non-reactive to avoid deep proxying
        this.isSqlTabActive
        session.dataTag

        if (session.isQueryResult) {
            return session.rawData
        }

        return this.isSqlTabActive ? session.queryData : session.rawData
    },
    get loading() {
        const session = this.activeSession
        if (!session) return false
        return this.usesSqlStorage(session) ? session.loadingQuery : session.loadingRaw
    },
    get error() {
        return this.activeSession?.error || null
    },
    get loadingMore() {
        const session = this.activeSession
        if (!session) return false
        return this.usesSqlStorage(session)
            ? session.loadingMoreQuery
            : session.loadingMoreRaw
    },
    get hasData() {
        return sessions.length > 0
    },
    get currentQuery() {
        return this.activeSession?.sqlQuery || null
    },
    set currentQuery(value: string | null) {
        const session = this.activeSession
        if (session) {
            session.sqlQuery = value
        }
    },
    get isQueryMode() {
        return (
            this.isSqlTabActive &&
            this.currentQuery !== null &&
            this.currentQuery.trim().length > 0
        )
    },
    get baseColumns() {
        return this.activeSession?.baseColumns || null
    },
    get columnWidths() {
        return this.activeSession?.columnWidths || {}
    },
    set columnWidths(value: Record<string, number>) {
        const session = this.activeSession
        if (session) {
            session.columnWidths = value
        }
    },
    get sortStates() {
        return this.activeSession?.sortStates || []
    },
    set sortStates(value: SortState[]) {
        const session = this.activeSession
        if (session) {
            session.sortStates = value
            session.selectedRow = null
        }
    },
    get tableLayout() {
        return this.activeSession?.tableLayout || 'auto'
    },
    set tableLayout(value: 'auto' | 'fixed') {
        const session = this.activeSession
        if (session) {
            session.tableLayout = value
        }
    },
    get fileMeta() {
        return this.data?.info.file_meta || null
    },
    get nullCount() {
        return this.data?.info.null_count ?? null
    },
    /** Rows the table shows: the filtered count when filtered, else all rows. */
    get totalRows() {
        const d = this.data
        return d?.filteredCount ?? d?.info.row_count ?? 0
    },
    get unfilteredRows() {
        return this.data?.info.row_count || 0
    },
    /** Data shown by `session`: query result or file rows. */
    shownData(session: FileSession): TableData | null {
        session.dataTag
        return session.isQueryResult || !this.usesSqlStorage(session) ? session.rawData : session.queryData
    },
    viewSpec(target?: FileSession | null): ViewSpec {
        const session = target === undefined ? this.activeSession : target
        if (!session) return buildViewSpec([], [], emptyViewState())
        const columns = this.shownData(session)?.info.columns ?? []
        return buildViewSpec(columns, session.sortStates, session.view)
    },
    /** Replaces the tab's view state and asks the table to reload. */
    setView(sessionId: string, state: ViewState) {
        const session = sessions.find((s) => s.id === sessionId)
        if (!session) return
        session.view = state
        session.selectedRow = null
        viewListeners.forEach((cb) => cb(sessionId))
    },
    get selectedRow() {
        return this.activeSession?.selectedRow ?? null
    },
    /** Selects a row of the tab's view; positions are only valid for the rows shown. */
    selectRow(sessionId: string, index: number | null) {
        const session = sessions.find((s) => s.id === sessionId)
        if (session) session.selectedRow = index
    },
    get inspectorOpen() {
        return inspectorOpen
    },
    toggleInspector(open?: boolean) {
        inspectorOpen = open ?? !inspectorOpen
    },
    get inspectorWidth() {
        return inspectorWidth
    },
    set inspectorWidth(value: number) {
        inspectorWidth = value
    },
    /** Checker that stays true until a newer read of the tab starts. */
    watchRead(sessionId: string): () => boolean {
        const n = readGenerations.get(sessionId) ?? 0
        return () => (readGenerations.get(sessionId) ?? 0) === n
    },
    /**
     * Reads the tab's first page in `view`. Returns null when a newer read of
     * the tab started meanwhile. If the view no longer fits the data (a
     * column changed type, say), the page is read without it and the tab's
     * view is cleared.
     */
    async firstPageForTab(
        sessionId: string,
        info: RelationInfo,
        sort: SortKey[],
        view: ViewState,
    ): Promise<TableData | null> {
        readGenerations.set(sessionId, (readGenerations.get(sessionId) ?? 0) + 1)
        // The new page may hold other rows at the same positions.
        this.selectRow(sessionId, null)
        const isCurrent = this.watchRead(sessionId)
        let page: TableData
        try {
            page = await firstPage(info, sort, view)
        } catch (error) {
            if (!isCurrent()) return null
            const misfit = isEngineError(error) && (error.kind === 'unsupported' || error.kind === 'not_found')
            if (!misfit || isEmptyView(view)) throw error
            page = await firstPage(info, sort, emptyViewState())
            if (!isCurrent()) return null
            const session = sessions.find((s) => s.id === sessionId)
            if (session) session.view = page.view
            message(`Filters and column choices were cleared: ${errorMessage(error)}`, {
                title: 'View reset',
                kind: 'warning',
            }).catch(() => {})
            return page
        }
        return isCurrent() ? page : null
    },
    onViewChange(cb: (sessionId: string) => void) {
        viewListeners.add(cb)
        return () => viewListeners.delete(cb)
    },
    firstPage,
    displayRelationId(target?: FileSession | null): string | null {
        const session = target === undefined ? this.activeSession : target
        if (!session) return null
        return session.isQueryResult || this.usesSqlStorage(session)
            ? session.queryRelationId
            : session.fileRelationId
    },
    get loadedRows() {
        const d = this.data
        return d?.rows.length || 0
    },
    get appVersion() {
        return appVersion
    },
    get latestVersion() {
        return latestVersion
    },
    get updateCount() {
        return updateCount
    },
    get checkingUpdates() {
        return checkingUpdates
    },
    get updateCheckError() {
        return updateCheckError
    },
    get updateSeen() {
        return updateSeen
    },
    set updateSeen(value: boolean) {
        updateSeen = value
    },
    get sqlEditorHeight() {
        return sqlEditorHeight
    },
    set sqlEditorHeight(value: number) {
        sqlEditorHeight = value
    },

    sanitizeTableName(name: string): string {
        let sanitized = name.replace(/[^A-Za-z0-9_]/g, '_')
        if (/^[0-9]/.test(sanitized)) {
            sanitized = '_' + sanitized
        }
        return sanitized || 'table'
    },

    async checkUpdates() {
        checkingUpdates = true
        updateCheckError = null
        try {
            const {getVersion} = await import('@tauri-apps/api/app')
            appVersion = await getVersion()

            const response = await fetch(
                'https://api.github.com/repos/marepilc/pink-parquet/releases',
                {
                    headers: {
                        'Accept': 'application/vnd.github.v3+json',
                        'User-Agent': 'Pink-Parquet-App'
                    }
                }
            )
            if (!response.ok) {
                const errorMsg = `GitHub releases fetch failed: ${response.statusText}`
                console.warn(errorMsg)
                updateCheckError = errorMsg
                return
            }

            const releases = await response.json()
            if (!Array.isArray(releases) || releases.length === 0) {
                latestVersion = appVersion // Assume up to date if no releases
                updateCount = 0
                return
            }

            latestVersion = releases[0].tag_name.replace(/^v/, '')

            // Simple version comparison for semantic versioning
            function parseVersion(v: string) {
                return v.replace(/^v/, '').split('.').map(Number)
            }

            const current = parseVersion(appVersion)

            let count = 0
            for (const release of releases) {
                const releaseVer = parseVersion(release.tag_name)
                // Compare releaseVer with current
                let isNewer = false
                for (let i = 0; i < Math.max(current.length, releaseVer.length); i++) {
                    const c = current[i] || 0
                    const r = releaseVer[i] || 0
                    if (r > c) {
                        isNewer = true
                        break
                    }
                    if (r < c) {
                        break
                    }
                }
                if (isNewer) {
                    count++
                } else {
                    // Assuming releases are sorted by date/version descending
                    break
                }
            }
            updateCount = count
        } catch (error) {
            const errorMsg = `Failed to check for updates: ${error}`
            console.error(errorMsg)
            updateCheckError = errorMsg
        } finally {
            checkingUpdates = false
        }
    },

    addSession(path: string) {
        const id = crypto.randomUUID()
        const fileName = path.split('\\').pop()?.split('/').pop() || path
        const name = fileName.split('.').slice(0, -1).join('.') || fileName

        const newSession: FileSession = {
            id,
            path,
            name,
            rawData: null,
            queryData: null,
            fileRelationId: null,
            queryRelationId: null,
            runId: null,
            loadingRaw: false,
            loadingQuery: false,
            loadingMoreRaw: false,
            loadingMoreQuery: false,
            error: null,
            baseColumns: null,
            columnWidths: {},
            sortStates: [],
            view: emptyViewState(),
            selectedRow: null,
            inspectorTab: 'row',
            tableLayout: 'auto',
            lastMeasuredColumnsJson: null,
            dataTag: 0,
            isQueryResult: false,
            isQueryEditor: false,
            sqlQuery: null,
            lastSuccessfulQuery: null,
            originalName: name,
        }
        sessions.push(newSession)
        activeSessionId = id
        return id
    },

    addQueryEditorSession() {
        const id = crypto.randomUUID()

        // Generate unique name query1, query2, ...
        let index = 1
        let name = `query${index}`
        while (sessions.some((s) => s.name === name)) {
            index++
            name = `query${index}`
        }

        const newSession: FileSession = {
            id,
            path: null,
            name,
            rawData: null,
            queryData: null,
            fileRelationId: null,
            queryRelationId: null,
            runId: null,
            loadingRaw: false,
            loadingQuery: false,
            loadingMoreRaw: false,
            loadingMoreQuery: false,
            error: null,
            baseColumns: null,
            columnWidths: {},
            sortStates: [],
            view: emptyViewState(),
            selectedRow: null,
            inspectorTab: 'row',
            tableLayout: 'auto',
            lastMeasuredColumnsJson: null,
            dataTag: 0,
            isQueryResult: false,
            isQueryEditor: true,
            sqlQuery: null,
            lastSuccessfulQuery: null,
            originalName: name,
        }

        sessions.push(newSession)
        activeSessionId = id
        isSqlTabActive = true
        return id
    },

    /** SQL tables the open tabs expose: one entry per relation. */
    relationTables(): { name: string; columns: ColumnInfo[] }[] {
        const seen = new Map<string, { name: string; columns: ColumnInfo[] }>()
        for (const session of sessions) {
            session.dataTag
            for (const data of [session.rawData, session.queryData]) {
                if (data && !seen.has(data.info.id)) {
                    seen.set(data.info.id, {name: data.info.name, columns: data.info.columns})
                }
            }
        }
        return [...seen.values()]
    },

    nextQueryResultsName(): string {
        // Generate unique name query1 results, query2 results, ...
        let index = 1
        let name = `query${index} results`
        while (sessions.some((s) => s.name === name)) {
            index++
            name = `query${index} results`
        }
        return name
    },

    addQuerySession(query: string, data: TableData, sessionId?: string, name?: string) {
        const id = sessionId || crypto.randomUUID()
        const existingSession = sessions.find((s) => s.id === id)

        if (existingSession) {
            existingSession.rawData = data
            existingSession.queryRelationId = data.info.id
            existingSession.baseColumns = data.info.columns
            existingSession.sqlQuery = query
            existingSession.lastSuccessfulQuery = query
            existingSession.isQueryResult = true
            existingSession.error = null
            existingSession.selectedRow = null
            existingSession.dataTag++
            activeSessionId = id
            // Do not hide the SQL editor if it's already an editor
            if (!existingSession.isQueryEditor) {
                isSqlTabActive = false
            }
            return id
        }

        const label = name || this.nextQueryResultsName()

        const newSession: FileSession = {
            id,
            path: null,
            name: label,
            rawData: data,
            queryData: null,
            fileRelationId: null,
            queryRelationId: data.info.id,
            runId: null,
            loadingRaw: false,
            loadingQuery: false,
            loadingMoreRaw: false,
            loadingMoreQuery: false,
            error: null,
            baseColumns: data.info.columns,
            columnWidths: {},
            sortStates: [],
            view: emptyViewState(),
            selectedRow: null,
            inspectorTab: 'row',
            tableLayout: 'auto',
            lastMeasuredColumnsJson: null,
            dataTag: 0,
            isQueryResult: true,
            isQueryEditor: false,
            sqlQuery: query,
            lastSuccessfulQuery: query,
            originalName: label,
        }

        sessions.push(newSession)
        activeSessionId = id
        isSqlTabActive = false
        return id
    },

    async removeSession(id: string) {
        const index = sessions.findIndex((s) => s.id === id)
        if (index !== -1) {
            const removed = sessions[index]
            const path = removed.path
            sessions.splice(index, 1)
            if (activeSessionId === id) {
                activeSessionId =
                    sessions.length > 0 ? sessions[sessions.length - 1].id : null
            }

            if (removed.runId) {
                await cancelQuery(removed.runId).catch((e) => console.error('Failed to cancel query:', e))
            }
            for (const relationId of [removed.queryRelationId, removed.fileRelationId]) {
                if (relationId) {
                    await closeRelation(relationId).catch((e) => console.error('Failed to close relation:', e))
                }
            }

            // Stop watching the file if no other session is using it
            const otherSessionUsingFile = sessions.some((s) => s.path === path)
            if (path && !otherSessionUsingFile) {
                try {
                    await invoke('stop_watching', {filePath: path})
                } catch (e) {
                    console.error('Failed to stop watching file:', e)
                }
            }
        }
    },

    setData(newData: TableData, sessionId?: string, isSqlResult?: boolean) {
        const session = sessionId
            ? sessions.find((s) => s.id === sessionId)
            : this.activeSession

        const effectiveIsSql = this.usesSqlStorage(session, isSqlResult)

        if (session) {
            // A click while the page loaded pointed at the old rows.
            session.selectedRow = null
            if (effectiveIsSql) {
                session.queryData = newData
                session.loadingQuery = false
                session.error = null
                session.dataTag++
            } else {
                // Raw file data is per-session
                session.rawData = newData
                session.loadingRaw = false
                if (
                    session.sqlQuery === null ||
                    session.sqlQuery.trim().length === 0
                ) {
                    session.baseColumns = newData.info.columns
                }
                session.error = null
                session.dataTag++
            }
        }
    },

    setQuery(query: string | null) {
        const session = this.activeSession
        if (session) {
            session.sqlQuery = query && query.trim().length > 0 ? query : null
            if (session.sqlQuery === null) {
                session.queryData = null
                session.loadingQuery = false
                session.loadingMoreQuery = false
                session.dataTag++
            }
        }
    },

    resetQueryResults() {
        const session = this.activeSession
        if (session) {
            session.queryData = null
            session.loadingQuery = false
            session.loadingMoreQuery = false
            session.dataTag++
        }
    },

    appendRows(newRows: Row[], sessionId?: string, isSql?: boolean) {
        const session = sessionId
            ? sessions.find((s) => s.id === sessionId)
            : this.activeSession

        const effectiveIsSql = this.usesSqlStorage(session, isSql)

        if (session) {
            if (effectiveIsSql && session.queryData) {
                session.queryData = {
                    ...session.queryData,
                    rows: [...session.queryData.rows, ...newRows],
                }
                session.loadingMoreQuery = false
                session.dataTag++
            } else if (!effectiveIsSql && session.rawData) {
                // Raw file data is per-session
                session.rawData = {
                    ...session.rawData,
                    rows: [...session.rawData.rows, ...newRows],
                }
                session.loadingMoreRaw = false
                session.dataTag++
            }
        }
    },

    setLoading(isLoading: boolean, sessionId?: string, isSql?: boolean) {
        const session = sessionId
            ? sessions.find((s) => s.id === sessionId)
            : this.activeSession
        if (session) {
            const effectiveIsSql = this.usesSqlStorage(session, isSql)
            if (effectiveIsSql) {
                session.loadingQuery = isLoading
            } else {
                // Raw file loading is per-session
                session.loadingRaw = isLoading
            }
        }
    },

    setLoadingMore(isLoading: boolean, sessionId?: string, isSql?: boolean) {
        const session = sessionId
            ? sessions.find((s) => s.id === sessionId)
            : this.activeSession
        if (session) {
            const effectiveIsSql = this.usesSqlStorage(session, isSql)
            if (effectiveIsSql) {
                session.loadingMoreQuery = isLoading
            } else {
                // Raw file loading is per-session
                session.loadingMoreRaw = isLoading
            }
        }
    },

    setError(newError: string, sessionId?: string) {
        const session = sessionId
            ? sessions.find((s) => s.id === sessionId)
            : this.activeSession
        if (session) {
            session.error = newError
            session.loadingRaw = false
            session.loadingQuery = false
            session.loadingMoreRaw = false
            session.loadingMoreQuery = false
            // Clear previous results when error occurs
            if (isSqlTabActive) {
                session.queryData = null
                session.error = newError
                session.loadingQuery = false
                session.loadingMoreQuery = false
                session.dataTag++
            }
        }
    },

    clearError(sessionId?: string) {
        const session = sessionId
            ? sessions.find((s) => s.id === sessionId)
            : this.activeSession
        if (session) {
            session.error = null
        }
    },

    async renameSession(id: string, newName: string) {
        const session = sessions.find((s) => s.id === id)
        if (session) {
            session.name = newName
            const relationId =
                session.isQueryResult || session.isQueryEditor
                    ? session.queryRelationId
                    : session.fileRelationId
            if (relationId) {
                try {
                    const info = await renameRelation(relationId, newName)
                    for (const data of [session.rawData, session.queryData]) {
                        if (data?.info.id === info.id) data.info = info
                    }
                    session.dataTag++
                } catch (e) {
                    console.error('Failed to rename relation:', e)
                }
            }
        }
    },

    reorderSession(draggedId: string, targetId: string, position: 'before' | 'after' = 'before') {
        if (!draggedId || draggedId === targetId) return

        const draggedIndex = sessions.findIndex((s) => s.id === draggedId)
        const targetIndex = sessions.findIndex((s) => s.id === targetId)

        if (draggedIndex !== -1 && targetIndex !== -1) {
            const [draggedSession] = sessions.splice(draggedIndex, 1)
            const adjustedTargetIndex =
                draggedIndex < targetIndex ? targetIndex - 1 : targetIndex
            const insertIndex =
                position === 'after' ? adjustedTargetIndex + 1 : adjustedTargetIndex
            sessions.splice(insertIndex, 0, draggedSession)
        }
    },

    async loadParquetFile(
        filePath: string,
        forceReload: boolean = false,
        gotoFn?: (url: string) => Promise<void>
    ) {
        const existingSession = sessions.find((s) => s.path === filePath)
        if (existingSession && !forceReload) {
            activeSessionId = existingSession.id
            if (gotoFn) await gotoFn('/app')
            return
        }

        const sessionId = existingSession
            ? existingSession.id
            : this.addSession(filePath)
        this.setLoading(true, sessionId, false)

        try {
            const session = sessions.find((s) => s.id === sessionId)!
            const info = session.fileRelationId
                ? await describeRelation(session.fileRelationId)
                : await openFile(filePath)
            session.fileRelationId = info.id
            // A reloaded file may have lost columns the tab was sorted or filtered by.
            const names = new Set(info.columns.map((c) => c.name))
            session.sortStates = session.sortStates.filter((s) => names.has(s.column))
            session.view = pruneViewState(session.view, info.columns)
            const page = await this.firstPageForTab(sessionId, info, session.sortStates, session.view)
            if (page) this.setData(page, sessionId, false)

            if (gotoFn) await gotoFn('/app')

            if (isSupportedDataFile(filePath)) {
                await invoke('start_watching', {filePath})
            }
        } catch (error) {
            console.error('Error loading data file:', error)
            this.setError(errorMessage(error), sessionId)
        }
    },

    clearData() {
        sessions = []
        activeSessionId = null
    },
}

