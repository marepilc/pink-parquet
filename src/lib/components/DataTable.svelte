<script lang="ts">
  import { dataStore } from '$lib/stores/dataStore.svelte'
  import { message } from '@tauri-apps/plugin-dialog'
  import {
    columnHistogram,
    columnValues,
    copyRelationTsv,
    errorMessage,
    fetchRows,
    isEngineError,
    relationStats,
    type ColumnInfo,
    type Row,
    type ValueCount,
  } from '$lib/engine'
  import { tooltipStore } from '$lib/stores/tooltipStore.svelte'
  import { onMount, tick, untrack } from 'svelte'
  import QueryGuide from '$lib/components/query/QueryGuide.svelte'
  import TableToolbar from '$lib/components/TableToolbar.svelte'
  import InspectorPanel from '$lib/components/inspector/InspectorPanel.svelte'
  import ColumnsPanel from '$lib/components/ColumnsPanel.svelte'
  import { dtypeIcon } from '$lib/dtypeIcon'
  import FilterPopover from '$lib/components/FilterPopover.svelte'
  import { addValueFilter, displayColumns, emptyViewState, isFiltered, splitMatches } from '$lib/view'
  import { nextRow, revealDelta } from '$lib/selection'
  import { placeVertically } from '$lib/popover'

  let tableContainer: HTMLDivElement | undefined = $state()
  let containerWidth = $state(0)
  const BATCH_SIZE = 100
  const TOP_VALUES = 10
  const MIN_COL_WIDTH = 100
  const MAX_COL_WIDTH_PERCENT = 0.8 // Max 80% of window width

  const data = $derived(dataStore.data)
  // The tab's view, which edits change, and the view the shown rows were read
  // with; headers, highlights and pins follow the rows until the new page arrives.
  const view = $derived(dataStore.activeSession?.view ?? emptyViewState())
  const shown = $derived(data?.view ?? emptyViewState())
  // Visible columns in display order; rows come back in the same order.
  const columns = $derived(displayColumns(data?.info.columns || [], shown))
  const filtered = $derived(isFiltered(shown))
  const highlight = $derived(shown.search.trim())
  const rows = $derived(data?.rows || [])

  const totalRows = $derived(dataStore.totalRows)
  const loadedRows = $derived(dataStore.loadedRows)
  const hasMoreRows = $derived(loadedRows < totalRows)
  const isLoadingMore = $derived(dataStore.loadingMore)
  const selectedRow = $derived(dataStore.selectedRow)

  // Column sizing & resizing (persisted in dataStore)
  let resizingColumn = $state<string | null>(null)
  let resizeStartX = $state(0)
  let resizeStartWidth = $state(0)

  const columnWidths = $derived(dataStore.columnWidths)
  const tableLayout = $derived(dataStore.tableLayout)

  // Track header cells to measure natural widths
  let headerCells: HTMLTableCellElement[] = $state([])

  // Column sorting - multiple columns support handled in dataStore
  const sortStates = $derived(dataStore.sortStates)

  // Context menu
  let contextMenu = $state<{
    visible: boolean
    x: number
    y: number
    type: 'cell' | 'header'
    rowIndex?: number
    colIndex?: number
  }>({ visible: false, x: 0, y: 0, type: 'cell' })

  let contextMenuElement: HTMLElement | undefined = $state()

  // Column stats popover
  let statsPopover = $state<{
    columnIndex: number | null
    stats: any
    histogram: {
      bins: number[]
      counts: number[]
      min: number
      max: number
    } | null
    topValues: ValueCount[] | null
    loading: boolean
    isOpen: boolean
  }>({
    columnIndex: null,
    stats: null,
    histogram: null,
    topValues: null,
    loading: false,
    isOpen: false,
  })

  let statsPopoverElement: HTMLElement | undefined = $state()
  // The latest stats read; a slower earlier one must not fill the popover.
  let statsRead = 0

  // Histogram tooltip
  let histogramTooltip = $state<{
    text: string
    x: number
    y: number
  }>({ text: '', x: 0, y: 0 })

  let histogramTooltipElement: HTMLElement | undefined = $state()

  function formatNumber(value: number, decimals: number = 2): string {
    const fixed = value.toFixed(decimals)
    // Only remove trailing zeros if there's a decimal point
    if (!fixed.includes('.')) {
      return fixed // Integer, no decimal point - keep as-is
    }
    // Remove trailing zeros after decimal point
    return fixed.replace(/\.?0+$/, '')
  }

  function showHistogramTooltip(
    event: MouseEvent,
    binIndex: number,
    count: number,
    bins: number[]
  ) {
    const rect = (event.target as SVGElement).getBoundingClientRect()
    const binStart = bins[binIndex]
    const binEnd = bins[binIndex + 1]
    const rangeText = `${formatNumber(binStart, 2)} - ${formatNumber(binEnd, 2)}`
    const countText = `Count: ${formatNumber(count, 0)}`

    histogramTooltip = {
      text: `${rangeText}\n${countText}`,
      x: rect.left + rect.width / 2,
      y: rect.top - 8,
    }

    if (histogramTooltipElement) {
      histogramTooltipElement.style.left = `${histogramTooltip.x}px`
      histogramTooltipElement.style.top = `${histogramTooltip.y}px`
      histogramTooltipElement.showPopover()
    }
  }

  function hideHistogramTooltip() {
    if (histogramTooltipElement) {
      histogramTooltipElement.hidePopover()
    }
  }

  function startResize(event: MouseEvent, columnName: string) {
    event.preventDefault()
    const th = (event.target as HTMLElement).closest('th')
    if (!th) return

    resizingColumn = columnName
    resizeStartX = event.clientX
    resizeStartWidth =
      dataStore.columnWidths[columnName] || th.offsetWidth || MIN_COL_WIDTH

    document.addEventListener('mousemove', handleResize)
    document.addEventListener('mouseup', stopResize)
  }

  function handleResize(event: MouseEvent) {
    if (resizingColumn === null) return

    let diff = event.clientX - resizeStartX
    const maxWidth = window.innerWidth * MAX_COL_WIDTH_PERCENT

    const newWidths = { ...dataStore.columnWidths }
    newWidths[resizingColumn] = Math.max(
      MIN_COL_WIDTH,
      Math.min(maxWidth, resizeStartWidth + diff)
    )
    dataStore.columnWidths = newWidths
  }

  function stopResize() {
    resizingColumn = null
    document.removeEventListener('mousemove', handleResize)
    document.removeEventListener('mouseup', stopResize)
  }

  async function handleSortClick(columnName: string, ascending: boolean) {
    if (!dataStore.displayRelationId()) return

    const existingIndex = sortStates.findIndex((s) => s.column === columnName)
    let newSortStates = [...sortStates]

    if (existingIndex !== -1) {
      const currentSort = sortStates[existingIndex]

      if (currentSort.ascending === ascending) {
        // Clicking the same direction toggles off (remove this column from multi-sort)
        newSortStates = newSortStates.filter((s) => s.column !== columnName)
      } else {
        // Change direction for this column, keep its position in the ordering
        newSortStates[existingIndex] = { column: columnName, ascending }
      }
    } else {
      // Add a new column to the end for multi-sorting
      newSortStates.push({ column: columnName, ascending })
    }

    dataStore.sortStates = newSortStates

    // Reload data with a new sort
    await reloadData()
  }

  function getSortOrder(columnName: string): number | null {
    const index = sortStates.findIndex((s) => s.column === columnName)
    return index !== -1 ? index + 1 : null
  }

  function getSortDirection(columnName: string): boolean | null {
    const sort = sortStates.find((s) => s.column === columnName)
    return sort ? sort.ascending : null
  }

  // Filter popover for one column; hidden columns can be filtered from their chip.
  let filterTarget = $state<{ column: ColumnInfo; anchor: HTMLElement } | null>(null)

  // The popover closes itself on pointerdown outside it; a click on the same
  // anchor right after that is the user closing it, not reopening it.
  let filterClosed: { anchor: HTMLElement; at: number } | null = null

  function openFilter(name: string, anchor: HTMLElement) {
    const column = data?.info.columns.find((c) => c.name === name)
    if (!column) return
    if (filterClosed?.anchor === anchor && performance.now() - filterClosed.at < 400) return
    filterTarget = { column, anchor }
  }

  function closeFilter() {
    if (filterTarget) filterClosed = { anchor: filterTarget.anchor, at: performance.now() }
    filterTarget = null
  }

  function hasFilter(name: string): boolean {
    return view.filters.some((f) => f.column === name)
  }

  function filterFromMenu() {
    const i = contextMenu.colIndex
    const name = i !== undefined ? columns[i]?.name : undefined
    closeContextMenu()
    if (name && i !== undefined && headerCells[i]) openFilter(name, headerCells[i])
  }

  let columnsAnchor = $state<HTMLElement | null>(null)
  let columnsClosed: { anchor: HTMLElement; at: number } | null = null

  function openColumns(anchor: HTMLElement) {
    if (columnsClosed?.anchor === anchor && performance.now() - columnsClosed.at < 400) return
    columnsAnchor = anchor
  }

  function closeColumns() {
    if (columnsAnchor) columnsClosed = { anchor: columnsAnchor, at: performance.now() }
    columnsAnchor = null
  }

  function updateView(patch: Partial<typeof view>) {
    const session = dataStore.activeSession
    if (session) dataStore.setView(session.id, { ...view, ...patch })
  }

  function hideFromMenu() {
    const name = contextMenu.colIndex !== undefined ? columns[contextMenu.colIndex]?.name : undefined
    closeContextMenu()
    if (name && columns.length > 1) updateView({ hidden: [...view.hidden, name] })
  }

  function togglePinFromMenu() {
    const name = contextMenu.colIndex !== undefined ? columns[contextMenu.colIndex]?.name : undefined
    closeContextMenu()
    if (!name) return
    updateView({
      pinned: view.pinned.includes(name)
        ? view.pinned.filter((n) => n !== name)
        : [...view.pinned, name],
    })
  }

  // Pinned columns come first in `columns`; each sticks at the summed width
  // of the pinned columns before it, measured from the rendered header.
  const pinnedCount = $derived(columns.filter((c) => shown.pinned.includes(c.name)).length)
  let pinnedLeft = $state<number[]>([])

  $effect(() => {
    const count = pinnedCount
    columnWidths
    columns
    requestAnimationFrame(() => {
      const offsets: number[] = []
      let left = 0
      for (let i = 0; i < count; i++) {
        offsets.push(left)
        left += headerCells[i]?.getBoundingClientRect().width ?? 0
      }
      pinnedLeft = offsets
    })
  })

  function pinStyle(i: number): string {
    return i < pinnedCount ? `left:${pinnedLeft[i] ?? 0}px;` : ''
  }

  function shouldUseSqlQuery(session = dataStore.activeSession): boolean {
    if (!session) return false

    if (session.isQueryResult) {
      return !!session.sqlQuery?.trim()
    }

    return dataStore.isSqlTabActive && dataStore.isQueryMode
  }


  async function reloadData() {
    const session = dataStore.activeSession
    if (!session) return

    // Reset scroll position when reloading data (e.g. after sort change)
    if (tableContainer) {
      tableContainer.scrollTop = 0
    }

    const isQuery = shouldUseSqlQuery(session)
    const current = dataStore.data
    const relationId = dataStore.displayRelationId(session)
    if (!relationId || !current) return
    dataStore.setLoading(true, session.id, isQuery)

    try {
      // Null when a newer read of this tab superseded this one.
      const page = await dataStore.firstPageForTab(session.id, current.info, session.sortStates, session.view)
      if (page) dataStore.setData(page, session.id, isQuery)
    } catch (error) {
      console.error('Error reloading data:', error)
      dataStore.setError(errorMessage(error), session.id)
    }
  }

  // The page being read, so a selection move can wait for it.
  let moreRowsRead: Promise<void> = Promise.resolve()

  function loadMoreRows(): Promise<void> {
    if (isLoadingMore || !hasMoreRows) return moreRowsRead
    moreRowsRead = readMoreRows()
    return moreRowsRead
  }

  async function readMoreRows() {
    const session = dataStore.activeSession
    if (!session) return

    const relationId = dataStore.displayRelationId(session)
    if (!relationId) return
    const isQuery = shouldUseSqlQuery(session)
    const isCurrent = dataStore.watchRead(session.id)
    dataStore.setLoadingMore(true, session.id, isQuery)

    try {
      const newRows = await fetchRows(relationId, loadedRows, BATCH_SIZE, dataStore.viewSpec(session))
      if (!isCurrent()) {
        dataStore.setLoadingMore(false, session.id, isQuery)
        return
      }
      dataStore.appendRows(newRows, session.id, isQuery)
    } catch (error) {
      console.error('Error loading more rows:', error)
      dataStore.setLoadingMore(false, session.id, isQuery)
    }
  }

  function selectRow(index: number) {
    const session = dataStore.activeSession
    // While a new page loads, positions still point at the old rows.
    if (session && !dataStore.loading) dataStore.selectRow(session.id, index)
  }

  function openRowInInspector(index: number) {
    selectRow(index)
    dataStore.toggleInspector(true)
  }

  function focusTable() {
    tableContainer?.focus({ preventScroll: true })
  }

  function toggleInspector() {
    dataStore.toggleInspector()
    // So arrow keys keep moving the selection right after clicking the button.
    focusTable()
  }

  /** The first row fully in sight below the sticky header. */
  function firstVisibleRow(): number {
    const body = tableContainer?.querySelector('tbody') as HTMLTableSectionElement | null
    const header = tableContainer?.querySelector('thead')
    if (!tableContainer || !body || !header) return 0
    const edge = tableContainer.getBoundingClientRect().top + tableContainer.clientTop + header.offsetHeight
    const index = Array.from(body.rows).findIndex((row) => row.getBoundingClientRect().top >= edge)
    return Math.max(0, index)
  }

  function revealRow(index: number) {
    const body = tableContainer?.querySelector('tbody') as HTMLTableSectionElement | null
    const header = tableContainer?.querySelector('thead')
    const row = body?.rows[index]
    if (!tableContainer || !row || !header) return
    const viewTop = tableContainer.getBoundingClientRect().top + tableContainer.clientTop
    const { top, bottom } = row.getBoundingClientRect()
    tableContainer.scrollTop += revealDelta(
      top - viewTop,
      bottom - viewTop,
      header.offsetHeight,
      tableContainer.clientHeight
    )
  }

  // Arrow keys wait for the next page, so one move at a time.
  let movingSelection = false

  async function moveSelection(delta: number) {
    const session = dataStore.activeSession
    if (!session || dataStore.loading || movingSelection) return
    const from = session.selectedRow
    const target = nextRow(from, delta, totalRows, from === null ? firstVisibleRow() : 0)
    if (target === null || target === from) {
      if (from !== null) revealRow(from)
      return
    }
    if (target >= loadedRows - 1 && hasMoreRows) {
      movingSelection = true
      try {
        await loadMoreRows()
      } finally {
        movingSelection = false
      }
      // The tab or the view may have changed meanwhile.
      if (dataStore.activeSession?.id !== session.id || session.selectedRow !== from) return
    }
    const index = Math.min(target, dataStore.loadedRows - 1)
    if (index < 0) return
    dataStore.selectRow(session.id, index)
    await tick()
    revealRow(index)
  }

  function handleTableKeydown(event: KeyboardEvent) {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
    event.preventDefault()
    moveSelection(event.key === 'ArrowDown' ? 1 : -1)
  }

  function handleCellContextMenu(
    event: MouseEvent,
    rowIndex: number,
    colIndex: number
  ) {
    event.preventDefault()
    tooltipStore.hideImmediate()

    // Set initial position
    contextMenu = {
      visible: true,
      x: event.clientX,
      y: event.clientY,
      type: 'cell',
      rowIndex,
      colIndex,
    }

    // Adjust position to stay within viewport
    adjustContextMenuPosition()
  }

  function handleHeaderContextMenu(event: MouseEvent, colIndex: number) {
    event.preventDefault()
    tooltipStore.hideImmediate()

    // Set initial position
    contextMenu = {
      visible: true,
      x: event.clientX,
      y: event.clientY,
      type: 'header',
      colIndex,
    }

    // Adjust position to stay within viewport
    adjustContextMenuPosition()
  }

  function adjustContextMenuPosition() {
    if (!contextMenuElement) {
      // Menu not rendered yet, defer adjustment
      queueMicrotask(() => adjustContextMenuPosition())
      return
    }

    const rect = contextMenuElement.getBoundingClientRect()
    const viewportWidth = window.innerWidth
    const viewportHeight = window.innerHeight
    const padding = 16

    let { x, y } = contextMenu

    // Adjust horizontal position if overflowing right edge
    if (x + rect.width > viewportWidth - padding) {
      x = viewportWidth - rect.width - padding
    }

    // Ensure not too far left
    if (x < padding) {
      x = padding
    }

    // Adjust vertical position if overflowing bottom edge
    if (y + rect.height > viewportHeight - padding) {
      y = viewportHeight - rect.height - padding
    }

    // Ensure not too far up
    if (y < padding) {
      y = padding
    }

    // Update position if it changed
    if (x !== contextMenu.x || y !== contextMenu.y) {
      contextMenu = { ...contextMenu, x, y }
    }
  }

  function closeContextMenu() {
    contextMenu = { visible: false, x: 0, y: 0, type: 'cell' }
  }

  async function copyValue() {
    if (
      contextMenu.rowIndex !== undefined &&
      contextMenu.colIndex !== undefined
    ) {
      const value = rows[contextMenu.rowIndex][contextMenu.colIndex]
      await navigator.clipboard.writeText(value ?? '')
    }
    closeContextMenu()
  }

  function rowToTsv(row: Row): string {
    return row.map((v) => v ?? '').join('\t')
  }

  async function copyRow() {
    if (contextMenu.rowIndex !== undefined) {
      const rowData = rowToTsv(rows[contextMenu.rowIndex])
      await navigator.clipboard.writeText(rowData)
    }
    closeContextMenu()
  }

  async function copyTable() {
    try {
      const relationId = dataStore.displayRelationId()
      if (!relationId) throw new Error('No data loaded')
      const tableData = await copyRelationTsv(relationId, dataStore.viewSpec())
      await navigator.clipboard.writeText(tableData)
    } catch (error) {
      console.error('Error copying table:', errorMessage(error))
      if (isEngineError(error) && error.kind === 'unsupported') {
        // e.g. over the row limit: say so instead of copying a partial table
        closeContextMenu()
        await message(error.message, { title: 'Copy table', kind: 'warning' })
        return
      }
      // Fallback to copying loaded rows if a backend fails
      const tableData = rows.map(rowToTsv).join('\n')
      await navigator.clipboard.writeText(tableData)
    }
    closeContextMenu()
  }

  async function copyColumnName() {
    if (contextMenu.colIndex !== undefined) {
      const columnName = columns[contextMenu.colIndex]?.name || ''
      await navigator.clipboard.writeText(columnName)
    }
    closeContextMenu()
  }

  async function copyHeaderRow() {
    const headerRow = columns.map((col) => col.name).join('\t')
    await navigator.clipboard.writeText(headerRow)
    closeContextMenu()
  }

  async function handleHeaderClick(event: MouseEvent, colIndex: number) {
    // Don't trigger if clicking on sort buttons or resize handle
    if ((event.target as HTMLElement).closest('.sort-button, .resize-handle, .filter-button')) {
      return
    }

    // Toggle: if clicking the same column that's already showing stats, close it
    if (statsPopover.isOpen && statsPopover.columnIndex === colIndex) {
      if (statsPopoverElement) {
        statsPopoverElement.hidePopover()
      }
      statsPopover.isOpen = false
      return
    }

    const headerCell = event.currentTarget as HTMLElement
    const read = ++statsRead
    const isCurrent = () => read === statsRead && statsPopover.isOpen

    statsPopover = {
      columnIndex: colIndex,
      stats: null,
      histogram: null,
      topValues: null,
      loading: true,
      isOpen: true,
    }

    // Show the popover
    if (statsPopoverElement) {
      statsPopoverElement.showPopover()
      placeStatsPopover(headerCell)
    }

    // Fetch statistics for this column
    try {
      const relationId = dataStore.displayRelationId()
      if (!relationId) return
      const columnName = columns[colIndex]?.name
      if (!columnName) return

      const spec = dataStore.viewSpec()
      const [allStats, topValues] = await Promise.all([
        relationStats(relationId, spec),
        columnValues(relationId, columnName, spec, undefined, TOP_VALUES).catch((valuesError) => {
          console.error('Error fetching top values:', errorMessage(valuesError))
          return null
        }),
      ])
      if (!isCurrent()) return
      statsPopover.topValues = topValues
      if (allStats[columnName]) {
        statsPopover.stats = allStats[columnName]
      }

      // Fetch histogram for numeric columns
      if (isNumericColumn(colIndex)) {
        try {
          const histogram = await columnHistogram(relationId, columnName, 20, spec)
          if (!isCurrent()) return
          statsPopover.histogram = histogram
        } catch (histError) {
          console.error('Error fetching histogram:', errorMessage(histError))
          if (!isCurrent()) return
          statsPopover.histogram = null
        }
      }

      statsPopover.loading = false
      // It has its real size now.
      await tick()
      if (isCurrent()) placeStatsPopover(headerCell)
    } catch (error) {
      console.error('Error fetching statistics:', error)
      if (isCurrent()) statsPopover.loading = false
    }
  }

  function filterOnValue(column: string, value: string | null) {
    const session = dataStore.activeSession
    closeStatsPopover()
    focusTable()
    if (!session) return
    const next = addValueFilter(session.view, column, value)
    if (next !== session.view) dataStore.setView(session.id, next)
  }

  /** Below the header cell if it fits, inside the window. */
  function placeStatsPopover(anchor: HTMLElement) {
    if (!statsPopoverElement) return
    statsPopoverElement.style.maxHeight = 'none'
    const rect = anchor.getBoundingClientRect()
    const size = statsPopoverElement.getBoundingClientRect()
    const margin = 16
    const left = Math.max(margin, Math.min(rect.left, window.innerWidth - size.width - margin))
    const { top, maxHeight } = placeVertically(rect.top, rect.bottom, size.height, window.innerHeight)
    statsPopoverElement.style.left = `${left}px`
    statsPopoverElement.style.top = `${top}px`
    statsPopoverElement.style.maxHeight = `${maxHeight}px`
  }

  function closeStatsPopover() {
    statsRead++
    if (statsPopoverElement) {
      statsPopoverElement.hidePopover()
    }
    statsPopover = {
      columnIndex: null,
      stats: null,
      histogram: null,
      topValues: null,
      loading: false,
      isOpen: false,
    }
  }

  function isNumericColumn(colIndex: number): boolean {
    const kind = columns[colIndex]?.kind
    return kind === 'integer' || kind === 'float' || kind === 'decimal'
  }

  function handleScroll() {
    tooltipStore.hideImmediate()
    if (!tableContainer) return

    const { scrollTop, scrollHeight, clientHeight } = tableContainer
    const scrollPercentage = (scrollTop + clientHeight) / scrollHeight

    // Load more when scrolled to 70%
    if (scrollPercentage > 0.7 && hasMoreRows && !isLoadingMore) {
      loadMoreRows()
    }
  }

  // Closing the inspector drops focus; give it back so arrow keys keep working.
  $effect(() => {
    if (!dataStore.inspectorOpen && document.activeElement === document.body) focusTable()
  })

  onMount(() => {
    const offView = dataStore.onViewChange((sessionId) => {
      if (sessionId !== dataStore.activeSessionId) return
      // The stats popover points at a column index of the old view.
      closeStatsPopover()
      reloadData()
    })
    // After mount and when columns rendered, measure natural header widths
    // Defer to the next microtask / paint without making the function async
    queueMicrotask(() => {
      measureAndLockColumnWidths()
    })
    return () => {
      offView()
    }
  })

  // Reset scroll position when switching between SQL and Raw data views
  $effect(() => {
    // We want to trigger this when isSqlTabActive changes
    dataStore.isSqlTabActive

    // untrack to avoid dependency on tableContainer if it were reactive (it is a $state)
    // but more importantly, we just want to perform the action
    untrack(() => {
      if (tableContainer) {
        tableContainer.scrollTop = 0
      }
    })
  })

  // Re-measure when columns structure actually changes
  $effect(() => {
    // Accessing columns makes this effect run whenever they change. Widths are
    // kept by name, so hiding or pinning only re-measures when a shown column
    // has no width yet.
    const colsCount = columns.length
    const session = dataStore.activeSession

    if (colsCount === 0 || !session) {
      return
    }

    const currentColumnsJson = JSON.stringify(
      (data?.info.columns ?? []).map((c) => ({ name: c.name, dtype: c.dtype }))
    )
    const shown = columns.map((c) => c.name)

    // Use untrack to prevent reading/writing columnWidths from retriggering this effect
    untrack(() => {
      // Check against a per-session column structure marker to avoid unnecessary re-measures when switching tabs
      if (
        session.lastMeasuredColumnsJson === currentColumnsJson &&
        shown.every((name) => session.columnWidths[name])
      ) {
        return
      }

      session.lastMeasuredColumnsJson = currentColumnsJson

      // Reset layout to auto to let the browser compute natural widths when columns update
      dataStore.tableLayout = 'auto'
      // Clear previous column widths to allow re-calculation
      dataStore.columnWidths = {}

      // Defer measurement to the next microtask / paint
      queueMicrotask(() => {
        measureAndLockColumnWidths()
      })
    })
  })

  function measureAndLockColumnWidths() {
    if (!headerCells || headerCells.length === 0) return
    const newWidths: Record<string, number> = {}
    const colsCount = columns.length
    const maxWidth = window.innerWidth * MAX_COL_WIDTH_PERCENT

    for (let i = 0; i < colsCount; i++) {
      const cell = headerCells[i]
      if (!cell) continue
      // Compute content width (what <col> width applies to) to avoid double-counting paddings/borders
      const cs = getComputedStyle(cell)
      const padL = parseFloat(cs.paddingLeft || '0')
      const padR = parseFloat(cs.paddingRight || '0')
      const bordL = parseFloat(cs.borderLeftWidth || '0')
      const bordR = parseFloat(cs.borderRightWidth || '0')
      const boxW = cell.offsetWidth || MIN_COL_WIDTH
      const contentW = Math.max(0, boxW - padL - padR - bordL - bordR)
      const natural = Math.ceil(contentW)
      // Apply min and max constraints
      newWidths[columns[i].name] = Math.max(MIN_COL_WIDTH, Math.min(maxWidth, natural))
    }
    if (Object.keys(newWidths).length > 0) {
      dataStore.columnWidths = newWidths
      dataStore.tableLayout = 'fixed'
    }
  }
