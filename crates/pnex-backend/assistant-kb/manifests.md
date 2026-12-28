---
id: manifests
title: YAML manifests
kind: feature
pages: 
nodes: 
err_codes: object-key-taken, manifest-kind-refused, manifest-none, manifest-too-large, manifest-invalid, manifest-apply-failed, manifest-changed, manifest-applying, manifest-launches-full, access-key-required
tools: get_manifest, propose_manifests
tags: yaml, manifest, as code, gitops, git, backup, export, import, copy to another organization, automation, sops, ansible, key, kubernetes
---
A manifest is a YAML file that describes one configuration object of an organization: a flow, a dashboard, a function, an agent, a pipeline, a rule, a connector, a notification channel, a role, an object type, a secret. People keep these files in git and apply them again, to the same organization or to another one. The `pnex` command line reads and writes them. The interface shows them: in most lists, the braces button "Show as YAML" at the end of a row opens the file, with a Copy button. Writing stays in the command line. The assistant never applies a file: it proposes one, and a person decides (see "Describe your task" below).

## What a manifest holds
- `apiVersion: pnex.io/v1`, `kind` (Flow, Dashboard, Rule, Agent, Connector, Secret…), `metadata.name`, and `spec`: the settings of the object.
- `metadata.org` is the name of the organization. The file decides: it wins over the organization chosen in the command line. Without it, the command line uses its own. To copy an object to another organization, change or remove this line. In the YAML editor of a chart or a notebook, remove it too: the page already says the organization.
- An object is found by its name. Flows, dashboards, functions, tours, folders, missions, map points, Lab projects and firmware projects can share a displayed name, so each has a **key** instead: made from the name at creation, unique in the organization, never changed by a rename.
- A setting that points to another object holds its name, not its number.
- A password field names an entry of the vault. Only the Secret kind carries a value, and no read gives it back.

## Good to know
- Applying a file creates or updates. It never deletes and never deploys a flow: a person still deploys.
- Applying uses the rights of the person signed in, like the interface.
- A machine, such as a CI, applies files with the access key of a service account. Its files make one request in "To validate" (/proposals), accepted or refused as a whole, with what changes in each object. The person who accepts writes with their own rights.
- Who decides is set for each service account, in Access (/access), tab "Service accounts", button "Who decides": a person by default, several steps, a validator agent first, or nobody ("Apply at once"). Access itself (roles, teams, service accounts) and what the roles of the account do not allow always wait for a person.
- Objects delivered by a pack are not exported: they belong to the pack.
- "No YAML for this object": it was deleted, or a pack or PneX manages it.
- "Too large to read or apply here": read the object with the `pnex` command line, or split the files.
- "The organization changed since these differences were shown": someone changed one of these objects meanwhile. The request now shows the new differences: read them, then accept again.
- "The apply stopped": one object was refused, and those before it stay written. The request stays open and says on which object it stopped. Correct the file and send it again, or refuse the request.
- "Too many requests of this service account wait for a decision": decide on those of "To validate" first.
- Pages, media, measurements and conversations have no manifest: they are content, not settings.
- "Another object of the same kind in the organization already uses this key": choose another key, or leave it empty to have one made from the name.

## Describe your task (the assistant writes the manifests)
- On **Knowledge › Kits**, the box "Describe your task" opens the assistant with the task typed in. The person can also ask in any conversation.
- The assistant reads the types of the installed packs (describe_ontology) and the objects of the organization as YAML (get_manifest). Then it calls propose_manifests: one request in "To validate" (/proposals), with what changes in each object and the reason. It writes nothing itself.
- A person reads the differences and accepts or refuses, with their own rights. No automatic accept and no validator agent: a person always decides. A flow is never deployed: a person deploys it after.
- It writes only the objects of a process: Flow, Function, Rule, NamedRequest, Dashboard, Chart, Notebook, Pipeline, Process, NotifyTemplate, DetectionRule, ObjectSet. A type, a role, a team, a secret, a connector or a device is refused with `manifest-kind-refused`: a person writes it.
- What the organization lacks (a type, a pack to install, a connector) is listed in the request as "Missing in the organization". Install the pack or add the connector, then describe the task again.
- To share the result with another organization, export the accepted objects as a kit (`pnex kit export`).
