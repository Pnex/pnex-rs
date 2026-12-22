---
id: exposed-flows
title: Exposed flows
kind: feature
pages: /flows
nodes: api_in, api_out
err_codes: flow-api-not-found, flow-api-timeout, flow-api-failed, flow-api-node-not-allowed, flow-api-route-taken, flow-api-outside-run
tools:
tags: API, route, exposed flow, flow exposé, exposer, expose, webhook, call, appel, run, endpoint, other tool, autre outil, idempotency, mapping, sync, async, callback, rappel, waiting, attente, proposal, proposition, signature, key, clé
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
- An access key of a service account may call: the run then has the roles of that account.

## When a person must decide
- When an **Object write** or **Link write** node makes a proposal, the run waits for the person who decides it. The caller gets 202, and the run says which proposal it waits for and by when, never who decides.
- The nodes after the write in the same pass do nothing, since the run waits.
- Accepted: the proposal makes the write, then the same message comes back from the **Exposed route** node with `msg.decision`. Route on `msg.decision` with a Function node, so that this message skips the write node and goes to the **API answer**. Without it, the flow proposes again.
- Rejected or expired: the run fails.

## Callback to the caller
- A caller may give a `Callback-Url` header. PNeX sends the run there when it waits for a person, then when it ends.
- Each callback is signed with the key of the flow, like the notification webhooks. The first deploy makes the key and shows it once: copy it then. An owner or an admin renews it with **Renew the callback key** in the Exposed route node; the old key stops at once.
- An address that is not http(s), holds a user name or password, or that the server may not reach answers 422 and starts no run.
- A callback that fails is sent again 8 times at most, after a longer wait each time.
- A caller may also follow the run live, until it ends.

## What an exposed flow may hold
Only nodes that act with the caller's rights or touch no data: Exposed route, API answer, Calc, JSON Split, Merge to JSON, Function, Debug, Ontology query, Ontology calculation, Object write, Link write and Named request. The deploy refuses any other node and names it. Reads hide what the caller may not read: marked objects and rows out of their visibility rules. A write on an object the caller may not read is refused.

## Good to know
- **flow-api-not-found**: no deployed flow takes this route and method. Check that the flow is deployed.
- **flow-api-route-taken**: another flow of the organization already takes this route.
- **flow-api-outside-run**: a node of an exposed flow got a message without `msg.run_id`. A Function node must keep `msg.run_id` in the message it sends on.
- **flow-api-failed**: the answer was larger than 1 MiB.
- **Roles allowed to call** limits the callers to some roles, such as `portal`. Empty lets anyone who may call flows (owner, admin, member).
