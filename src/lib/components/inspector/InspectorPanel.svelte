<script lang="ts">
  import { untrack } from 'svelte'
  import { SvelteSet } from 'svelte/reactivity'
  import {
    errorMessage,
    parquetDetails,
    rowDetail,
    type ParquetDetails,
    type RelationInfo,
    type RowDetail,
    type ViewSpec,
  } from '$lib/engine'
  import { latestReader } from '$lib/latestRead'
  import { rowTree } from '$lib/rowTree'
  import { dataStore, type InspectorTab } from '$lib/stores/dataStore.svelte'
  import RowGroupsView from './RowGroupsView.svelte'
  import RowTree from './RowTree.svelte'
  import SchemaView from './SchemaView.svelte'

  const MIN_WIDTH = 280
  const MAX_WIDTH_SHARE = 0.6
  const KEY_STEP = 16

  const session = $derived(dataStore.activeSession)
  const data = $derived(dataStore.data)
  const relationId = $derived(dataStore.displayRelationId())
  const isParquet = $derived(
    data?.info.kind === 'file' && !!data.info.file_meta?.path.toLowerCase().endsWith('.parquet')
  )
  const tabs = $derived<{ id: InspectorTab; label: string }[]>([
    { id: 'row', label: 'Row' },
    { id: 'schema', label: 'Schema' },
    ...(isParquet ? [{ id: 'row_groups' as const, label: 'Row groups' }] : []),
  ])
  const tab = $derived<InspectorTab>(
    session?.inspectorTab === 'row_groups' && !isParquet ? 'row' : (session?.inspectorTab ?? 'row')
  )
  const selectedRow = $derived(dataStore.selectedRow)

  let windowWidth = $state(window.innerWidth)
  const width = $derived(
    Math.max(MIN_WIDTH, Math.min(dataStore.inspectorWidth, windowWidth * MAX_WIDTH_SHARE))
  )

  function resizeTo(next: number) {
    dataStore.inspectorWidth = Math.max(MIN_WIDTH, Math.min(next, windowWidth * MAX_WIDTH_SHARE))
  }

  let drag: { x: number; width: number } | null = null

  function onHandleDown(event: PointerEvent) {
    drag = { x: event.clientX, width }
    ;(event.currentTarget as HTMLElement).setPointerCapture(event.pointerId)
    event.preventDefault()
  }

  function onHandleMove(event: PointerEvent) {
    if (drag) resizeTo(drag.width + drag.x - event.clientX)
  }

  function onHandleKeydown(event: KeyboardEvent) {
    if (event.key === 'ArrowLeft') resizeTo(width + KEY_STEP)
    else if (event.key === 'ArrowRight') resizeTo(width - KEY_STEP)
    else return
    event.preventDefault()
  }

  function onPanelKeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape') return
    event.preventDefault()
    dataStore.toggleInspector(false)
  }

  /** A row to read, and which rows its position refers to. */
  interface RowRead {
    id: string
    info: RelationInfo
    spec: ViewSpec
    specKey: string
    index: number
  }

  function sameRows(a: RowRead, b: RowRead) {
    return a.id === b.id && a.info === b.info && a.specKey === b.specKey
  }

  const wanted = $derived.by<RowRead | null>(() => {
    const id = relationId
    const info = data?.info
    if (tab !== 'row' || selectedRow === null || !id || !info) return null
    const spec = dataStore.viewSpec()
    return { id, info, spec, specKey: JSON.stringify(spec), index: selectedRow }
  })

  let shownRow = $state.raw<{ read: RowRead; detail: RowDetail } | null>(null)
  let rowFailure = $state.raw<{ read: RowRead; message: string } | null>(null)
  let lastRead: RowRead | null = null

  const reader = latestReader<RowRead, RowDetail>(
    (read) => rowDetail(read.id, read.spec, read.index),
    (read, outcome) => {
      if ('value' in outcome) {
        shownRow = { read, detail: outcome.value }
        rowFailure = null
      } else {
        rowFailure = { read, message: errorMessage(outcome.error) }
      }
    }
  )

  $effect(() => {
    const read = wanted
    if (!read) {
      reader.clear()
      lastRead = null
      return
    }
    // A new page of rows changes the data's identity, not the row.
    if (lastRead && sameRows(lastRead, read) && lastRead.index === read.index) return
    lastRead = read
    reader.request(read)
  })

  // A row read for other data (another tab, another view) is never shown; one
  // of these rows that the selection has moved past stays, dimmed, until the
  // next read arrives.
  const currentRow = $derived(shownRow && wanted && sameRows(shownRow.read, wanted) ? shownRow : null)
  const catchingUp = $derived(!!currentRow && !!wanted && currentRow.read.index !== wanted.index)
  const rowError = $derived(
    rowFailure && wanted && sameRows(rowFailure.read, wanted) && rowFailure.read.index === wanted.index
      ? rowFailure.message
      : null
  )
  // Paths stay open while moving between rows.
  const expanded = new SvelteSet<string>()
  const nodes = $derived(currentRow ? rowTree(currentRow.detail.fields) : [])

  // Read once per relation and version of its data: a reload brings a new `info` object.
  let detailsByRelation = $state.raw<
    Record<string, { info: RelationInfo; value: ParquetDetails | null; error: string | null }>
  >({})

  const wantsDetails = $derived(isParquet && (tab === 'schema' || tab === 'row_groups'))
  const detailsEntry = $derived.by(() => {
    const entry = relationId ? detailsByRelation[relationId] : undefined
    return entry && entry.info === data?.info ? entry : null
  })
  const shownDetails = $derived(detailsEntry?.value ?? null)
  const detailsError = $derived(detailsEntry?.error ?? null)

  $effect(() => {
    const info = data?.info
    const id = relationId
    if (!wantsDetails || !info || !id) return
    untrack(() => {
      if (detailsByRelation[id]?.info === info) return
      const store = (value: ParquetDetails | null, error: string | null) => {
        detailsByRelation = { ...detailsByRelation, [id]: { info, value, error } }
      }
      store(null, null)
      // A reload may have started another read; only the latest version is kept.
      parquetDetails(id)
        .then((value) => {
          if (detailsByRelation[id]?.info === info) store(value, null)
        })
        .catch((error) => {
          if (detailsByRelation[id]?.info === info) store(null, errorMessage(error))
        })
    })
  })

  function toggle(path: string) {
    if (!expanded.delete(path)) expanded.add(path)
  }
