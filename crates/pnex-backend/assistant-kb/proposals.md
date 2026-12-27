---
id: proposals
title: Proposals to validate
kind: feature
pages: /proposals
nodes: 
err_codes: proposal-decided, proposal-own, proposal-not-approver, ontology-version-conflict, ontology-transition-refused, ontology-transition-forbidden, ontology-transition-performer, write-back-conflict, write-back-unmapped, write-back-object-gone, write-back-outcome-unknown, write-back-no-version, write-back-no-external-id, write-back-not-a-number
tools: 
tags: assignee, destinataire, due date, échéance, escalation, escalade, expired, expirée, reassign, réassigner, mine, à moi, my teams, mes équipes, batch, lot, keyboard, clavier, voice, voix, recognized voice, voix reconnue, automatic, automatique, rule, règle, to validate, à valider, proposal, proposition, accept, accepter, reject, rejeter, inbox, review, machine, community data, wikidata, candidate, candidat, decided by, décidé par, field note, note terrain, validator, valideur, approval, approbation, step, étape, transition, status, statut, write-back, écriture retour, external system, système externe, before, avant
---
Some writes come from a source that is not sure it is right: a group link from a community source, a website candidate, a value read by a model, a detection on the tracks of an investigation case. They do not enter the ontology on their own. They wait as **proposals** on the **To validate** page (Knowledge menu), and on the page of each object concerned.

## What you can do
- See what is proposed: what (new object, change, new link, link changed or closed), the objects concerned, the proposed values, the origin (an import, a flow, a detector) and its confidence.
- **Accept** (members): the value is written in the ontology with the same checks as an edit by hand, and its history says it came from a proposal.
- **Correct and accept** (proposals that carry text values): fix a value before it is written; the decision keeps the correction.
- **Reject**: give a reason if you wish; the proposal is kept with it and the same value is never proposed again; another value would be a new proposal.
- **Automatic** (in the Decided by column): a proposal accepted by a rule of the organization, without anyone deciding, for example a website whose score reaches the confirming score of the Web presence pack (Ontology › Packs › Settings). The rule and the score are shown; if it is wrong, close the link on the object page: the flow never opens it again.
- **Case event**: a detection of an investigation case (two members together, a stop, a signal lost); accepting it adds the event to the case, as **Retain** does in the case; *Correct and accept* edits the event's title.
- **Recognized voice**: a person recognized by their voice on an audio or video file (consented voice profile). It is listed here but decided on the file's review page, where you can hear it and move its span: **Listen and decide** opens it.
- **Field note** (maintenance pack): a technician writes a note on an equipment, a part or a model, with photos, from the object page. It waits here; once accepted, it is a field note linked to the object, with its photos. Without network, the app keeps the note and sends it when the network is back.
- **Rule**: an object a rule proposes when it fires (Automation › Rules), linked to the object or device that fired it. Nobody filed it: any member who may validate accepts it.
- Filter by status: to validate, accepted, rejected, replaced (a newer proposal for the same thing replaced it before anyone decided), expired. Each tab shows its count.
- Filter by kind: objects, links, agent actions, cases and voices, personal data.
- **Detail panel**: click a row to open it beside the table: what changes (for a change, today's value beside the proposed one), the objects, the evidence, the origin and the decision.
- **Batch**: tick several rows, then **Accept selection** or **Reject selection** (one reason for all). A proposal you filed stays to validate: another member accepts it.
- **Asked of**: a proposal can be addressed to a member, a team or a role, with a due date. Filter **Mine** (addressed to you) or **My teams** (also to your teams and roles). Past its due date, an open proposal goes to the person or role named for escalation, once (**Escalated**). Past its expiry date, it becomes **Expired**: the same value may be proposed again. **Reassign** (members who may decide) hands it to someone else or moves its due date; a new due date restarts the escalation. A flow sets these with the routing of its *object upsert* or *link upsert* node (with propose).
- **Approvals**: a proposal can ask for approvals in steps, taken in order: for example two owners, then a member of the Finance team. Each approval keeps who gave it and when (detail panel, **Approvals**). Accept on a step short of its last approval records yours; the proposal stays to validate and goes to the next step's people. A role asked at a step is a minimum: an admin approves a step asked of members. Correct and accept is not offered: approvers approve what was proposed. One rejection by a person of any step rejects it. An agent's request with a validator agent starts with the validator's step.
- **Changes of status that need approvals**: a pack can declare which changes of a status are allowed, who makes them, and which need approvals (for example a work order going to *done* needs an owner). Saving such a change on the object writes nothing yet: the change waits here as a proposal with its steps (*Change sent for approval*). Accepting it makes the change.
- **Agent action** from an AI client (MCP): its script had read a mail, a web page, a document or the answer of a flow, so its writes wait here, one proposal each. The panel shows the operation and its exact values. Accepting runs it with your own rights; if it is refused, it stays to validate.
- **Changes made by an agent or a flow**: such a change of status waits here for one person by default. An owner or admin chooses otherwise on the page of the process (Automation › Processes), button **Change who decides**: at once without a decision, or several approvals in order. A person who makes the change by hand on the object is not asked for it.
- **Told** (detail panel): who was told about the proposal and how: each member's **Bell** (read or unread), their **E-mail** and the **Team channel**, each pending, sent, failed or not sent. A member who turned their e-mail off on their profile gets only the bell. The cause of a failed send is in Notifications › Delivery log.
- **Keyboard**: J and K move through the page, A accepts the open proposal, R opens its rejection.

Viewers read the proposals but do not decide. A person never accepts a proposal they filed: another member does. The maintenance pack's proposals need the right to validate maintenance: an org can keep it to its referents with a custom role. The assistant never decides: it can only list them.

## Good to know
- *proposal-decided*: someone already decided it the other way, a newer proposal replaced it, or it expired; refresh the list.
- *proposal-own*: you filed this proposal; another member accepts it.
- *ontology-transition-refused*: the type does not allow this change of status (for example *requested* straight to *done*); go through the steps in between.
- *ontology-transition-forbidden*: this change of status is kept to a permission or a role you do not have; ask a member who has it.
- *ontology-transition-performer*: this change of status is kept to a person, an agent or a flow. When it is kept to a person, make it yourself on the page of the object: an agent, the assistant or a flow is refused. When it is kept to an agent or a flow, a member with the rights can also make it by hand. Only a person changes the transitions of such a property on the page of the type.
- *proposal-not-approver*: an access key never approves in place of a person; or the step that waits is not yours (see Approvals in the detail panel), or you approved it already: another person of that step approves it.
- *access-denied* in an AI client: deciding, choosing who decides, undoing an action and activating a skill version are acts of a person, whatever the rights of the account; do it in PneX.
- *ontology-version-conflict* on accepting a change: the object was edited since the value was read; the proposal stays to validate; reject it if it no longer applies.

**Before and Write-back.** A change of an object shows each field with its value **Before** (as it was when the proposal was made, « — » when empty) and the proposed one. When an Outbox consumer of the organization writes that type to an external system, the detail says **Written to <system> once accepted**. Accepting is the only gesture: PneX then writes the accepted values to the external system by itself, and the **Write-back** section shows its state — waiting, sending, written, conflict or failed, with the reason. A change made on the object without a proposal is never written to the external system.

Troubleshooting:
- **Conflict** (the record changed in the external system): nothing was written. The flow that made the proposal proposes again from the external system's current state; accept the new proposal.
- **Failed, the object has no external identity**: the linked object (an opportunity for a note) is not known in the external system yet. Check its Provenance tab.
- **Failed, server stopped during the call**: check in the external system whether the value arrived before proposing again.
