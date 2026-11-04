<script lang="ts">
  import { SvelteSet } from 'svelte/reactivity'
  import type { ParquetDetails } from '$lib/engine'
  import { formatBytes } from '$lib/format'

  let { details }: { details: ParquetDetails } = $props()

  // A big file has thousands of cells per group, so only open groups render them.
  const open = new SvelteSet<number>()
</script>

<section>
  {#if details.row_groups.length === 0}
    <p class="empty">This file has no row groups</p>
  {/if}
  {#each details.row_groups as group (group.id)}
    <details
      ontoggle={(e) => {
        if (e.currentTarget.open) open.add(group.id)
        else open.delete(group.id)
      }}
    >
      <summary>
        #{group.id} · {group.num_rows.toLocaleString()} rows · {formatBytes(group.compressed_size)} → {formatBytes(group.uncompressed_size)}
      </summary>
      {#if open.has(group.id)}
        <div class="scroll">
          <table>
            <thead>
              <tr>
                <th>Path</th>
                <th>Min</th>
                <th>Max</th>
                <th class="num">NULLs</th>
                <th class="num">Size</th>
                <th>Compression</th>
              </tr>
            </thead>
            <tbody>
              {#each group.columns as column, i (i)}
                <tr>
                  <td class="mono">{column.path}</td>
                  <td class="mono stat" title={column.min ?? undefined}>{column.min ?? ''}</td>
                  <td class="mono stat" title={column.max ?? undefined}>{column.max ?? ''}</td>
                  <td class="num">{column.null_count?.toLocaleString() ?? ''}</td>
                  <td class="num">{formatBytes(column.compressed_size)}</td>
                  <td>{column.compression ?? ''}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </details>
  {/each}
</section>

<style>
  section {
    padding: 0.5rem 0.75rem;
    font-size: var(--text-sm, 0.875rem);
    color: var(--text);
  }

  .empty {
    margin: 1rem 0;
    text-align: center;
    color: var(--text-muted);
  }

  details + details {
    margin-top: 0.15rem;
  }

  summary {
    padding: 0.15rem 0;
    cursor: pointer;
  }

  .scroll {
    overflow-x: auto;
    margin-bottom: 0.5rem;
  }

  table {
    border-collapse: collapse;
    width: 100%;
  }

  th,
  td {
    padding: 0.2rem 0.5rem 0.2rem 0;
    text-align: left;
    white-space: nowrap;
    border-bottom: 1px solid var(--border);
  }

  th {
    font-weight: 500;
    color: var(--text-muted);
  }

  td {
    user-select: text;
  }

  .num {
    text-align: right;
  }

  .mono {
    font-family: var(--font-mono), monospace;
  }

  /* Text columns can hold very long statistics. */
  .stat {
    max-width: 12rem;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
