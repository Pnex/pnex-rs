---
id: llm-providers
title: LLM providers (assistant, flows, file analyses)
kind: feature
pages: /orgs/current
nodes: llm_text, media_fuse, vision_caption
err_codes: access-denied, llm-provider-not-found, llm-provider-name-taken, llm-provider-no-images, llm-usage-unavailable, ai-timeout
tools: 
tags: max tokens, reasoning, réflexion, effort, slow assistant, assistant lent, cut answer, réponse coupée, history, historique, llm, ai, consumption, consommation, tokens, jetons, usage cost, capabilities, capacités, price, prix, cost, coût, context window, vision model, assistant, model per node, modèle par nœud, choose model, choisir le modèle, used for, usage, flows llm, separate llm, anthropic, claude, openai, api key, model, provider, ia, configure assistant, bring your own llm, byo
---
The assistant runs on an LLM that your organization provides: PNeX itself supplies none. LLM providers are configured in the organization detail (Organizations → Manage, or the active organization's detail), with the API key stored in the secrets vault.

## What you can do
In the **LLM providers** section of the organization detail (Owner or Admin):
- **Add a provider**: fill **Name**, **Type** (Anthropic or OpenAI-compatible), **Base URL** for OpenAI-compatible (the version root, e.g. https://api.openai.com/v1, no trailing slash), **Model**, **Timeout per call (seconds)** and the **API key**, then **Save**.
  - The API key is a secret field: **Type a value** (stored encrypted as a dedicated secret) or **Pick an existing secret** from the Secrets page.
  - Tick **Default provider** for the one used by everything not routed elsewhere.
  - **Capabilities** (all optional, what you know about the model): **Reads images** (Yes, No or Not specified), **Context (tokens)**, **Price per million input tokens**, **Price per million output tokens** and **Currency** (ISO code such as EUR or USD, required with a price). PneX keeps no list of models: you copy these values from the vendor's price page.
  - **Call settings** (all optional, empty = default): **Tokens per answer (maximum)** (256 to 128000, reasoning included), **Reasoning** (Chosen by the model, None, Low, Medium, High; None is for OpenAI-compatible providers only), **Assistant: calls per message (maximum)** (2 to 20, 6 by default) and **Assistant: messages read again** (2 to 200, 24 by default). The first two apply to every call to this provider: assistant, flows, agents, file analyses.
  - **Used for**: tick **Assistant**, **Flows and file analyses (text)** or **Images (captions)** to give that usage to this provider instead of the default. This keeps, for example, a local model for flows and Claude for the assistant. Ticking a usage takes it away from the provider that had it.
- **Test**: sends a check to the provider; a toast shows "Provider working (N ms)" or "Test failed" with the reason (e.g. no API key set).
- **Edit** or **Delete** (**Confirm deletion**) a provider.

The table shows **Name**, **Type**, **Model**, **API key** (set, with the secret name, or missing), a **Default** badge and one badge per usage given to the provider.

## Good to know
- Each usage runs on the provider it is given to, else on the default provider: the assistant, the flow nodes `llm_text` and `media_fuse` and the summaries of files (text), `vision_caption` (images). Deleting a provider sends its usages back to the default.
- **One model per flow node**: the nodes **AI text**, **Image description** and **Media fusion** have an **LLM provider** field. **Organization default** follows the usages above. Picking a provider uses its model for that node only: a large model for a weekly report, a small fast one for sorting news. For two models of the same vendor, add two providers that pick the same existing secret as API key.
- The **LLM provider** field of a node shows each provider's model, context and prices. **Image description** hides the providers declared **Reads images: No**; a provider with **Not specified** stays listed with that mention. An image call on a provider declared without images fails with `llm-provider-no-images`, also when it comes from the **Images** usage or the default: declare the right value on the provider or pick another one in the node.
- **Consumption**: the provider table has a **Consumption (30 days)** column (calls, tokens, estimated cost of every LLM call of the organization: assistant, flows, agents, file analyses, pipelines). The inspector of an LLM node shows **LLM, 7 days** for that node, and the flow header shows an **LLM 7 d** chip once the flow made a call. The cost uses the prices declared on the provider at the time of each call: a provider without prices shows tokens only, and changing a price does not change past costs. Costs in two currencies are shown side by side, never converted. "unavailable" = the organization has no telemetry store (`llm-usage-unavailable`).
- **The assistant answers wrong, or changes only some of the objects asked**: the model matters more than every other setting. Choose a strong model that can call tools: **Edit** the provider and change **Model**. PneX imposes none.
- **The assistant is slow**: lower **Reasoning** on its provider. **An answer is empty or cut**: raise **Tokens per answer (maximum)**, a reasoning model spends part of it before it answers. **It forgets the start of a long conversation**: raise **Assistant: messages read again**. **It stops its research too early**: raise **Assistant: calls per message (maximum)**. Higher values cost more tokens and time; raise **Timeout per call** with them.
- Press **Test** after changing **Reasoning**: a model that refuses the level fails there. For two settings of the same model, add two providers with the same existing secret and pick one in each flow node or agent.
- A node whose provider was deleted shows **Deleted provider: pick another one** and its calls fail with `llm-provider-not-found`: they never fall back to another provider, so the data never reaches a model nobody chose.
- Without any provider the assistant shows "Assistant not configured for this organization: add an LLM provider in Organizations → org detail."
- There is no platform-wide fallback: every organization configures its own.
- Members and Viewers see the list but cannot change it.
- The server refuses provider addresses that point at itself or at its internal services (loopback, link-local, cloud metadata, single-word host names such as `ollama`): use the LAN address of the machine running the model (for example `http://192.168.1.20:11434`). The platform administrator can allow a specific host name.
- The key is never shown again; replace it from the provider form or from the Secrets page. Its usage appears in the Secrets page **Used by** column as "LLM provider".
- Provider names are unique within the organization.
- **Timeout per call** (10 to 900 s, default 90) bounds how long the server waits for one answer, for the assistant, flow nodes and file analyses alike. "The LLM provider did not answer in time" on long answers = raise it on that provider; a local model running on CPU often needs 300 or more.