</script>

<div class="data-table-container">
  {#if dataStore.error}
    <div class="error-banner">
      <div class="error-content">
        <svg
          xmlns="http://www.w3.org/2000/svg"
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <circle cx="12" cy="12" r="10" />
          <line x1="12" y1="8" x2="12" y2="12" />
          <line x1="12" y1="16" x2="12.01" y2="16" />
        </svg>
        <span class="error-label">Error:</span>
        <span class="error-message">{dataStore.error}</span>
      </div>
      <button
        class="error-dismiss"
        onclick={() => dataStore.clearError()}
        aria-label="Dismiss error"
        title="Dismiss"
      >
        <svg
          xmlns="http://www.w3.org/2000/svg"
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <line x1="18" y1="6" x2="6" y2="18" />
          <line x1="6" y1="6" x2="18" y2="18" />
        </svg>
      </button>
    </div>
  {/if}

  {#if dataStore.activeSession?.isQueryEditor && !data}
    <QueryGuide />
  {:else if !data}
    <QueryGuide />
  {:else}
    <TableToolbar onEditFilter={openFilter} onOpenColumns={openColumns} onToggleInspector={toggleInspector} />
    <div class="table-body">
      <!-- Table container with scroll -->
      <!-- Holds the focus for arrow keys; the rows inside are the grid. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
      <div
        bind:this={tableContainer}
        bind:clientWidth={containerWidth}
        class="table-scroll-container"
        tabindex="0"
        onscroll={handleScroll}
        onkeydown={handleTableKeydown}
      >
        <table
          role="grid"
          class="data-table"
          class:layout-fixed={tableLayout === 'fixed'}
          class:layout-auto={tableLayout === 'auto'}
        >
          <colgroup>
            {#each columns as column (column.name)}
              {#if columnWidths[column.name]}
                <col style="width: {columnWidths[column.name]}px;" />
              {:else}
                <col />
              {/if}
            {/each}
          </colgroup>
          <thead class="table-header">
            <tr class="header-row">
              {#each columns as column, i}
                <th
                  bind:this={headerCells[i]}
                  class="header-cell"
                  class:pinned={i < pinnedCount}
                  class:last-pinned={i === pinnedCount - 1}
                  style={`min-width:${MIN_COL_WIDTH}px;${pinStyle(i)}`}
                  onclick={(e) => handleHeaderClick(e, i)}
                  oncontextmenu={(e) => handleHeaderContextMenu(e, i)}
                >
                  <!-- Reference-style layout: inline flex with content and control rail.
                     Content stack has ellipsis on both name and dtype text. No borders. -->
                  <div class="header-layout">
                    <!-- Content stack (flex-1) -->
                    <div class="header-content">
                      <div class="column-name">
                        <!-- svelte-ignore a11y_no_static_element_interactions -->
                        <span
                          class="column-name-text"
                          onmouseenter={(e) => tooltipStore.show(e.currentTarget, column.name, e.clientX, e.clientY)}
                          onmousemove={(e) => {
                            if (tooltipStore.visible) {
                              tooltipStore.hide()
                            } else {
                              tooltipStore.show(e.currentTarget, column.name, e.clientX, e.clientY)
                            }
                          }}
                          onmouseleave={() => tooltipStore.hide()}
                          >{column.name}</span
                        >
                      </div>
                      {#key column.dtype}
                        {@const IconComponent = dtypeIcon(column)}
                        <div class="column-dtype">
                          <span class="dtype-icon primary-color">
                            <IconComponent size={18} className="dtype-icon-svg" />
                          </span>
                          <!-- svelte-ignore a11y_no_static_element_interactions -->
                          <span
                            class="dtype-text"
                            onmouseenter={(e) => tooltipStore.show(e.currentTarget, column.dtype, e.clientX, e.clientY)}
                            onmousemove={(e) => {
                              if (tooltipStore.visible) {
                                tooltipStore.hide()
                              } else {
                                tooltipStore.show(e.currentTarget, column.dtype, e.clientX, e.clientY)
                              }
                            }}
                            onmouseleave={() => tooltipStore.hide()}
                            >{column.dtype}</span
                          >
                          <button
                            type="button"
                            class="filter-button"
                            class:filter-active={hasFilter(column.name)}
                            title="Filter"
                            aria-label={`Filter ${column.name}`}
                            tabindex="-1"
                            onclick={(e) => {
                              e.stopPropagation()
                              openFilter(column.name, e.currentTarget)
                            }}
                          >
                            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linejoin="round" aria-hidden="true">
                              <path d="M3 4h18l-7 8.5V19l-4 2v-8.5z" />
                            </svg>
                          </button>
                        </div>
                      {/key}
                    </div>

                    <!-- Control rail (fixed width), vertically distributed, right-aligned -->
                    {#if !dataStore.isQueryMode}
                      <div class="control-rail">
                        <button
                          class="sort-button ascending"
                          class:sort-active={getSortDirection(column.name) ===
                            true}
                          class:sort-inactive={getSortDirection(column.name) !==
                            true}
                          title="Sort ascending"
                          onclick={() =>
                            !dataStore.isQueryMode &&
                            handleSortClick(column.name, true)}
                          disabled={dataStore.isQueryMode}
                          tabindex="-1"
                        >
                        </button>
                        {#if getSortOrder(column.name) !== null}
                          <span class="sort-order-visible"
                            >{getSortOrder(column.name)}</span
                          >
                        {:else}
                          <span class="sort-order-hidden" aria-hidden="true"
                            >0</span
                          >
                        {/if}
                        <button
                          class="sort-button descending"
                          class:sort-active={getSortDirection(column.name) ===
                            false}
                          class:sort-inactive={getSortDirection(column.name) !==
                            false}
                          title="Sort descending"
                          onclick={() =>
                            !dataStore.isQueryMode &&
                            handleSortClick(column.name, false)}
                          disabled={dataStore.isQueryMode}
                          tabindex="-1"
                        >
                        </button>
                      </div>
                    {/if}
                  </div>

                  <!-- Resize handle at the far right -->
                  <button
                    type="button"
                    aria-label="Resize column"
                    title="Resize column"
                    class="resize-handle"
                    onmousedown={(e) => startResize(e, column.name)}
                    tabindex="-1"
                  >
                    <span class="resize-handle-line"></span>
                  </button>
                </th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#if rows.length > 0}
              {#each rows as row, index (index)}
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <tr
                  class="data-row"
                  class:selected={index === selectedRow}
                  aria-selected={index === selectedRow}
                  onclick={() => selectRow(index)}
                  ondblclick={() => openRowInInspector(index)}
                >
                  {#each row as cell, colIndex}
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <td
                      class="data-cell"
                      class:pinned={colIndex < pinnedCount}
                      class:last-pinned={colIndex === pinnedCount - 1}
                      style={`min-width:${MIN_COL_WIDTH}px;${pinStyle(colIndex)}`}
                      onmouseenter={(e) => tooltipStore.show(e.currentTarget, cell ?? 'NULL', e.clientX, e.clientY)}
                      onmousemove={(e) => {
                        if (tooltipStore.visible) {
                          tooltipStore.hide()
                        } else {
                          tooltipStore.show(e.currentTarget, cell ?? 'NULL', e.clientX, e.clientY)
                        }
                      }}
                      onmouseleave={() => tooltipStore.hide()}
                      oncontextmenu={(e) =>
                        handleCellContextMenu(e, index, colIndex)}
                    >
                      {#if cell === null}
                        <span class="null-cell">NULL</span>
                      {:else if highlight}
                        {#each splitMatches(cell, highlight) as part}{#if part.match}<mark
                              class="search-match">{part.text}</mark
                            >{:else}{part.text}{/if}{/each}
                      {:else}
                        {cell}
                      {/if}
                    </td>
                  {/each}
                </tr>
              {/each}
            {:else if !dataStore.loading && dataStore.hasData}
              <tr>
                <td colspan={columns.length || 1} class="empty-state">
                  <!-- Kept in view however wide the table is -->
                  <div class="empty-state-content" style={`width:${containerWidth}px`}>
                    <span class="empty-state-title"
                      >{filtered
                        ? 'No rows match'
                        : dataStore.isSqlTabActive
                          ? 'No SQL results'
                          : 'No data'}</span
                    >
                    {#if filtered}
                      <span class="empty-state-hint">Change or clear the filters and search</span>
                    {:else if dataStore.isSqlTabActive && !dataStore.currentQuery}
                      <span class="empty-state-hint"
                        >Enter a query and press Run</span
                      >
                    {/if}
                  </div>
                </td>
              </tr>
            {/if}

            <!-- Loading indicator -->
            {#if isLoadingMore}
              <tr>
                <td colspan={columns.length} class="loading-cell">
                  <div class="loading-content">
                    <div class="loading-spinner"></div>
                    <span>Loading more rows...</span>
                  </div>
                </td>
              </tr>
            {/if}
          </tbody>
        </table>
      </div>
      {#if dataStore.inspectorOpen}
        <InspectorPanel />
      {/if}
    </div>
  {/if}

  <!-- Context Menu -->
  {#if contextMenu.visible}
    <div
      bind:this={contextMenuElement}
      class="context-menu"
      style={`left: ${contextMenu.x}px; top: ${contextMenu.y}px;`}
      role="menu"
      tabindex="-1"
      onmouseleave={closeContextMenu}
    >
      {#if contextMenu.type === 'cell'}
        <button class="context-menu-item" onclick={copyValue} role="menuitem">
          Copy Value
        </button>
        <button class="context-menu-item" onclick={copyRow} role="menuitem">
          Copy Row
        </button>
        <button class="context-menu-item" onclick={copyTable} role="menuitem">
          Copy Table
        </button>
      {:else}
        <button class="context-menu-item" onclick={filterFromMenu} role="menuitem">
          Filter…
        </button>
        <button
          class="context-menu-item"
          onclick={hideFromMenu}
          role="menuitem"
          disabled={columns.length <= 1}
        >
          Hide Column
        </button>
        <button class="context-menu-item" onclick={togglePinFromMenu} role="menuitem">
          {contextMenu.colIndex !== undefined && view.pinned.includes(columns[contextMenu.colIndex]?.name)
            ? 'Unpin'
            : 'Pin to Left'}
        </button>
        <button
          class="context-menu-item"
          onclick={copyColumnName}
          role="menuitem"
        >
          Copy Column Name
        </button>
        <button
          class="context-menu-item"
          onclick={copyHeaderRow}
          role="menuitem"
        >
          Copy Header Row
        </button>
      {/if}
    </div>
  {/if}

  <!-- Stats Popover using native Popover API -->
  <div
    bind:this={statsPopoverElement}
    class="stats-popover"
    popover="auto"
    id="column-stats-popover"
  >
    {#if statsPopover.columnIndex !== null}
      {@const col = columns[statsPopover.columnIndex]}
      {@const isNumeric = isNumericColumn(statsPopover.columnIndex)}
      <div class="stats-header">
        <h3 class="stats-title">
          {col?.name || 'Column Statistics'}
          {#if filtered}<span class="stats-filtered">(filtered)</span>{/if}
        </h3>
        <button
          class="stats-close"
          onclick={closeStatsPopover}
          aria-label="Close"
        >
          <svg
            width="16"
            height="16"
            viewBox="0 0 16 16"
            fill="none"
            xmlns="http://www.w3.org/2000/svg"
          >
            <line
              x1="4"
              y1="4"
              x2="12"
              y2="12"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
            />
            <line
              x1="12"
              y1="4"
              x2="4"
              y2="12"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
            />
          </svg>
        </button>
      </div>

      {#if statsPopover.loading}
        <div class="stats-loading">Loading statistics...</div>
      {:else if statsPopover.stats}
        {@const totalRows = dataStore.totalRows}
        {@const statsOrder = [
          'null_values',
          'true_count',
          'false_count',
          'min',
          'max',
          'mean',
          'percentile_25',
          'median',
          'percentile_75',
          'unique_values',
        ]}
        {@const sortedStats = statsOrder
          .filter((key) => key in statsPopover.stats)
          .map((key) => [key, statsPopover.stats[key]])}
        {@const isIntegerColumn = col?.kind === 'integer'}
        <div class="stats-content">
          {#each sortedStats as [key, value]}
            {@const isNullValues = key === 'null_values'}
            {@const isMinMax = key === 'min' || key === 'max'}
            {@const displayValue =
              isNullValues && typeof value === 'number'
                ? (() => {
                    const pct = totalRows > 0 ? (value / totalRows) * 100 : 0
                    let pctStr
                    if (pct > 0 && pct < 0.5) {
                      pctStr = '~0.0'
                    } else if (pct >= 99.95 && pct < 100) {
                      pctStr = '~100.0'
                    } else {
                      pctStr = pct.toFixed(1)
                    }
                    return `${formatNumber(value, 0)} (${pctStr}%)`
                  })()
                : typeof value === 'number'
                  ? isIntegerColumn && isMinMax
                    ? formatNumber(value, 0)
                    : formatNumber(value, 2)
                  : value}
            <div class="stat-row">
              <span class="stat-label">{key.replace(/_/g, ' ')}:</span>
              <span class="stat-value">{displayValue}</span>
            </div>
          {/each}
        </div>

        {#if isNumeric && statsPopover.histogram && statsPopover.histogram.counts.length > 0}
          {@const hist = statsPopover.histogram}
          {@const maxCount = Math.max(...hist.counts, 1)}
          {@const bins = statsPopover.histogram.bins}
          {@const width = 280}
          {@const height = 120}
          {@const padding = 10}
          {@const barWidth = (width - 2 * padding) / hist.counts.length}
          <div class="histogram-container">
            <div class="histogram-title">Distribution</div>
            <svg viewBox={`0 0 ${width} ${height}`} class="histogram-svg">
              {#each hist.counts as count, i}
                {@const normalizedHeight = count / maxCount}
                {@const minBarHeight = 2}
                {@const barHeight =
                  count > 0
                    ? Math.max(
                        minBarHeight,
                        normalizedHeight * (height - 2 * padding)
                      )
                    : 0}
                {@const x = padding + i * barWidth}
                {@const y = height - padding - barHeight}
                <!--suppress HtmlUnknownAttribute -->
                <rect
                  {x}
                  {y}
                  width={barWidth - 1}
                  height={barHeight}
                  class="histogram-bar"
                  role="graphics-symbol"
                  aria-label={`Bin ${i + 1}: ${count} values`}
                  onmouseenter={(e) => showHistogramTooltip(e, i, count, bins)}
                  onmouseleave={hideHistogramTooltip}
                />
              {/each}
              <!-- Axes -->
              <line
                x1={padding}
                y1={height - padding}
                x2={width - padding}
                y2={height - padding}
                class="histogram-axis"
              />
              <line
                x1={padding}
                y1={padding}
                x2={padding}
                y2={height - padding}
                class="histogram-axis"
              />
            </svg>
          </div>
        {/if}
      {:else}
        <div class="stats-empty">No statistics available</div>
      {/if}

      {#if !statsPopover.loading && col && statsPopover.topValues && statsPopover.topValues.length > 0}
        {@const tops = statsPopover.topValues}
        {@const largest = Math.max(...tops.map((t) => t.count))}
        <!-- The list ignores the column's own filter, so its counts have no share of the view. -->
        {@const ownFilter = view.filters.some((f) => f.column === col.name)}
        {@const viewRows = dataStore.totalRows}
        {@const other = viewRows - tops.reduce((sum, t) => sum + t.count, 0)}
        <div class="top-values">
          <div class="top-title">Top values</div>
          {#if tops.every((t) => t.count === 1)}
            <div class="top-note">All values are unique</div>
          {:else}
            {#each tops as top, i (i)}
              <button class="top-value" title={top.value ?? 'NULL'} onclick={() => filterOnValue(col.name, top.value)}>
                <span class="top-bar" style={`width:${(top.count / largest) * 100}%`}></span>
                <span class="top-label" class:null-cell={top.value === null}>{top.value ?? 'NULL'}</span>
                <span class="top-count">
                  {top.count.toLocaleString()}{#if !ownFilter && viewRows > 0}
                    {' '}({((top.count / viewRows) * 100).toFixed(1)}%){/if}
                </span>
              </button>
            {/each}
            {#if ownFilter}
              <div class="top-note">Not narrowed by this column's filter</div>
            {:else if other > 0}
              <div class="top-note">Other: {other.toLocaleString()}</div>
            {/if}
          {/if}
        </div>
      {/if}
    {/if}
  </div>
</div>

<!-- Histogram Tooltip - using popover API to render in top layer -->
<div
  bind:this={histogramTooltipElement}
  class="histogram-tooltip"
  popover="manual"
>
  {histogramTooltip.text}
</div>

<!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
{#if columnsAnchor}
  {#key columnsAnchor}
    <ColumnsPanel anchor={columnsAnchor} onClose={closeColumns} />
  {/key}
{/if}

{#if filterTarget}
  {#key filterTarget}
    <FilterPopover
      column={filterTarget.column}
      anchor={filterTarget.anchor}
      onClose={closeFilter}
    />
  {/key}
{/if}

<svelte:window onclick={closeContextMenu} onblur={closeStatsPopover} />

<style>
  /* Container */
  .data-table-container {
    display: flex;
    flex: 1;
    width: 100%;
    flex-direction: column;
    overflow: hidden;
    border: 1px groove var(--surface-9);
    border: 1px groove oklch(from var(--surface-9) l c h / 0.5);
    border-radius: 0.25rem;
    box-shadow: var(--default-inset);
    margin-bottom: 0.25rem;
    user-select: none;
  }

  /* Error banner */
  .error-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    background-color: var(--color-error-bg);
    border-bottom: 1px solid var(--color-error);
    border-bottom: 1px solid oklch(from var(--color-error) l c h / 0.5);
    color: var(--color-error);
    padding: 1rem;
    font-size: 0.875rem;
  }

  .error-content {
    display: flex;
    align-items: start;
    gap: 0.5rem;
    flex: 1;
    margin-right: 0.5rem;
    svg {
      margin-top: 0.2rem;
    }
  }

  .error-label {
    font-weight: bold;
  }

  .error-message {
    font-family: var(--font-mono), monospace;
    user-select: text;
  }

  .error-dismiss {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0.25rem;
    background: transparent;
    border: none;
    color: var(--color-error);
    cursor: pointer;
    border-radius: 0.25rem;
    transition: all 0.2s ease;
    flex-shrink: 0;
  }

  .error-dismiss:hover {
    background-color: var(--color-error-hover);
  }

  .error-dismiss:active {
    transform: scale(0.95);
  }

  /* The table and, beside it, the inspector */
  .table-body {
    display: flex;
    flex: 1;
    min-height: 0;
  }

  /* Table scroll container */
  .table-scroll-container {
    flex: 1;
    min-width: 0;
    overflow: auto;
  }

  /* Table */
  .data-table {
    font-family: var(--font-mono), monospace;
    font-size: var(--font-size-mono, 14px);
    width: 100%;
    border-collapse: collapse;
  }

  .layout-fixed {
    table-layout: fixed;
  }

  .layout-auto {
    table-layout: auto;
  }

  /* Table header */
  .table-header {
    position: sticky;
    top: 0;
    z-index: 10;
    background-color: var(--surface-3);
    /*background-image: linear-gradient(*/
    /*  to top,*/
    /*  var(--surface-2),*/
    /*  var(--surface-3)*/
    /*);*/
    box-shadow:
      0 4px 6px -1px rgba(0, 0, 0, 0.1),
      0 2px 4px -2px rgba(0, 0, 0, 0.1);
  }

  .search-match {
    background: color-mix(in srgb, var(--accent) 28%, transparent);
    color: inherit;
    border-radius: 2px;
  }

  .null-cell {
    color: var(--text-dim);
    font-style: italic;
  }

  .header-cell {
    color: var(--ink-4);
    position: relative;
    padding-left: 0.5rem;
    padding-top: 0.25rem;
    padding-bottom: 0.25rem;
    height: 3rem;
    text-align: left;
    letter-spacing: 0.025em;
    &:has(.header-content:hover) {
      background-color: var(--surface-4);
    }
  }

  /* Header layout */
  .header-layout {
    position: relative;
    display: flex;
    height: 100%;
    align-items: stretch;
    border-right: 1px solid var(--surface-6);
  }

  .header-content {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    justify-content: center;
  }

  .column-name {
    min-width: 0;
    line-height: 1.25;
    font-weight: bold;
    font-size: calc(var(--font-size-mono, 14px) + 10%);
  }

  .column-name-text {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .column-dtype {
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 0.25rem;
    font-size: calc(var(--font-size-mono, 14px) - 10%);
    color: var(--ink-5);
  }

  .dtype-icon {
    flex-shrink: 0;
  }

  .filter-button {
    display: flex;
    flex-shrink: 0;
    align-items: center;
    margin-left: auto;
    padding: 0.1rem 0.2rem;
    border: none;
    border-radius: 0.2rem;
    background: none;
    color: var(--ink-4);
    cursor: pointer;
    opacity: 0;

    &:hover {
      background: var(--surface-5);
      color: var(--ink-5);
    }

    &.filter-active {
      opacity: 1;
      color: var(--accent);
    }
  }

  .header-cell:hover .filter-button {
    opacity: 1;
  }

  .primary-color {
    color: var(--accent);
  }

  .dtype-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  /* Control rail (sort buttons) */
  .control-rail {
    flex-shrink: 0;
    width: 0.75rem;
    margin: 0 0.35rem;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    overflow: hidden;
  }

  .sort-button {
    height: 1rem;
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    background-color: transparent;
    border: none;
    padding: 0;
    cursor: pointer;
    position: relative;
  }

  .sort-button::before {
    content: '';
    position: absolute;
    inset: 0;
    background-color: var(--surface-8);
  }

  .ascending::before {
    clip-path: shape(
      from left bottom,
      line to center top,
      line to right bottom,
      arc to left bottom of 90% ccw
    );
  }

  .descending::before {
    clip-path: shape(
      from left top,
      line to center bottom,
      line to right top,
      arc to left top of 90% cw
    );
  }

  .sort-active::before {
    background-color: var(--accent);
  }

  .sort-inactive:hover::before {
    background-color: var(--ink-5);
  }

  .sort-order-visible,
  .sort-order-hidden {
    color: var(--accent);
    font-size: 0.75rem;
    font-family: 'iosevkaMP', monospace;
    height: 1rem;
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    line-height: 1;
  }

  .sort-order-hidden {
    opacity: 0;
  }

  /* Resize handle */
  .resize-handle {
    position: absolute;
    top: 0;
    right: 0;
    z-index: 10;
    height: 100%;
    width: 0.25rem;
    cursor: col-resize;
    transition: colors 150ms;
    background: none;
    border: none;
    padding: 0;
  }

  .resize-handle-line {
    position: absolute;
    right: 0;
    top: 0;
    height: 100%;
    width: 1px;
    background-color: transparent;
    transition: background-color 150ms;
  }

  .resize-handle:hover .resize-handle-line {
    background-color: var(--accent);
  }

  /* Data rows */
  .data-row {
    border-bottom: 1px solid var(--surface-3);
    background-color: var(--surface-1);
    background-color: oklch(from var(--surface-1) l c h / 0.5);
    transition: background-color 150ms;
  }

  .data-row:hover {
    background-color: var(--surface-3);
  }

  .data-row.selected,
  .data-row.selected:hover {
    background-color: color-mix(in srgb, var(--accent) 18%, transparent);
  }

  .data-row.selected .data-cell:first-child {
    box-shadow: inset 3px 0 0 var(--accent);
  }

  /* Pinned columns stay at the left while scrolling sideways. */
  .header-cell.pinned {
    position: sticky;
    z-index: 2;
    background-color: var(--surface-3);
  }

  .header-cell.pinned:has(.header-content:hover) {
    background-color: var(--surface-4);
  }

  .data-cell.pinned {
    position: sticky;
    z-index: 1;
    /* Opaque version of the half-transparent row background */
    background-color: color-mix(in oklch, var(--surface-1) 50%, var(--bg));
  }

  .data-row:hover .data-cell.pinned {
    background-color: var(--surface-3);
  }

  .data-row.selected .data-cell.pinned,
  .data-row.selected:hover .data-cell.pinned {
    background-color: color-mix(in srgb, var(--accent) 18%, var(--bg));
  }

  .last-pinned {
    box-shadow: 4px 0 6px -2px rgba(0, 0, 0, 0.25);
  }

  .data-row.selected .data-cell.last-pinned:first-child {
    box-shadow:
      inset 3px 0 0 var(--accent),
      4px 0 6px -2px rgba(0, 0, 0, 0.25);
  }

  .data-cell {
    color: var(--ink-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 0.25rem 0.5rem;
    border-right: 1px solid var(--surface-3);
  }

  /* Empty state */
  .empty-state {
    color: var(--text-muted);
    padding: 5rem 0;
    text-align: center;
  }

  .empty-state-content {
    position: sticky;
    left: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.5rem;
  }

  .empty-state-title {
    font-size: 1.125rem;
    font-weight: 500;
  }

  .empty-state-hint {
    font-size: 0.875rem;
  }

  /* Loading indicator */
  .loading-cell {
    padding: 1rem;
    text-align: center;
  }

  .loading-content {
    color: var(--surface-4);
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0.5rem;
  }

  .loading-spinner {
    height: 1rem;
    width: 1rem;
    border: 2px solid var(--surface-4);
    border-top-color: var(--accent);
    border-radius: 9999px;
    animation: spin 1s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  /* Context Menu */
  .context-menu {
    position: fixed;
    z-index: 1000;
    background-color: var(--surface-2);
    border: 1px solid var(--surface-5);
    border-radius: 0.25rem;
    box-shadow:
      0 4px 6px -1px rgba(0, 0, 0, 0.3),
      0 2px 4px -2px rgba(0, 0, 0, 0.2);
    padding: 0.25rem;
    min-width: 150px;
  }

  .context-menu-item:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .context-menu-item {
    display: block;
    width: 100%;
    padding: 0.5rem 0.75rem;
    text-align: left;
    background: none;
    border: none;
    color: var(--ink-5);
    font-size: 0.875rem;
    cursor: pointer;
    border-radius: 0.125rem;
    transition: background-color 0.15s;
  }

  .context-menu-item:hover {
    background-color: var(--surface-4);
  }

  .context-menu-item:active {
    background-color: var(--surface-5);
  }

  /* Stats Popover - native popover API */
  .stats-popover {
    position: fixed;
    background-color: var(--surface-2);
    border: 1px solid var(--surface-5);
    border-radius: 0.5rem;
    box-shadow:
      0 10px 15px -3px rgba(0, 0, 0, 0.3),
      0 4px 6px -2px rgba(0, 0, 0, 0.2);
    min-width: 320px;
    max-width: 400px;
    overflow-y: auto;
    padding: 0;
    margin: 0;
    inset: unset;
  }

  .stats-popover:popover-open {
    animation: popover-fade-in 0.2s ease-out;
  }

  @keyframes popover-fade-in {
    from {
      opacity: 0;
      transform: translateY(-10px);
    }
    to {
      opacity: 1;
      transform: translateY(0);
    }
  }

  /* Reset default popover backdrop */
  .stats-popover::backdrop {
    background: transparent;
  }

  .stats-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 0.5rem 0.75rem;
    border-bottom: 1px solid var(--surface-4);
  }

  .stats-filtered {
    font-weight: 400;
    color: var(--text-dim);
    margin-left: 0.35em;
  }

  .stats-title {
    font-size: 1rem;
    font-weight: 600;
    color: var(--ink-5);
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .stats-close {
    background: none;
    border: none;
    color: var(--ink-4);
    cursor: pointer;
    padding: 0;
    width: 1.5rem;
    height: 1.5rem;
    display: flex;
    align-items: center;
    justify-content: center;
    border-radius: 0.25rem;
    transition: all 0.15s;
  }

  .stats-close svg {
    flex-shrink: 0;
  }

  .stats-close:hover {
    background-color: var(--surface-4);
    color: var(--ink-5);
  }

  .stats-content {
    padding: 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.1rem;
  }

  .stat-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0.25rem 0;
  }

  .stat-label {
    font-size: 0.875rem;
    color: var(--ink-4);
    text-transform: capitalize;
  }

  .stat-value {
    font-size: 0.875rem;
    font-weight: 600;
    color: var(--ink-5);
    font-family: var(--font-mono), monospace;
  }

  .stats-loading,
  .stats-empty {
    padding: 2rem 1rem;
    text-align: center;
    color: var(--ink-3);
    font-size: 0.875rem;
  }

  /* Top values */
  .top-values {
    padding: 0.5rem 1rem 1rem;
    border-top: 1px solid var(--surface-5);
  }

  .top-title {
    padding-bottom: 0.35rem;
    font-size: 0.875rem;
    color: var(--ink-4);
  }

  .top-note {
    padding-top: 0.35rem;
    font-size: 0.8rem;
    color: var(--ink-3);
  }

  .top-value {
    position: relative;
    display: flex;
    justify-content: space-between;
    gap: 0.75rem;
    width: 100%;
    padding: 0.15rem 0.35rem;
    border: none;
    border-radius: 0.2rem;
    background: none;
    color: var(--ink-5);
    font-family: var(--font-mono), monospace;
    font-size: 0.8rem;
    text-align: left;
    cursor: pointer;

    &:hover {
      background: var(--surface-4);
    }

    /* Above the bar */
    .top-label,
    .top-count {
      position: relative;
    }
  }

  .top-bar {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    border-radius: 0.2rem;
    background: color-mix(in srgb, var(--accent) 22%, transparent);
  }

  .top-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .top-count {
    flex-shrink: 0;
    color: var(--ink-3);
  }

  /* Histogram */
  .histogram-container {
    padding: 1rem;
    border-top: 1px solid var(--surface-4);
  }

  .histogram-title {
    font-size: 0.875rem;
    font-weight: 600;
    color: var(--ink-4);
    margin-bottom: 0.75rem;
  }

  .histogram-svg {
    width: 100%;
    height: auto;
  }

  .histogram-bar {
    fill: var(--accent);
    opacity: 0.8;
    transition: opacity 0.2s;
    cursor: pointer;
  }

  .histogram-bar:hover {
    opacity: 1;
  }

  .histogram-axis {
    stroke: var(--surface-6);
    stroke-width: 1;
  }

  /* Histogram tooltip */
  .histogram-tooltip {
    position: fixed;
    transform: translate(-50%, -100%);
    background-color: var(--surface-6);
    color: var(--ink-5);
    padding: 0.5rem 0.75rem;
    border-radius: 0.25rem;
    font-size: 0.875rem;
    font-weight: 600;
    white-space: pre-line;
    text-align: center;
    pointer-events: none;
    box-shadow:
      0 4px 6px -1px rgba(0, 0, 0, 0.3),
      0 2px 4px -2px rgba(0, 0, 0, 0.2);
    border: none;
    margin: 0;
    inset: unset;
  }

  .histogram-tooltip:popover-open {
    animation: tooltip-fade-in 0.15s ease-out;
  }

  .histogram-tooltip::backdrop {
    background: transparent;
  }

  @keyframes tooltip-fade-in {
    from {
      opacity: 0;
      transform: translate(-50%, -100%) translateY(4px);
    }
    to {
      opacity: 1;
      transform: translate(-50%, -100%);
    }
  }
</style>

