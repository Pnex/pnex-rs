---
id: admin-status
title: Platform status
kind: feature
pages: /admin/status
nodes: 
err_codes: platform-admin-required, retention-out-of-range, retention-locked-by-plan, tier-unknown, system-mail-unset, notify-test-failed
tools: 
tags: platform admin, system mail, e-mail système, SMTP, subscription, tier, quota, table quota, quota de tables, abonnement, health, status, infrastructure, monitoring, retention, master key, rekey, hosted agents, agent limits, build memory, dependency cache, SBOM, limites des agents, uptime, disk, database, administrateur plateforme
---
Platform status is the platform administrator's page: the health of every infrastructure component of the PNeX installation, the platform-wide telemetry retention settings per organization, and the secrets master-key rotation. It appears in the menu only for platform administrators; anyone else gets "Reserved to platform administrators".

## What you can do
- **Table quota per organization** (section Organizations, column **Tables (quota)**): the table storage used and its limit, in GB; a value set here overrides the default, **Reset** returns to it. The bulk loads of tables (vessel and aircraft positions, property sales) only run for an organization whose table quota is set here: anyone who signs up owns an organization, so these multi-GB daily loads are a platform administrator's decision.
- **Component cards** (auto-refreshed every 30 s, or with the refresh button): Database, Rauthy (identity), OpenObserve (telemetry), Valkey (cache), Iggy (messages between processes), Object storage, Host machine, Topology, AI service, Secrets vault. Each shows a status (Operational, Degraded, Down, Not configured), its latency and metrics such as database size, stored points, used memory, disk, CPU cores, load and uptime. The header shows the version and the mode (Self-hosted or SaaS).
- **Topology card**: where the platform runs (Kubernetes, a container or the host machine), single node or cluster, the elected placement controller and one block per server node with its role (API serves the UI and devices, Flows runs the deployed flows, or API + flows) and the background tasks it holds. Degraded when no node runs flows (deployed flows are stopped) or when no controller holds the placement. One **Host machine** card per machine of the cluster, with the nodes that run on it. AI service shows Not configured until an organization adds an LLM provider.
- **Organizations**:
  - **Platform default (days)**: retention applied to every organization without a specific value; **Save**, or **Reset** to inherit.
  - Per organization: **Subscription** (pick a subscription, or **No subscription**, in the list: saved at once), effective **Retention**, **Specific value (days)** (Save / Reset) and **Telemetry storage (on disk)**.
- **Master key rotation**: once the operator has installed a new master key on every server, **Re-encrypt the secrets** (then **Re-encrypt now**) rewrites the secrets still encrypted under an older key; the result tells how many were re-encrypted, unreadable, or left.

## Good to know
- **OpenObserve card, Lost points**: measurement points that never reached the history. During an OpenObserve outage the server keeps the points and sends them later; it loses points only when an organization's queue is full (100,000 points), when OpenObserve refuses a batch as invalid, or when a server stops during the outage. The card shows Degraded until 24 hours after the last loss. Check the disk and the health of OpenObserve; the server logs name the organization.
- The subscription sets device quotas, the build interval, the telemetry quota and the retention **in SaaS mode only**; a self-hosted installation keeps the choice but applies no quota. If the list shows a subscription that no longer exists, reload the page.
- Retention must be between 1 and 3650 days. In SaaS mode retention follows the subscription and cannot be changed here.
- Organization members see their effective retention, read-only, on the System page.
- This page is about the installation; the AI service card does not configure any LLM — each organization brings its own in its organization detail.
- Component details are runtime diagnostics shown as the server reports them.

## Assistant conversations

The **Assistant conversations** card sets the platform retention of inactive assistant conversations (1–3650 days, default 180); **Default value** restores it. Organizations can only shorten it.

## Hosted agent limits

The **Hosted agent limits** card sets, for every organization, the memory and disk of an environment build (a quantity such as `8Gi`), the largest input or output and all the outputs of a run (MiB), how long inputs and outputs, untouched dependency caches, SBOMs, scan results and logs are kept (1–3650 days), and the largest dependency cache (MiB). Each field shows its default, from the server configuration; **Fill in the defaults** puts them back in the form, **Save** applies the whole set. Changes apply to the next build, run or cleanup, without a restart. A value out of its bounds is shown under its field and nothing is saved.

## System mail

The **System mail** card sets the SMTP server PneX sends its own e-mails through: the notices of proposals, by default for every organization. **Configure** opens the SMTP form without a name nor recipients: each e-mail names its recipient. Its password is typed, then encrypted in the platform's vault; it never shows again, and an empty field keeps it. Untick **Enabled** to stop every e-mail of PneX. **Send a test to my address** sends one e-mail to your account address; it answers that the system mail is unset when it is not configured, turned off, or your account has no e-mail.
