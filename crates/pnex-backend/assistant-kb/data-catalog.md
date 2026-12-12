---
id: data-catalog
title: Data catalog and glossary
kind: feature
pages: /pipelines/tables/:id, /ontology
nodes:
err_codes: marking-required, ontology-transition-refused, ontology-transition-forbidden
tags: data catalog, catalogue de données, glossary, glossaire, term, terme, steward, organizational unit, unité organisationnelle, team, équipe, responsable, domain, domaine, description, table, dataset, synonym, synonyme
---
Each Table of the organization is an object of the ontology. Its **sheet** says what the Table means: a description, a **steward** (a person or an organizational unit who answers for it), a **domain** and the **terms** that define it. The **Data catalog** pack brings these fields: an administrator installs it from the Ontology page, **Packs** tab.

## Describe a Table
Open the Table (**Sources › Pipelines**, then its name). The **Data catalog** section shows what is written. **Open the sheet** leads to its object: **Edit** changes the description, the **Links** tab adds the steward, the domain and the terms. The steward link takes a role: business, technical or steward. **Open the Table** goes back to the rows.

## Organizational units and access teams
An **organizational unit** is a division, a department or a team of the company. It comes with the **Organizational structure** pack, installed with the Data catalog. Create one from the Ontology page, type **Organizational unit**. The link *is a unit of* puts it in a company or a wider unit, and people are tied to it by *works in*, even without a PNeX account. It gives no right.
An access **team** (**Settings › Access**, **Teams** tab) gathers members of PNeX to give them roles. Editing a team, the field **Unit of the company it stands for** names the matching unit: it gives no right and copies no member.

## Glossary
A **term** has a definition, synonyms and a status. Create one from the Ontology page, type **Term**. A term starts as a draft, goes in review, then an administrator approves it; only an administrator deprecates it. The links *is narrower than*, *is related to* and *is replaced by* tie the terms together, and the **Hierarchy** tab of a term shows the terms under it. A **data domain** gathers Tables and terms, and can be part of a wider domain.

## Search
The global search finds a Table by its name, in the **Tables** group, with its description; terms and domains are in **Objects**.

## Rights
A steward gets no extra right: reading the rows of a Table still needs the right to read Tables and, if it is marked, a clearance for each marking. A marking set on the Table or on its sheet is the same one. Someone not cleared sees the sheet masked, and the search does not return it.

## Troubleshooting
- ***ontology-transition-refused* on a term.** The status cannot go there directly: send the term for review first.
- ***ontology-transition-forbidden* on a term.** Only an administrator approves or deprecates a term: ask one.
- **No description field on the sheet.** The Data catalog pack is not installed.
