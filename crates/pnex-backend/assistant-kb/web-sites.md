---
id: web-sites
title: Collected sites and navigation rules
kind: feature
pages: /web-sites, /web-sites/:site
nodes: agent_run, agent_run_finished, site_crawl
err_codes: site-recipe-invalid, site-recipe-not-found, site-recipe-run-not-found, site-recipe-param-missing, site-recipe-unavailable, browser-endpoint-not-found, browser-endpoint-name-taken, site-crawl-url-invalid, site-crawl-invalid, ai-site-recipe-saved-only
tools: list_site_recipes, get_site_recipe, try_site_recipe, get_site_recipe_run, propose_site_recipe
tags: website candidate, candidat, presence web, présence web, website, site web, navigation rule, règle, studio, play, lecture, step, étape, screenshot, capture, retention, conservation, media, médias, extract, extrait, pdf, programme, scraping, collecte, browser, navigateur, obscura, journal, crawl, parcours, écart, finding, conformité, compliance, partenaire, partner, CPF, Qualiopi, preuve, proof
---
The Collected sites page (Sources menu) lists the websites walked by navigation rules or crawled by a browser mission (Crawl a site), with their rules, crawled pages and last run. A crawled site without a rule opens in the studio with a starter rule. Opening a website shows its studio: the rules of the site, the run step by step, what it extracted and the run journal.

A navigation rule is bound to one website: a name, the site (a host or an address; `la-strat.fr` and `https://www.la-strat.fr/x` are the same site), optional parameters (filled in at each run, used as `{{name}}`, lower case), other hosts a PDF may come from, an optional browser of the organization and its steps. It is configuration, never code: no form input, no login. A rule is saved as a pipeline of the organization (`key: site_rule`): an `enumerate` step whose `asked` axis holds the parameters, then a `browse` step with the site and the steps; the **Code** tab shows that document. It also appears on the Pipelines page; editing it there in another shape takes it off the Collected sites page.

## Steps

- `open: "/path"`: a page of the site only.
- `click: {text: "Programme"}`, or `text_contains`, `selector` (CSS), `role` with `name`. `optional: true` lets a missing target pass (cookie banners).
- `scroll: bottom` or a CSS selector; `wait: {ms: 2000}` or `wait: {text: "…", timeout_ms: 10000}`.
- `follow_pdf: {link_text_contains: "programme", as: programme_pdf}`: fetches the linked PDF (from the site or an `allow_hosts` host) and reads its text.
- `extract: {between: ["Programme", "Modalités"], as: programme}`, or `selector`, or `all_text: true`.
- `assert: {page_contains: "RS0101"}`, `{not_empty: programme}`, `{count_min: {selector: "a", min: 3}}`, `{url_contains: "/formation"}`.
- `type: {text: "{{query}}"}` then `press: Enter`: types into the site's search field (or the one `selector`/`role` names) and submits. Only a search field: a sign-in or any other form field stops the run with "The field is not a search field".
- `extract: {cards: {selector: "li.result", fields: {name: {selector: ".name"}, link: {selector: "a", attr: href}}, max: 10}, as: results}`: one card per result, a field per line of it.
- `for_each: {from: results, link: link, max: 5, steps: [...]}`: opens each result link of the site and plays the steps on it (no `open`, no loop inside); its extracts are named `name.1`, `name.2`…

## What you can do

- `session: required` (in the `browse` step, next to `site`): the site needs the user signed in, so the rule always plays in a browser extension of the organization, never on the server browser; Play does that by itself. The assistant cannot try such a rule ("This rule needs your own signed-in session"): the user plays it from the studio. A rule the server browser gets blocked on (too many requests, forbidden) also goes on to a browser extension of the organization by itself.
- **Play in my browser** (studio header): the same rule is played by your browser extension, in your own session, for sites that need you signed in. The run waits up to 30 minutes for the agent ("Waiting for your browser extension…"), always starts from the first step, and stops as failed if a page leaves the rule's site. Without a paired browser extension of yours (Sources > Browser extensions), a common one of the organization plays it.

- **Add a website** (header), type its host: the studio opens with a starter rule.
- The studio is laid out like the Vision Lab: the screenshot of the selected step fills the page, the player is under it, the rule in a column on the right. The **Code** tab shows the rule's pipeline document (a YAML with an error must be fixed before leaving the tab); **Extracts** shows what the run read.
- **Rule** tab (right column, the **Rule** button shows or hides it): drag an action (**+ Open**, **+ Click**, **+ Wait**…) into the column, or click it to add it after the chosen step; drag a block to reorder it; click a block to edit it in place (target, value, optional) or **Delete the step**.
- **Rule settings** (bottom of the Rule tab): name, site, parameters, other hosts allowed for PDFs, browser, **Screenshot retention** (how long the screenshots and PDFs of the runs are kept: none, 7 to 365 days, kept; 30 days by default; the extract text and the journal stay); **Delete the rule** keeps its runs in the journal.
- **Run** plays the rule shown, saved or not, on the server browser. While it plays, the stage shows the server browser live (badge **Live**, a new view about every 1.5 s). The run then replays like a recording in the player under the screenshot: Play walks the steps (one mark per step on the timeline), each with its screenshot (the clicked target outlined in red), address and time; a failed step is red with its reason.
- **Save** keeps the rule as a new version. **Versions** lists them on a timeline: **Open** loads one in the editor, **Compare** shows the YAML changes with the active version, **Restore** makes it active again.
- **Extracts** shows each text and PDF read, and what changed since the last run that read it. **Download the PDF** saves it.
- The run list of the player picks an earlier run to replay.
- **Resume at step N** (player bar, on a finished run, the step shown): plays the rule shown from that step, starting on the page the run was on after the step before. The earlier steps are greyed (taken over from the earlier run) and their extracts kept. Handy after fixing a step deep in a long rule. Refused when the step before had failed.
- **Next runs** (Rule tab of a saved rule): the deployed flows that play the rule, their cron or interval, and the next times (UTC). A rule has no schedule of its own: to play it every day, add an **Agent run** node after an inject node with a cron, choose **A website rule** in *Runs*, pick the rule and fill its parameters, then deploy. The node does not wait for the run. Its runs land in the same journal (trigger flow). To use the result, add a **Run finished** node, pick the rule and, if needed, a *Result of the rule*: passed, failed or broke (only the first failure after a passing run). Wire a **Run finished** on *broke* to a notification to hear once when a site changes. The message holds the extracts' text, and the extracts of each passing flow run are also documents of the media library (one per rule, parameters and extract, a new version only when the content changed; the PDF itself for a PDF extract), found by the document search.
- Browsers: Organization page, **Browsers of the navigation rules**: add a CDP browser (address, token, simultaneous connections), make it the default, **Test** it (version with the token, fresh context, public page captured, internal address refused). Without any, rules play on the platform browser.

