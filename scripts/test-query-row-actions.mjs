// Run with node scripts/test-query-row-actions.mjs from the repository root.
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { createServer } from '../app/ui/node_modules/vite/dist/node/index.js';

const server = await createServer({
  root: fileURLToPath(new URL('../app/ui/', import.meta.url)),
  configFile: false,
  server: { middlewareMode: true, watch: null, hmr: false, ws: false },
  appType: 'custom',
});
try {
  const { queryUpdateTarget } = await server.ssrLoadModule('/src/lib/query-update.ts');
  const { Pending } = await server.ssrLoadModule('/src/lib/changeset.ts');
  const { render, renderUpdates } = await server.ssrLoadModule('/src/lib/copy.ts');
  const { quoteName } = await server.ssrLoadModule('/src/lib/sqlname.ts');
  const fields = ['tenant_id', 'id', 'name'].map((name, i) => ({ name, type_name: i < 2 ? 'int' : 'text', nullable: false, primary_key: i < 2 }));
  const columns = fields.map(({ name, type_name }) => ({ name, type_name }));
  const table = { name: 'items', columns: fields, indexes: [] };
  const schema = { current_database: 'shop', namespaces: [{ name: 'shop', tables: [table] }] };
  const target = queryUpdateTarget('SELECT tenant_id, id, name FROM shop.items WHERE id = 2', columns, 'mysql', schema, 'shop');
  assert.deepEqual(target.keys, [0, 1]);
  for (const sql of ['SELECT name FROM shop.items', 'SELECT DISTINCT tenant_id, id, name FROM shop.items', 'SELECT * FROM shop.items JOIN shop.other USING (id)', 'SELECT * FROM shop.items UNION SELECT * FROM shop.items', 'SELECT * FROM shop.items; DELETE FROM shop.items']) {
    assert.equal(queryUpdateTarget(sql, columns, 'mysql', schema, 'shop'), null, sql);
  }
  const noKey = { ...schema, namespaces: [{ name: 'shop', tables: [{ ...table, columns: fields.map((c) => ({ ...c, primary_key: false })) }] }] };
  assert.equal(queryUpdateTarget('SELECT * FROM shop.items', columns, 'mysql', noKey, 'shop'), null);
  const unique = { ...noKey, namespaces: [{ name: 'shop', tables: [{ ...noKey.namespaces[0].tables[0], indexes: [{ unique: true, columns: ['id'] }] }] }] };
  assert.deepEqual(queryUpdateTarget('SELECT * FROM shop.items', columns, 'mysql', unique, 'shop').keys, [1]);
  unique.namespaces[0].tables[0].columns[1].nullable = true;
  assert.equal(queryUpdateTarget('SELECT * FROM shop.items', columns, 'mysql', unique, 'shop'), null);

  const pending = new Pending({ table: { namespace: 'shop', name: 'items' }, columns: fields.map((c) => c.name), types: fields.map((c) => c.type_name), key: target.keys });
  const first = ['1', '2', 'before'];
  const other = ['9', '2', 'other tenant'];
  pending.set(first, 1, '3');
  pending.set(first, 2, 'edited');
  pending.toggleDelete(first);
  pending.toggleDelete(other);
  assert.deepEqual(pending.counts, { cells: 0, rows: 0, inserted: 0, deleted: 2, total: 2 });
  const deletes = pending.build().set.changes;
  assert.equal(deletes[0].kind, 'delete');
  assert.deepEqual(deletes[0].key, [{ column: 'tenant_id', value: '1' }, { column: 'id', value: '2' }]);
  assert.deepEqual(deletes[0].original, fields.map((c, i) => ({ column: c.name, value: first[i] })));
  pending.toggleDelete(first);
  assert.equal(pending.rowState(first), 'edited');
  assert.equal(pending.cell(first, 1).value, '3');
  assert.equal(pending.rowState(other), 'deleted');

  const odd = [{ name: 'plain', type_name: 'int' }, { name: 'a`b', type_name: 'text' }];
  assert.equal(render('insert', odd, [['1', "O'Reilly"]], { table: 'items', dialect: 'mysql' }), "INSERT INTO items (`plain`, `a``b`) VALUES (1, 'O''Reilly');");
  const updates = [{ columns: [1], values: ['changed'], original: ['1', 'before'] }];
  assert.equal(renderUpdates(odd, updates, 'items', [0], 'mysql'), "UPDATE items SET `a``b` = 'changed' WHERE `plain` = 1;");
  assert.equal(renderUpdates(odd, updates, 'items', [0], 'clickhouse'), "ALTER TABLE items UPDATE `a``b` = 'changed' WHERE `plain` = 1;");
  assert.equal(renderUpdates(odd, updates, 'items', [], 'mysql'), '');
  assert.equal(renderUpdates(odd, [{ ...updates[0], original: [null, 'before'] }], 'items', [0], 'mysql'), '');
  assert.equal(quoteName('mysql', 'plain'), 'plain');
  assert.equal(quoteName('mysql', 'plain', true), '`plain`');
  assert.equal(quoteName('postgres', 'a"b', true), '"a""b"');
  assert.equal(quoteName('mssql', 'a]b', true), '[a]]b]');
  console.log('PASS: query target guards, composite-key deletion/restoration, original values and dialect quoting');
} finally {
  await server.close();
}
