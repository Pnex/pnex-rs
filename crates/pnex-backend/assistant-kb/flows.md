---
id: flows
title: Flows
kind: feature
pages: /flows
nodes: inject, device_read, device_write, calc, metric, pnex_notify, debug, display, ontology_query, ontology_aggregate, ontology_outbox_read, ontology_outbox_ack, object_upsert, link_upsert, identity_match, case_detection, check_record, document_text, sheet_write
err_codes: access-denied, pin-already-assigned, flow-stale-version, flow-debug-disabled, flow-start-not-stopped, flow-no-deployed-version, flow-inject-not-deployed, flow-inject-node, flow-inject-unavailable, ai-flow-running, ontology-node-unknown, outbox-node-unset, outbox-consumer-not-found, document-text-no-text, document-text-unreadable
tools: 
tags: flow, flows, etl, automation, node-red, deploy, pipeline, nodes, debug, automatisation, déployer
---
The Flows page (Automation menu) lists the organization's flows: visual pipelines of nodes wired on a canvas (Node-RED style) that read devices, compute, store metrics, notify and drive outputs. Only a flow deployed by a human acts on devices.

## What you can do

- **New flow** creates and opens a flow; **Open** edits one, **Delete** removes it with all its versions. Filter by status (Draft, Deployed, Stopped, Error) or by label (**Filter by label**, e.g. `site:serre`).
- In the editor, click **+** (Add a node) to pick a node from the palette (Triggers, Devices, Data & math, Code, Storage & series, AI & predictive, Integrations, Debug…), drag from an output port to the next node to wire it, and configure the selected node in the inspector.
- **Arrange** (bottom left of the canvas) lays the nodes out automatically: one column per stage, from left to right, branches stacked; a long flow stays long and a node group moves as one block. **Fit** frames every node. The new layout is kept only once saved.
- **Group** draws a node group (a named frame) round the selected node, or an empty one; **Quick add** adds three empty groups, Inputs, Processing and Outputs, to rename or delete as you like. Drag a node into a frame to put it in the group, out of the frame to take it out; drag the frame to move the whole group. Click a frame to rename it, pick its tone, **Fold** it into one block (the wires then enter and leave by the block) or **Ungroup** it (the nodes stay). A group has no effect on the run; a node is in one group at most. In a pack, a flow's groups are written in its YAML, under `graph.groups`.
- **Save** stores a new version. **Deploy** runs the saved version; the editor proposes "Deploy vN?" right after a save.
- **Stop** pauses a deployed flow, **Start** resumes its last deployed version, **Restart** reloads the engine as-is and clears what the nodes remember (notification anti-spam, values waiting for a trigger); deploying the same version again keeps it.
- **Run now** (select an Inject node of a deployed flow) sends that trigger's message right away, in the deployed version, without waiting for its interval or cron; the result shows in the debug feed and node statuses. Deploy first (*flow-inject-not-deployed*); a node added since the last deploy cannot run yet (*flow-inject-node*); *flow-inject-unavailable* means the flow engine is not answering.
- **History** lists versions: **Load** one into the editor, or **Deploy** an earlier version (rollback, no new version).
- **References** opens a drawer: what the last saved version **Uses** (devices, functions, agents, and the attached device) and what it is **Used by** (dashboards whose layout cites the flow).
- **Debug** opens the debug feed (last 100 entries, 5-minute window) when the server enables debug tools; otherwise the full feed is disabled (run mode), but each Debug and Display node still shows the last message it received.

