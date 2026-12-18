// Run with `bun test js/`.
import { expect, test } from 'bun:test';
import { fill } from './chart_fill.js';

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
