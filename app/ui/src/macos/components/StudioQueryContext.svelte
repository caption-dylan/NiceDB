<script lang="ts">
  import { ChevronRight, Database, ShieldAlert } from '@lucide/svelte';
  import { ENV_LABEL } from '../../lib/connections.svelte';
  import type { ConnectionProfile } from '../../lib/api';
  import { m } from '../../paraglide/messages';

  let { connection, database, environment }: {
    connection: string;
    database: string;
    environment: ConnectionProfile['environment'];
  } = $props();
</script>

<!-- Read the actual active session; never use a tab title as the database.
     This is contextual information, not a replacement for write protection. -->
<div class="studio-context" role="group" aria-label={m.studio_query_context()}>
  <div class="studio-context-path">
    {#if connection}
      <span class="studio-context-connection" data-tip={connection}>{connection}</span>
    {/if}
    {#if database}
      {#if connection}<ChevronRight size={12} strokeWidth={1.8} aria-hidden="true" />{/if}
      <Database size={13} strokeWidth={1.8} aria-hidden="true" />
      <span class="studio-context-database" data-tip={database}>{database}</span>
    {/if}
  </div>
  <span class="studio-context-env" data-environment={environment}>
    {#if environment === 'production'}<ShieldAlert size={13} strokeWidth={2} aria-hidden="true" />{/if}
    {ENV_LABEL[environment]()}
  </span>
</div>
