---
id: troubleshooting-changed-meanwhile
title: Someone changed this item since you opened it
kind: troubleshooting
pages: /map, /devices, /profile
nodes: 
err_codes: item-version-conflict, item-revision-required
tools: 
tags: conflict, overwritten, changed meanwhile, reload, save refused, conflit, écrasé, modifié entre-temps, recharger, enregistrement refusé
---
A save is refused because the item is no longer the one that the form showed. Nothing was written, and the change of the other person is kept.

## Symptom

- A save answers "Reload the page, then make your change again: someone changed this item since you opened it."
- It concerns the items without a version history: map points, controls, labels, folders, pack settings, templates, time ranges, the profile and others.

## Cause

The form was opened before another person, another tab, a script or `pnex apply` changed the same item. PNeX compares the item with what the form had read, and refuses to overwrite a change that you have not seen.

## Fix (in the UI)

1. Copy the text you typed, if it is long.
2. Reload the page. The item shows the change of the other person.
3. Make your change again, then save.
