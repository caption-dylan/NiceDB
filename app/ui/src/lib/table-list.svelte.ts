import { m } from '../paraglide/messages';
import { api, describe, driverMessage } from './api';
import { hasTool } from './family';
import type { GridData } from './grid';
import { tabOn } from './explorer.svelte';
import { ensureSession, sessionFor } from './workspace.svelte';
import { tableListSql } from './table-list';

export interface TableListAsk {
  connectionId: string;
  database: string;
}

export async function showTableList(connectionId: string, database: string) {
  const tab = await tabOn(connectionId, database);
  if (tab && sessionFor(connectionId, database)?.info.caps.words.table === 'table') tab.view = 'tables';
}

const columns = () => [m.tables_name(), m.tables_namespace(), m.tables_comment(), m.tables_rows(), m.tables_engine(), m.tables_data_mb(), m.tables_index_mb(), m.tables_created()].map((name, i) => ({ name, type_name: [3, 5, 6].includes(i) ? 'NUMERIC' : null }));
const FIELDS = ['表名', '模式', '表注释', '记录数', '存储引擎', '数据大小(MB)', '索引大小(MB)', '创建时间'];

async function readCatalog(id: string, text: string, signal?: AbortSignal): Promise<GridData> {
  signal?.throwIfAborted();
  const runId = crypto.randomUUID();
  let names: string[] = [];
  const rows: (string | null)[][] = [];
  let failure: Error | null = null;
  const cancel = () => { void api.runCancel(runId).catch(() => {}); };
  signal?.addEventListener('abort', cancel, { once: true });
  try {
    await api.run({ run_id: runId, session_id: id, text, scope: { kind: 'script' }, all_rows: true }, (event) => {
      if (event.type === 'columns') names = event.columns.map((c) => c.name);
      else if (event.type === 'rows') for (const row of event.rows) rows.push(row);
      else if (event.type === 'failed') failure = new Error(driverMessage(event.error));
      else if (event.type === 'lost') failure = new Error(describe(event.error));
      else if ((event.type === 'done' && event.truncated) || (event.type === 'finished' && event.cancelled)) failure = new Error(m.tables_incomplete());
    });
    signal?.throwIfAborted();
    if (failure) throw failure;
    if (!names.includes('表名')) throw new Error(m.tables_incomplete());
    const positions = FIELDS.map((name) => names.indexOf(name));
    const normalized = rows.map((row) => positions.map((at) => at < 0 ? null : row[at] ?? null));
    return { columns: columns(), rows: normalized, count: normalized.length, sql: '' };
  } finally {
    signal?.removeEventListener('abort', cancel);
  }
}

export async function loadTableList(ask: TableListAsk, signal?: AbortSignal): Promise<GridData> {
  if (!(await ensureSession(ask.connectionId, ask.database))) throw new Error(m.dbs_open_failed());
  const session = sessionFor(ask.connectionId, ask.database);
  if (!session) throw new Error(m.dbs_open_failed());
  const id = session.info.session_id;
  const sql = tableListSql(session.info);
  if (sql) return readCatalog(id, sql, signal);
  signal?.throwIfAborted();
  const opened = await api.schemaOpen(id);
  // Read every namespace, including hidden and lazily loaded ones. Never show a partial inventory.
  const namespaces = [...opened.schema.namespaces];
  for (const pending of opened.pending) {
    signal?.throwIfAborted();
    const schema = await api.schemaNamespace(id, pending.name);
    const found = schema.namespaces.find((n) => n.name === pending.name);
    if (!found) throw new Error(m.dbs_open_failed());
    const at = namespaces.findIndex((n) => n.name === pending.name);
    if (at < 0) namespaces.push(found);
    else namespaces[at] = found;
  }
  // Size statistics are optional; a lack of permissions must not hide the table list.
  const sizes = hasTool(session.info.caps, 'space') ? await api.serverSizes(id).catch(() => null) : null;
  const statistics = new Map(sizes?.tables.map((t) => [JSON.stringify([t.namespace, t.name]), t]));
  const mb = (value: number | null | undefined) => value == null ? null : (value / 1048576).toFixed(2);
  const rows = namespaces.flatMap((ns) => ns.tables.map((table) => {
    const stats = statistics.get(JSON.stringify([ns.name, table.name]));
    const count = stats?.rows ?? table.estimated_rows;
    return [table.name, ns.name, null, count == null ? null : String(count), null, mb(stats?.data_bytes), mb(stats?.index_bytes), null];
  })).sort((a, b) => (a[0] ?? '').localeCompare(b[0] ?? '') || (a[1] ?? '').localeCompare(b[1] ?? ''));
  return {
    columns: columns(),
    rows, count: rows.length, sql: '',
  };
}
