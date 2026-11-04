<script lang="ts">
  import { dtypeIcon } from '$lib/dtypeIcon'
  import type { ParquetDetails, RelationInfo } from '$lib/engine'
  import { formatBytes, formatRatio, logicalTypeLabel } from '$lib/format'

  let {
    info,
    details,
  }: {
    info: RelationInfo
    details: ParquetDetails | null
  } = $props()
</script>

{#if details}
  <section>
    <h3>Columns</h3>
    <div class="scroll">
      <table>
        <thead>
          <tr>
            <th>Path</th>
            <th>Physical</th>
            <th>Logical</th>
            <th>Compression</th>
            <th>Encodings</th>
            <th class="num">Compressed</th>
            <th class="num">Uncompressed</th>
            <th class="num">Ratio</th>
          </tr>
        </thead>
        <tbody>
          {#each details.columns as column, i (i)}
            <tr>
              <td class="mono">{column.path}</td>
              <td>{column.physical_type ?? ''}</td>
              <td title={column.logical_type ?? undefined}>{logicalTypeLabel(column.logical_type ?? '')}</td>
              <td>{column.compression}</td>
              <td>{column.encodings}</td>
              <td class="num">{formatBytes(column.compressed_size)}</td>
              <td class="num">{formatBytes(column.uncompressed_size)}</td>
              <td class="num">{formatRatio(column.compressed_size, column.uncompressed_size)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </section>

  <section>
    <h3>File</h3>
    <dl>
      <dt>Created by</dt>
      <dd>{details.file.created_by ?? ''}</dd>
      <dt>Format version</dt>
      <dd>{details.file.format_version ?? ''}</dd>
      <dt>Rows</dt>
      <dd>{details.file.num_rows.toLocaleString()}</dd>
      <dt>Row groups</dt>
      <dd>{details.file.num_row_groups.toLocaleString()}</dd>
      <dt>Size</dt>
      <dd>{formatBytes(details.file.size)}</dd>
    </dl>
  </section>

  {#if details.key_value.length > 0}
    <section>
      <h3>Key-value metadata</h3>
      {#each details.key_value as entry, i (i)}
        <!-- Lengths count characters, not UTF-16 units. -->
        {@const shown = [...entry.value].length}
        <details>
          <summary class="mono">{entry.key}</summary>
          <pre>{entry.value}</pre>
          {#if entry.length > shown}
            <p class="note">showing {shown.toLocaleString()} of {entry.length.toLocaleString()} characters</p>
          {/if}
        </details>
      {/each}
    </section>
  {/if}
{:else}
  <section>
    <div class="scroll">
      <table>
        <thead>
          <tr>
            <th>Name</th>
            <th>Type</th>
            <th>Kind</th>
          </tr>
        </thead>
        <tbody>
          {#each info.columns as column (column.name)}
            {@const Icon = dtypeIcon(column)}
            <tr>
              <td class="mono">
                <span class="icon"><Icon /></span>
                {column.name}
              </td>
              <td>{column.dtype}</td>
              <td>{column.kind}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </section>
{/if}

<style>
  section {
    padding: 0.5rem 0.75rem;
    font-size: var(--text-sm, 0.875rem);
    color: var(--text);
  }

  h3 {
    margin: 0 0 0.35rem;
    font-size: inherit;
    font-weight: 600;
    color: var(--text-muted);
  }

  .scroll {
    overflow-x: auto;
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

  .mono,
  summary,
  pre {
    font-family: var(--font-mono), monospace;
  }

  .icon {
    display: inline-flex;
    vertical-align: -1px;
    color: var(--text-muted);
  }

  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 0.15rem 0.75rem;
    margin: 0;
  }

  dt {
    color: var(--text-muted);
  }

  dd {
    margin: 0;
    overflow-wrap: anywhere;
    user-select: text;
  }

  details + details {
    margin-top: 0.15rem;
  }

  summary {
    cursor: pointer;
    overflow-wrap: anywhere;
  }

  pre {
    margin: 0.25rem 0 0.5rem;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--ink-2);
    user-select: text;
  }

  .note {
    margin: 0 0 0.5rem;
    color: var(--text-muted);
  }
</style>
