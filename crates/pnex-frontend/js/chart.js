// Draws a chart as code with Apache ECharts (viz.md D1180), bundled as an IIFE
// into assets/chart.js and loaded by main.rs like graph.js.
//
// window.pnexChart:
//   draw(hostId, payload) → bool    {option, rows, on}, as JSON; mounts on the first call
//   svg(hostId) → text of the chart as a standalone SVG, or null
//   unmount(hostId)
// The option and the rows are data: no function, no HTML (R11, D1183).
import * as echarts from 'echarts';
import { fill, mark, packed, picked } from './chart_fill.js';

const hosts = {};
const SERIES = ['signal', 'mark', 'ok', 'warn', 'idle', 'signal-300', 'ink'];

function theme() {
  const css = getComputedStyle(document.documentElement);
  const of = (k) => css.getPropertyValue(`--color-${k}`).trim();
  const axis = {
    axisLine: { lineStyle: { color: of('line-strong') } },
    axisTick: { lineStyle: { color: of('line-strong') } },
    // A time axis writes every label, even one over another.
    axisLabel: { color: of('slate'), hideOverlap: true },
    nameTextStyle: { color: of('slate') },
    splitLine: { lineStyle: { color: of('line') } },
  };
  const select = { itemStyle: { borderColor: of('ink'), borderWidth: 2 } };
  const beside = { color: of('ink'), textBorderWidth: 0 };
  return {
    color: SERIES.map(of),
    backgroundColor: 'transparent',
    textStyle: { color: of('ink'), fontFamily: getComputedStyle(document.body).fontFamily },
    title: { textStyle: { color: of('ink') }, subtextStyle: { color: of('slate') } },
    // Its default place, the bottom, covers the labels of the x axis.
    legend: { top: 0, textStyle: { color: of('slate') } },
    // The default mark is hollow and filled white, whatever the theme.
    line: { symbol: 'circle' },
    bar: { select },
    pie: { select },
    scatter: { select },
    // Labels next to a node, on the page: the default is dark in both themes.
    sankey: { label: beside },
    graph: { label: beside },
    tree: { label: beside },
    tooltip: {
      backgroundColor: of('surface'),
      borderColor: of('line-strong'),
      textStyle: { color: of('ink') },
    },
    categoryAxis: axis,
    valueAxis: axis,
    logAxis: axis,
    timeAxis: axis,
  };
}

function mount(hostId, el) {
  const chart = echarts.init(el, theme());
  const colors = new MutationObserver(() => chart.setTheme(theme()));
  colors.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
  const h = { el, chart, colors };
  h.resize = new ResizeObserver(() => {
    chart.resize();
    const grid = h.option && packed(h.option, h.rows, chart.getHeight());
    if (grid) chart.setOption(grid);
  });
  h.resize.observe(el);
  chart.on('click', (e) => {
    h.picked = picked(h.option, h.rows, e);
  });
  hosts[hostId] = h;
  return hosts[hostId];
}

function draw(hostId, payload) {
  const el = document.getElementById(hostId);
  if (!el) return false;
  if (hosts[hostId] && hosts[hostId].el !== el) unmount(hostId);
  const { option, rows, on } = JSON.parse(payload);
  try {
    const h = hosts[hostId] ?? mount(hostId, el);
    Object.assign(h, { option, rows, full: null });
    // `aria` gives the canvas a text for screen readers.
    const full = fill(option, rows);
    const marks = mark(full, rows, on ?? {});
    h.chart.setOption({ aria: { enabled: true }, ...full, ...packed(full, rows, h.chart.getHeight()) }, { notMerge: true });
    h.full = full;
    for (const m of marks) h.chart.dispatchAction({ type: 'select', ...m });
    return true;
  } catch (e) {
    // ECharts throws on data it cannot lay out, such as a loop in a sankey.
    console.warn('chart not drawn:', e);
    unmount(hostId);
    return false;
  }
}

function unmount(hostId) {
  const h = hosts[hostId];
  if (!h) return;
  h.resize.disconnect();
  h.colors.disconnect();
  h.chart.dispose();
  delete hosts[hostId];
}

// The row of the mark clicked last, as JSON, once.
function take(hostId) {
  const h = hosts[hostId];
  const row = h?.picked;
  if (!row) return null;
  h.picked = null;
  return JSON.stringify(row);
}

// Drawn again off the page, at the size shown, on the surface color: the theme of the
// page gives light texts, which a transparent file would lose on white.
function svg(hostId) {
  const h = hosts[hostId];
  if (!h?.full) return null;
  const [width, height] = [h.chart.getWidth(), h.chart.getHeight()];
  const chart = echarts.init(document.createElement('div'), theme(), { renderer: 'svg', width, height });
  try {
    const surface = getComputedStyle(document.documentElement).getPropertyValue('--color-surface').trim();
    chart.setOption({ backgroundColor: surface, ...h.full, ...packed(h.full, h.rows, height), animation: false });
    chart.getZr().flush();
    // Not `renderToSVGString`: it writes a color or a font of the document unescaped.
    return new XMLSerializer().serializeToString(chart.getDom().querySelector('svg'));
  } finally {
    chart.dispose();
  }
}

window.pnexChart = { draw, svg, unmount, picked: take };
