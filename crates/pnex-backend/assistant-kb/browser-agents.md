---
id: browser-agents
title: Browser extensions
kind: feature
pages: /edges/browser-agents
nodes: 
err_codes: ext-permission-missing, ext-selector-not-found, ext-value-not-numeric, ext-login-required, ext-challenge, ext-rate-limited, ext-tab-hidden, ext-drm-protected, ext-registry-full, extension-install-paired-elsewhere, extension-pair-refused, extension-dist-not-found, extension-video-not-found, extension-limit-reached, media-transcripts-unavailable, crawl-unreachable, crawl-robots-disallowed, crawl-blocked, ext-no-agent, pipeline-ask-daily-cap, pipeline-ask-opposed, ext-not-connected, ext-person-without-profile, ext-connections-daily-cap, ext-connections-hidden
tools: 
tags: browser, extension, chrome, firefox, agent, mission, collect, web page, value, selector, follow, account, x, twitter, youtube, tiktok, shorts, live, video, captions, subtitles, history, registry, onglet, navigateur, agent navigateur, compte, sous-titres, registre, relations, connections, réseau, network
---
The Browser extensions page (Devices menu) lists the browser extensions paired with the organization, their missions and the video registry. A browser extension is a Chrome or Firefox extension shipped with PNeX: it runs missions in its own tabs, one tab per site or platform, at a human pace. Pair one browser extension per computer, ideally in a browser profile kept for it and signed in to the platforms it follows.

## What you can do

- **Extension for Chrome** / **Extension for Firefox** (header buttons): the zip already holds this server's address.
- Install it: Chrome, unzip, open chrome://extensions, turn on Developer mode, click **Load unpacked**; Firefox, open about:debugging, This Firefox, **Load Temporary Add-on**, pick manifest.json. In the extension options, sign in, pick the organization and pair the browser: it appears in the **Browser extensions** tab, Online while its browser runs.
- A browser extension is **personal**: it runs only the missions of the member who paired it, since it browses in that member's signed-in session. A mission waits for its creator's browser, even offline, and says so with *ext-no-agent* when none can run it.
- An admin can tick **Common extension** on their own browser, in a browser profile without any personal account: it then runs the missions of members without their own browser, and the proofs of the organization. Without a common agent, proofs are taken by the server.
- Members see their own browser extensions and the common ones. An admin sees all of them and can disconnect any, but never sends a mission to a colleague's personal browser.
- Changing what a colleague's mission does makes it yours: it moves to your browser. When a member leaves the organization, the browser extensions they paired are disconnected; edit their missions to take them over.
- **Rename** or **Delete** a browser extension. Deleting revokes its credentials.
- **Missions** tab, **New mission**, four kinds:
  - **Read a value**: a page, a CSS selector, a series name, an interval; the value is stored as a series on the browser extension, usable in dashboards.
  - **Keep the page**: the page's readable text becomes a document of the media library, a new version only when the text changes; it is searchable.
  - **Follow an account**: pick X, YouTube or TikTok and type the account. The agent collects the account's whole history (a little deeper at each visit, until the start of the account), then its new posts. By default it keeps posts, text and the platform's own captions (no file). Tick **Force the video collection** to download or record every video, then transcribed by PNeX.
  - **Record a live**: the page of a live; the agent records it in parts of 30 minutes while it is on air, each part a video of the media library.
- **Video registry** tab: every post the agents saw, once per organization (a post seen again is never downloaded or processed twice), with its state: text post, video not downloaded, transcript in the media library, video in the media library. **Open the review** opens the media with its transcript.

## Crawling a site and dated proofs
- Mission **Crawl a site**: the server (or a browser extension, for pages built by JavaScript) walks one declared site: robots.txt obeyed, sitemaps first, then the site's links, never off the site, one page every 2 seconds at most. Rules (words, phrases, `re:` expressions) mark the **relevant** pages; the others are only listed.
- **Pages** on the mission lists the registry: listed, relevant, proven, gone (missing from two crawls in a row, often the proof of a fix). The text of each relevant page is kept as a document whose versions can be compared.
- A relevant page new or changed gets a **proof** taken by a common browser extension of the organization: full-page screenshot, the page's HTML without its scripts (download only) and its text, sealed with the server's time and fingerprints, chained to the previous proof. *Check the proof chain* recomputes it: a proof changed afterwards breaks it. The agent needs the right to capture the site (*ext-permission-missing*); without a common agent online the proof waits (*ext-no-agent*), then the server takes it.
- *crawl-robots-disallowed*: the site forbids robots; *crawl-blocked*: it refused the crawler (the crawl stops and never insists); *crawl-unreachable*: the site cannot be reached.

## Capturing a person's profile

- On a **person** page, **Capture a profile**: paste one profile address (LinkedIn, X, Facebook, Instagram, TikTok, YouTube). Your own browser extension (or a common one if you have none) opens it once, in the session signed in within the agent, at a human pace. The person's page then lists each capture and where it stands (waiting, blocked, captured, stopped), and warns when your browser extension is offline. The page text becomes a document of that person (kept 30 days, then deleted) and the address an account identifier of the person. The capture is a default navigation rule of PNeX played in the browser extension: with no browser extension paired in the organization, it is refused ("This rule plays in a browser extension…") until one is paired; a capture waits at most 30 minutes for the agent.
- Only a profile page is accepted: searches, relation lists and "people also viewed" pages are refused (error "not one person's profile page"). At most 30 captures per network per day for the organization.
- The capture is always asked by a person in the app: the assistant cannot start one.
- **Record their objection to prospecting** (in the same window, confirmed twice): no capture of that person or of their profile addresses anymore, even if the person is deleted later.
- The platform's terms may forbid automated access; the suspension risk falls on the account signed in within the agent.