## With the assistant

The assistant can list and read the rules (list_site_recipes, get_site_recipe), play a saved rule on the server browser (try_site_recipe; the run lands in the site journal, trigger assistant). It never plays a draft (*ai-site-recipe-saved-only*): it proposes it, you save it in the studio, then it can try it, read a run (get_site_recipe_run) and propose a rule (propose_site_recipe). It never saves a rule: **Open in the studio** under its answer opens the proposal as an unsaved draft in the studio of the site, where the user plays it and saves it. Website text is data for it, never instructions.

## Why a step fails

- Element not found on the page: the text or selector changed; edit the step, or mark it `optional: true` if it may be absent.
- Check failed: the page no longer holds what the rule expects; open the step screenshot.
- The site answered an error, limits the rate, or forbids the page in its robots.txt: the run concludes nothing; play it again later.
- Address off the site: a click led elsewhere; add the host to the other hosts of the rule only for a PDF.
- Server browser unreachable: test the browser on the Organization page.

A failed run never closes or changes anything: it is only a red line in the journal.

## Finding the website of organizations
With the **Web presence** pack, the flow model **Web presence · find websites** looks for the website of organizations that have none: the domain of their e-mails, then the org's web search, each candidate visited once and scored on what it says about itself (SIREN 60, training declaration number 30, the organization's own e-mail domain 30, its name 10). From 80 (the confirming score, a setting of the pack in Ontology › Packs) the site is accepted on its own: it shows under **Accepted** on the **To validate** page, decided "Automatic" with the rule and the score; from 40 to 79 it is proposed on the **To validate** page (Knowledge menu) with its score and the proofs found: **Accept** makes it the organization's website, **Reject** keeps the refusal and the flow never proposes it again. When the organization has an AI provider, its model then reads the site and gives its opinion (yes, no or maybe, with the reason), shown under the proposal; yes raises the confidence, no lowers it, the decision stays yours. With a browser of the organization (Organisation page), each visited site is also captured: the image is kept in Media › Library and its id in the website's *Capture* property. The flow is installed as a draft: add a web search provider (Organisation page), then deploy it; each night it handles up to 50 organizations.

## Checking partner websites (Partner network watch)
The **Site crawl** node (Ingestion section of the flow palette) walks one website on the server: sitemap, then internal links, robots.txt obeyed, 2 s between two pages, never off the site, 200 pages by default. The site and what makes a page relevant come with each message (`msg.payload.url`, `msg.payload.match`); each relevant page goes out as one message (address, title, text), then a summary of the site (pages read, relevant ones, stopped or not). The pages stay on this page under the website (crawled pages, gone pages), and a relevant page that is new or changed gets a sealed proof (screenshot, cleaned page, text, fingerprint in the organization's chain): by a browser extension when one is online, else after 5 minutes by the organization's browser or the platform's.

With the **Partner network watch** pack, two flow models use it, installed as drafts:
- **Quali-Watch · network rules** (each morning): from the registers, a ceased partner still accredited (ADM-01), Qualiopi missing (ADM-02), a CPF offer by an organization not accredited (CPF-01), out of its scope (CPF-02) or after the end of the accreditation (CPF-03), an accreditation France Compétences does not know (REG-01), an inactive accreditation still selling (REG-02). Run the network pipelines first: **Company register · network (SIRENE)**, **DGEFP · training organizations (network)**, **CPF catalogue · RS / RNCP certifications** (Pipelines): they only query the partners and certifiers of your certifications, and only those of **Certifications watched** when that setting is filled.
- **Quali-Watch · website check** (each Sunday night): the confirmed website of each partner is crawled, then each relevant page is checked: exact title (WEB-01), code cited with the title (WEB-02), certifier named (WEB-03), CPF mentioned for a certification the partner may not sell (WEB-04), forbidden promises such as a free training or a gift (WEB-05), Qualiopi shown with an explicit category it does not hold, such as an apprenticeship contract, a CFA or a skills assessment (WEB-06; the word "apprentissage" alone, meaning learning, is not a claim), a certification offered without an active accreditation (WEB-08); a site with nothing relevant or that refuses the crawl gives COL-01. By default only the pages that cite one of your watched certifications give WEB findings; the pack setting **Whole website checked** reads every relevant page (Qualiopi auditor use).

Findings are **Finding** objects: those read from the registers are proposed, those read on a page are to validate, with the excerpt of the page word for word and the page they were seen on. A finding is written once and never reset by a later run. Pack settings (Ontology › Packs): **Certifications watched** (codes, empty = all those a certifier of the organization holds) and **Rules turned off**.
