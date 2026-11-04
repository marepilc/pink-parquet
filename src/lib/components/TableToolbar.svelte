<script lang="ts">
  import { dataStore } from '$lib/stores/dataStore.svelte'
  import {
    chipLabel,
    emptyViewState,
    hiddenChipLabel,
    searchChipLabel,
    type ViewState,
  } from '$lib/view'

  let {
    onEditFilter,
    onOpenColumns,
    onToggleInspector,
  }: {
    onEditFilter: (column: string, anchor: HTMLElement) => void
    onOpenColumns: (anchor: HTMLElement) => void
    onToggleInspector: () => void
  } = $props()

  const SEARCH_DELAY = 300

  const session = $derived(dataStore.activeSession)
  const view = $derived(session?.view ?? emptyViewState())
  const appliedSearch = $derived(view.search.trim())
  const chipCount = $derived(
    view.filters.length + (appliedSearch ? 1 : 0) + (view.hidden.length > 0 ? 1 : 0)
  )

  let searchInput: HTMLInputElement | undefined = $state()
  let columnsButton: HTMLButtonElement | undefined = $state()
  let text = $state('')
  let timer: ReturnType<typeof setTimeout> | undefined
  // Session and search the field was last synced with, so a debounced apply
  // does not overwrite what the user kept typing.
  let synced = { sessionId: null as string | null, search: '' }

  // Show the tab's search when switching tabs or when it changes elsewhere.
  $effect(() => {
    const sessionId = session?.id ?? null
    const search = view.search
    if (sessionId !== synced.sessionId || search !== synced.search) {
      if (sessionId !== synced.sessionId) clearTimeout(timer)
      text = search
      synced = { sessionId, search }
    }
  })

  function update(patch: Partial<ViewState>) {
    if (!session) return
    dataStore.setView(session.id, { ...view, ...patch })
  }

  function applySearch(value: string) {
    clearTimeout(timer)
    if (value === view.search) return
    synced = { sessionId: session?.id ?? null, search: value }
    update({ search: value })
  }

  function onSearchInput() {
    clearTimeout(timer)
    const value = text
    timer = setTimeout(() => applySearch(value), SEARCH_DELAY)
  }

  function onSearchKeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.preventDefault()
      text = ''
      applySearch('')
      searchInput?.blur()
    } else if (event.key === 'Enter') {
      applySearch(text)
    }
  }

  function removeFilter(column: string) {
    update({ filters: view.filters.filter((f) => f.column !== column) })
  }

  function clearAll() {
    clearTimeout(timer)
    text = ''
    synced = { sessionId: session?.id ?? null, search: '' }
    update({ filters: [], search: '', hidden: [] })
  }

  function onWindowKeydown(event: KeyboardEvent) {
    if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 'f') return
    // The SQL editor has its own search.
    if ((event.target as HTMLElement | null)?.closest?.('.cm-editor')) return
    event.preventDefault()
    searchInput?.focus()
    searchInput?.select()
  }
</script>

<svelte:window onkeydown={onWindowKeydown} />

<div class="table-toolbar">
  <label class="search">
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
      <circle cx="11" cy="11" r="7" />
      <line x1="21" y1="21" x2="16.65" y2="16.65" />
    </svg>
    <input
      bind:this={searchInput}
      bind:value={text}
      oninput={onSearchInput}
      onkeydown={onSearchKeydown}
      type="text"
      spellcheck="false"
      placeholder="Search… Ctrl+F"
      aria-label="Search all visible columns"
    />
  </label>

  <div class="chips">
    {#each view.filters as filter (filter.column)}
      <span class="chip">
        <button class="chip-label" onclick={(e) => onEditFilter(filter.column, e.currentTarget)}>
          {chipLabel(filter)}
        </button>
        <button class="chip-remove" aria-label="Remove filter" onclick={() => removeFilter(filter.column)}>✕</button>
      </span>
    {/each}
    {#if appliedSearch}
      <span class="chip">
        <button class="chip-label" onclick={() => searchInput?.focus()}>{searchChipLabel(appliedSearch)}</button>
        <button class="chip-remove" aria-label="Clear search" onclick={() => {
            text = ''
            applySearch('')
          }}>✕</button>
      </span>
    {/if}
    {#if view.hidden.length > 0}
      <span class="chip">
        <button class="chip-label" onclick={(e) => onOpenColumns(e.currentTarget)}>
          {hiddenChipLabel(view.hidden.length)}
        </button>
        <button class="chip-remove" aria-label="Show all columns" onclick={() => update({ hidden: [] })}>✕</button>
      </span>
    {/if}
    {#if chipCount > 1}
      <button class="clear-all" onclick={clearAll}>Clear all</button>
    {/if}
  </div>

  <button
    class="columns-button"
    class:active={dataStore.inspectorOpen}
    aria-pressed={dataStore.inspectorOpen}
    onclick={onToggleInspector}
  >
    Inspector
  </button>
  <button
    bind:this={columnsButton}
    class="columns-button"
    onclick={() => columnsButton && onOpenColumns(columnsButton)}
  >
    Columns
  </button>
</div>

<style>
  .table-toolbar {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.3rem 0.5rem;
    background: var(--panel);
    border-bottom: 1px solid var(--border);
    font-size: var(--text-sm, 0.875rem);
    min-height: 2.25rem;
  }

  .search {
    display: flex;
    align-items: center;
    gap: 0.35rem;
    padding: 0 0.5rem;
    height: 1.75rem;
    width: 14rem;
    flex-shrink: 0;
    border: 1px solid var(--border);
    border-radius: 0.375rem;
    background: var(--bg);
    color: var(--text-muted);

    &:focus-within {
      border-color: var(--accent);
    }

    input {
      flex: 1;
      min-width: 0;
      border: none;
      outline: none;
      background: transparent;
      color: var(--text);
      font: inherit;
    }
  }

  .chips {
    display: flex;
    flex: 1;
    min-width: 0;
    align-items: center;
    gap: 0.35rem;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .chip {
    display: inline-flex;
    align-items: center;
    flex-shrink: 0;
    height: 1.5rem;
    border-radius: 999px;
    background: var(--accent-soft);
    border: 1px solid var(--accent-soft-border);
    color: var(--accent-soft-fg);
    white-space: nowrap;
  }

  .chip-label,
  .chip-remove {
    border: none;
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }

  .chip-label {
    padding: 0 0.25rem 0 0.6rem;
    max-width: 18rem;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .chip-remove {
    padding: 0 0.5rem 0 0.25rem;
    font-size: 0.7rem;
    opacity: 0.7;

    &:hover {
      opacity: 1;
    }
  }

  .clear-all,
  .columns-button {
    flex-shrink: 0;
    height: 1.75rem;
    padding: 0 0.6rem;
    border-radius: 0.375rem;
    font: inherit;
    cursor: pointer;
  }

  .clear-all {
    border: none;
    background: none;
    color: var(--text-muted);

    &:hover {
      color: var(--text);
    }
  }

  .columns-button {
    border: 1px solid var(--border);
    background: var(--panel-2);
    color: var(--text);

    &:hover {
      background: var(--hover);
    }

    &.active {
      background: var(--accent-soft);
      border-color: var(--accent-soft-border);
      color: var(--accent-soft-fg);
    }
  }
</style>
