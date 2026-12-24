---
id: scenarios
title: Scenarios
kind: feature
pages: /scenarios
nodes:
err_codes: ontology-scenario-closed, ontology-scenario-full, ontology-scenario-stale, ontology-action-refused
tools:
tags: scenario, scénario, try, essayer, flow trial, essai de flow, plan, simulate, simuler, merge, fusion, fusionner, actions, draft, brouillon, before writing, avant d'écrire
---
A scenario plays actions over the real data without writing them. A person then accepts its merge, and every action is written at once. **Automation › Scenarios** lists the scenarios of the organization.

## Play actions in a scenario
1. Click **New scenario** and give it a name.
2. Click **Add an action**. Choose a type, an object of that type and one of its actions, then **Next**.
3. Fill in the parameters and click **Play in the scenario**. The conditions of the action are checked on the data as the earlier actions of the scenario left it. Nothing real is written and no flow starts.
4. **See in the scenario** shows the object as the actions leave it. **Remove** takes an action out.

On the page of an object, an action's dialog also has **Play in**: choose an open scenario instead of **The real data**.

A query of the objects can read a scenario too: give its id in `scenario`. It never takes `as_of`.

**Compare with**, on the page of a scenario, chooses another scenario. Each object either one acts on shows the properties that differ: in the real data, in this scenario and in the other.

## Try a flow
A flow can run once in an open scenario, as the branch of the scenario leaves it.
1. On the page of an open scenario, click **Try a flow**.
2. Choose the **Flow**, its **Trigger** (an ontology trigger) and the **Object** it receives, as if the object had just changed. Click **Try**.
- Each object or link the flow writes becomes an action of the scenario, labelled **Flow write**. Its reads see the scenario. Nothing real is written before the merge.
- **Flow trials** lists each trial, its state, and the nodes it did not run (**Not run**).
- Only ontology and pure computing nodes run. Mail, device, outside calls and every other node are blocked and listed.
- The trial ends on its own, once its nodes are quiet. You cannot start a trial: a person starts it.

## Merge
- **Ask for the merge** puts one proposal in **To validate** (/proposals). The scenario then takes no more actions. **Reopen** withdraws the merge and opens it again.
- A person accepts: every action runs again, in order, with their rights, in one go. If one fails, none is written. The flows of the actions start after the write.
- A person rejects: nothing is written and the scenario is discarded.
- **Who decides a merge**, on the **System** page: a person by default. The organization can name a validator agent, alone or before a person. The agent reads the actions and **Changed since the actions**. If it cannot read an object of the scenario, a person decides. A scenario already submitted keeps its rule.
- **Changed since the actions**, on the page of an open or submitted scenario and in the merge decision of To validate, lists the real objects changed since the scenario acted on them: their properties at the action and now. The merge plays the actions on the values of now.
- The actions of a scenario never show in **To validate** one by one.

## Good to know
- **The scenario is out of date** (`ontology-scenario-stale`): an object changed after its action was played. Remove that action and play it again.
- **The scenario is closed** (`ontology-scenario-closed`): its merge was asked, or it was merged, discarded or expired. Reopen it while the merge waits.
- A scenario takes 200 actions at most and expires after 31 days, unless the org sets another duration (1 to 365 days) in **System**, card **Scenarios**. A scenario already open keeps its date.
- Merging needs to see every object of the scenario: a marking you are not cleared for stops the merge.
