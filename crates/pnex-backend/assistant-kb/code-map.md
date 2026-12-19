---
id: code-map
title: Questions on the code (code map)
kind: feature
pages: 
nodes: named_request
err_codes: analysis-table-unknown, analysis-result-too-large
tools: query_code
tags: code, code map, several repositories, plusieurs dépôts, api route, image, topic, carte du code, git, repository, dépôt, symbol, symbole, function, fonction, callers, appelants, impact, who changed, qui a changé, history, historique, commit, owner, stack trace, search code, chercher dans le code
---
A **code map** is a set of Tables filled by pipelines that read git repositories: the history (`commits`, `changes`) and the code (`files`, `symbols`, `links`, `names`, `passages`). See the pipelines card for the two pipelines. The map is not the ontology: it creates no object.

The pack **Code map** gives ready questions on these Tables, as named requests:
- `code_search`: pieces of code that hold some words;
- `code_symbol`: where a function or a type is, with its signature;
- `code_callers`: who uses it;
- `code_impact`: what depends on it, up to three steps;
- `code_shared`: which repositories provide or use an API route, an image, a topic, a table or an environment variable;
- `code_between`: what links the repositories of the map, one name per row;
- `code_at`: the code at a line of a file, such as a line of a stack trace;
- `code_history`: who changed a file or a folder, when and why;
- `code_owners`: who knows it best;
- `code_suspects`: the last commits that changed the files an error names, from the text of the error and, if known, its time;
- `code_status`: which commit was read, and how many files in each state.

Each question takes the **names of the Tables** it reads, so the same ones serve every map of the organization. Every answer gives the repository, the file, the line and `head`, the commit that was read.

## Who asks them
- A person, in **Named requests**, or by asking the assistant, which uses `query_code`.
- A flow, with a `named_request` node.
- An internal agent whose record allows the tool `query_code`.

All read with the rights of the person who asks: running a question needs `analysis:run`, and a marked Table needs its clearance.

## What to know
- A link marked `name` is likely, not sure: open the file before relying on it.
- A use whose symbol is not known has no link. "No caller found" does not prove that a function is unused.
- Two repositories that write the same name may not talk to each other: `written` shows the host or the registry, and `providers` how many repositories give that name. A name the code builds at run time, a shell variable, or a file of a language the map does not know (PowerShell, a web server template) is in no answer: never call a list complete.
- The map follows what was pushed, at the last run of its pipeline. Work not pushed is not in it.

- A suspect commit is a lead to check, not a proven cause. The Table keeps no line numbers for a commit: open the commit to see if it changed the line of the error.

## Troubleshooting
- **The questions are missing**: an administrator installs the pack *Code map* on the Packs page.
- **`code_suspects` gives no row**: the error names no file of the map. A Java trace gives a class without its folder: find the file with `code_symbol`, then ask `code_history`.
- **`code_between` gives no row**: the pipeline must read all the repositories in one `connector` step, or in several steps joined before one `write`, with `records: names`. A single repository has no link.
- **Table unknown**: check the name of the Table; a marked Table without the clearance answers the same way.
- **Result too large**: narrow the question with `repo`, or a more precise path.
