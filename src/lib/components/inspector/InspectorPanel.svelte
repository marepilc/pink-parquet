<script lang="ts">
  import { SvelteSet } from 'svelte/reactivity'
  import { errorMessage, rowDetail, type RowDetail } from '$lib/engine'
  import { rowTree } from '$lib/rowTree'
  import { dataStore, type InspectorTab } from '$lib/stores/dataStore.svelte'
  import RowTree from './RowTree.svelte'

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

  let detail = $state<RowDetail | null>(null)
  let rowError = $state<string | null>(null)
  // Paths stay open while moving between rows.
  const expanded = new SvelteSet<string>()
  let lastRequest = 0

  $effect(() => {
    const index = selectedRow
    const id = relationId
    const spec = dataStore.viewSpec()
    // Reads again for a reloaded file or a re-run query.
    const shown = data
    const request = ++lastRequest
    if (tab !== 'row' || index === null || !id || !shown) {
      detail = null
      rowError = null
      return
    }
    rowDetail(id, spec, index)
      .then((result) => {
        if (request !== lastRequest) return
        detail = result
        rowError = null
      })
      .catch((error) => {
        if (request !== lastRequest) return
        detail = null
        rowError = errorMessage(error)
      })
  })

  const nodes = $derived(detail ? rowTree(detail.fields) : [])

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
    tabindex="0"
    onpointerdown={onHandleDown}
    onpointermove={onHandleMove}
    onpointerup={() => (drag = null)}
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
          <RowTree {nodes} {expanded} onToggle={toggle} />
        {/if}
      {/if}
    {/if}
  </div>
</aside>

<style>
  .inspector {
    position: relative;
    display: flex;
    flex-direction: column;
    flex-shrink: 0;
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
