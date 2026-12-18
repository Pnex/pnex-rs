// Puts the rows of a chart into its ECharts option (viz.md D1181, D1183, D1185).
// Pure: the option and the rows come as JSON, a new option comes out.

const FLOWS = new Set(['sankey', 'graph']);
const TREES = new Set(['tree', 'treemap', 'sunburst']);

const num = (v) => (v === null || v === '' || !Number.isFinite(Number(v)) ? 0 : Number(v));

// One node per distinct name, one link per row.
function flow(series, rows) {
  const { source, target, value } = series.rows;
  const names = new Set();
  const links = [];
  for (const row of rows) {
    if (row[source] == null || row[target] == null) continue;
    const link = { source: String(row[source]), target: String(row[target]), value: num(row[value]) };
    names.add(link.source).add(link.target);
    links.push(link);
  }
  return { data: [...names].map((name) => ({ name })), links };
}

// `path` goes from the widest column to the finest; a null ends the branch.
function tree(series, rows) {
  const { path, value } = series.rows;
  const root = { children: new Map(), value: 0 };
  for (const row of rows) {
    let at = root;
    for (const column of path) {
      if (row[column] == null) break;
      const name = String(row[column]);
      if (!at.children.has(name)) at.children.set(name, { children: new Map(), value: 0 });
      at = at.children.get(name);
      at.value += num(row[value]);
    }
  }
  const out = (node) =>
    [...node.children].map(([name, n]) => {
      const children = out(n);
      return children.length ? { name, value: n.value, children } : { name, value: n.value };
    });
  const data = out(root);
  // A `tree` draws its first root only.
  return { data: series.type === 'tree' && data.length > 1 ? [{ name: '', children: data }] : data };
}

function fillSeries(series, rows) {
  if (!series?.rows) return series;
  const { rows: _, ...rest } = series;
  if (FLOWS.has(series.type)) return { ...rest, ...flow(series, rows) };
  if (TREES.has(series.type)) return { ...rest, ...tree(series, rows) };
  return rest;
}

// ECharts nests an option in another (`baseOption`, `options`, `media`): every
// tooltip draws text and never HTML (R11), every series gets its rows.
function walk(v, rows) {
  if (Array.isArray(v)) return v.map((x) => walk(x, rows));
  if (v === null || typeof v !== 'object') return v;
  const each = (x, one) => (Array.isArray(x) ? x.map(one) : one(x));
  return Object.fromEntries(
    Object.entries(v).map(([k, x]) => {
      const inner = walk(x, rows);
      if (k === 'tooltip') return [k, each(inner, (t) => ({ ...t, renderMode: 'richText' }))];
      if (k === 'series') return [k, each(inner, (s) => fillSeries(s, rows))];
      return [k, inner];
    }),
  );
}

export function fill(option, rows) {
  const out = walk(option, rows);
  const base = out.baseOption ?? out;
  const [first, ...others] = [].concat(base.dataset ?? {});
  base.dataset = [{ ...first, source: rows }, ...others];
  base.tooltip ??= { renderMode: 'richText' };
  return out;
}

// Horizontal bars stay together at the top: one band of `yAxis.rowHeight` pixels per row,
// until the frame is full (D1185).
export function packed(option, rows, height) {
  const base = option.baseOption ?? option;
  const { rowHeight } = [].concat(base.yAxis ?? {})[0] ?? {};
  const grid = [].concat(base.grid ?? {})[0] ?? {};
  if (!(rowHeight > 0) || !rows.length) return null;
  const top = Number(grid.top) || 0;
  const room = height - top - (Number(grid.bottom) || 0);
  return { grid: { ...grid, top, bottom: undefined, height: Math.max(0, Math.min(rows.length * rowHeight, room)) } };
}

// The columns a clicked mark stands for (D1186), or null.
export function picked(option, rows, e) {
  if (e.componentType !== 'series') return null;
  const series = [].concat((option.baseOption ?? option).series ?? [])[e.seriesIndex];
  const named = series?.rows;
  if (!named) return e.data !== null && typeof e.data === 'object' && !Array.isArray(e.data) ? e.data : null;
  if (named.path) {
    // The first is the root ECharts adds; a `tree` of several roots has one more.
    const names = (e.treePathInfo ?? []).slice(1).map((n) => n.name);
    if (series.type === 'tree' && names[0] === '') names.shift();
    return Object.fromEntries(names.map((name, i) => [named.path[i], name]));
  }
  if (e.dataType === 'edge') return { [named.source]: e.data.source, [named.target]: e.data.target };
  const leaves = rows.some((r) => String(r[named.source]) === e.name);
  return { [leaves ? named.source : named.target]: e.name };
}

// Where the value a click set stands: the row of `on`, {column: value}, in each series
// that draws the rows as they come. These series may then show it as selected.
export function mark(filled, rows, on) {
  const wanted = Object.entries(on);
  const dataIndex = wanted.length
    ? rows.findIndex((r) => wanted.every(([column, v]) => String(r[column]) === String(v)))
    : -1;
  if (dataIndex < 0) return [];
  const out = [];
  [].concat((filled.baseOption ?? filled).series ?? []).forEach((s, seriesIndex) => {
    if (s.data || s.datasetIndex || s.datasetId) return;
    s.selectedMode = 'single';
    out.push({ seriesIndex, dataIndex });
  });
  return out;
}
