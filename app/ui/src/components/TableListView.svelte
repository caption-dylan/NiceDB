<script lang="ts">
  import { onMount } from 'svelte';
  import { RefreshCw, Search, Table2 } from '@lucide/svelte';
  import { m } from '../paraglide/messages';
  import { loadTableList } from '../lib/table-list.svelte';
  import { filterTableList } from '../lib/table-list';
  import { tableListMenu } from '../lib/table-list-menu.svelte';
  import { openRelation } from '../lib/explorer.svelte';
  import { databaseOf, type Tab, type SessionState } from '../lib/workspace.svelte';
  import type { GridData } from '../lib/grid';
  import Grid from './Grid.svelte';

  let { tab, session }: { tab: Tab; session: SessionState } = $props();
  let data = $state.raw<GridData | null>(null);
  let failure = $state<string | null>(null);
  let loading = $state(false);
  let controller: AbortController | null = null;
  const shown = $derived(data ? filterTableList(data, tab.tableSearch) : null);
  const database = $derived(databaseOf(tab) ?? session.database);

  function tableAt(r: number) {
    const row = shown?.rows[r];
    if (!row?.[0]) return null;
    return { name: row[0], namespace: row[1] ?? session.schema?.namespaces[0]?.name ?? database };
  }

  function open(r: number) {
    const table = tableAt(r);
    if (table) void openRelation(tab.connectionId, database, table.namespace, table.name);
  }

  function menu(r: number) {
    const table = tableAt(r);
    return table ? tableListMenu(tab.connectionId, database, table.namespace, table.name, session.info, () => void load()) : [];
  }

  async function load() {
    controller?.abort();
    const current = new AbortController();
    controller = current;
    loading = true;
    failure = null;
    try {
      const result = await loadTableList({ connectionId: tab.connectionId, database: databaseOf(tab) ?? session.database }, current.signal);
      if (!current.signal.aborted) data = result;
    } catch (e) {
      if (!current.signal.aborted) failure = e instanceof Error ? e.message : String(e);
    } finally {
      if (controller === current) loading = false;
    }
  }

  onMount(() => { void load(); return () => controller?.abort(); });
</script>

<section class="er table-list" aria-label={m.ex_view_all_tables()} aria-busy={loading}>
  <div class="er-bar">
    <Table2 size={14} strokeWidth={1.8} aria-hidden="true" />
    <span>{m.ex_view_all_tables()}</span>
    <div class="er-search">
      <label class="field">
        <Search size={13} strokeWidth={1.8} aria-hidden="true" />
        <input type="search" placeholder={m.tables_search()} aria-label={m.tables_search()} bind:value={tab.tableSearch} />
      </label>
    </div>
    {#if data}<span class="hint" role="status">{m.tables_count({ shown: shown?.count ?? 0, total: data.count })}</span>{/if}
    <span class="spacer"></span>
    <button class="btn ghost" type="button" disabled={loading} onclick={() => void load()}><RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />{m.schema_refresh()}</button>
  </div>
  <div class="table-list-body">
    {#if failure}<p class="tool-note err" role="alert">{failure}</p>{/if}
    {#if loading}<p class="tool-note" role="status">{m.schema_loading()}</p>{/if}
    {#if shown}
      {#if shown.count}
        <Grid result={shown} layout={`tables:${tab.connectionId}:${session.database}`} rowmenu={menu} onrowopen={open} />
      {:else}
        <p class="tool-empty">{tab.tableSearch.trim() ? m.tables_no_matches() : m.tables_empty()}</p>
      {/if}
    {/if}
    <p class="hint table-list-note">{m.tables_estimates()}</p>
  </div>
</section>

<style>
  .table-list-body { display: flex; flex-direction: column; min-height: 0; overflow: hidden; }
  .table-list-note { padding: 0 12px; }
</style>
