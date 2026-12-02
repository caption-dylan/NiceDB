import type { Column, Dialect } from './bindings';
import type { Schema } from './api';
import { scan, lower, isName, type Token } from './complete/scan';
import { quoteName } from './sqlname';

// Fail closed: only direct, unaliased columns of a single base table.
export function queryUpdateTarget(sql: string, columns: readonly Column[], dialect: Dialect, schema: Schema, database: string | null) {
  if (dialect !== 'mysql' && dialect !== 'postgres') return null;
  const tokens = scan(sql, dialect);
  if (tokens.some((t) => t.k === 'comment' || t.k === 'param' || t.open)) return null;
  if (tokens.at(-1)?.text === ';') tokens.pop();
  if (tokens.some((t) => t.text === ';') || lower(tokens[0]) !== 'select') return null;
  const from = tokens.findIndex((t) => lower(t) === 'from');
  if (from < 2) return null;
  const ident = (t: Token | undefined) => isName(t) ? dialect === 'postgres' && t.k === 'word' ? t.text.toLowerCase() : t.text : null;
  const projection = tokens.slice(1, from);
  const star = projection.length === 1 && projection[0]?.text === '*';
  const selected: string[] = [];
  if (!star) {
    for (let i = 0; i < projection.length; i++) {
      const t = projection[i];
      if (i % 2) { if (t?.text !== ',') return null; }
      else {
        const name = ident(t);
        if (!name) return null;
        selected.push(name);
      }
    }
    if (projection.length % 2 === 0) return null;
  }
  let at = from + 1;
  const first = ident(tokens[at++]);
  if (!first) return null;
  let namespace = database;
  let name = first;
  if (tokens[at]?.text === '.') {
    at++;
    namespace = first;
    const second = ident(tokens[at++]);
    if (!second) return null;
    name = second;
  } else if (dialect === 'postgres') return null; // search_path can change
  if (!namespace) return null;
  const tail = tokens.slice(at);
  if (tail.length && !['where', 'order', 'limit', 'offset'].includes(lower(tail[0]))) return null;
  if (tail.some((t) => ['select','join','union','intersect','except','group','having','window','into','for','lock','procedure','returning'].includes(lower(t)))) return null;
  const relation = schema.namespaces.find((n) => n.name === namespace)?.tables.find((r) => r.name === name);
  if (!relation || !columns.length || new Set(columns.map((c) => c.name)).size !== columns.length) return null;
  const actual = star ? relation.columns.map((c) => c.name) : selected;
  if (actual.length !== columns.length || actual.some((n,i) => n !== columns[i]?.name)) return null;
  const fields = actual.map((n) => relation.columns.find((c) => c.name === n));
  if (fields.some((c) => !c)) return null;
  const complete = (key: string[]) => key.length > 0 && key.every((n) => actual.includes(n));
  const pk = relation.columns.filter((c) => c.primary_key).map((c) => c.name);
  // Postgres catalog Index does not distinguish partial unique indexes; use PK only.
  const unique = dialect === 'mysql' ? relation.indexes.find((ix) => ix.unique && complete(ix.columns) && ix.columns.every((n) => relation.columns.some((c) => c.name === n && !c.nullable))) : undefined;
  const key = complete(pk) ? pk : unique?.columns;
  if (!key?.length) return null;
  return { namespace, name, table: quoteName(dialect, namespace) + '.' + quoteName(dialect, name), keys: key.map((n) => actual.indexOf(n)), fields: fields.map((f) => f!) };
}
