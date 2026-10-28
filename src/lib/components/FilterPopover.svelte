<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { dataStore } from '$lib/stores/dataStore.svelte'
  import { columnValues, countRows, errorMessage, type ColumnInfo, type ValueCount } from '$lib/engine'
  import { buildViewSpec, draftFromFilter, filterFromDraft, isRangeKind, type FilterDraft } from '$lib/view'
  import { placePopover } from '$lib/popover'

  let {
    column,
    anchor,
    onClose,
  }: { column: ColumnInfo; anchor: HTMLElement; onClose: () => void } = $props()

  const VALUE_LIMIT = 100
  const LIST_DELAY = 250

  const session = dataStore.activeSession
  const current = $derived(session?.view.filters.find((f) => f.column === column.name))
  const isRange = $derived(isRangeKind(column))
  const isNumeric = $derived(column.kind !== 'temporal' && isRange)
  const isBoolean = $derived(column.kind === 'boolean')
  const isDate = $derived(column.dtype.toUpperCase() === 'DATE')

  let element: HTMLDivElement | undefined = $state()
  let draft = $state<FilterDraft>(untrack(() => draftFromFilter(current)))
  let listFilter = $state('')
  let values = $state<ValueCount[]>([])
  let loadingValues = $state(false)
  let error = $state<string | null>(null)
  let applying = $state(false)
  let listTimer: ReturnType<typeof setTimeout> | undefined
  let listRequest = 0

  const invalidNumber = (text: string) => isNumeric && text.trim() !== '' && !Number.isFinite(Number(text.trim()))
  const minInvalid = $derived(invalidNumber(draft.min))
  const maxInvalid = $derived(invalidNumber(draft.max))
  const candidate = $derived(filterFromDraft(column.name, draft))
  const canApply = $derived(candidate !== null && !minInvalid && !maxInvalid && !applying)
  const ticked = $derived(new Set(draft.values ?? []))
  // NULL mode counts only when no range, value or contains condition is set.
  const nullModeUnused = $derived(
    draft.contains.trim() !== '' || draft.values !== null || draft.min.trim() !== '' || draft.max.trim() !== ''
  )

  async function loadValues() {
    const relationId = dataStore.displayRelationId()
    if (!relationId || isRange) return
    const request = ++listRequest
    loadingValues = true
    try {
      const result = await columnValues(relationId, column.name, dataStore.viewSpec(), listFilter || undefined, VALUE_LIMIT)
      if (request === listRequest) values = result
    } catch (e) {
      if (request === listRequest) error = errorMessage(e)
    } finally {
      if (request === listRequest) loadingValues = false
    }
  }

  function onListFilterInput() {
    clearTimeout(listTimer)
    listTimer = setTimeout(loadValues, LIST_DELAY)
  }

  function toggleValue(value: string | null) {
    const next = new Set(ticked)
    if (next.has(value)) next.delete(value)
    else next.add(value)
    draft.values = next.size > 0 ? [...next] : null
  }

  function selectAll() {
    const next = new Set(ticked)
    for (const v of values) next.add(v.value)
    draft.values = next.size > 0 ? [...next] : null
  }

  function selectNone() {
    draft.values = null
  }

  async function apply() {
    if (!session || !canApply || !candidate) return
    const relationId = dataStore.displayRelationId()
    const info = dataStore.shownData(session)?.info
    if (!relationId || !info) return
    const state = {
      ...session.view,
      filters: [...session.view.filters.filter((f) => f.column !== column.name), candidate],
    }
    applying = true
    error = null
    try {
      // Check the filter first so a bad bound is reported here, not as a table error.
      await countRows(relationId, buildViewSpec(info.columns, session.sortStates, state))
    } catch (e) {
      error = errorMessage(e)
      applying = false
      return
    }
    applying = false
    dataStore.setView(session.id, state)
    element?.hidePopover()
  }

  function clear() {
    if (session && current) {
      dataStore.setView(session.id, {
        ...session.view,
        filters: session.view.filters.filter((f) => f.column !== column.name),
      })
    }
    element?.hidePopover()
  }

  function onKeydown(event: KeyboardEvent) {
    const target = event.target as HTMLElement
    // Enter in the value finder only searches the list.
    if (event.key === 'Enter' && target.tagName === 'INPUT' && !target.classList.contains('list-filter')) {
      event.preventDefault()
      apply()
    }
  }

  onMount(() => {
    if (!element) return
    element.showPopover()
    placePopover(element, anchor)
    element.querySelector<HTMLInputElement>('input')?.focus()
    loadValues()
    return () => clearTimeout(listTimer)
  })
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  bind:this={element}
  class="filter-popover"
  popover="auto"
  role="dialog"
  tabindex="-1"
  aria-label={`Filter ${column.name}`}
  ontoggle={(e) => {
    if ((e as ToggleEvent).newState === 'closed') onClose()
  }}
  onkeydown={onKeydown}
