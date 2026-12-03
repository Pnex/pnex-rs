---
id: troubleshooting-version-needs-review
title: An AI version waits for approval
kind: troubleshooting
pages: /flows
nodes: 
err_codes: version-needs-review, version-approver-is-launcher
tools: 
tags: AI, approve, approval, review, deploy refused, activate refused, AI version, IA, approuver, approbation, revue, version IA, déploiement refusé
---
A deploy, an activation, a build or a run is refused with "An AI wrote this version. A person must approve it before this step."

## Symptom

- Deploying a flow, activating an agent skill, building an environment, or running a pipeline or an agent is refused.
- The version shows an "AI" mark and "To approve" in its versions panel.
- Clicking **Approve** answers "You launched this AI write: another person must approve it."

## Cause

The assistant, an agent or a flow node wrote this version with an LLM. A person reads an AI version before it runs. The person who launched the AI write never approves it. For the assistant, that is the person who chatted with it. For a flow, it is the person who deployed it.

## Fix (in the UI)

1. Open the versions panel of the object (flow, dashboard, skill, agent, environment, pipeline).
2. Read the AI version, and compare it with the previous one.
3. Ask another member who may edit this kind of object to click **Approve** on that version.
4. Or edit the object yourself and save it: your save is a new version written by a person, without the AI mark.
5. Deploy, activate or run again.
