---
id: pages
title: Pages
kind: feature
pages: /pages
nodes: 
err_codes: access-denied, doc-comment-not-author, analysis-busy
tools: search_docs, read_note
tags: mention, backlink, rétrolien, link between pages, outline, plan, checkbox, case à cocher, table, tableau, callout, encadré, shortcut, raccourci, offline, hors ligne, page, pages, live block, bloc vivant, comment, comments, commentaire, document, notes, procedure, report, collaborative, rich text, markdown, version, note, compte rendu, procédure
---
Pages (Knowledge › Pages) are documents of the organization written together, live: procedures, incident reports, meeting notes, project logs. Every member of the organization sees every page.

## What you can do

- **New page**: give it a title; the editor opens at once. Rename it by editing the title at the top.
- Write rich text: headings, bulleted and numbered lists, quotes, code blocks, dividers, bold, italic, inline code and links. Use the toolbar, or type `/` in an empty line to open the block palette. Markdown shortcuts work too (`# `, `- `, `1. `, `> `, three backticks).
- **Checkboxes, tables, callouts**: `/` offers them. `[ ] ` or `[x] ` starts a checkbox (Ctrl+Enter ticks it); `> ` then `[!note] ` (or tip, important, warning, caution) starts a callout, and a click on its name changes its kind. In a table, Tab goes to the next cell and adds a row at the end; the bar under the table adds or deletes rows and columns. Such a table holds text only: for data, use a Table or a live block.
- **Mentions**: type `@` or `[[` and a few letters, then choose a page or an object (a device, a company, a work order…). The mention always shows the current title, and a click opens it. A mention or a link struck through with **not found** points to an object that was deleted or that you may not see. The overview of the object shows the latest pages that mention it, with the text around.
- A page whose object carries a marking is missing from the list for a member without the clearance, owner included: an admin grants it in the governance settings.
- **Links** (button at the top): what the page mentions, the pages that mention it with the text around, and the pages that name it without a link; **Create the link** turns the name into a link in that page. The lists follow an edit after a few seconds.
- **Outline** (button at the top): the headings of the page; a click goes to one.
- **Find a page**: the search box at the top of the sidebar finds a page by its title or by the words in its text. The assistant finds them too (`search_docs`) and reads one in full (`read_note`).
- **Shortcuts** (Cmd on a Mac): Ctrl+B bold, Ctrl+I italic, Ctrl+U underline, Ctrl+Shift+X strikethrough, Ctrl+Shift+H highlight, Ctrl+K link, Ctrl+Alt+1 to 3 headings, Ctrl+Alt+0 text, Ctrl+Shift+7 / 8 / 9 numbered list, bulleted list, checkboxes, Alt+Up / Alt+Down move the line. Ctrl+click follows a link.
- **Live collaboration**: several people edit the same page at once; their cursors appear with their names, and the header shows how many others are on the page. The status says **Saving…** until the server has confirmed the last change, then **Saved**. Offline edits are kept in this browser, even if the tab is closed, and are sent when the page is opened again with a connection; signing out erases them.
- **Versions**: name the current content to freeze it ("validated by X"), view an old version, compare a version with the previous one, or restore it. Restoring is a normal edit (it can be undone) and creates a new version that says where it came from; nothing is ever erased.
- **Pages written by flows**: a **Write a page** node creates pages (a report per run) or appends to one; its versions say "written by a flow". A version holding AI text shows "Holds AI text · review it before it is sent": read it, fix it if needed (then freeze a new version), and **Approve** it. Approval records who approved and when; viewers cannot approve.
- **PDF**: each version has a **PDF** button (A4, page numbers, the organization and version in the header; an AI version says whether it was reviewed).
- **Comments**: select some text, then **Comment**: the thread sticks to that text even when the page is edited, and the commented text is highlighted. Reply, **Resolve** or **Reopen** a thread; resolved threads are hidden until you show them. Click highlighted text to find its thread, or a quote in the panel to find the text.
- **Live blocks**: type `/` then **Live block** to insert a value computed when the page is read: a **calculation on objects** (count, sum, average, minimum or maximum over a type of objects, split by a property or not, or a **crosstab** with a second property in columns, with filters) or a read-only **SQL query** on your tables and objects (the same as the **SQL query** tab of Pipelines). Open its **Settings** to choose what it shows. Each reader sees the result computed with their own rights; someone without the right sees the reason instead of the value. A SQL result is kept five minutes per reader; **Refresh** computes it again now. The block shows "Value as of" the time it was computed. In a PDF, blocks are computed at the export, with the rights of the person exporting, and dated; a PDF made by a flow leaves them empty ("Not computed in an automatic export").
- **Markdown**: export a page as a `.md` file, or import a `.md` file, which is appended at the end of the page.

## Good to know

- Links may only point to http, https, mailto or to a page of the app (`/…`); other links are removed.
- Pasted web content is cleaned: only text, headings, lists, tables, quotes, code and links are kept.
- Images, maps and charts in pages come in later versions. A Markdown export keeps mentions, links, underline, highlight and live blocks (with their query), and an import reads them back; comments and versions stay in the app.
- Viewers read pages and comments live but cannot change or comment them.
- Only its author edits or deletes a comment (an org admin may delete it too).
- If the status says the change was refused, reload the page: the content you typed did not fit the page format.