>
  <div class="header">
    <span class="title">{column.name}</span>
    <span class="dtype">{column.dtype}</span>
  </div>

  <div class="body">
    {#if isRange}
      <div class="range">
        <label>
          <span>from</span>
          <input
            type={isDate ? 'date' : 'text'}
            inputmode={isNumeric ? 'decimal' : undefined}
            class:invalid={minInvalid}
            placeholder={isNumeric ? 'min' : isDate ? '' : '2024-01-01 00:00:00'}
            bind:value={draft.min}
          />
        </label>
        <label>
          <span>to</span>
          <input
            type={isDate ? 'date' : 'text'}
            inputmode={isNumeric ? 'decimal' : undefined}
            class:invalid={maxInvalid}
            placeholder={isNumeric ? 'max' : isDate ? '' : '2024-12-31 23:59:59'}
            bind:value={draft.max}
          />
        </label>
      </div>
      {#if minInvalid || maxInvalid}
        <div class="message">Enter a number</div>
      {/if}
    {:else}
      {#if !isBoolean}
        <label class="field">
          <span>contains</span>
          <input type="text" spellcheck="false" bind:value={draft.contains} />
        </label>
      {/if}

      <div class="values" class:dimmed={draft.contains.trim() !== ''}>
        {#if !isBoolean}
          <input
            class="list-filter"
            type="text"
            spellcheck="false"
            placeholder="Find values…"
            bind:value={listFilter}
            oninput={onListFilterInput}
          />
        {/if}
        <div class="list-actions">
          <button onclick={selectAll}>Select all</button>
          <button onclick={selectNone}>None</button>
          {#if loadingValues}<span class="hint">Loading…</span>{/if}
        </div>
        <div class="list">
          {#each values as item (item.value)}
            <label class="value-row">
              <input type="checkbox" checked={ticked.has(item.value)} onchange={() => toggleValue(item.value)} />
              <span class="value" class:null-value={item.value === null}>{item.value ?? 'NULL'}</span>
              <span class="count">{item.count.toLocaleString()}</span>
            </label>
          {:else}
            {#if !loadingValues}<div class="hint">No values</div>{/if}
          {/each}
        </div>
        {#if values.length >= VALUE_LIMIT}
          <div class="hint">Showing the {VALUE_LIMIT} most frequent</div>
        {/if}
      </div>
    {/if}

    <fieldset class="null-mode" disabled={nullModeUnused}>
      <legend>NULL</legend>
      <label><input type="radio" value="all" bind:group={draft.nullMode} /> all</label>
      <label><input type="radio" value="only" bind:group={draft.nullMode} /> only NULL</label>
      <label><input type="radio" value="none" bind:group={draft.nullMode} /> no NULL</label>
    </fieldset>
    {#if nullModeUnused}
      <div class="hint">
        {isRange
          ? 'NULL mode applies when no range is set; a range excludes NULL.'
          : 'NULL mode applies when nothing else is set. To include NULL, tick it in the list.'}
      </div>
    {/if}

    {#if error}
      <div class="message">{error}</div>
    {/if}
  </div>

  <div class="footer">
    <button class="secondary" onclick={clear}>Clear</button>
    <button class="primary" disabled={!canApply} onclick={apply}>Apply</button>
  </div>
</div>

<style>
  .filter-popover {
    position: fixed;
    inset: unset;
    margin: 0;
    padding: 0;
    width: 300px;
    max-height: min(520px, calc(100vh - 32px));
    display: none;
    flex-direction: column;
    background: var(--surface-2);
    border: 1px solid var(--surface-5);
    border-radius: 0.5rem;
    color: var(--text);
    font-size: var(--text-sm, 0.875rem);
    box-shadow:
      0 10px 15px -3px rgba(0, 0, 0, 0.3),
      0 4px 6px -2px rgba(0, 0, 0, 0.2);

    &:popover-open {
      display: flex;
    }

    &::backdrop {
      background: transparent;
    }
  }

  .header {
    display: flex;
    align-items: baseline;
    gap: 0.5rem;
    padding: 0.5rem 0.75rem;
    border-bottom: 1px solid var(--surface-4);
  }

  .title {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dtype {
    color: var(--text-muted);
    font-family: var(--font-mono), monospace;
    font-size: 0.75rem;
    white-space: nowrap;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
    padding: 0.6rem 0.75rem;
    min-height: 0;
    overflow: auto;
  }

  input[type='text'],
  input[type='date'] {
    width: 100%;
    min-width: 0;
    height: 1.75rem;
    padding: 0 0.4rem;
    border: 1px solid var(--border);
    border-radius: 0.3rem;
    background: var(--bg);
    color: var(--text);
    font: inherit;
    outline: none;

    &:focus {
      border-color: var(--accent);
    }

    &.invalid {
      border-color: var(--color-error);
    }
  }

  .range {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 0.5rem;
  }

  .range label,
  .field {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    color: var(--text-muted);
  }

  .values {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    min-height: 0;

    &.dimmed {
      opacity: 0.5;
    }
  }

  .list-actions {
    display: flex;
    align-items: center;
    gap: 0.5rem;

    button {
      border: none;
      background: none;
      padding: 0;
      color: var(--accent-text, var(--accent));
      font: inherit;
      cursor: pointer;
    }
  }

  .list {
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 0.3rem;
  }

  .value-row {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    padding: 0.15rem 0.4rem;
    cursor: pointer;

    &:hover {
      background: var(--hover);
    }
  }

  .value {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono), monospace;
  }

  .null-value {
    color: var(--text-dim);
    font-style: italic;
  }

  .count {
    color: var(--text-muted);
    font-variant-numeric: tabular-nums;
  }

  .null-mode:disabled {
    opacity: 0.5;
  }

  .null-mode {
    display: flex;
    gap: 0.75rem;
    border: none;
    margin: 0;
    padding: 0;

    legend {
      float: left;
      margin-right: 0.25rem;
      color: var(--text-muted);
    }

    label {
      display: flex;
      align-items: center;
      gap: 0.25rem;
      cursor: pointer;
    }
  }

  .hint {
    color: var(--text-muted);
    font-size: 0.75rem;
    padding: 0.15rem 0.4rem;
  }

  .message {
    color: var(--color-error);
    font-size: 0.8rem;
  }

  .footer {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
    padding: 0.5rem 0.75rem;
    border-top: 1px solid var(--surface-4);

    button {
      height: 1.75rem;
      padding: 0 0.8rem;
      border-radius: 0.3rem;
      font: inherit;
      cursor: pointer;
    }
  }

  .secondary {
    border: 1px solid var(--border);
    background: var(--panel-2);
    color: var(--text);
  }

  .primary {
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-fg);

    &:disabled {
      opacity: 0.5;
      cursor: default;
    }
  }
</style>
