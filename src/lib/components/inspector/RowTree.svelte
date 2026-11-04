<script lang="ts">
  import { tick } from 'svelte'
  import { dtypeIcon } from '$lib/dtypeIcon'
  import type { TreeNode } from '$lib/rowTree'

  let {
    nodes,
    expanded,
    onToggle,
  }: {
    nodes: TreeNode[]
    expanded: Set<string>
    onToggle: (path: string) => void
  } = $props()

  let menu = $state<{ x: number; y: number; node: TreeNode } | null>(null)
  let menuElement: HTMLDivElement | undefined = $state()
  let treeElement: HTMLDivElement | undefined = $state()

  async function openMenu(event: MouseEvent, node: TreeNode) {
    event.preventDefault()
    // Past the window listener, which closes the menu on a right-click elsewhere.
    event.stopPropagation()
    menu = { x: event.clientX, y: event.clientY, node }
    await tick()
    if (!menuElement) return
    // Stay inside the window.
    const { width, height } = menuElement.getBoundingClientRect()
    menu = {
      ...menu,
      x: Math.min(menu.x, window.innerWidth - width - 4),
      y: Math.min(menu.y, window.innerHeight - height - 4),
    }
    menuElement.focus()
  }

  function closeMenu() {
    menu = null
  }

  async function copy(text: string) {
    closeMenu()
    treeElement?.focus()
    try {
      await navigator.clipboard.writeText(text)
    } catch (error) {
      console.error('Failed to copy:', error)
    }
  }

  function onMenuKeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape') return
    // Only the menu closes, not the panel around it.
    event.stopPropagation()
    closeMenu()
    treeElement?.focus()
  }
</script>

<svelte:window onclick={closeMenu} oncontextmenu={closeMenu} onblur={closeMenu} onscrollcapture={closeMenu} />

{#snippet line(node: TreeNode, depth: number)}
  {@const open = expanded.has(node.path)}
  {@const branch = node.children.length > 0}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="line"
    class:hidden-field={node.hidden}
    style={`padding-left:${depth * 0.9 + 0.25}rem`}
    oncontextmenu={(e) => openMenu(e, node)}
  >
    {#if branch}
      <button
        class="chevron"
        class:open
        aria-expanded={open}
        aria-label={open ? `Collapse ${node.key}` : `Expand ${node.key}`}
        onclick={() => onToggle(node.path)}
      >
        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" aria-hidden="true">
          <polyline points="9 6 15 12 9 18" />
        </svg>
      </button>
    {:else}
      <span class="chevron-space"></span>
    {/if}
    {#if node.columnKind}
      {@const Icon = dtypeIcon({ name: node.key, dtype: node.type, kind: node.columnKind })}
      <span class="icon" title={node.type}><Icon /></span>
    {/if}
    <span class="key">{node.key}</span>
    {#if depth === 0 && node.hidden}
      <span class="tag">hidden</span>
    {/if}
    {#if !node.columnKind}
      <span class="tag">{node.type}</span>
    {/if}
    {#if node.summary !== null}
      <span class="value summary">{node.summary}</span>
    {:else if node.text === null}
      <span class="value null-value">NULL</span>
    {:else}
      <span class="value">{node.text}</span>
    {/if}
  </div>
  {#if open}
    <!-- By position: JSON held in a column can repeat a key. -->
    {#each node.children as child, i (i)}
      {@render line(child, depth + 1)}
    {/each}
    {#if node.more > 0}
      <div class="line more" style={`padding-left:${(depth + 1) * 0.9 + 0.25}rem`}>
        … {node.more.toLocaleString()} more
      </div>
    {/if}
  {/if}
{/snippet}

<div bind:this={treeElement} class="tree" tabindex="-1">
  {#each nodes as node (node.path)}
    {@render line(node, 0)}
  {/each}
</div>

{#if menu}
  <div
    bind:this={menuElement}
    class="menu"
    style={`left:${menu.x}px;top:${menu.y}px`}
    role="menu"
    tabindex="-1"
    onkeydown={onMenuKeydown}
  >
    <button role="menuitem" onclick={() => menu && copy(menu.node.copyText)}>Copy value</button>
    <button role="menuitem" onclick={() => menu && copy(menu.node.path)}>Copy path</button>
  </div>
{/if}

<style>
  .tree {
    outline: none;
    padding: 0.25rem 0;
  }

  .line {
    display: flex;
    align-items: baseline;
    gap: 0.35rem;
    padding: 0.1rem 0.5rem 0.1rem 0.25rem;
    font-size: var(--text-sm, 0.875rem);

    &:hover {
      background: var(--hover);
    }
  }

  .hidden-field {
    opacity: 0.6;
  }

  .chevron,
  .chevron-space {
    flex-shrink: 0;
    width: 1rem;
    height: 1rem;
  }

  .chevron {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    align-self: center;
    padding: 0;
    border: none;
    border-radius: 0.2rem;
    background: none;
    color: var(--text-muted);
    cursor: pointer;

    &:hover {
      color: var(--text);
    }

    svg {
      transition: transform 0.1s;
    }

    &.open svg {
      transform: rotate(90deg);
    }
  }

  .icon {
    display: inline-flex;
    flex-shrink: 0;
    align-self: center;
    color: var(--text-muted);
  }

  .key {
    flex-shrink: 0;
    max-width: 45%;
    overflow-wrap: anywhere;
    color: var(--text);
  }

  .tag {
    flex-shrink: 0;
    font-size: 0.7rem;
    color: var(--text-dim);
  }

  .value {
    flex: 1;
    min-width: 0;
    font-family: var(--font-mono), monospace;
    color: var(--ink-2);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
  }

  .summary {
    color: var(--text-muted);
  }

  .null-value {
    color: var(--text-dim);
    font-style: italic;
  }

  .more {
    color: var(--text-muted);
  }

  .menu {
    position: fixed;
    z-index: 1000;
    min-width: 150px;
    padding: 0.25rem;
    outline: none;
    background-color: var(--surface-2);
    border: 1px solid var(--surface-5);
    border-radius: 0.25rem;
    box-shadow:
      0 4px 6px -1px rgba(0, 0, 0, 0.3),
      0 2px 4px -2px rgba(0, 0, 0, 0.2);

    button {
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

      &:hover {
        background-color: var(--surface-4);
      }
    }
  }
</style>
