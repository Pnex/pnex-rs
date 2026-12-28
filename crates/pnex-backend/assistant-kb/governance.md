---
id: governance
title: Markings and clearances
kind: feature
pages: /pipelines/tables/:id, /ontology
nodes:
err_codes: marking-required, marking-not-found, marking-key-taken, marking-name-taken, marking-in-use, clearance-not-found, governance-journal-unavailable, audit-unavailable, audit-destination-not-found, audit-destination-taken
tags: audit trail, piste d'audit, siem, syslog, splunk, elastic, opensearch, bucket, destination, marking, marquage, clearance, habilitation, purpose, finalité, declassify, déclassifier, sensitive, sensible, governance, gouvernance
---
A **marking** is a compartment of the organization, such as HR or Health. A table that carries markings shows its rows only to people **cleared** for every one of them; its name, columns and versions stay visible to all. The owner and the administrators need a clearance too.

An administrator creates the markings, marks a table, and clears a member for a marking: a clearance names a **purpose** (why this person reads this data) and ends after 1 to 365 days, or when it is revoked. Every read of marked data, every clearance and every change of markings is kept in a journal, with the purpose; an administrator exports it as a CSV file for a period.

An **object** of the ontology can carry markings too, set by an administrator or by the sync of a marked table into objects. Someone not cleared sees the object masked (`•••• ` and the start of its id, no property), cannot change or archive it, and a search or a filter never returns it. An import that reads a marked table needs an author cleared for its markings, otherwise its run fails with *marking-required*.

What a pipeline computes from a marked table carries the same markings. Running a pipeline that reads a marked table needs a clearance for each of its markings, for the person who runs it or for the author of the build. Removing a marking from a table is a **declassification**: it needs a written reason, kept in the journal, and a later run that still reads marked data puts the marking back.

PneX also reads the first rows of each new table version and, when a column looks like e-mails, phone numbers, IBANs, card numbers or social security numbers, proposes in **To validate** to mark the table: with the org's marking keyed by that category (`iban`, `nir`…) if there is one, else *personal*. Nothing changes until an administrator accepts. Two markings of an org never share a key or a name.

The **audit trail** says who did what in the organization: access decisions, reads of marked data and of cases, actions of the assistant and of agents, changes of objects. In **Access > Markings and clearances**, *Download the audit trail* gives the last 30 days as JSON lines, one event per line, with the stream it comes from and an `event_id` that stays the same if the event is sent again. It names what was touched, never the data read. Only owners and administrators may download it.

Under **Where the audit trail goes**, an owner or administrator sends the audit trail out: **Add a destination** names a connector of the organization. A REST connector is a SIEM over HTTP, with a **Format** (JSON lines, Splunk HTTP Event Collector, or Elastic or OpenSearch bulk) and a **Path** on it. A **Syslog server** connector gets RFC 5424 lines over TLS. An **S3 bucket** connector gets one file a day, `audit/<org>/<date>.jsonl.gz`, after the end of the day in UTC. Sending starts when the destination is added (the download gives what came before), about 5 minutes after each event, and an event can arrive twice: the SIEM keeps one copy by `event_id`. The table shows the events sent, up to when, and the last error.

When a person asks for the data the organization holds about them, an administrator exports their object: one JSON file with the object, every link it has or had (the cases and pages where it appears) and the history of its changes.

## Troubleshooting

- ***audit-destination-taken* when adding a destination.** The audit trail already goes to this connector with this path: use the destination already in the table, or give another path.
- **A destination shows an error such as *connector-unreachable* or *connector-host-refused*.** The SIEM or the bucket does not answer, or its host is on a private network the organization may not reach: check the connector with **Test** in Sources › Pipelines › Connectors; for a private host, ask the administrator of the instance to allow it. Nothing is lost: the events leave once it works again.
- ***marking-required* on a table page.** The table carries a marking you are not cleared for, or your clearance ended: ask an administrator for a clearance, with the purpose.
- ***audit-unavailable* when downloading the audit trail.** The telemetry store of the organization cannot be read right now, or the organization has none yet: try again later; an administrator of the instance checks that telemetry is set up.
- ***marking-in-use* when deleting a marking.** A table still carries it: declassify that table first.
