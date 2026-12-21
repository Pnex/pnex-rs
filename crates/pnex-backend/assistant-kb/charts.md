---
id: charts
title: Charts
kind: feature
pages: /charts
nodes:
err_codes: chart-invalid, chart-not-found, chart-key-taken, chart-version-conflict, chart-inline-data, chart-external-url, chart-rows-type
tools: list_charts, get_chart, create_chart, update_chart
tags: chart, graphique, courbe, curve, line, bar, barres, histogram, pie, camembert, sankey, treemap, yaml, echarts, axis, color, dashboard
---
A chart is a YAML document that says which rows to read and how Apache ECharts draws them. Open **Operate › Charts**: the list holds the charts of the organization and those of its packs, which are read only. Everyone reads them; a member creates, edits and deletes.

**Create.** **New chart** asks a name and what the chart reads: *a query on the Tables* (it starts with sample rows), *a series of a device* (the device, then the series), or *objects, counted by a property* (the type, then the property). The chart then opens in its editor.

**Edit.** The editor opens on the chart; the buttons **Chart** and **YAML** at the top switch between the drawing and the text. The chart draws the text being written, before it is saved. **Save** makes a version, **History** opens an earlier one. Every dashboard that shows the chart follows its latest version. The rows of a changed query are read once it is saved.

**The document.** `apiVersion: pnex.io/v1`, `kind: Chart`, `metadata.name` (the key, fixed after creation) and `spec`:
- `name`, and `names` by language;
- `data`: either `query` (a `sql` text on the Tables, or the id of a named request) with its `params`, or `source` (a series with `metric`, `device_id` and `window`, or `objects`);
- `echarts`: an option of Apache ECharts as its documentation writes it. `encode` ties a column to an axis: `encode: { x: region, y: revenue }`;
- `emits`: the column a click writes, and the filter or the variable it sets.

A series gives the columns `time` and `value`. Objects give one column named as the property, its stable key in `<property>_key`, and one column per metric. Amounts in several currencies are never added up: there is one row per currency, with its `currency`.

**Per time range or slice of the day.** Beside a series, `aggregate` gives one row per bucket: `aggregate: { op: avg, window: 7d, buckets: { mode: slices, bounds: ["00:00", "08:00", "20:00"] } }`. `op` is `sum`, `avg`, `max`, `min` or `increase` (a counter); `window` is `24h` or `7d`; `mode: ranges` with a `stream_id` gives one row per show of the stream. The columns are `label`, `span`, `basis` (`actual`, `planned` or `slice`) and `value`.

`yAxis.rowHeight` keeps horizontal bars together at the top, with that many pixels per row.

**Download it.** Move the pointer over a drawn chart and use the button at its top right, “Download as SVG”. The file shows the chart as it is on the screen, without the tooltips.

**With the assistant.** Ask it to list, read, write or change a chart. It writes the same document, on the version it has read, and each version keeps who wrote it. In a document it writes itself, a query reads the Tables only. It never deletes a chart.

**Show it.** In a dashboard or the screen of an application, add the widget **Chart** and pick it in the **Inspector**. In a dashboard, **From a device** makes the chart of a metric in one click. A notebook shows a chart in a cell.

## Troubleshooting
- ***chart-invalid*.** The message under the text names the field and the rule. "This text is not the YAML of a chart" means the indentation is wrong, or a field does not exist.
- ***chart-inline-data*.** A chart carries no rows: put them in a Table and read them with a query.
- ***chart-external-url*.** A chart carries no web address and no image.
- ***chart-rows-type*.** Only the types sankey, graph, tree, treemap and sunburst take `rows`; the others use `encode`.
- ***chart-key-taken*.** Another chart has this key: choose another name.
- ***chart-version-conflict*.** Someone saved the chart since it was opened: copy your text, reload the page, then put your changes back.
- ***chart-not-found*.** The chart was deleted, or its pack is not installed.
- **The chart says that there are no rows.** The query or the calculation found nothing, or the device sent nothing in the window.
