---
id: exposed-flows
title: Exposed flows
kind: feature
pages: /flows
nodes: api_in, api_out, agent_run, agent_run_finished, text_decide
err_codes: flow-api-not-found, flow-api-timeout, flow-api-failed, flow-api-node-not-allowed, flow-api-route-taken, flow-api-outside-run, flow-api-run-as-unknown, flow-api-run-as-taken
tools:
tags: API, route, exposed flow, flow exposé, exposer, expose, webhook, call, appel, run, endpoint, other tool, autre outil, idempotency, mapping, sync, async, callback, rappel, waiting, attente, proposal, proposition, signature, key, clé, service account, compte de service, run as, contract, contrat, openapi, expose request, exposer la requête, agent, expose agent, exposer un agent, MCP, AI client, client IA, tool, outil
---
An exposed flow is a route of the organization that other tools call. Each call starts a run of the flow, with the values of the call. The run acts with the rights of the caller, never with those of the person who deployed.

## Expose a flow
1. In the flow editor, add the **Exposed route** node (Triggers).
2. Give the **Route**, such as `orders/{customer_id}`, the **Method** and the **Answer** mode.
3. In **Mapping**, write one field per line: `customer_id = path.customer_id`, `since = query.since | default("30d")`, `limit = query.limit | max(500)`.
4. Wire the message through the nodes that read or write, then to an **API answer** node. In **Answer**, write `orders = payload.rows`, or leave it empty to answer `msg.payload`.
5. Deploy the flow. An owner or an admin may deploy it: the deploy needs the permission flows:expose.

## What a caller gets
- **Wait for the answer**: the answer of the flow, or 504 after the wait, and the run is cancelled.
- **Answer at once with the run**: 202 with the run id. The caller reads the run later by its id.
- **Wait, then answer what is known** (default): the answer if the run ended within the wait, else 202.
- A value missing or out of bounds answers 422 and starts no run. `max` and `min` refuse a value, they never cut it.
- The same `Idempotency-Key` header within 24 hours gives the same run.
- Only the caller reads a run and its answer, since the answer holds what this caller may read.
- An access key of a service account may call: the run then has the rights of that account, and its writes become proposals.

## Act as a service account
- **Act as** in the Exposed route node: empty means the caller, with their rights. Or write the name of a service account an owner or an admin made for this route alone, in Access, Service accounts.
- The run then has the rights of that account, as when the account calls with its key: it reads, and its Object write and Link write nodes always make proposals a person decides. Give the account a role with the right to propose on the ontology. It closes and changes no link.
- **flow-api-run-as-unknown**: no service account of this name. Create it, or fix the name.
- **flow-api-run-as-taken**: the account already serves another exposed flow. Give each route its own account.

## Expose an agent
- In Agents, open the agent and click **Expose as an API**: it makes this draft flow, each input of the agent read from the body of the call. Or wire it yourself: Exposed route → Agent run, then Run finished (filtered on the same agent) → API answer. Call the route in async mode: an agent run takes minutes, the caller follows the run.
- The agent run then holds what both the agent and the caller hold: only the rights both have, and nothing either may not read. It keeps only its ontology read tools; a hosted agent gets no PneX tool there.
- **Types it reads** on the Agent run node (any flow): tick the ontology types the run may read. The other types stay hidden from its tools. None ticked: every type its rights allow.
- **Actions it may ask for** on the Agent run node: tick the actions the run may ask for. Each request waits in To validate, and the person who accepts it runs the action with their own rights. Another action is refused and the run's journal says so. None ticked: every action its rights allow.
- Run finished hears the end only in the flow that started the run, as a message of that run, so API answer can reply.
- **flow-api-outside-run** on the Agent run node: a message reached it outside a call of the route. Start it from the Exposed route only.

## Expose a saved request
On a request of **Named requests**, **Expose as an API** makes a draft flow: Exposed route, the request, API answer. Each parameter comes from the query of the call (from the body when a parameter takes JSON), checked by its type. A Table parameter stays to be written in the request node. Check the flow, then deploy it.

## The contract of the exposed flows
Other tools read the contract of the routes they may call as an OpenAPI document: the inputs each mapping reads and the answer of each flow. It lists only the routes the reader may call.

## Call from an AI client (MCP)
- An AI client connected to PneX (MCP) finds each exposed route it may call with its tool `search`: an operation named `flow_` and the operation id of the contract, with its inputs. It calls it from a script of its tool `execute`.
- The call waits like the default mode, even for a route that answers at once. A run still going on gives its run: read it later with the operation `flows_runs_get`.
- Once a script has called a flow, or read a mail, a web page or a document, its next writes wait in **To validate**, one proposal each: a person accepts them with their own rights.

## When a person must decide
- When an **Object write** or **Link write** node makes a proposal, the run waits for the person who decides it. The caller gets 202, and the run says which proposal it waits for and by when, never who decides.
- The nodes after the write in the same pass do nothing, since the run waits.
- Accepted: the proposal makes the write, then the same message comes back from the **Exposed route** node with `msg.decision`. Route on `msg.decision` with a Function node, so that this message skips the write node and goes to the **API answer**. Without it, the flow proposes again.
- A run that asks for a change already proposed waits for that proposal. If a person already rejected it, the run fails at once with `proposal rejected`.
- Rejected or expired: the run fails.

## Callback to the caller
- A caller may give a `Callback-Url` header. PNeX sends the run there when it waits for a person, then when it ends.
- Each callback is signed with the key of the flow, like the notification webhooks. The first deploy makes the key and shows it once: copy it then. An owner or an admin renews it with **Renew the callback key** in the Exposed route node; the old key stops at once.
- An address that is not http(s), holds a user name or password, or that the server may not reach answers 422 and starts no run.
- A callback that fails is sent again 8 times at most, after a longer wait each time. The count starts again when the run changes state.
- A caller may also follow the run live, until it ends.
- PNeX keeps an ended run, its inputs and its answer for 90 days, then deletes it. Copy an answer you must keep longer.

## What an exposed flow may hold
Only nodes that act with the caller's rights or touch no data: Exposed route, API answer, Calc, JSON Split, Merge to JSON, Function, Debug, Ontology query, Ontology calculation, Object write, Link write, Named request, Text decision, Agent run and Run finished. The deploy refuses any other node and names it. Reads hide what the caller may not read: marked objects and rows out of their visibility rules. A write on an object the caller may not read is refused.

## Good to know
- **flow-api-not-found**: no deployed flow takes this route and method. Check that the flow is deployed.
- **flow-api-route-taken**: another flow of the organization already takes this route.
- **flow-api-outside-run**: a node of an exposed flow got a message without `msg.run_id`. A Function node must keep `msg.run_id` in the message it sends on.
- **flow-api-failed**: the answer was larger than 1 MiB.
- **Roles allowed to call** limits the callers to some roles, such as `portal`. Empty lets anyone who may call flows (owner, admin, member).
