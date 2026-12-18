---
id: manifests
title: YAML manifests
kind: feature
pages: 
nodes: 
err_codes: object-key-taken, manifest-none, manifest-too-large
tools: 
tags: yaml, manifest, as code, gitops, git, backup, export, import, copy to another organization, automation, sops, ansible, key, kubernetes
---
A manifest is a YAML file that describes one configuration object of an organization: a flow, a dashboard, a function, an agent, a pipeline, a rule, a connector, a notification channel, a role, an object type, a secret. People keep these files in git and apply them again, to the same organization or to another one. The `pnex` command line reads and writes them. The interface shows them: in most lists, the braces button "Show as YAML" at the end of a row opens the file, with a Copy button. Writing stays in the command line, and the assistant cannot apply a file.

## What a manifest holds
- `apiVersion: pnex.io/v1`, `kind` (Flow, Dashboard, Rule, Agent, Connector, Secret…), `metadata.name`, and `spec`: the settings of the object.
- An object is found by its name. Flows, dashboards, functions, tours, folders, missions, map points, Lab projects and firmware projects can share a displayed name, so each has a **key** instead: made from the name at creation, unique in the organization, never changed by a rename.
- A setting that points to another object holds its name, not its number.
- A password field names an entry of the vault. Only the Secret kind carries a value, and no read gives it back.

## Good to know
- Applying a file creates or updates. It never deletes and never deploys a flow: a person still deploys.
- Applying uses the rights of the person signed in, like the interface.
- Objects delivered by a pack are not exported: they belong to the pack.
- "No YAML for this object": it was deleted, or a pack or PneX manages it.
- "Too large to show as YAML here": read the object with the `pnex` command line.
- Pages, media, measurements and conversations have no manifest: they are content, not settings.
- "Another object of the same kind in the organization already uses this key": choose another key, or leave it empty to have one made from the name.
