---
id: detection-rules
title: Detection rules
kind: feature
pages: /detection-rules, /detection-rules/coverage
nodes:
err_codes: outpost-detections-closed, hook-rules-slow, detection-rules-busy, detection-rules-changed, detection-rule-invalid, detection-rule-not-found, detection-rule-key-taken, detection-rule-version-conflict, detection-rule-limit
tools: list_detection_rules, get_detection_rule, test_detection_rule, create_detection_rule, update_detection_rule, list_rejected_findings, propose_detection_exception
tags: prompt injection, atr, ai agent, detection, règle de détection, sigma, sigmahq, siem, soc, security, sécurité, attack, mitre, log, journal, threat, menace, yaml
---
A detection rule describes a suspicious event, in the public Sigma format. Open **Automation › Detection rules**. Everyone reads them; a member creates, edits, turns on and deletes.

**Create.** **New detection rule** takes the text of a Sigma rule: paste one, or change the example. PneX keeps the text word for word, comments included, and the rule starts off.

**Bring the public rules.** Install the pack **Detection rules** (**Ontology › Packs**). It adds the connector `sigma_rules` and the pipeline **Sigma rules (SigmaHQ)**, which reads the last version SigmaHQ published, once a week. Run it once from **Pipelines** to have the rules now. Each arrives **off**: installing the pack detects nothing by itself. Without access to the internet, change the host of the connector to a copy of the repository. A repository of your own works the same way: a pipeline reads its files (`format: code`, `records: contents`) and writes them with `write: {from: …, detections: {}}`.

**When the source changes a rule.** A rule that is off and that nobody changed takes the new text by itself. A rule that is on, or that your organization changed, keeps its text: **To validate** gets a proposal with the difference. Accepting writes the new text and keeps `enabled` and `values`. A rule the source took away is marked, and if it is on, a proposal asks to turn it off. The editor shows the source, and **Put the source's text in the editor** takes it later.

**Turn many on.** Filter the list (severity, label, text, ATT&CK technique such as `attack.t1070`), choose the state **Off**, then press **Turn on these … rules**. A template without its values stays off and is named. The state **On** gives the button that turns them off. Only a person does it.

**Make it yours.** Change the rule itself, and PneX never overwrites your text. Or **Copy to a new rule**, which no longer follows the source.

**Try it.** In the editor, paste one event as JSON and press **Try**. The answer says whether the rule matches, which values made it match, and which fields the rule reads that the event does not carry. A field with another name never matches and gives no error: read that list first. Neither the event nor the try is kept.

**Turn it on.** **Turn on** saves a version with `enabled: true`. Only a person does it: the assistant and an MCP client write drafts, and do not change a rule that is on.

**Read a live source.** The rules that are on run on each stream that someone opens to them:
- an outpost: its policy says `detections: true` under the subscription, then **Run the detection rules on these events** is ticked on the page of the outpost;
- a webhook that adds its events up: the same box, in the connector.

Then say what the events are, in the words of the rules (product, category, service), how their fields are named, and the **Table of the findings**. A rule made for another source does not run there. A rule that asks for something the stream does not say runs all the same. A change of a rule reaches an outpost within a minute.

A finding is one row per rule, entity and step: the title, level and author of the rule, the entity and a count. The event is never kept. **Fields never seen in these events** lists what the rules read and the stream never carried: those rules may never find anything.

**What follows a finding.** **Propose in a case from** sets the level, on each stream: `High` at first, or **Never, the Table is enough**. From that level, **To validate** gets one question per entity. A rule that matches later on the same entity joins the open question. Once someone decided, the rules it named stay quiet for a day on that entity. Say which object type and which property hold the entity (a server by its name): the question then goes to the open cases that hold this object. Otherwise, accepting opens a new case. A step asks 20 questions at most, the worst first; the others share one, and the Table keeps every row.

**Exceptions.** An exception leaves out events that you expect, and the Sigma rule stays as its author wrote it. **Add an exception** in the editor puts one to fill in: `reason`, `until` (its last day, UTC) and `filter`, with a `selection` and `condition: not selection`. Without `until`, `reason` is asked. **Try** says when an exception leaves the event out. An exception is about its rule only, and a new text from the source keeps it.

**Test cases.** A test case is an event the rule must find, or must leave out: `spec.tests`, with `matches` and `event`, 20 at most. After **Try**, **Keep: the rule must find it** or **Keep: the rule must leave it** adds the event to the text. Each save plays every test case, whoever writes: an exception that leaves out a case the rule must find is refused, and so is a rule that no longer finds it. A rule with test cases never takes a new text from its source by itself: **To validate** asks, and the cases prove the new text.

**An exception from rejected findings.** When people reject the questions of a rule in **To validate** with a reason, an agent may propose an exception: `list_rejected_findings` gives them, `propose_detection_exception` files the proposal. It cites 3 rejected findings of the rule at least, with a reason, from 2 people, and the rule holds a test case it must find. Every test case must pass with the exception: a filter too wide is refused. A person accepts it in **To validate**, and the rule gets a new version with the exception.

**The document.** `apiVersion: pnex.io/v1`, `kind: DetectionRule`, `metadata.name` (the key, fixed after creation) and `spec`:
- `enabled`;
- `exceptions`: see above, 50 at most;
- `values`: what each `%name%` of a template stands for, `values: { admins: [svc-backup] }`. A rule with `|expand` cannot be turned on without its values;
- `rule`: the Sigma rule, with `title`, `author`, `logsource`, `detection`, `level` and `tags` (`attack.t1070.001` is an ATT&CK technique).

