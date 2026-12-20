---
id: detection-rules
title: Detection rules
kind: feature
pages: /detection-rules
nodes:
err_codes: detection-rule-invalid, detection-rule-not-found, detection-rule-key-taken, detection-rule-version-conflict, detection-rule-limit
tools: list_detection_rules, get_detection_rule, test_detection_rule, create_detection_rule, update_detection_rule
tags: detection, règle de détection, sigma, siem, soc, security, sécurité, attack, mitre, log, journal, threat, menace, yaml
---
A detection rule describes a suspicious event, in the public Sigma format. Open **Automation › Detection rules**. Everyone reads them; a member creates, edits, turns on and deletes.

**Create.** **New detection rule** takes the text of a Sigma rule: paste one, or change the example. PneX keeps the text word for word, comments included, and the rule starts off.

**Try it.** In the editor, paste one event as JSON and press **Try**. The answer says whether the rule matches, which values made it match, and which fields the rule reads that the event does not carry. A field with another name never matches and gives no error: read that list first. Neither the event nor the try is kept.

**Turn it on.** **Turn on** saves a version with `enabled: true`. Only a person does it: the assistant and an MCP client write drafts, and do not change a rule that is on. In this version a rule that is on does not read the events of a source yet: it answers to **Try** only.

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
- ***detection-rule-key-taken*.** A rule has this key already: change `metadata.name`, or the title of a pasted rule.
- ***detection-rule-version-conflict*.** Someone saved the rule since it was opened: copy your text, reload the page, then put your changes back.
- ***detection-rule-not-found*.** The rule was deleted.
- ***detection-rule-limit*.** The organization holds 10,000 detection rules: delete some first.
