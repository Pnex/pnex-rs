// Run with `bun test js/`.
import { expect, test } from 'bun:test';
import { fill, mark, packed, picked } from './chart_fill.js';

test('the rows go to the dataset, the transforms stay', () => {
  const rows = [{ kind: 'a', n: 1 }];
  const out = fill({ dataset: [{}, { transform: { type: 'sort' } }], series: { type: 'bar' } }, rows);
  expect(out.dataset).toEqual([{ source: rows }, { transform: { type: 'sort' } }]);
  expect(out.series).toEqual({ type: 'bar' });
});

test('no tooltip writes HTML, whatever the document says', () => {
  const out = fill({ tooltip: { renderMode: 'html' }, series: [{ type: 'pie', tooltip: {} }] }, []);
  expect(out.tooltip.renderMode).toEqual('richText');
  expect(out.series[0].tooltip.renderMode).toEqual('richText');
  expect(fill({}, []).tooltip.renderMode).toEqual('richText');
});

test('a sankey has one node per name and one link per row', () => {
  const series = { type: 'sankey', rows: { source: 'a', target: 'b', value: 'v' } };
  const rows = [{ a: 'x', b: 'y', v: '2' }, { a: 'x', b: '__proto__', v: 1 }, { a: null, b: 'y', v: 9 }];
  const s = fill({ series }, rows).series;
  expect(s.data).toEqual([{ name: 'x' }, { name: 'y' }, { name: '__proto__' }]);
  expect(s.links[0]).toEqual({ source: 'x', target: 'y', value: 2 });
  expect(s.links.length).toEqual(2);
  expect(s.rows).toBeUndefined();
});

test('a treemap nests its path, a tree has one root', () => {
  const rows = [{ c: 'FR', t: 'Paris', v: 2 }, { c: 'FR', t: 'Lyon', v: 1 }, { c: 'BE', t: null, v: 4 }];
  const of = (type) => fill({ series: [{ type, rows: { path: ['c', 't'], value: 'v' } }] }, rows).series[0].data;
  const nested = [
    { name: 'FR', value: 3, children: [{ name: 'Paris', value: 2 }, { name: 'Lyon', value: 1 }] },
    { name: 'BE', value: 4 },
  ];
  expect(of('treemap')).toEqual(nested);
  expect(of('tree')).toEqual([{ name: '', children: nested }]);
});

test('a nested option is filled too', () => {
  const series = [{ type: 'treemap', rows: { path: ['c'], value: 'v' } }];
  const out = fill({ baseOption: {}, media: [{ option: { series, tooltip: {} } }] }, [{ c: 'FR', v: 1 }]);
  expect(out.baseOption.dataset).toEqual([{ source: [{ c: 'FR', v: 1 }] }]);
  expect(out.media[0].option.series[0].data).toEqual([{ name: 'FR', value: 1 }]);
  expect(out.media[0].option.tooltip.renderMode).toBe('richText');
});

test('a clicked mark gives the columns of its rows', () => {
  const click = (series, e, rows = []) => picked({ series }, rows, { componentType: 'series', seriesIndex: 0, ...e });
  expect(click({ type: 'bar' }, { data: { region: 'North', n: 1 } })).toEqual({ region: 'North', n: 1 });
  expect(click({ type: 'bar' }, { data: 4 })).toBeNull();
  const flow = { type: 'sankey', rows: { source: 'a', target: 'b', value: 'v' } };
  expect(click(flow, { dataType: 'edge', data: { source: 'x', target: 'y' } })).toEqual({ a: 'x', b: 'y' });
  const rows = [{ a: 'x', b: 'y', v: 1 }];
  expect(click(flow, { dataType: 'node', name: 'x' }, rows)).toEqual({ a: 'x' });
  expect(click(flow, { dataType: 'node', name: 'y' }, rows)).toEqual({ b: 'y' });
  const nested = { type: 'treemap', rows: { path: ['c', 't'], value: 'v' } };
  const info = [{ name: '' }, { name: 'FR' }, { name: 'Paris' }];
  expect(click(nested, { treePathInfo: info })).toEqual({ c: 'FR', t: 'Paris' });
  expect(picked({}, [], { componentType: 'title' })).toBeNull();
});

test('the value a click set marks its row, in the series that draw the rows', () => {
  const rows = [{ s: 'new', n: 1 }, { s: 'won', n: 2 }];
  const filled = { series: [{ type: 'bar' }, { type: 'sankey', data: [] }, { type: 'bar', datasetIndex: 1 }] };
  expect(mark(filled, rows, { s: 'won' })).toEqual([{ seriesIndex: 0, dataIndex: 1 }]);
  expect(filled.series[0].selectedMode).toBe('single');
  expect(mark({ series: { type: 'bar' } }, rows, {})).toEqual([]);
  expect(mark({ series: { type: 'bar' } }, rows, { s: 'lost' })).toEqual([]);
});

test('a row height packs the bars at the top, within the frame', () => {
  const option = { grid: { top: 8, bottom: 2, left: 0 }, yAxis: { rowHeight: 30 } };
  expect(packed(option, [{}, {}], 400).grid).toEqual({ top: 8, bottom: undefined, left: 0, height: 60 });
  expect(packed(option, [{}, {}], 50).grid.height).toEqual(40);
  expect(packed({ yAxis: {} }, [{}], 400)).toBeNull();
});