## Ontology nodes
- **Ontology query** reads the objects of one type matching filters (values `$today`, `$now`, `$msg.payload.x` read when the message arrives); one message per object, or one message with the list.
- **Object write** creates or updates an object from the message, found by a unique property of its type or by its id; *Create only* leaves an existing object as it is (a finding a human reviewed is never reset). Never on a system type (device, flow, media…).
- **Link write** opens, updates or closes a link between two objects.
- **Report to a case** goes after the first output of an *Anomaly detection* node. `msg.topic` names the object, by a unique property of its type or by its id in an outside system. The anomaly is proposed in each open case that holds the object, or as a new case, on the page *To validate*: one proposal per anomaly, from its first unusual value to the next normal one. Rejecting it says nothing of the next one. No proposal? The series may still be warming up (30 values by default), or this anomaly was already proposed.
- **Find same entity** takes an object id, looks for other records of the same person or thing from the clues its type declares, and proposes the link on the page *To validate*. See the ontology card, *Two objects, one real thing*. **Read the records of one entity as one** on an *Ontology query* node reads linked records together.
- The writes follow the same rules as the ontology pages (validations, roles: a type reserved to admins stays out of reach) and are marked as made by the flow in the object's *Provenance*; 600 writes a minute per organization at most. Deploying a node naming a type, key or link type that does not exist is refused (*ontology-node-unknown*).
- **Check record** keeps the trace of a watch: each run of a check on a subject (a partner, a machine) is counted, and an event lands in the subject's watch case only when the result changes (OK, unknown, finding). The case is opened by the first run, under its parent case when the flow gives one; its *Checks* panel shows the last run and since when the result holds.
- **Document text** reads the text of a document of the media library (PDF with text, DOCX, XLSX, text); a scanned PDF has no text and is refused (*document-text-no-text*): upload a PDF with text or enter the content by hand. **Workbook write** writes an xlsx workbook into the media library, a new version each time the flow writes the same name (Media page).
- Packs may ship flow models (for example *Quali-Watch · reminders*): they arrive as drafts; complete them (a Notification node for the e-mails) and deploy them yourself.

## Good to know

- Saving never deploys. The status chip "Deployed · to redeploy" means the running version is older than the saved one.
- Invalid graphs are refused at save with an "Invalid graph" banner listing each problem (e.g. an Inject without interval or cron, a Notification without its trigger wire).
- An output pin has one writer: deploy is refused if another deployed flow already writes that pin.
- Wires are neutral grey; hover a wire or an output port to see what travels on it (number, true/false, text, object, video, audio, detections). A wire turns red when one of its ends has a problem.
- To switch an output on or off, check its pin in **Device (write)** and set **Value** to **Always on** or **Always off** (or **Fixed** with a duty for PWM): any message reaching that pin, such as an Inject, then writes that value. **From the message** writes the value the message carries.
- An amber badge under a node ("Nothing written", "Message rejected") counts the messages it refused; click it to read the reason, for example a device that is offline or a value the pin does not accept.
- If another user saved a newer version, choose **Reload from server** or **Overwrite with my version**.
- The assistant can draft flows and edit only stopped flows; deploying, stopping and deleting stay human actions in the editor.
- **Labels** are a plain search aid shared by the whole organization: chips `name` or `name:value` (lowercase letters, digits, `_`, `-`), on every object you can list (devices, media, dashboards, flows, 3D tours, sites and their folders, pages, cases and objects, functions, custom firmware, controls, streams, vision models, notification channels and templates, annotation layers, pipelines, agents, skills, environments, applications, rules). You see an object's labels only if you can read that kind of object. A label belongs to the object that carries it: it is never inherited from a folder. Filter any list with **Filter by label**: press Enter to add each label as a chip, several labels show only the objects carrying all of them (× or Backspace removes one). Or type `#value` (or `#name:value`) in the search box of the sidebar. In the flow editor, the **Labels** button of the toolbar edits the flow's labels (type `name:value`, Enter, then **Save**).
- **Consumption** shows what a deployed flow costs over 7 days. The flow list has a **CPU 7 d** column; click its header to sort the page by CPU. In the editor, the consumption chip opens a panel: CPU time of all the flow's nodes, the memory peak of its functions (JS, Starlark, Luau), the function calls, and the LLM tokens and estimated cost, with hourly curves. A flow without functions shows no memory: only function memory can be measured. "Consumption: —" means no point over 7 days (never deployed, stopped, or no telemetry store).
- Viewers see flows read-only.

To push the organization's changes to an outside tool without loss, use the Outbox node (ontology_outbox_read) then the Acknowledge outbox node (ontology_outbox_ack). The Outbox node reads the next page of changes of a consumer: the objects and links of the types it follows. Wire the push to the outside tool between the two nodes. The cursor moves only at the Acknowledge node, so a failed push gives the same page at the next read. The node lists the outbox consumers of the organization, each declared by the outside application it serves; the deploy refuses a node without one (outbox-node-unset) or with an unknown one (outbox-consumer-not-found).
