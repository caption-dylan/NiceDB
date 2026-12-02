const KEY = 'nicedb.query.excluded-columns';
function read(): string {
  try { return localStorage.getItem(KEY) ?? ''; } catch { return ''; }
}
export const queryExclusions = $state({ text: read() });
export function setQueryExclusions(text: string) {
  const clean = [...new Map(text.split(/[,，\s]+/).map((v) => v.trim()).filter(Boolean).map((v) => [v.toLowerCase(), v])).values()].join(', ');
  localStorage.setItem(KEY, clean);
  queryExclusions.text = clean;
}
export function excludedColumns(text: string): Set<string> {
  return new Set(text.split(/[,，\s]+/).map((v) => v.toLowerCase()).filter(Boolean));
}
