---
id: agent-runs
title: Agent runs (hosted agents and their model gateway)
kind: feature
pages: /agents
nodes: agent_run, agent_run_finished
err_codes: agent-run-not-found, agent-run-no-active-build, agent-run-ended, agent-run-unauthorized, agent-run-llm-budget, agent-gateway-quota, agent-gateway-not-configured, agent-gateway-protocol-mismatch, agent-gateway-invalid, agent-gateway-upstream, agent-run-logs-unavailable, agent-artifact-not-found, agent-artifact-not-declared, agent-artifact-already-sent, agent-artifact-too-large, agent-artifact-interrupted, agent-artifact-storage-unavailable, agent-run-output-missing, agent-not-found, agent-name-taken, agent-version-conflict, agent-quota, agent-provider-not-found, agent-chain-not-found, agent-chain-closed, agent-chain-exhausted, agent-chain-busy, agent-subject-taken
tools: 
tags: agent, run, chain, subject, flow, sandbox, gateway, llm, token, budget, environment, logs, journal, artifact, file, input, output
---
A run starts a hosted agent in a sandbox: one pod, on a runner of the organization, from the active build of an environment. It ends with the pod; nothing stays running between runs.

The Agents page lists the agents and their runs. A click on a row opens its details in a drawer on the right, over the page. From it a person creates an agent, starts a run by giving the files it asks for, follows its log, downloads its outputs and stops it.

**Filter by label** narrows the list; the **Labels** button of a row edits the labels of an agent; the Environments tab of the Tooling page has the same filter and button.