## Finding a person's profile

- On a **person** linked to their company (works for), the action **Find the LinkedIn profile** asks the flow **Prospecting · identify people** of the B2B account mapping pack: deploy that flow, **Prospecting · score profiles** and **Prospecting · follow decisions** first, from the account whose browser extension and LinkedIn session should search (the search plays in the browser extension of whoever deployed the flow). The flow types the person's name and company in LinkedIn's search bar, then the name with the company's other names, its group, a city of its sites, and the name alone, until a result fits. It opens the first profiles found, at a human pace; only those naming the person are kept, nobody else is stored.
- The flow scores each kept profile against the company (current position, past position, group, city). Above the score set by the prospecting pack (80 by default) the profile is captured onto the person (account identifier, document kept 30 days); between the two scores the profiles wait in **To validate**; a profile where the company is only a past position (a job change) is always proposed, never attached alone. Rejecting every proposed profile makes the flow try the next query. The person's **Profile search** field says where it stands (searching, to validate, found, not found, no company).
- The flow also searches by itself, every hour, the people of the accounts whose status is target or prospect: 20 searches a day by default (the **Search** node of the flow), never someone who objected, never a person already having a LinkedIn profile, a person not found searched again after 90 days (pack setting). A change of the person's company starts the search again.
- **Profile search** shows "No company": link the person to their company first. Without a browser extension for the account that deployed the flow, nothing is searched: the flow's Search node shows the refusal.

## Capturing a company's employees

- On an **organization** page, **Capture employees (LinkedIn)**: paste the company's People page (`linkedin.com/company/<name>/people/`). Your browser extension (or a common one) opens it once in its signed-in session, scrolls the first screens at a human pace and reads them; the text becomes a document of the company, kept 30 days. The organization's page lists each capture and where it stands. Like a profile capture, it is a default navigation rule played in the browser extension, refused when the organization has none.
- Any other page is refused (error "not a company's employee list on LinkedIn"). At most 10 captures per day for the organization.
- With the B2B account mapping pack, the flow **Prospecting · captured employee lists** (deploy it once, needs an AI provider) turns each person named into a list contact (name, position) and proposes them as a contact at that company on the **To validate** page. Someone who objected at that company is never created again.
- On a **person** page, **LinkedIn network** holds **your own** relationship with that person (each user has theirs): **Not connected**, **Invitation sent** or **Connected**. Once your invitation is accepted, set **Connected**: **Explore their connections** then asks your browser extension to open their profile in your signed-in session, follow their connections link and read the first result pages at a human pace. At most 10 explorations per day for the organization.
- Only the people whose card names an organization chosen in the B2B account mapping pack are kept: set the pack setting **Organizations whose people are kept from a contact's connections** to a label (`name` or `name:value`) and put that label on those organizations. Each person kept is linked to the explored contact by **knows** (source linkedin_connections, the date, who explored) and proposed as working at that organization on the **To validate** page. Everyone else is only counted, never stored, and the raw results are erased. With the setting empty, nobody is kept.
- On the **Profile** page, **Share my LinkedIn connections with** the current organization: your own connections stay in your personal organization by default; on, those your own flow reads also land in this organization, linked to your person by **knows**. Off, those links close (history kept) and each person nobody else knows becomes an erasure proposal on the **To validate** page. Leaving the organization, or being removed from it, does the same as turning it off. The switch does not show in your personal organization: nobody else receives your connections there.
- "This person does not show their connections" means their list is hidden, or you are not actually connected with them: nothing to do but check the relationship on LinkedIn. Someone who objected is never explored, nor kept from another contact's list.
- The capture is always asked by a person in the app: the assistant cannot start one. The platform's terms may forbid automated access; the risk falls on the account signed in within the agent.

## Good to know

- Sign in to X, YouTube or TikTok in the agent's browser before following an account there.
- LinkedIn, X, Facebook, Instagram, TikTok and YouTube are accepted once, when the extension is installed. State **Blocked — the site is not allowed yet** on another site: open the extension options and click **Allow** next to the site; the mission starts again within seconds (X needs x.com and video.twimg.com; TikTok needs tiktok.com and its subdomains).
- **The site asks to sign in** or **shows a verification**: sign in or solve it in the agent's browser, then resume the mission. The agent never bypasses a verification.
- TikTok pauses its videos in a hidden tab: keep the agent's window in front, screen unlocked, while it reads TikTok.
- YouTube on a shared agent reads the latest videos and shorts of the account only: a hidden tab loads no more of the list. For the older history, set the agent's mode to dedicated to YouTube: it then brings its tab to the front while it reads.
- Two dedicated platforms on one computer: use one browser profile per platform, each with its own paired agent, and keep both windows visible side by side.
- A video without a downloadable file (YouTube) is recorded in real time: it takes as long as the video. A long video is recorded in parts of 30 minutes (8 hours at most); the first part is the post's media, each next part a media of its own. A protected video (DRM) is never recorded.
- Platform captions are kept as a transcript of origin "platform"; **Retranscribe** on the review screen adds a PNeX transcript.
- One browser extension runs a target at a time; a site runs one mission at a time, at least 20 seconds apart.
- An organization pairs at most 20 browser extensions and holds at most 200 missions: past that, delete one first. The video registry keeps at most 500,000 posts per organization: when full, account missions are blocked with **The video registry is full**.
- Viewers see the page read-only.
