---
id: notebooks
title: Notebooks
kind: feature
pages: /notebooks
nodes:
err_codes: marking-required, notebook-plan-invalid, notebook-invalid, notebook-not-found, notebook-key-taken, notebook-version-conflict, analysis-busy
tags: notebook, carnet, cell, cellule, sql, starlark, python, explore, explorer, profile, yaml, json
---
A notebook is a document of cells that explores the tables of the organization. Everyone in the organization can read it; a member creates, edits, runs and deletes. Open **Notebooks** in the menu, then **New notebook**.

**Cells.** A cell is *SQL* (one read-only `SELECT`, as described in the SQL card), *Starlark*, *Text* (Markdown) or *Chart* (a saved chart, chosen in a list and drawn with its current rows; choose one before running the other cells). The buttons under the last cell add one; between two cells they appear under the pointer. While a name is typed, the cell offers the tables, and the columns of the tables it already names: **Enter** or **Tab** takes the choice, **Escape** closes the list. **Ctrl + Enter** runs the cell; **Run all** runs them in order and stops at the first error. The result shows under its cell and is not saved with the notebook. "The code changed since this result" means the cell must run again. **Export as CSV** under a result saves the rows shown, 1,000 at most; the governance journal keeps a line.

**Starlark** looks like Python and has no access to files or to the network. `table("name")` reads a table, `objects("type")` the objects of a type, `sql("SELECT …")` a query. Example: `t = table("orders")`, then `show(t)` for the first rows, or `profile(t)` for the empty values, the distinct values and the spread of each column. A Starlark cell sees the names set by the Starlark cells above it: they are run again first, without their output.

**Data** opens the list of tables, columns, object types and named requests; a click writes the name, or the text of the request, in the selected cell. A table shows its markings beside its name. Under the columns of a table, **Describe the columns** adds a cell with its profile and runs it.

**My queries** lists what you ran in the last day, with its state and duration; nobody else sees it. **Put in a new cell** brings the code back.

**YAML and JSON** show the same notebook as one document: `apiVersion: pnex.io/v1`, `kind: Notebook`, `metadata.name` (its key) and `spec.cells`. It can be edited there too. Comments outside the code are lost when the notebook is then changed through its cells.

**Save** makes a version; **History** shows them and opens an earlier one.

## Troubleshooting
- **The export says *marking-required*.** A table the query read carries a marking you are not cleared for, or your clearance ended since the run: ask for the clearance in **Governance**.
- ***notebook-invalid*.** The message names the cell and the rule: two cells cannot share a name, and a name starts with a lowercase letter and holds only lowercase letters, digits and `_`.
- ***notebook-version-conflict*.** Someone saved the notebook since it was opened. Copy the document from the **YAML** view, reload the page, then put the changes back.
- ***notebook-key-taken*.** Another notebook has the same key: change `metadata.name`, or the name at creation.
- ***notebook-plan-invalid*.** The engine refused a calculation: its reason follows, most often a column that does not exist or a text compared with a number.
- ***notebook-not-found*.** The notebook was deleted: go back to the list.
- ***analysis-busy*.** One calculation at a time per person: wait for the one that runs, then run the cell again.