</script>

<svelte:window bind:innerWidth={windowWidth} />

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<aside class="inspector" style={`width:${width}px`} aria-label="Inspector" tabindex="-1" onkeydown={onPanelKeydown}>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    class="handle"
    role="separator"
    aria-orientation="vertical"
    aria-label="Resize inspector"
    aria-valuenow={width}
    aria-valuemin={MIN_WIDTH}
    aria-valuemax={Math.round(windowWidth * MAX_WIDTH_SHARE)}
    tabindex="0"
    onpointerdown={onHandleDown}
    onpointermove={onHandleMove}
    onpointerup={() => (drag = null)}
    onpointercancel={() => (drag = null)}
    onlostpointercapture={() => (drag = null)}
    onkeydown={onHandleKeydown}
  ></div>

  <div class="tabs" role="tablist">
    {#each tabs as item (item.id)}
      <button
        class="tab"
        class:active={tab === item.id}
        role="tab"
        aria-selected={tab === item.id}
        onclick={() => session && (session.inspectorTab = item.id)}
      >
        {item.label}
      </button>
    {/each}
    <button class="close" aria-label="Close inspector" onclick={() => dataStore.toggleInspector(false)}>✕</button>
  </div>

  <div class="content">
    {#if tab === 'row'}
      {#if selectedRow === null}
        <p class="placeholder">Select a row to inspect it</p>
      {:else}
        <div class="row-header">
          Row {(selectedRow + 1).toLocaleString()} of {dataStore.totalRows.toLocaleString()}
        </div>
        {#if rowError}
          <p class="error">{rowError}</p>
        {:else}
          <div class:catching-up={catchingUp}>
            <RowTree {nodes} {expanded} onToggle={toggle} />
          </div>
        {/if}
      {/if}
    {:else if wantsDetails && detailsError}
      <p class="error">{detailsError}</p>
    {:else if wantsDetails && !shownDetails}
      <p class="placeholder">Reading the file's metadata…</p>
    {:else if tab === 'row_groups' && shownDetails}
      <RowGroupsView details={shownDetails} />
    {:else if tab === 'schema' && data}
      <SchemaView info={data.info} details={shownDetails} />
    {/if}
  </div>
</aside>

<style>
  .inspector {
    position: relative;
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--panel);
    border-left: 1px solid var(--border);
    outline: none;
  }

  .handle {
    position: absolute;
    left: -3px;
    top: 0;
    bottom: 0;
    width: 6px;
    z-index: 11;
    cursor: col-resize;
    touch-action: none;
    outline: none;

    &:hover,
    &:focus-visible {
      background: color-mix(in srgb, var(--accent) 40%, transparent);
    }
  }

  .tabs {
    display: flex;
    align-items: center;
    gap: 0.15rem;
    flex-shrink: 0;
    padding: 0 0.5rem;
    border-bottom: 1px solid var(--border);
    font-size: var(--text-sm, 0.875rem);
  }

  .tab {
    padding: 0.4rem 0.6rem;
    border: none;
    border-bottom: 2px solid transparent;
    background: none;
    color: var(--text-muted);
    font: inherit;
    cursor: pointer;

    &:hover {
      color: var(--text);
    }

    &.active {
      color: var(--text);
      border-bottom-color: var(--accent);
    }
  }

  .close {
    margin-left: auto;
    padding: 0.2rem 0.4rem;
    border: none;
    border-radius: 0.25rem;
    background: none;
    color: var(--text-muted);
    font-size: 0.75rem;
    cursor: pointer;

    &:hover {
      background: var(--hover);
      color: var(--text);
    }
  }

  .content {
    flex: 1;
    min-height: 0;
    overflow: auto;
  }

  .row-header {
    position: sticky;
    top: 0;
    z-index: 1;
    padding: 0.35rem 0.75rem;
    background: var(--panel);
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
    font-size: var(--text-sm, 0.875rem);
  }

  .catching-up {
    opacity: 0.55;
  }

  .placeholder {
    padding: 2rem 1rem;
    text-align: center;
    color: var(--text-muted);
    font-size: var(--text-sm, 0.875rem);
  }

  .error {
    padding: 0.75rem;
    color: var(--color-error);
    font-size: var(--text-sm, 0.875rem);
    overflow-wrap: anywhere;
    user-select: text;
  }
</style>
