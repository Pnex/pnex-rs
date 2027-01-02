---
id: named-requests
title: Named requests and outside calls
kind: feature
pages: /named-requests
nodes: named_request
err_codes: named-request-not-found, named-request-collection-not-found, named-request-collection-name-taken, named-request-collection-not-empty, named-request-name-taken, named-request-version-conflict, named-request-connector-missing, named-request-page-too-large, named-request-in-use, analysis-result-too-large
tools: 
tags: named request, request, api, rest, sql, graphql, http, connector, outside system, call, journal, requête nommée, appel sortant, système extérieur, dossier, collection, catalog, catalogue, API, instance, self-hosted
---
A named request is one thing asked of an outside system (an SQL statement, an HTTP call or a GraphQL operation) or of the Tables of the organization (a read-only SELECT). It is written once, with its parameters, and a flow plays it by name. Open **Named requests** in the Automation group of the menu.

## What you can do
- **Collections** tab: one line per collection, the requests of one system. A pack brings its own collection; your organization makes its own with **New collection**. A search there also lists the requests it finds in every collection.
- Open a collection: its requests, filtered by folder (v4/CI) and by read or write. Click a request to open it in the panel on the right. A folder only sorts the display.
- A collection is deleted only when empty: move or delete its requests and its connectors first.
- **API catalog** tab: more than 2,000 outside APIs whose requests are ready. Search by name or address, then **Add** (administrators): the API becomes a collection, with its connector. Then set the secret of that connector in the **Connectors** tab and try a request. If the API runs on your own server, PNeX asks for its address; if it signs in with a user or an OAuth2 client, it asks for that name too. These requests come from the documentation of each API and were not tried on the real service: one may fail or miss rows. **Copy to change it** to fix one. **Remove the API** takes the collection away and keeps the connector.
- **Connectors** tab: each connector is one instance of an outside system (its address and access key) and serves one collection. Two servers of the same service are two connectors on the same collection.
- **New request** (needs the right to write named requests): pick a **System** (a connector, or **Tables of the organization**), write the request, declare its **Parameters**. `{{name}}` marks the place of a value, in the path, the URL parameters, the JSON body, the GraphQL variables or the SQL.
- A **MongoDB** connector takes a collection and an **Aggregation pipeline (JSON)** instead of SQL, read only. A value takes a whole string, `"{{status}}"`; a parameter of type `json` gives a list of values (for `$in`), never an operator. A timestamp or a date is compared as a date. An optional value left out removes its condition, so the request reads more. **Fields kept** chooses the columns; empty, every field is shown.
- An **Elasticsearch or OpenSearch** connector takes an **Index** (`logs-*` for several) and a **Search (JSON)**, an object with `query`, `sort` and `size`, read only. A value takes a whole string, `"{{status}}"`; a parameter of type `json` gives a value or a list of values, never a clause. Scripts and aggregations are refused. An optional value left out removes its condition, so the request reads more. **Fields kept** chooses the columns; empty, every field is shown.
- **Try it**: pick the connector it goes to when several serve the collection, fill the parameters, then **Run**. A read shows its rows. An SQL write is run, counted, then undone. ClickHouse and Trino cannot undo one, so a write on them cannot be tried (*named-request-no-undo*): play it from a flow. An HTTP or GraphQL write really leaves, so it asks you to confirm first.
- A write may send a **form** instead of a JSON body, for a service that takes no JSON (Zulip, many payment and messaging APIs): `request.form` in the YAML, one field per line, `{{name}}` in its value. A field whose parameter is left out is not sent, a list or an object goes as its JSON text. A form never goes with a JSON body, nor on a read.
- Pages counted from 0: `first_page: 0` under `paging:` in the YAML. Requests from catalogue packs already carry it.
- A POST that changes nothing (a search) may be declared a read: tick **This POST changes nothing (a search): read it**. Any member may then run it, and it reads page after page with its page fields in the JSON body. Tick it only if the call changes nothing at the other end.
- **Versions**: every save is a version. A deployed flow keeps the version it was deployed with; the node says when a newer one is available.
- A request that comes from a pack cannot be changed. **Copy to change it** makes one of your own.
- **Outside calls** tab (administrators): every call that left the organization, with who called, the connector, the result and the duration. Filter by period, caller, connector, collection, request, read or write, and result. A call opens on the right: open its request, or show the calls of the same request, flow or connector. It never shows a value nor an address, and nobody can turn it off.

## In a flow
The **Named request** node is the only node that calls an outside system or reads the rows of a Table. Two modes:
- **Saved in the organization**: search in the box of the node. It lists the collections first; type to search every request (accents do not matter), arrows and Enter to pick. Then choose the **Connector**: the one the request names, another one of its collection (your own server of the same service), or **Another address** for this node only. Give its values: a fixed value, or a path in the message such as `$msg.payload.id`.
- **Written here**: write the request in the node, at an address of your own (no connector, no administrator needed) on a connector of the organization (needs the right to write named requests), or on the **Tables of the organization** (needs the right to run analyses).

Output: one message per row, or one message with the list. When rows are left, `msg.next` holds the point to resume from: give it back in **Resume the read from**.

## On the Tables
- Write a SELECT that names the Table: `SELECT siren, city FROM companies WHERE name = {{name}}`. `{{name}}` goes without quotes.
- It answers a lookup, a top ten or a total. Past 500 rows or 1 MiB it is refused (the result is too large), never cut: add a condition or a LIMIT, or use a pipeline.
- It reads with the rights of the person who deployed the flow. A Table with a marking needs their clearance.
- It waits for its turn behind the Analysis page and shares the engine with the pipelines. A long pipeline step can make it wait up to 60 seconds, then it fails: set **If the call fails** to let the message go on.
- It is not an outside call: no line in the journal.
- The French companies pack brings two ready ones: **French companies by name** (with a postcode or a city to tell namesakes apart) and **Sites of a French company**. They read the Tables `sirene_companies` and `sirene_sites`, filled once a month from the files of INSEE. If the Tables do not exist, a platform administrator must first set the Table quota of the organization: these two pipelines are large and wait for it.

- The Companies pack fills two Tables once a month from the files of GLEIF, the worldwide register of legal entity identifiers (LEI): `gleif_entities` (one entity per `lei`, with its number in the local register in `registered_as`, the SIREN in France) and `gleif_relations` (`lei`, `kind`, `to_lei`: its direct and ultimate parents, branches, funds). Write your own SELECT on them. The same Table quota is needed.

## Pages
The paging of a read (page number, offset, cursor, Link header) comes from the connector, or is set on the request. The size and the number of pages can be parameters, so each flow chooses them.

## Good to know
- Playing a read needs only the member role. A request that writes needs the right to write named requests, which an administrator can give to one person without giving the connectors.
- A run stops at 500 rows, 1 MiB or 60 seconds. A bigger read belongs in a pipeline.
- If the connector of a request is gone: create a connector with the same name, or change the request.
- If a delete is refused because a deployed flow plays the request: stop the flow, or pick another request in its node, then delete.