The Runs tab lists every run of the organization, whatever played it: a hosted agent in its sandbox, an internal agent, or a navigation rule played by the server browser or by a browser extension (its rule's name is shown; **Open the site** opens it in the website studio with its steps). The Engine filter keeps one of them. The drawer of a run shows its state, its model usage, its outputs, its merge requests and its coloured log; it reloads by itself while the run goes on.

While the organization has no agent, the page explains the three steps: an environment (the image), an agent (the task), a run (one launch).

## Agents
- An agent is an identity of the organization: a service account, listed with the other service accounts, never a member. Only an admin creates or changes one.
- It is born viewer and can be raised to member at most, never above the person who sets it.
- Its record says what it runs: environment, command, the files it needs, the files it leaves, its limits, and optionally a model provider of its own with its own key.
- Every change of the record is a new version. A run starts from the current version and may only ask for less: a shorter time, fewer model calls. It must be given every file the record names.
- The tier of the organization caps how many agents it can have, apart from its members (`agent-quota`).
- Deleting an agent removes its identity, keys and roles; its past runs stay readable.
- **New agent** asks only for a name, where it runs (hosted or internal) and, optionally, an environment ("Choose later"). **Create and open** opens its record to set the rest.
- **Run** opens a dialog that first lists what the run needs, in the order to fix it: an approved record, its skills, an environment, an active build, a scan within the policy and an online runner for a hosted agent, an LLM provider for an internal one. A missing item is fixed in place when you hold the right: pick and **Assign** an environment, **Activate build vN**, or go to the Environments or Runners tab of the Tooling page. Otherwise it says "An admin sets it". **Run** is enabled once everything holds and every input file is given.
- The drawer of an agent shows what its next run needs, its files, its command, its last runs and its limits. **Edit** opens its record, full screen, in short sections: task, skills, where it works (environment, model provider, command one argument per line), files, repositories, test services, limits, variables, dependency caches. A repository or a test service shows one line and opens in the drawer. Save makes a new version; History lists the versions, compares two, opens one into the form or makes it current again. **References** opens a drawer: what the agent **Uses** (environment, LLM provider, skills, prompts, validator agent) and what it is **Used by** (deployed flows that run it, agents it validates for). Check it before you delete an agent or change its record.
- If someone saved the agent meanwhile, the save is refused (`agent-version-conflict`) and the agent is shown again at its latest version: redo the change there.
- The role is chosen when the agent is created and is shown read only afterwards. **Skills** adds a skill at its active version, moves a pinned one to the newer active version, or removes it; the agent keeps its version until someone changes it. A skill can also be pinned from the Skills page. A draft cannot be pinned.
- A variable that looks like a secret is refused: pick the token from the vault on the repository, or ask a test service for a generated password.

## The model
- The agent reaches the model of the organization through the PneX gateway only. The provider key stays in the vault and never enters the sandbox.
- The organization picks that model in the AI settings, under the usage "Hosted agents". Whatever model the agent asks for, the gateway uses this one.
- The run gets a run token instead of a key. It works only while the run is running: a stop or the end of the run closes it at once.

## Questions on the code
- A hosted agent can ask the code map of the organization: search the code, find who uses a function, who changed a file. Tick `query_code` under **Tools** in its record.
- It asks with the rights that its own account and the person who started the run both hold: the agent needs the Member role, and a clearance for each marked Table. For a marked Table, the person who started the run needs the clearance too (`marking-required`). Anyone who may see the agents reads the log of a run, so clear an agent only for what they may read.
- A question counts as a model call, in the budget of the run and in the day of the organization.
- The run then gets a skill, `pnex-code-map`, that explains how to ask. The pack `code_map` must be installed.
- `access-denied` in the run: the tool is not ticked in the version the run started from, or the agent is a viewer.

## The journal of a run
- When a run ends, its runner sends the last lines of each container of the sandbox: clone, test services, setup, then the agent, in that order.
- The secrets of the run are masked, and so is anything shaped like a known credential. A container with more output keeps its last lines only, marked as such.
- The journal is for debugging. A run stopped by hand keeps it too: its runner sends it right after the stop.
- `agent-run-logs-unavailable`: the journal cannot be read on this deployment right now. Try again later; the run itself is not affected.

## Files in and out of a run (artifacts)
- A run can take files as inputs and leave files as outputs, by name. An input is a file someone uploaded, or an output of an earlier run.
- Inputs are placed before the agent starts and checked against their fingerprint; a changed file stops the run before anything runs.
- Outputs are collected when the agent ends, also when it failed. An output marked required that is not there fails the run (`agent-run-output-missing`).
- A file over the size limit is refused whole, never cut (`agent-artifact-too-large`).
- Files expire after a while and are then removed. Their content is only downloaded, never shown, and needs its own right: it may hold a secret the agent wrote.
- The agent never talks to the storage itself: PneX carries every file.

## Repositories and test services
- A run, or an agent's record, can name repositories to clone (`https` only) and test services to start beside the agent, such as a database.
- A repository's read token is a secret of the vault: only the clone step gets it, never the agent.
- A service variable set to `@generated` becomes a fresh password at every run; the agent reads it as `<SERVICE>_<VARIABLE>`. No password is ever written in the record.
- A coder agent's changes can go out as a branch: give the repository a write token of the vault (GitHub, or GitLab on any other host, self-hosted included). At the end of the run its changes are pushed as branch `pnex/run-<run id>` and a merge request is opened onto the cloned branch; its link appears under "Merge requests" in the run. When a flow gives the run's ticket ("Ticket path" of the Agent run node: ref, title, URL, from Jira, GitLab or GitHub), the branch ends with the ticket reference, the merge request title starts with it and its description links the ticket (Closes #N when the ticket is in the same repository), so the tracker shows the branch and merge request on the ticket. In the Ontology the ticket is linked to its runs and merge requests. The agent never holds the write token, and nothing is ever merged: merging stays your decision.

## Dependency caches
- A run, or an agent's record, can keep folders from one run to the next, such as the downloaded packages of a build tool.
- Each cache is keyed by its lock files: the same lock file restores the same cache; a changed one starts from the latest cache and saves a new one.
- Caches belong to their environment, expire after two weeks without use, and have a size limit.

## Chains of runs, started by a flow
- A deployed flow chains short runs: the "Agent run" node starts a run and answers at once; the "Run finished" node receives each run that ends, with its outputs by name, and starts the next step. An output that is short text (64 KiB at most) also comes as its text, so the flow can post an agent's report or questions. No flow waits for a run.
- Every run started by a flow belongs to a chain of runs. The chain has one budget: runs at most, model calls of all its runs together, and runs of the same agent (rounds, such as a fix after a review). Each run gets at most what the chain has left.
- A chain runs one run at a time (`agent-chain-busy`). Past a bound, the next run is refused (`agent-chain-exhausted`): a person takes over.
- A chain can hold a subject, such as a repository and a ticket. While it is active, the same subject starts no second run: a repeated report joins the chain (`agent-subject-taken` when started by hand).
- A person closes a chain when the work is done or abandoned: it takes no more runs and its subject is free again (`agent-chain-closed` after that).
- The flow runs agents within the rights of the person who deployed it, checked again at each run: someone who may not run agents cannot deploy such a flow, and one who loses that right stops its runs.

## Limits
- Each run has a number of model calls (200 by default); past it, calls are refused with `agent-run-llm-budget`.
- The agents of an organization also share a number of calls per day, apart from the assistant and the flows.
- Tokens and calls of each run are counted and shown on the run.

## When something goes wrong
- `agent-run-no-active-build`: the environment has no build to run. Build it, then activate the build on its environment.
- `agent-gateway-not-configured`: no model provider is set for the organization. Add one in the AI settings and route the usage "Hosted agents" to it.
- `agent-gateway-protocol-mismatch`: the engine of the agent speaks another protocol than the provider (Anthropic or OpenAI compatible). Pick a provider of the same kind.

## What you can do
- You can read runs, chains and their usage, and you may add "Agent run" and "Run finished" nodes to a flow that is not deployed. You never deploy it, never close a chain, and never start or stop a run: those stay with the people who hold `agents:run` and `agents:stop`.