**Versions.** Every save makes a version. **History** opens an earlier one; saving it makes it the latest.

**By command line.** `pnex apply -f rule.yaml` saves the same document, and `pnex get DetectionRule <key>` reads it back.

The licence of the public Sigma rules asks to keep their author: PneX shows it beside the rule.

**Chains.** A chain is a detection rule that joins other rules in time, in the Sigma format: `correlation:` with `type` (`event_count`, `value_count`, `temporal`, `temporal_ordered` and the others of Sigma), `rules` (the `metadata.name` of the rules it reads), `group-by`, `timespan` and `condition`. Example: ten failed logins of one account in 10 minutes, then a success. A chain may read another chain. The time of the event counts, not the time it was read, and a stream that stops and starts again keeps its open chains. The rules a chain reads must be on. As in Sigma, a chain read by another one tells nothing by itself, unless the other says `generate: true`. **Try** does not take a chain: try the rules it reads.

**ATT&CK coverage.** **Detection rules › ATT&CK coverage** shows the techniques of MITRE ATT&CK by tactic. Each has a state: *Covered* (a rule is on and its source sent what it reads in the last 24 hours), *Blind* (a rule is on, but its source is silent or lacks a field), *Available* (its rules are all off) or *No rule*. Click a technique to see its rules. The techniques come from the import **ATT&CK techniques** of the pack Detection rules.

**Watch the AI agents.** A rule with `logsource: { product: pnex, service: agent }` reads the assistant and the internal agents of the organization: the task of an agent, each tool call (`tool_name`, `tool_args`) and each text a tool gives back (`tool_response`, `content`). No stream to set up: turned on, it watches. When it finds something, nothing is stopped, but each later write of that run waits for a person, whatever the agent may do alone, and the proposal names the rule and its author. The pack Detection rules brings the public rules of Agent Threat Rules with the import **AI agent rules (ATR)**, each off. PneX writes them in Sigma and plays the examples of their author first; the history of the pipeline names those it does not take. Turn on the stable ones first: filter with the tag `atr.stable`. These rules look for words, so a text that only speaks of an attack may match. An agent that runs in a sandbox (**Hosted**) and an MCP client are not watched.

## Troubleshooting
- **Every write of an agent waits for a person.** The proposal says which detection rule found something, or that some rules could not run: the rules for agents share 128 MB, and all the public ones do not fit together, so turn on fewer. If what a rule found is expected, add an exception or turn it off.
- **The coverage page is empty.** Install the pack Detection rules, then run its import ATT&CK techniques.
- **A technique stays blind.** Its rule is on, but no stream sent events in the last 24 hours, or the stream never sent a field the rule reads. Open the stream and read **Fields never seen in these events**.
- ***detection-rule-invalid*.** The message names the place and gives the words of the Sigma reader. "One rule" means that the text holds several rules or chains, or a filter.
- **Values are missing.** The rule is a template: add `values` under `spec`, or leave it off.
- **The rule never matches.** Try it on a real event and read the missing fields.
- ***outpost-detections-closed*.** The policy of the outpost does not let rules run on this subscription: add `detections: true` to it, then start the outpost again.
- ***hook-rules-slow*.** The rules take more than five seconds on one call of a webhook: send smaller calls, say the product and category of the events so that fewer rules run, or turn rules off. The sender keeps its events and sends them again.
- **A save is refused on `spec.tests[n]`.** The message says what the case shows: an exception leaves it out, or the rule no longer finds it, or finds a case it must leave. Narrow the exception, or change the case if the attack it shows is no longer one.
- ***detection-exception-unproven*.** The exception cites too few findings people rejected with a reason, or they come from one person, or the rule has no test case it must find. Reject more questions with a reason, or add a test case of the attack first.
- **A chain never finds anything.** Its rules must be on, and their names in `rules` must be their `metadata.name`. The editor names the rules that are off or absent. The fields of `group-by` must be in the events of the stream, under the names the rules read.
- ***detection-rules-busy*.** The rules of the organization are already at work, on its streams or on a try. Try again in a moment.
- **A rule that is on finds nothing live.** Check that its source fits the stream, then read **Fields never seen in these events** and give the other names.
- **The same question does not come back.** A rule already decided on stays quiet for a day on that entity; its findings are in the Table.
- **A rule no longer sees known events.** Read its exceptions: one of them may be too wide. Press **Try** with the event.
- ***detection-rule-key-taken*.** A rule has this key already: change `metadata.name`, or the title of a pasted rule.
- ***detection-rule-version-conflict*.** Someone saved the rule since it was opened: copy your text, reload the page, then put your changes back.
- ***detection-rules-changed*.** The list no longer has the number of rules you confirmed: look at it again, then press the button.
- **Files are left out of an import.** The steps of the run name each file: the same identifier twice, a file that is not one Sigma rule, or a value that looks like a secret. Such a value is hidden on reading, and the rule would then match everything: write that rule by hand.
- **A deleted rule came back.** Its source still has it: leave it off instead.
- ***detection-rule-not-found*.** The rule was deleted.
- ***detection-rule-limit*.** The organization holds 10,000 detection rules: delete some first.
