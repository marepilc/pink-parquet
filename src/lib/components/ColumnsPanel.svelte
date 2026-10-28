<script lang="ts">
  import { onMount } from 'svelte'
  import { dataStore } from '$lib/stores/dataStore.svelte'
  import { dtypeIcon } from '$lib/dtypeIcon'
  import { emptyViewState, type ViewState } from '$lib/view'
  import { placePopover } from '$lib/popover'

  let { anchor, onClose }: { anchor: HTMLElement; onClose: () => void } = $props()

  let element: HTMLDivElement | undefined = $state()
  let query = $state('')

  const session = $derived(dataStore.activeSession)
  const view = $derived(session?.view ?? emptyViewState())
  const columns = $derived(session ? (dataStore.shownData(session)?.info.columns ?? []) : [])
  const listed = $derived(
    columns.filter((c) => c.name.toLowerCase().includes(query.trim().toLowerCase()))
  )
  const visibleCount = $derived(columns.filter((c) => !view.hidden.includes(c.name)).length)

  function update(patch: Partial<ViewState>) {
    if (session) dataStore.setView(session.id, { ...view, ...patch })
  }

  function toggleHidden(name: string) {
    if (view.hidden.includes(name)) {
      update({ hidden: view.hidden.filter((n) => n !== name) })
    } else if (visibleCount > 1) {
      update({ hidden: [...view.hidden, name] })
    }
  }

  function togglePinned(name: string) {
    if (view.pinned.includes(name)) {
      update({ pinned: view.pinned.filter((n) => n !== name) })
    } else {
      // Pinning a hidden column shows it.
      update({ pinned: [...view.pinned, name], hidden: view.hidden.filter((n) => n !== name) })
    }
  }

  onMount(() => {
    if (!element) return
    element.showPopover()
    placePopover(element, anchor)
    element.querySelector<HTMLInputElement>('input')?.focus()
  })
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
  bind:this={element}
  class="columns-panel"
  popover="auto"
  role="dialog"
  tabindex="-1"
  aria-label="Columns"
  ontoggle={(e) => {
    if ((e as ToggleEvent).newState === 'closed') onClose()
  }}
>
  <div class="top">
    <input type="text" spellcheck="false" placeholder="Find columns…" bind:value={query} />
    <button class="show-all" disabled={view.hidden.length === 0} onclick={() => update({ hidden: [] })}>
      Show all
    </button>
  </div>
  <div class="list">
    {#each listed as column (column.name)}
      {@const Icon = dtypeIcon(column)}
      {@const hidden = view.hidden.includes(column.name)}
      {@const pinned = view.pinned.includes(column.name)}
      <div class="row" class:is-hidden={hidden}>
        <label class="visibility">
          <input
            type="checkbox"
            checked={!hidden}
            disabled={!hidden && visibleCount <= 1}
            onchange={() => toggleHidden(column.name)}
          />
          <span class="icon"><Icon size={16} className="dtype-icon-svg" /></span>
          <span class="name" title={column.name}>{column.name}</span>
        </label>
        <button
          class="pin"
          class:pinned
          title={pinned ? 'Unpin' : 'Pin to left'}
          aria-label={pinned ? `Unpin ${column.name}` : `Pin ${column.name} to left`}
          aria-pressed={pinned}
          onclick={() => togglePinned(column.name)}
        >
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M9 4h6l-1 6 3 3H7l3-3z" />
            <line x1="12" y1="13" x2="12" y2="20" />
          </svg>
        </button>
      </div>
    {:else}
      <div class="empty">No columns match</div>
    {/each}
  </div>
</div>

<style>
  .columns-panel {
    position: fixed;
    inset: unset;
    margin: 0;
    padding: 0;
    width: 280px;
    max-height: min(480px, calc(100vh - 32px));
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

  .top {
    display: flex;
    gap: 0.5rem;
    padding: 0.5rem;
    border-bottom: 1px solid var(--surface-4);

    input {
      flex: 1;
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
    }
  }

  .show-all {
    border: none;
    background: none;
    color: var(--accent-text, var(--accent));
    font: inherit;
    cursor: pointer;
    white-space: nowrap;

    &:disabled {
      color: var(--text-muted);
      cursor: default;
    }
  }

  .list {
    overflow: auto;
    padding: 0.25rem 0;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 0.25rem;
    padding: 0 0.5rem;

    &:hover {
      background: var(--hover);
    }

    &.is-hidden .name {
      color: var(--text-muted);
    }
  }

  .visibility {
    display: flex;
    flex: 1;
    min-width: 0;
    align-items: center;
    gap: 0.4rem;
    padding: 0.2rem 0;
    cursor: pointer;
  }

  .icon {
    display: flex;
    color: var(--accent);
    flex-shrink: 0;
  }

  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pin {
    display: flex;
    flex-shrink: 0;
    padding: 0.2rem;
    border: none;
    border-radius: 0.2rem;
    background: none;
    color: var(--text-muted);
    cursor: pointer;
    opacity: 0.5;

    &:hover {
      opacity: 1;
    }

    &.pinned {
      color: var(--accent);
      opacity: 1;
    }
  }

  .empty {
    padding: 0.5rem;
    color: var(--text-muted);
  }
</style>
