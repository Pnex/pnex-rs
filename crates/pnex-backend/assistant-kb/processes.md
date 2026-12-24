---
id: processes
title: Processes
kind: feature
pages: /processes
nodes: ontology_trigger
err_codes: ontology-transition-refused, ontology-transition-performer
tools:
tags: validator agent, agent validateur, process, processus, business process, status, statut, state, état, step, étape, who decides, qui décide, who makes it, qui la fait, performer, exécutant, late, retard, en retard, delay, délai, due, échéance, transition, approval, approbation, automatic, automatique, YAML
---
A process is a status of an object type whose changes are declared: a purchase request goes from asked to approved, then ordered. **Automation › Processes** lists every process of the organization, with its objects and how many are late. Click one to open it.

## What the page shows
- The states, from top to bottom, with the number of objects in each and how many are late. Click the number to open these objects. An object you may not read is not counted.
- Under each state, the steps that leave it: who makes each one (a person, an agent or a flow) and who decides it.
- **Late**: the 50 objects late for the longest. Click one to open it.
- **Real process**: every change of state the objects really made, with the number of objects and the median time spent in the state they left. Each row says **Declared and seen**, **Declared, never seen** or **Seen, never declared**. **At least** hides the changes made by fewer objects; a declared change never seen always stays. Only the objects you may read count.

## What an owner or admin can change
- **Change who decides**, on a step made by an agent or a flow: at once without a decision, one person (the default), a validator agent, or several approvals in order. For a validator agent, choose **Validator agent** as the first step, then an internal agent. It reads each change within a minute and accepts or refuses it with its reason. Alone, it needs the Member role to write the change. A change that waits is in **To validate** (/proposals).
- **Choose who makes it**, on a step made by an agent or a flow: pick the only agent (or the only flow) that may make it. Any other agent or flow then gets `ontology-transition-performer`; a person can still make the step by hand. Choosing does not start the agent: a flow that reacts to the state does. **Removed** means the chosen agent or flow no longer exists: choose another one.
- **Change the delay** of a state: the hours an object may stay there before it is late. Empty keeps the delay of the pack, 0 means never late.
- **Who is told of a late object**, in the same dialog: a person, a team or a role. They get one notice when an object becomes late, in the bell and by e-mail; a team also in its shared channel. Several objects late in one state make one notice with their number. An object that leaves the state and comes back is told again. Nobody is chosen at first, even when the pack brings a delay.
- A new version of the pack keeps these settings.

## Start a flow when an object enters a state
In the flow, add the ontology trigger. Give the object type, the status in **Watched properties** (that one only), and the states in **States entered**. An object created in the state counts. A state written by a pipeline does not start the flow, unless **Also when a pipeline writes the state** is ticked. The deploy refuses a state the type does not have, and a property classified personal or sensitive.

## Good to know
- **Nobody receives the reminder**: the person left the organization, the team is empty, or the person may not read the object (a marking they are not cleared for, or a visibility rule of its type). Reminders go out every ten minutes.
- A person may make by hand a step meant for an agent or a flow: its history keeps who did it.
- The delay counts from the moment the object entered the state. A late object is always shown here.
- The states and the steps themselves come from the object type: its pack, or its YAML (kind `ObjectType`, `transitions`). The settings of this page are the YAML kind `Process`, named `<type>.<property>`.
- "No process yet": no object type declares the changes of a status. Install a pack that does, or apply the YAML of a type.
- **A change set to a validator agent waits for a person**: the agent gave no clear answer, may not write the object or read one of its values, or stopped itself after too many decisions (its record shows **Rearm**).
- The assistant and MCP clients read where the objects are, never change who decides.
