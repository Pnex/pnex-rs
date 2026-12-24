---
id: branches
title: Branches
kind: feature
pages: /branches
nodes:
err_codes: ontology-branch-closed, ontology-branch-full, ontology-branch-conflict, ontology-branch-waiting, ontology-scenario-branch-open
tools: change_in_branch
tags: branch, branche, definitions, définitions, schema, schéma, change types together, changer ensemble, merge, fusion, fusionner, conflict, conflit
---
A branch changes object types (their actions included), link types, flows and applications together, without changing them. A person then merges it, and every change applies at once. **Knowledge › Branches** lists the branches of the organization.

## Change definitions in a branch
1. Click **New branch** and give it a name.
2. Click **Add a change**. Choose **What changes**, type the key of the type or link type, or the identifier of the flow or application.
3. Click **Start from the current one** to load its definition, edit it, then click **Add a change**. The branch must still play from start to end with it: the checks of a normal change apply. Nothing changes for real.
4. A type or link type that does not exist is created by the merge. A secret of a flow is chosen from the vault, never typed.

The editor of a type, the new link type dialog, the flow editor and the dialog of an application also have **Save in**: choose an open branch instead of **The current definitions**, then save.

The assistant can also draft a change in an open branch for you: name the branch. It never submits nor merges: you do.

A scenario can play actions over a branch: choose it in **Over the definitions of** when creating the scenario. Its merge waits for the merge of the branch.

## Agree and merge
- **Ask for the agreements** puts each change in **To validate** (/proposals). Each one is agreed alone, on the page of the branch.
- A refused change sends the branch back to its author: every change waits for a new agreement.
- Once every change is agreed, **Merge** applies them all in one go. A flow gets a new version and is not deployed: deploy it from its page.
- A definition changed outside the branch since shows a conflict. Choose **Keep the branch version** or **Keep the current version** before the merge.

## Troubleshooting
- **This branch has changes that still wait for their agreement**: agree or refuse each change marked **Waits for its agreement**, then merge.
- **Some changes of the branch were also changed outside it**: choose a version for each change in conflict, then merge again.
- **This scenario plays over a branch that is not merged yet**: merge the branch, then accept the merge of the scenario.
