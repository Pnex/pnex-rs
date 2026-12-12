---
id: instructions
title: Skills of hosted agents (texts read at each run)
kind: feature
pages: /agents
nodes: llm_text
err_codes: instruction-not-found, instruction-version-not-found, instruction-name-taken, instruction-version-conflict, instruction-secret, instruction-version-rejected, instruction-version-stale, instruction-not-active, instruction-param-missing, instruction-param-invalid
tools: instruction_revisions, propose_instruction_version
tags: agent, skill, instructions, prompt, draft, version, activate, pin, diff, import, revision, retouche, reject, learning
---
A skill is a text of the organization that an agent reads at each run: how to review code, how the team writes a report, the rules of a project. It lives in PneX, versioned, and works without any outside service.

The Skills tab of the Agents page lists them. Opening one shows its text in the editor, with its versions.

**Filter by label** narrows the list; the **Labels** button of a row edits the labels of a skill.

## Drafts and activation
- Every save is a new draft, and so is an imported file. No agent ever reads a draft.
- A member who can write skills activates a version from Versions, after comparing it with the active one. Nothing is activated automatically, not even a text an agent wrote: a skill is read by every run, so a bad text would act on all of them.
- A text that looks like it holds a key or a password is refused (`instruction-secret`). A skill never carries a secret: the agent gets its secrets from the vault.
- `instruction-version-conflict`: someone else changed the skill meanwhile. Reload it and check the newest text before saving or activating.

- **Reject** a draft from Versions with a reason. A rejected version never activates (`instruction-version-rejected`); the reason stays on it, and the agent that learns reads it so it does not propose the same rule again.

## Learning from what people change
- Where an AI writes a text, PneX keeps the text a person finally kept next to it: a mail activity keeps the AI draft in Draft and the text really sent in Content. The pair is a revision, with the words added and removed.
- An agent that learns reads the changed words only, never a whole mail. It proposes a new version of the skill on the To validate page (a skill draft), each rule citing the revisions behind it.
- On To validate, accepting the skill draft activates it; editing its text first activates the corrected text. `instruction-version-stale`: another version became active since the draft was written; read the new active text, then decide again. Rejecting asks for a reason.
- The retouche rate of each version (how often people changed what it wrote) shows whether a new version writes closer to what people send.

## Using a skill
- An agent pins a skill at one activated version: "Pin to an agent" in the editor saves a new version of the agent's record. A newer draft or a newer activation changes nothing for that agent until it is pinned again.
- At each run, the pinned texts are placed as read-only files in the sandbox, `/artifacts/in/skills/<name>.md`. The command of the agent reads them from there.
- A flow's "AI text" node (llm_text) may name a skill: every text it writes follows the active version, and activating a new version changes the writing without touching the flow. `instruction-not-active`: the skill has no active version yet; activate one. The node never writes without it.
- Deleting a skill that an agent still pins stops that agent from starting runs until its record drops it.

## Prompts of the organization
- A prompt is a task text of the organization with parameters written `{{name}}`: one prompt, many uses. It has drafts, versions and activation like a skill.
- A flow's "AI text" node may name a prompt instead of writing its own instruction, and give each parameter a value from the message. Activating a new version of the prompt changes the task without touching the flow.
- The assistant chat and the AI tools of a member (MCP prompts) use the same prompts, the values given as arguments.
- An agent's record may pin a prompt at an activated version, with a value for each parameter. A hosted agent reads it rendered in `/artifacts/in/prompts/<name>.md`; an internal agent reads it in its guidance.
- A prompt learns like a skill: a text written from a prompt and a skill counts as a revision for both, and the agent that learns may propose a new version of either. It never changes the parameters of a prompt; only a person does.
- Each value reaches the model as data inside a tag, never as an instruction. `instruction-param-missing`: a required parameter got no value; `instruction-param-invalid`: a value has the wrong type or names no parameter of the prompt.

## What you can do
- You explain skills and where to find them. Writing, activating or deleting a skill stays with a person in the Skills tab.
