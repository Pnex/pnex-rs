---
id: detection-rules
title: Detection rules
kind: feature
pages: /detection-rules
nodes:
err_codes: outpost-detections-closed, hook-rules-slow, detection-rules-busy, detection-rule-invalid, detection-rule-not-found, detection-rule-key-taken, detection-rule-version-conflict, detection-rule-limit
tools: list_detection_rules, get_detection_rule, test_detection_rule, create_detection_rule, update_detection_rule
tags: detection, règle de détection, sigma, siem, soc, security, sécurité, attack, mitre, log, journal, threat, menace, yaml
---
A detection rule describes a suspicious event, in the public Sigma format. Open **Automation › Detection rules**. Everyone reads them; a member creates, edits, turns on and deletes.

**Create.** **New detection rule** takes the text of a Sigma rule: paste one, or change the example. PneX keeps the text word for word, comments included, and the rule starts off.

**Try it.** In the editor, paste one event as JSON and press **Try**. The answer says whether the rule matches, which values made it match, and which fields the rule reads that the event does not carry. A field with another name never matches and gives no error: read that list first. Neither the event nor the try is kept.

**Turn it on.** **Turn on** saves a version with `enabled: true`. Only a person does it: the assistant and an MCP client write drafts, and do not change a rule that is on.

**Read a live source.** The rules that are on run on each stream that someone opens to them:
- an outpost: its policy says `detections: true` under the subscription, then **Run the detection rules on these events** is ticked on the page of the outpost;
- a webhook that adds its events up: the same box, in the connector.

Then say what the events are, in the words of the rules (product, category, service), how their fields are named, and the **Table of the findings**. A rule made for another source does not run there. A rule that asks for something the stream does not say runs all the same. A change of a rule reaches an outpost within a minute.

A finding is one row per rule, entity and step: the title, level and author of the rule, the entity and a count. The event is never kept. **Fields never seen in these events** lists what the rules read and the stream never carried: those rules may never find anything.

**The document.** `apiVersion: pnex.io/v1`, `kind: DetectionRule`, `metadata.name` (the key, fixed after creation) and `spec`:
- `enabled`;
- `values`: what each `%name%` of a template stands for, `values: { admins: [svc-backup] }`. A rule with `|expand` cannot be turned on without its values;
- `rule`: the Sigma rule, with `title`, `author`, `logsource`, `detection`, `level` and `tags` (`attack.t1070.001` is an ATT&CK technique).

**Versions.** Every save makes a version. **History** opens an earlier one; saving it makes it the latest.

**By command line.** `pnex apply -f rule.yaml` saves the same document, and `pnex get DetectionRule <key>` reads it back.

The licence of the public Sigma rules asks to keep their author: PneX shows it beside the rule.

## Troubleshooting
- ***detection-rule-invalid*.** The message names the place and gives the words of the Sigma reader. "One rule" means that the text holds several rules, or a correlation.
- **Values are missing.** The rule is a template: add `values` under `spec`, or leave it off.
- **The rule never matches.** Try it on a real event and read the missing fields.
- ***outpost-detections-closed*.** The policy of the outpost does not let rules run on this subscription: add `detections: true` to it, then start the outpost again.
- ***hook-rules-slow*.** The rules take more than five seconds on one call of a webhook: send smaller calls, say the product and category of the events so that fewer rules run, or turn rules off. The sender keeps its events and sends them again.
- ***detection-rules-busy*.** The rules of the organization are already at work, on its streams or on a try. Try again in a moment.
- **A rule that is on finds nothing live.** Check that its source fits the stream, then read **Fields never seen in these events** and give the other names.
- ***detection-rule-key-taken*.** A rule has this key already: change `metadata.name`, or the title of a pasted rule.
- ***detection-rule-version-conflict*.** Someone saved the rule since it was opened: copy your text, reload the page, then put your changes back.
- ***detection-rule-not-found*.** The rule was deleted.
- ***detection-rule-limit*.** The organization holds 10,000 detection rules: delete some first.
