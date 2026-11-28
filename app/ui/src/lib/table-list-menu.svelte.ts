import type { SessionInfo } from './api';
import type { MenuEntry } from './contextmenu.svelte';
import { copyDdl, showDdl } from './ddl.svelte';
import { keyOf, type ExNode, type NodePath } from './explorer';
import { relationMenu, type RelationMenuContext } from './explorer-menu';
import { loadedSchema, openRelation, queryOn, showRelationEr, showTool, toggleKey } from './explorer.svelte';
import { namesOf, sqlOf } from './family';
import { maintain } from './monitor.svelte';
import { askExport, askImport } from './tools.svelte';

export function tableListMenu(connectionId: string, database: string, namespace: string, name: string, info: SessionInfo, refresh: () => void): MenuEntry[] {
  const path: NodePath = { database, namespace, name, group: 'tables', server: null, id: null };
  const node: ExNode = {
    key: keyOf(connectionId, 'db', database, 'ns', namespace, 'tables', name),
    kind: 'relation', label: name, path, depth: 0, expandable: false, open: false,
    count: null, detail: null, active: false, dim: false, busy: false, failed: false,
  };
  const context: RelationMenuContext = {
    connectionId, dialect: namesOf(info) ?? sqlOf(info), info,
    schema: (db) => loadedSchema(connectionId, db),
    act: {
      openData: () => void openRelation(connectionId, database, namespace, name),
      query: (db, sql) => void queryOn(connectionId, db, sql),
      er: () => void showRelationEr(connectionId, database, namespace, name),
      ddl: (db, object) => showDdl({ connectionId, database: db, dialect: info.dialect ?? null, product: info.server.product, object }),
      copyDdl: (db, object) => void copyDdl(connectionId, db, object),
      tool: (db, kind) => void showTool(connectionId, db, kind),
      maintain: (db, action, table) => void maintain(connectionId, db, action, table),
      exportTable: () => askExport({ connectionId, database, source: { kind: 'table', namespace, name }, label: name, expected: null }),
      importTable: () => askImport({ connectionId, database, table: { namespace, name } }),
      refresh, toggle: (n) => toggleKey(n.key),
    },
  };
  return relationMenu(context, node);
}
