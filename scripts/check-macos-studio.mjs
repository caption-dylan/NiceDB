// Dependency-free source checks for the sixth theme. Not a browser/visual test.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const read = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const dir = 'app/ui/src/styles/macos-studio/';
const css = read(dir + 'tokens.css');
const blocks = [...css.matchAll(/^\[data-style='macos_studio'\]([^\{]*)\{([^}]+)\}/gm)].map((m) => ({
  selector: m[1],
  vars: Object.fromEntries([...m[2].matchAll(/(--[\w-]+):\s*(#[0-9a-f]{3,6});/gi)].map((v) => [v[1], v[2]])),
}));
function luminance(hex) {
  assert.ok(hex, 'Missing declared color');
  let h = hex.slice(1);
  if (h.length === 3) h = [...h].map((x) => x + x).join('');
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16) / 255)
    .map((v) => v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)
    .reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0);
}
function ratio(a, b) {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}
let count = 0;
let min = Infinity;
function check(a, b, label) {
  const r = ratio(a, b);
  min = Math.min(min, r);
  count++;
  assert.ok(r >= 4.5, label + ': ' + r.toFixed(2));
}
for (const theme of ['light', 'dark']) {
  for (const palette of ['1', '2', '3']) {
    const v = {};
    for (const b of blocks) {
      if (b.selector.includes("dark") && theme !== 'dark') continue;
      const p = b.selector.match(/palette='(\d)'/);
      if (p && p[1] !== palette) continue;
      Object.assign(v, b.vars);
    }
    for (const fg of ['ink', 'secondary', 'muted', 'accent', 'ok', 'error', 'warn', 'prod', 'keyword', 'function', 'string', 'number']) {
      for (const bg of ['chrome', 'surface', 'subtle', 'raised']) {
        check(v['--mac-' + fg], v['--mac-' + bg], [theme, palette, fg, bg].join('/'));
      }
    }
    check(v['--mac-accent'], v['--mac-accent-ink'], theme + '/' + palette + '/primary');
  }
}
for (const locale of ['en', 'it', 'zh-CN']) {
  const messages = JSON.parse(read('app/ui/messages/' + locale + '.json'));
  for (const key of ['style_macos_studio', 'style_macos_studio_desc', 'studio_query_context', ...['1', '2', '3'].map((p) => 'palette_macos_studio_' + p)]) {
    assert.ok(typeof messages[key] === 'string' && messages[key].trim(), locale + '/' + key);
  }
}
const data = read('app/ui/src/components/DataView.svelte');
assert.ok(data.includes('macos_studio: m.data_pending_listino'));
assert.ok(data.includes('macos_studio: m.data_page_listino'));
console.log('macOS Studio source colors: ' + count + ' comparisons; minimum ' + min.toFixed(2) + ':1. Locale and data-view mappings present.');
