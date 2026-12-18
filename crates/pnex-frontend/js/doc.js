// Pages editor (pages.md #21, spike L0: yrs + Yjs) — esbuild IIFE bundle
// `assets/doc.js` → `window.pnexDoc`, driven by `src/doc_editor.rs`.
//
// ProseMirror holds the text and the selection; Yjs (y-prosemirror) holds
// the shared state, synced with the server over `/ws/doc/{id}` by the
// small provider below (y-protocols sync + awareness). The server is the
// authority: it re-checks every update against the same schema
// (`pnex_core::pages`), so this schema and its allowlists must stay in step
// with it (guarded by a Rust test reading this file).
//
// Events back to Rust by polling (tron.rs school, works in wasm and
// native): `window.__pnexDoc[hostId] = {status, closeCode, needTicket,
// peers, request, commentsSeq, activeComment, pending, headings, mentionQuery}`. The websocket ticket is single-use: on every
// disconnect `needTicket` is bumped and Rust answers with `reconnect()`.

import * as Y from 'yjs';
import { ySyncPlugin, ySyncPluginKey, yCursorPlugin, yUndoPlugin, undo, redo, yXmlFragmentToProseMirrorRootNode, absolutePositionToRelativePosition, relativePositionToAbsolutePosition } from 'y-prosemirror';
import * as syncProtocol from 'y-protocols/sync';
import * as awarenessProtocol from 'y-protocols/awareness';
import * as encoding from 'lib0/encoding';
import * as decoding from 'lib0/decoding';
import { EditorState, Plugin, PluginKey, TextSelection } from 'prosemirror-state';
import { EditorView, Decoration, DecorationSet } from 'prosemirror-view';
import { Schema } from 'prosemirror-model';
import { schema as basic } from 'prosemirror-schema-basic';
import { addListNodes, wrapInList, splitListItem, liftListItem, sinkListItem } from 'prosemirror-schema-list';
import { keymap } from 'prosemirror-keymap';
import { baseKeymap, chainCommands, toggleMark, setBlockType, wrapIn } from 'prosemirror-commands';
import { inputRules, InputRule, wrappingInputRule, textblockTypeInputRule } from 'prosemirror-inputrules';
import { tableEditing, goToNextCell, isInTable, addRowAfter, addColumnAfter, deleteRow, deleteColumn, deleteTable } from 'prosemirror-tables';
import { MarkdownParser, MarkdownSerializer, defaultMarkdownSerializer } from 'prosemirror-markdown';
import MarkdownIt from 'markdown-it';

// ── Schema (mirror of pnex_core::pages::NODES / MARKS) ──────────────────
// Nodes: paragraph heading blockquote horizontal_rule code_block hard_break
// bullet_list ordered_list list_item live_block table table_row table_header
// table_cell mention (image removed: media blocks come in L4).
const LINK_SCHEMES = ['http:', 'https:', 'mailto:'];
function linkAllowed(href) {
  const h = String(href || '').trim();
  if (h.startsWith('/') && !h.startsWith('//')) return true;
  return LINK_SCHEMES.some((s) => h.length > s.length && h.slice(0, s.length).toLowerCase() === s);
}

const wrapMark = (tag, parse) => ({ parseDOM: parse, toDOM: () => [tag, 0] });
const marks = basic.spec.marks
  .addToEnd('strike', wrapMark('s', [{ tag: 's' }, { tag: 'del' }, { tag: 'strike' }, { style: 'text-decoration=line-through' }]))
  .addToEnd('underline', wrapMark('u', [{ tag: 'u' }]))
  .addToEnd('highlight', wrapMark('mark', [{ tag: 'mark' }]))
  .update('link', {
  attrs: { href: {}, title: { default: null } },
  inclusive: false,
  parseDOM: [{ tag: 'a[href]', getAttrs: (dom) => ({ href: dom.getAttribute('href'), title: dom.getAttribute('title') }) }],
  toDOM: (node) => ['a', { href: node.attrs.href, title: node.attrs.title, rel: 'noopener noreferrer nofollow', target: '_blank' }, 0],
});
// Live block (analysis.md D831): a SQL query or a calculation on objects,
// computed by Rust under the reader's rights and drawn by LiveView. Never
// parsed from pasted HTML: only the "/" menu creates one.
const liveBlock = {
  group: 'block',
  atom: true,
  selectable: true,
  attrs: { bid: { default: '' }, source: { default: 'sql' }, sql: { default: '' }, query: { default: '' }, title: { default: '' } },
  toDOM: (n) => ['div', { 'data-live-block': n.attrs.bid }],
};
// Kinds of a framed quote (`pnex_core::pages::CALLOUTS`).
const CALLOUTS = ['note', 'tip', 'important', 'warning', 'caution'];
const CALLOUT_ICONS = { note: '\u2139', tip: '\u2713', important: '\u2605', warning: '!', caution: '\u2715' };
const callout = (v) => (CALLOUTS.includes(v) ? v : null);
// A mention of a page or of any object: `object` is its id, `label` the title
// when it was written; the current title is drawn by MentionView.
const mention = {
  group: 'inline',
  inline: true,
  atom: true,
  attrs: { object: {}, kind: {}, label: { default: '' } },
  leafText: (n) => n.attrs.label,
  toDOM: (n) => ['span', { class: 'pnex-mention', 'data-mention': n.attrs.object, 'data-kind': n.attrs.kind }, n.attrs.label],
  parseDOM: [
    {
      tag: 'span[data-mention]',
      getAttrs: (dom) => {
        const object = dom.getAttribute('data-mention');
        const kind = dom.getAttribute('data-kind');
        if (!/^[0-9a-f-]{36}$/i.test(object) || !/^[\w-]{1,64}$/.test(kind || '')) return false;
        return { object, kind, label: dom.textContent.slice(0, 200) };
      },
    },
  ],
};
// No column width: the server refuses any other cell attribute.
const span = (dom, name) => Math.min(50, Math.max(1, parseInt(dom.getAttribute(name), 10) || 1));
const cell = (tag, role) => ({
  content: 'paragraph+',
  attrs: { colspan: { default: 1 }, rowspan: { default: 1 } },
  tableRole: role,
  isolating: true,
  parseDOM: [{ tag, getAttrs: (dom) => ({ colspan: span(dom, 'colspan'), rowspan: span(dom, 'rowspan') }) }],
  toDOM: (n) => [tag, { ...(n.attrs.colspan > 1 && { colspan: n.attrs.colspan }), ...(n.attrs.rowspan > 1 && { rowspan: n.attrs.rowspan }) }, 0],
});
const baseNodes = addListNodes(basic.spec.nodes.remove('image'), 'paragraph block*', 'block');
const schema = new Schema({
  nodes: baseNodes
    .update('list_item', {
      ...baseNodes.get('list_item'),
      attrs: { checked: { default: null } },
      parseDOM: [
        {
          tag: 'li',
          getAttrs: (dom) => {
            const box = dom.querySelector(':scope > input[type=checkbox], :scope > label > input[type=checkbox], :scope > p > input[type=checkbox]');
            return { checked: box ? box.hasAttribute('checked') : null };
          },
        },
      ],
      toDOM: (n) =>
        n.attrs.checked === null
          ? ['li', 0]
          : ['li', { class: 'pnex-task' }, ['input', { type: 'checkbox', ...(n.attrs.checked && { checked: '' }) }], ['div', 0]],
    })
    .update('blockquote', {
      ...baseNodes.get('blockquote'),
      attrs: { callout: { default: null } },
      parseDOM: [{ tag: 'blockquote', getAttrs: (dom) => ({ callout: callout(dom.getAttribute('data-callout')) }) }],
      toDOM: (n) => ['blockquote', n.attrs.callout ? { 'data-callout': n.attrs.callout } : {}, 0],
    })
    .addToEnd('live_block', liveBlock)
    .addToEnd('table', { group: 'block', content: 'table_row+', tableRole: 'table', isolating: true, parseDOM: [{ tag: 'table' }], toDOM: () => ['table', ['tbody', 0]] })
    .addToEnd('table_row', { content: '(table_cell | table_header)*', tableRole: 'row', parseDOM: [{ tag: 'tr' }], toDOM: () => ['tr', 0] })
    .addToEnd('table_header', cell('th', 'header_cell'))
    .addToEnd('table_cell', cell('td', 'cell'))
    .addToEnd('mention', mention),
  marks,
});

// ── Markdown ─────────────────────────────────────────────────────────────
// Before the inline text is read: `[x]` becomes the state of its list item,
// `[!note]` the kind of its quote, and the text of a cell gets its paragraph.
// Not `crypto.randomUUID`: a browser hides it on a plain http server.
const newBid = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('');

// A live block is a fence: "```live-sql Title" and its query.
function liveOf(info, body) {
  const m = /^live-(sql|objects)(?:\s+(.*))?$/.exec(info);
  if (!m) return null;
  const block = { bid: newBid(), source: m[1], sql: '', query: '', title: (m[2] || '').slice(0, 200) };
  if (m[1] === 'sql') return { ...block, sql: body };
  try {
    if (body) JSON.parse(body);
  } catch (e) {
    return null;
  }
  return { ...block, query: body };
}
function mdBlocks(md) {
  md.core.ruler.before('inline', 'pnex_blocks', (state) => {
    const out = [];
    state.tokens.forEach((tok, i, all) => {
      const live = tok.type === 'fence' && liveOf(tok.info.trim(), tok.content.replace(/\n$/, ''));
      if (live) {
        tok.type = 'live_block';
        tok.meta = live;
      }
      const line = all[i + 2];
      if (all[i + 1] && all[i + 1].type === 'paragraph_open' && line && line.type === 'inline') {
        const take = (re) => {
          const m = re.exec(line.content);
          if (m) line.content = line.content.slice(m[0].length);
          return m && m[1].toLowerCase();
        };
        if (tok.type === 'list_item_open') {
          const box = take(/^\[([ xX])\](?:\s+|$)/);
          if (box) tok.attrSet('checked', box);
        } else if (tok.type === 'blockquote_open') {
          const kind = take(/^\[!(note|tip|important|warning|caution)\][ \t]*(?:\n|$)/i);
          if (kind) tok.attrSet('callout', kind);
        }
      }
      if (tok.type === 'th_close' || tok.type === 'td_close') out.push(new state.Token('paragraph_close', 'p', -1));
      out.push(tok);
      if (tok.type === 'th_open' || tok.type === 'td_open') out.push(new state.Token('paragraph_open', 'p', 1));
    });
    state.tokens = out;
  });
  // `<u>` and `<mark>`: two marks that have no Markdown.
  md.inline.ruler.push('pnex_tags', (state, silent) => {
    const m = /^<(\/?)(u|mark)>/.exec(state.src.slice(state.pos, state.pos + 7));
    if (!m) return false;
    if (!silent) {
      const name = m[2] === 'u' ? 'underline' : 'highlight';
      state.push(name + (m[1] ? '_close' : '_open'), m[2], m[1] ? -1 : 1).content = m[0];
    }
    state.pos += m[0].length;
    return true;
  });
  // A link to an object that names its type is a mention; a tag without its
  // pair ends with its line.
  md.core.ruler.after('inline', 'pnex_inline', (state) => {
    for (const line of state.tokens) {
      if (line.type !== 'inline') continue;
      const open = [];
      const out = [];
      let cited = null;
      for (let tok of line.children) {
        const object = tok.type === 'link_open' && /^\/ontology\/object\/([0-9a-f-]{36})$/i.exec(tok.attrGet('href'));
        const tag = /^(underline|highlight)_(open|close)$/.exec(tok.type);
        if (object && /^[\w-]{1,64}$/.test(tok.attrGet('title') || '')) {
          cited = new state.Token('mention', '', 0);
          cited.meta = { object: object[1], kind: tok.attrGet('title'), label: '' };
          continue;
        }
        if (cited) {
          if (tok.type === 'link_close') {
            cited.meta.label = cited.meta.label.slice(0, 200);
            out.push(cited);
            cited = null;
          } else cited.meta.label += tok.content;
          continue;
        }
        if (tag) {
          const at = open.indexOf(tag[1]);
          if ((tag[2] === 'open') === at < 0) {
            if (at < 0) open.push(tag[1]);
            else open.splice(at, 1);
          } else {
            const text = new state.Token('text', '', 0);
            text.content = tok.content;
            tok = text;
          }
        }
        out.push(tok);
      }
      for (const name of open) out.push(new state.Token(name + '_close', '', -1));
      line.children = out;
    }
  });
}
const mdParser = new MarkdownParser(schema, MarkdownIt('commonmark', { html: false }).enable(['table', 'strikethrough']).use(mdBlocks), {
  blockquote: { block: 'blockquote', getAttrs: (tok) => ({ callout: tok.attrGet('callout') }) },
  paragraph: { block: 'paragraph' },
  list_item: { block: 'list_item', getAttrs: (tok) => ({ checked: tok.attrGet('checked') && tok.attrGet('checked') === 'x' }) },
  table: { block: 'table' },
  thead: { ignore: true },
  tbody: { ignore: true },
  tr: { block: 'table_row' },
  th: { block: 'table_header' },
  td: { block: 'table_cell' },
  s: { mark: 'strike' },
  underline: { mark: 'underline' },
  highlight: { mark: 'highlight' },
  mention: { node: 'mention', getAttrs: (tok) => tok.meta },
  bullet_list: { block: 'bullet_list' },
  ordered_list: { block: 'ordered_list', getAttrs: (tok) => ({ order: +tok.attrGet('start') || 1 }) },
  heading: { block: 'heading', getAttrs: (tok) => ({ level: +tok.tag.slice(1) }) },
  code_block: { block: 'code_block', noCloseToken: true },
  fence: { block: 'code_block', noCloseToken: true },
  hr: { node: 'horizontal_rule' },
  live_block: { node: 'live_block', getAttrs: (tok) => tok.meta },
  image: { ignore: true, noCloseToken: true },
  hardbreak: { node: 'hard_break' },
  em: { mark: 'em' },
  strong: { mark: 'strong' },
  link: { mark: 'link', getAttrs: (tok) => ({ href: tok.attrGet('href'), title: tok.attrGet('title') || null }) },
  code_inline: { mark: 'code', noCloseToken: true },
});

// Drops links outside the allowlist, whatever brought them (paste, import,
// typing): the server would refuse the whole update otherwise.
const linkGuard = new Plugin({
  appendTransaction(trs, _old, state) {
    if (!trs.some((tr) => tr.docChanged)) return null;
    let tr = null;
    state.doc.descendants((node, pos) => {
      for (const m of node.marks) {
        if (m.type === schema.marks.link && !linkAllowed(m.attrs.href)) {
          tr = (tr || state.tr).removeMark(pos, pos + node.nodeSize, m);
        }
      }
    });
    return tr;
  },
});

// ── Commands ("/" menu, bubble, header)  ─────────────────────────────────
const S = schema.nodes;
// Label name → mark, in the order of the selection bar.
const MARKS = {
  bold: schema.marks.strong,
  italic: schema.marks.em,
  underline: schema.marks.underline,
  strike: schema.marks.strike,
  highlight: schema.marks.highlight,
  code: schema.marks.code,
};

// Innermost list item holding the cursor: {node, pos}, or null.
function itemAt(state) {
  const { $from } = state.selection;
  for (let d = $from.depth; d > 0; d--) if ($from.node(d).type === S.list_item) return { node: $from.node(d), pos: $from.before(d) };
  return null;
}

const setAttrs = (state, dispatch, at, attrs) => {
  if (dispatch) dispatch(state.tr.setNodeMarkup(at.pos, null, { ...at.node.attrs, ...attrs }));
  return true;
};

// Checks or unchecks the task under the cursor.
function toggleTask(state, dispatch) {
  const at = itemAt(state);
  return !!at && at.node.attrs.checked !== null && setAttrs(state, dispatch, at, { checked: !at.node.attrs.checked });
}

// The list item under the cursor becomes a task (or a plain item again); elsewhere, a new list.
function taskList(state, dispatch) {
  const at = itemAt(state);
  if (at) return setAttrs(state, dispatch, at, { checked: at.node.attrs.checked === null ? false : null });
  return wrapInList(S.bullet_list)(
    state,
    dispatch &&
      ((tr) => {
        const { from, to } = tr.selection;
        tr.doc.nodesBetween(from, to, (n, pos) => {
          if (n.type === S.list_item) tr.setNodeMarkup(pos, null, { checked: false });
        });
        dispatch(tr);
      }),
  );
}

function splitItem(state, dispatch) {
  const at = itemAt(state);
  return splitListItem(S.list_item, at && at.node.attrs.checked !== null ? { checked: false } : undefined)(state, dispatch);
}

// A block at the very end leaves a line to keep writing on.
function keepLine(tr) {
  const last = tr.doc.lastChild;
  return last && last.type === S.paragraph ? tr : tr.insert(tr.doc.content.size, S.paragraph.create());
}

function insertTable(state, dispatch) {
  if (isInTable(state)) return false;
  if (!dispatch) return true;
  const row = (type) => S.table_row.create(null, [0, 1, 2].map(() => type.createAndFill()));
  const table = S.table.create(null, [row(S.table_header), row(S.table_cell), row(S.table_cell)]);
  let tr = state.tr.replaceSelectionWith(table);
  let at = -1;
  tr.doc.descendants((n, pos) => {
    if (n === table) at = pos;
    return at < 0;
  });
  if (at < 0) return false;
  tr = keepLine(tr);
  dispatch(tr.setSelection(TextSelection.near(tr.doc.resolve(at + 3))).scrollIntoView());
  return true;
}

// Tab in the last cell adds a row.
function nextCell(state, dispatch, view) {
  if (!isInTable(state)) return false;
  if (goToNextCell(1)(state, dispatch)) return true;
  if (!view) return true;
  addRowAfter(state, view.dispatch);
  return goToNextCell(1)(view.state, view.dispatch);
}

// Moves the selected lines one step: the neighbour goes to the other side, so
// the selection stays where it is in the text.
function moveBlock(dir) {
  return (state, dispatch) => {
    const { $from, $to } = state.selection;
    let depth = 1;
    if (!isInTable(state)) for (let d = $from.depth; d > 0; d--) if ($from.node(d).type === S.list_item) { depth = d; break; }
    if ($from.depth < depth) return false;
    const parent = $from.node(depth - 1);
    const first = $from.index(depth - 1);
    const last = $to.depth >= depth && $to.start(depth - 1) === $from.start(depth - 1) ? $to.index(depth - 1) : first;
    const other = dir < 0 ? first - 1 : last + 1;
    if (other < 0 || other >= parent.childCount) return true;
    if (!dispatch) return true;
    let start = $from.start(depth - 1);
    for (let i = 0; i < first; i++) start += parent.child(i).nodeSize;
    let end = start;
    for (let i = first; i <= last; i++) end += parent.child(i).nodeSize;
    const node = parent.child(other);
    const tr = state.tr;
    if (dir < 0) tr.insert(end, node).delete(start - node.nodeSize, start);
    else tr.delete(end, end + node.nodeSize).insert(start, node);
    dispatch(tr.scrollIntoView());
    return true;
  };
}

const COMMANDS = {
  paragraph: () => setBlockType(S.paragraph),
  h1: () => setBlockType(S.heading, { level: 1 }),
  h2: () => setBlockType(S.heading, { level: 2 }),
  h3: () => setBlockType(S.heading, { level: 3 }),
  bullet: () => wrapInList(S.bullet_list),
  ordered: () => wrapInList(S.ordered_list),
  task: () => taskList,
  quote: () => wrapIn(S.blockquote),
  callout: () => wrapIn(S.blockquote, { callout: 'note' }),
  table: () => insertTable,
  codeblock: () => setBlockType(S.code_block),
  rule: () => (state, dispatch) => {
    if (dispatch) dispatch(state.tr.replaceSelectionWith(S.horizontal_rule.create()).scrollIntoView());
    return true;
  },
  // An empty live block, whose settings Rust opens at once.
  live: () => (state, dispatch, view) => {
    if (!dispatch) return true;
    const bid = newBid();
    dispatch(keepLine(state.tr.replaceSelectionWith(S.live_block.create({ bid }))).scrollIntoView());
    const host = view && view.dom.parentNode && view.dom.parentNode.id;
    if (host) report(host, { request: { seq: ++seq, kind: 'live-edit', bid } });
    return true;
  },
  undo: () => undo,
  redo: () => redo,
};

// `[ ] ` or `[x] ` at the start of a line: a task.
const taskRule = new InputRule(/^\[([ xX]?)\]\s$/, (state, m, start, end) => {
  const $s = state.doc.resolve(start);
  if ($s.parent.type !== S.paragraph) return null;
  const checked = m[1].toLowerCase() === 'x';
  if ($s.depth > 1 && $s.node(-1).type === S.list_item) {
    if ($s.index(-1) !== 0) return null;
    return state.tr.delete(start, end).setNodeMarkup($s.before(-1), null, { checked });
  }
  const at = $s.before();
  if (!$s.node(-1).canReplaceWith($s.index(-1), $s.index(-1) + 1, S.bullet_list)) return null;
  const line = S.paragraph.create(null, $s.parent.content.cut(end - $s.start()));
  const tr = state.tr.replaceWith(at, $s.after(), S.bullet_list.create(null, S.list_item.create({ checked }, line)));
  return tr.setSelection(TextSelection.create(tr.doc, at + 3));
});
// `[!note] ` at the start of a quote: a framed one.
const calloutRule = new InputRule(/^\[!(note|tip|important|warning|caution)\]\s$/i, (state, m, start, end) => {
  const $s = state.doc.resolve(start);
  if ($s.depth < 2 || $s.node(-1).type !== S.blockquote || $s.index(-1) !== 0) return null;
  return state.tr.delete(start, end).setNodeMarkup($s.before(-1), null, { callout: m[1].toLowerCase() });
});
// `~~text~~` and `==text==`.
const markRule = (re, mark) =>
  new InputRule(re, (state, m, start, end) => {
    const open = start + m[0].indexOf(m[1]);
    const tr = state.tr.delete(open + 2 + m[2].length, end).delete(open, open + 2);
    return tr.addMark(open, open + m[2].length, mark.create()).removeStoredMark(mark);
  });

function rules() {
  return inputRules({
    rules: [
      taskRule,
      calloutRule,
      markRule(/(?:^|\s)(~~([^~\s](?:[^~]*[^~\s])?)~~)$/, schema.marks.strike),
      markRule(/(?:^|\s)(==([^=\s](?:[^=]*[^=\s])?)==)$/, schema.marks.highlight),
      textblockTypeInputRule(/^(#{1,3})\s$/, S.heading, (m) => ({ level: m[1].length })),
      wrappingInputRule(/^\s*>\s$/, S.blockquote),
      wrappingInputRule(/^\s*([-+*])\s$/, S.bullet_list),
      wrappingInputRule(/^(\d+)\.\s$/, S.ordered_list, (m) => ({ order: +m[1] }), (m, n) => n.childCount + n.attrs.order === +m[1]),
      textblockTypeInputRule(/^```$/, S.code_block),
    ],
  });
}

// ── State shared with Rust ───────────────────────────────────────────────
const editors = {};
window.__pnexDoc = window.__pnexDoc || {};
let seq = 0;
function report(host, patch) {
  window.__pnexDoc[host] = Object.assign(window.__pnexDoc[host] || {}, patch);
}

// ── Notion-like chrome: "/" menu, selection bubble, "+" handle, hint ─────
// Drawn here, not in Rust, so arrow keys answer without the polling delay;
// every label comes from Rust at mount (`opts.labels`, fluent).
// [command, icon, Markdown shortcut]
const BLOCK_ITEMS = [
  ['paragraph', 'T', ''],
  ['h1', 'H1', '#'],
  ['h2', 'H2', '##'],
  ['h3', 'H3', '###'],
  ['bullet', '\u2022', '-'],
  ['ordered', '1.', '1.'],
  ['task', '\u2611', '[ ]'],
  ['table', '\u229E', ''],
  ['quote', '\u275D', '>'],
  ['callout', '\u2139', '> [!note]'],
  ['codeblock', '</>', '```'],
  ['rule', '\u2014', '---'],
  ['live', '\u03A3', ''],
];

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

// "/query" right before the cursor, the "/" at the start of a block or after a space.
function slashMatch(state) {
  const { $from, empty } = state.selection;
  if (!empty || !$from.parent.isTextblock || $from.parent.type === S.code_block) return null;
  const before = $from.parent.textBetween(0, $from.parentOffset, null, '\ufffc');
  const m = /(?:^|\s)\/([^\s/]{0,24})$/.exec(before);
  if (!m) return null;
  return { from: $from.pos - m[1].length - 1, to: $from.pos, query: m[1].toLowerCase() };
}

function slashPlugin(labels) {
  let menu = null;
  let items = [];
  let index = 0;
  let match = null;
  let dismissed = null;
  const close = () => {
    if (menu) menu.remove();
    menu = null;
    match = null;
  };
  const pick = (view, cmd) => {
    const m = match;
    close();
    if (!m) return;
    view.dispatch(view.state.tr.delete(m.from, m.to));
    COMMANDS[cmd]()(view.state, view.dispatch, view);
    view.focus();
  };
  const highlight = () => {
    menu.querySelectorAll('.pnex-doc-menu-item').forEach((b, i) => {
      b.classList.toggle('is-active', i === index);
      b.setAttribute('aria-selected', String(i === index));
      if (i === index) b.scrollIntoView({ block: 'nearest' });
    });
  };
  const render = (view) => {
    if (!menu) {
      menu = el('div', 'pnex-doc-menu');
      menu.setAttribute('role', 'listbox');
      document.body.appendChild(menu);
    }
    menu.replaceChildren(el('div', 'pnex-doc-menu-section', labels.basicBlocks || ''));
    if (!items.length) menu.append(el('div', 'pnex-doc-menu-empty', labels.noResults || ''));
    items.forEach(([cmd, icon, hint], i) => {
      const b = el('button', 'pnex-doc-menu-item');
      b.type = 'button';
      b.setAttribute('role', 'option');
      b.append(el('span', 'pnex-doc-menu-icon', icon), el('span', 'pnex-doc-menu-label', labels[cmd] || cmd), el('span', 'pnex-doc-menu-hint', hint));
      b.onmousedown = (e) => e.preventDefault();
      b.onclick = () => pick(view, cmd);
      b.onmouseenter = () => {
        index = i;
        highlight();
      };
      menu.append(b);
    });
    highlight();
    // Below the "/", or above it when the viewport is too short.
    const c = view.coordsAtPos(match.from);
    const h = menu.offsetHeight;
    menu.style.left = Math.max(8, Math.min(c.left, window.innerWidth - menu.offsetWidth - 8)) + 'px';
    menu.style.top = (window.innerHeight - c.bottom > h + 8 ? c.bottom + 4 : Math.max(8, c.top - h - 4)) + 'px';
  };
  return new Plugin({
    view: () => ({
      update(view) {
        const m = slashMatch(view.state);
        if (!m) dismissed = null;
        if (!m || dismissed === m.from) return close();
        const changed = !match || match.query !== m.query;
        match = m;
        items = BLOCK_ITEMS.filter(([cmd, , hint]) => {
          const q = m.query;
          return !q || (labels[cmd] || '').toLowerCase().includes(q) || cmd.includes(q) || hint === q;
        });
        if (changed) index = 0;
        render(view);
      },
      destroy: close,
    }),
    props: {
      handleKeyDown(view, ev) {
        if (!menu) return false;
        if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
          if (items.length) {
            index = (index + (ev.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
            highlight();
          }
          return true;
        }
        if (ev.key === 'Enter' || ev.key === 'Tab') {
          if (!items.length) {
            close();
            return false;
          }
          pick(view, items[index][0]);
          return true;
        }
        if (ev.key === 'Escape') {
          dismissed = match.from;
          close();
          return true;
        }
        return false;
      },
      handleDOMEvents: {
        blur: () => {
          close();
          return false;
        },
      },
    },
  });
}

// Floating bar over a text selection: marks here, link and comment asked
// to Rust (`request`), which owns the link bar and the comments panel.
function bubblePlugin(host, labels) {
  let bar = null;
  const hide = () => {
    if (bar) bar.remove();
    bar = null;
  };
  const button = (label, text, cls, active, onclick) => {
    const b = el('button', 'pnex-doc-bubble-btn ' + cls + (active ? ' is-active' : ''), text);
    b.type = 'button';
    b.title = label || '';
    if (text !== label) b.setAttribute('aria-label', label || '');
    b.onmousedown = (e) => e.preventDefault();
    b.onclick = onclick;
    return b;
  };
  return new Plugin({
    view: () => ({
      update(view) {
        const { state } = view;
        const { from, to, empty } = state.selection;
        if (empty || !(state.selection instanceof TextSelection) || !view.hasFocus()) return hide();
        if (!bar) {
          bar = el('div', 'pnex-doc-bubble');
          bar.setAttribute('role', 'toolbar');
          document.body.appendChild(bar);
        }
        const mark = (name, text) =>
          button(labels[name], text, 'is-' + name, state.doc.rangeHasMark(from, to, MARKS[name]), () => {
            toggleMark(MARKS[name])(view.state, view.dispatch);
            view.focus();
          });
        const ask = (kind) => button(labels[kind], labels[kind], '', false, () => report(host, { request: { seq: ++seq, kind } }));
        bar.replaceChildren(mark('bold', 'B'), mark('italic', 'i'), mark('underline', 'U'), mark('strike', 'S'), mark('highlight', 'H'), mark('code', '</>'), el('span', 'pnex-doc-bubble-sep'), ask('link'), ask('comment'));
        const a = view.coordsAtPos(from);
        const z = view.coordsAtPos(to);
        const left = Math.max(8, Math.min((a.left + z.right) / 2 - bar.offsetWidth / 2, window.innerWidth - bar.offsetWidth - 8));
        bar.style.left = left + 'px';
        bar.style.top = (a.top > bar.offsetHeight + 12 ? a.top - bar.offsetHeight - 8 : z.bottom + 8) + 'px';
      },
      destroy: hide,
    }),
    props: {
      handleDOMEvents: {
        blur: () => {
          hide();
          return false;
        },
      },
    },
  });
}

// Rows and columns of the table holding the cursor.
function tablePlugin(labels) {
  let bar = null;
  const hide = () => {
    if (bar) bar.remove();
    bar = null;
  };
  const ACTIONS = [
    ['rowAdd', addRowAfter],
    ['colAdd', addColumnAfter],
    ['rowDelete', deleteRow],
    ['colDelete', deleteColumn],
    ['tableDelete', deleteTable],
  ];
  return new Plugin({
    view: (view) => ({
      update() {
        if (!isInTable(view.state) || !view.hasFocus() || !view.editable) return hide();
        if (!bar) {
          bar = el('div', 'pnex-doc-bubble is-table');
          bar.setAttribute('role', 'toolbar');
          for (const [name, run] of ACTIONS) {
            const b = el('button', 'pnex-doc-bubble-btn', labels[name] || name);
            b.type = 'button';
            b.onmousedown = (e) => e.preventDefault();
            b.onclick = () => {
              run(view.state, view.dispatch);
              view.focus();
            };
            bar.append(b);
          }
          document.body.appendChild(bar);
        }
        let dom = view.domAtPos(view.state.selection.from).node;
        dom = (dom.nodeType === 1 ? dom : dom.parentElement).closest('table');
        if (!dom) return hide();
        const r = dom.getBoundingClientRect();
        bar.style.left = Math.max(8, Math.min(r.left, window.innerWidth - bar.offsetWidth - 8)) + 'px';
        bar.style.top = (r.bottom + 6 + bar.offsetHeight < window.innerHeight ? r.bottom + 6 : Math.max(8, r.top - bar.offsetHeight - 6)) + 'px';
      },
      destroy: hide,
    }),
    props: {
      handleDOMEvents: {
        blur: () => {
          hide();
          return false;
        },
      },
    },
  });
}

// ── Mentions ─────────────────────────────────────────────────────────────
// `[[` or `@` right before the cursor opens a search of pages and objects:
// Rust reads `mentionQuery`, asks the server with the person's rights and
// answers with setMentionResults.
const mentionMenus = {};

function mentionMatch(state) {
  const { $from, empty } = state.selection;
  if (!empty || !$from.parent.isTextblock || $from.parent.type === S.code_block || schema.marks.code.isInSet($from.marks())) return null;
  const before = $from.parent.textBetween(0, $from.parentOffset, null, '\ufffc');
  const m = /(\[\[)([^[\]\ufffc]{0,60})$/.exec(before) || /(?:^|[\s(])(@)([^\s@\ufffc]+(?: [^\s@\ufffc]*){0,3}|)$/.exec(before);
  if (!m) return null;
  return { from: $from.pos - m[2].length - m[1].length, to: $from.pos, query: m[2] };
}

function mentionPlugin(host, labels) {
  let menu = null;
  let match = null;
  let dismissed = null;
  let asked = 0;
  // Results of the query now typed; null while they are on their way.
  let items = null;
  let index = 0;
  let timer = null;
  let view = null;
  const close = () => {
    clearTimeout(timer);
    if (menu) menu.remove();
    menu = null;
    match = null;
    items = null;
  };
  const pick = (item) => {
    const m = match;
    close();
    if (!m || !item) return;
    const node = S.mention.create({ object: item.object, kind: item.kind, label: item.label });
    (mentionTitles[host] = mentionTitles[host] || {})[item.object] = item.label;
    const tr = view.state.tr.replaceWith(m.from, m.to, [node, schema.text(' ')]);
    view.dispatch(tr.scrollIntoView());
    view.focus();
  };
  const render = () => {
    if (!menu) {
      menu = el('div', 'pnex-doc-menu');
      menu.setAttribute('role', 'listbox');
      document.body.appendChild(menu);
    }
    menu.replaceChildren(el('div', 'pnex-doc-menu-section', labels.mentionTitle || ''));
    if (items && !items.length) menu.append(el('div', 'pnex-doc-menu-empty', labels.noResults || ''));
    (items || []).forEach((item, i) => {
      const b = el('button', 'pnex-doc-menu-item' + (i === index ? ' is-active' : ''));
      b.type = 'button';
      b.setAttribute('role', 'option');
      b.setAttribute('aria-selected', String(i === index));
      b.append(el('span', 'pnex-doc-menu-label', item.label), el('span', 'pnex-doc-menu-hint is-text', item.type));
      b.onmousedown = (e) => e.preventDefault();
      b.onclick = () => pick(item);
      b.onmouseenter = () => {
        if (index !== i) {
          index = i;
          render();
        }
      };
      menu.append(b);
    });
    const c = view.coordsAtPos(match.from);
    const h = menu.offsetHeight;
    menu.style.left = Math.max(8, Math.min(c.left, window.innerWidth - menu.offsetWidth - 8)) + 'px';
    menu.style.top = (window.innerHeight - c.bottom > h + 8 ? c.bottom + 4 : Math.max(8, c.top - h - 4)) + 'px';
  };
  return new Plugin({
    view: (v) => {
      view = v;
      mentionMenus[host] = (n, list) => {
        if (!match || n !== asked) return;
        items = list;
        index = 0;
        render();
      };
      return {
        update() {
          const m = mentionMatch(view.state);
          if (!m) dismissed = null;
          if (!m || dismissed === m.from || !view.hasFocus()) return close();
          const changed = !match || match.query !== m.query;
          match = m;
          if (changed) {
            items = null;
            clearTimeout(timer);
            timer = setTimeout(() => {
              asked = ++seq;
              report(host, { mentionQuery: { seq: asked, text: m.query.trim() } });
            }, 120);
          }
          render();
        },
        destroy() {
          close();
          delete mentionMenus[host];
        },
      };
    },
    props: {
      handleKeyDown(_view, ev) {
        if (!menu) return false;
        if (ev.key === 'Escape') {
          dismissed = match.from;
          close();
          return true;
        }
        if (!items || !items.length) return false;
        if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
          index = (index + (ev.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
          render();
          return true;
        }
        if (ev.key === 'Enter' || ev.key === 'Tab') {
          pick(items[index]);
          return true;
        }
        return false;
      },
      handleDOMEvents: {
        blur: () => {
          close();
          return false;
        },
      },
    },
  });
}

// Current titles, by object id; a mention without one keeps its label.
// `null`: the object is gone, or the reader may not see it.
const mentionTitles = {};
const lostKey = new PluginKey('pnexLost');
const linkedPage = (m) => (/^\/(?:pages\?id=|ontology\/object\/)([0-9a-f-]{36})/i.exec(m.attrs.href || '') || [])[1];

// Marks the links whose page or object is gone.
function lostPlugin(host, labels) {
  const marks = (doc) => {
    const titles = mentionTitles[host] || {};
    const decos = [];
    doc.descendants((node, pos, parent, index) => {
      const link = node.marks.find((m) => m.type === schema.marks.link);
      if (!link || titles[linkedPage(link)] !== null) return;
      const end = pos + node.nodeSize;
      decos.push(Decoration.inline(pos, end, { class: 'is-lost' }));
      const next = index + 1 < parent.childCount && parent.child(index + 1);
      if (!next || !link.isInSet(next.marks)) decos.push(Decoration.widget(end, () => el('span', 'pnex-lost', labels.notFound), { side: -1, key: 'lost' }));
    });
    return DecorationSet.create(doc, decos);
  };
  return new Plugin({
    key: lostKey,
    state: {
      init: (_, state) => marks(state.doc),
      apply: (tr, set) => (tr.docChanged || tr.getMeta(lostKey) ? marks(tr.doc) : set),
    },
    props: { decorations: (state) => lostKey.getState(state) },
  });
}
const mentionViews = {};

class MentionView {
  constructor(node, host, labels) {
    this.node = node;
    this.host = host;
    this.labels = labels;
    this.dom = el('a', 'pnex-mention');
    this.dom.setAttribute('role', 'link');
    this.dom.tabIndex = 0;
    this.dom.contentEditable = 'false';
    this.dom.dataset.mention = node.attrs.object;
    const open = (e) => {
      e.preventDefault();
      report(host, { request: { seq: ++seq, kind: 'open-mention', bid: this.node.attrs.object } });
    };
    this.dom.onclick = open;
    this.dom.onkeydown = (e) => {
      if (e.key === 'Enter') open(e);
    };
    (mentionViews[host] = mentionViews[host] || new Set()).add(this);
    this.render();
  }
  render() {
    const { object, label } = this.node.attrs;
    const title = (mentionTitles[this.host] || {})[object];
    this.dom.textContent = title || label;
    this.dom.classList.toggle('is-lost', title === null);
    if (title === null) this.dom.append(el('span', 'pnex-lost', this.labels.notFound));
  }
  stopEvent(e) {
    return e.type === 'keydown' && e.key === 'Enter';
  }
  ignoreMutation() {
    return true;
  }
  destroy() {
    const set = mentionViews[this.host];
    if (set) set.delete(this);
  }
}

// A task: its box is checked with the mouse or the keyboard.
function itemView(labels) {
  return (node, view, getPos) => {
    const dom = el('li');
    if (node.attrs.checked === null) return { dom, contentDOM: dom };
    dom.className = 'pnex-task' + (node.attrs.checked ? ' is-done' : '');
    const box = el('input');
    box.type = 'checkbox';
    box.checked = node.attrs.checked;
    box.disabled = !view.editable;
    box.contentEditable = 'false';
    box.setAttribute('aria-label', labels.taskDone || '');
    box.onchange = () => {
      if (!view.editable) return void (box.checked = node.attrs.checked);
      view.dispatch(view.state.tr.setNodeMarkup(getPos(), null, { ...node.attrs, checked: box.checked }));
    };
    const contentDOM = el('div');
    dom.append(box, contentDOM);
    return { dom, contentDOM, stopEvent: (e) => e.target === box, ignoreMutation: (m) => m.type !== 'selection' && !contentDOM.contains(m.target) };
  };
}

// A framed quote shows its kind; a click on it takes the next one.
function quoteView(labels) {
  return (node, view, getPos) => {
    const dom = el('blockquote');
    const kind = node.attrs.callout;
    if (!kind) return { dom, contentDOM: dom };
    dom.dataset.callout = kind;
    const name = labels['callout_' + kind] || kind;
    const b = el('button', 'pnex-callout-kind');
    b.type = 'button';
    b.contentEditable = 'false';
    b.disabled = !view.editable;
    b.append(el('span', 'pnex-callout-icon', CALLOUT_ICONS[kind]), name);
    b.firstChild.setAttribute('aria-hidden', 'true');
    b.title = labels.calloutNext || '';
    b.onmousedown = (e) => e.preventDefault();
    b.onclick = () => {
      if (!view.editable) return;
      const next = CALLOUTS[(CALLOUTS.indexOf(kind) + 1) % CALLOUTS.length];
      view.dispatch(view.state.tr.setNodeMarkup(getPos(), null, { callout: next }));
    };
    const contentDOM = el('div');
    dom.append(b, contentDOM);
    return { dom, contentDOM, stopEvent: (e) => b.contains(e.target), ignoreMutation: (m) => m.type !== 'selection' && !contentDOM.contains(m.target) };
  };
}

// "+" in the left gutter of the hovered block: a new line below that opens
// the "/" menu (or the menu in place when that block is an empty line).
function handlePlugin(labels) {
  return new Plugin({
    view(view) {
      const host = view.dom.parentNode;
      const h = el('button', 'pnex-doc-handle', '+');
      h.type = 'button';
      h.title = labels.addBlock || '';
      h.setAttribute('aria-label', labels.addBlock || '');
      host.appendChild(h);
      let target = null;
      const onMove = (e) => {
        const block = Array.from(view.dom.children).find((c) => {
          const r = c.getBoundingClientRect();
          return e.clientY >= r.top - 4 && e.clientY <= r.bottom + 4;
        });
        if (!block) return;
        const pos = view.posAtDOM(block, 0);
        const $p = view.state.doc.resolve(pos);
        target = $p.depth ? $p.before(1) : pos;
        const hr = host.getBoundingClientRect();
        const br = block.getBoundingClientRect();
        const line = parseFloat(getComputedStyle(block).lineHeight) || 24;
        h.style.top = br.top - hr.top + Math.max(0, (Math.min(line, br.height) - 24) / 2) + 'px';
        h.style.left = view.dom.getBoundingClientRect().left - hr.left - 30 + 'px';
        h.classList.add('is-visible');
      };
      const onLeave = () => h.classList.remove('is-visible');
      h.onmousedown = (e) => e.preventDefault();
      h.onclick = () => {
        const node = target === null ? null : view.state.doc.nodeAt(target);
        if (!node) return;
        let tr = view.state.tr;
        if (node.type === S.paragraph && node.content.size === 0) {
          tr = tr.insertText('/', target + 1).setSelection(TextSelection.create(tr.doc, target + 2));
        } else {
          const at = target + node.nodeSize;
          tr = tr.insert(at, S.paragraph.create(null, schema.text('/')));
          tr.setSelection(TextSelection.create(tr.doc, at + 2));
        }
        view.focus();
        view.dispatch(tr.scrollIntoView());
      };
      host.addEventListener('mousemove', onMove);
      host.addEventListener('mouseleave', onLeave);
      return {
        destroy() {
          host.removeEventListener('mousemove', onMove);
          host.removeEventListener('mouseleave', onLeave);
          h.remove();
        },
      };
    },
  });
}

// Grey hint on the empty line holding the cursor, and on an empty page.
function placeholderPlugin(text) {
  return new Plugin({
    props: {
      decorations(state) {
        const { doc } = state;
        const { $from, empty } = state.selection;
        let pos = null;
        if (doc.childCount === 1 && doc.firstChild.type === S.paragraph && doc.firstChild.content.size === 0) pos = 0;
        else if (empty && $from.parent.type === S.paragraph && $from.parent.content.size === 0) pos = $from.before();
        if (pos === null) return null;
        const node = doc.nodeAt(pos);
        return DecorationSet.create(doc, [Decoration.node(pos, pos + node.nodeSize, { class: 'is-empty', 'data-placeholder': text || '' })]);
      },
    },
  });
}

// Remote cursor. Name and color come from other clients' presence, relayed
// unchecked by the server: the name is text, the color must be #rrggbb
// (it lands in a style attribute).
function cursorBuilder(user) {
  const color = /^#[0-9a-fA-F]{6}$/.test(user && user.color) ? user.color : '#6b7280';
  const cursor = document.createElement('span');
  cursor.classList.add('ProseMirror-yjs-cursor');
  cursor.style.borderColor = color;
  const label = document.createElement('div');
  label.style.backgroundColor = color;
  label.textContent = String((user && user.name) || '').slice(0, 64);
  cursor.append('\u2060', label, '\u2060');
  return cursor;
}

// ── Comment anchors (P12) ────────────────────────────────────────────────
// An anchor is two Yjs relative positions ("<start b64>.<end b64>"): it
// follows the text through every edit, local or remote.
const b64 = (u8) => {
  let bin = '';
  for (let i = 0; i < u8.length; i += 8192) bin += String.fromCharCode(...u8.subarray(i, i + 8192));
  return btoa(bin);
};
const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));

function binding(state) {
  const s = ySyncPluginKey.getState(state);
  return s && s.binding;
}

function anchorRange(state, anchor) {
  const b = binding(state);
  if (!b || !anchor) return null;
  try {
    const [a, z] = anchor.split('.');
    const frag = b.type;
    const from = relativePositionToAbsolutePosition(b.doc, frag, Y.decodeRelativePosition(unb64(a)), b.mapping);
    const to = relativePositionToAbsolutePosition(b.doc, frag, Y.decodeRelativePosition(unb64(z)), b.mapping);
    if (from === null || to === null || to <= from) return null;
    return { from, to };
  } catch (e) {
    return null;
  }
}

const commentsKey = new PluginKey('pnexComments');
function commentsPlugin(host) {
  return new Plugin({
    key: commentsKey,
    state: {
      init: () => [],
      apply: (tr, list) => tr.getMeta(commentsKey) || list,
    },
    props: {
      decorations(state) {
        const decos = [];
        for (const c of commentsKey.getState(state)) {
          if (c.resolved) continue;
          const r = anchorRange(state, c.anchor);
          if (r) decos.push(Decoration.inline(r.from, r.to, { class: 'pnex-doc-comment', 'data-comment': String(c.id) }));
        }
        return DecorationSet.create(state.doc, decos);
      },
      handleClick(view, pos) {
        for (const c of commentsKey.getState(view.state)) {
          if (c.resolved) continue;
          const r = anchorRange(view.state, c.anchor);
          if (r && pos >= r.from && pos <= r.to) {
            report(host, { activeComment: { seq: ++seq, id: c.id } });
            return false;
          }
        }
        return false;
      },
    },
  });
}

// ── Websocket provider (y-protocols) ─────────────────────────────────────
const MSG_SYNC = 0;
const MSG_AWARENESS = 1;
const MSG_QUERY_AWARENESS = 3;
// Custom message of the server: the comments of the page changed (room.rs).
const MSG_COMMENTS_CHANGED = 100;
// Close codes after which retrying is pointless (see controllers/ws_doc.rs).
const FINAL = new Set([4004, 4006, 4422, 4413]);

// Edits the server has not confirmed are kept in this browser, so that closing
// the tab while offline loses nothing. One entry per editor: the key ends with
// its Yjs client id.
const UNSAVED_MAX = 2 * 1024 * 1024;

class Provider {
  // `storeKey`: where unsaved edits go; empty for a reader, who has none.
  constructor(host, doc, awareness, storeKey) {
    this.storePrefix = storeKey ? storeKey + ':' : '';
    this.edits = 0;
    this.pending = false;
    this.savedState = Y.encodeStateVector(doc);
    this.host = host;
    this.doc = doc;
    this.awareness = awareness;
    this.ws = null;
    this.synced = false;
    // Pending flush() calls, answered in order by the server's SyncStep2.
    this.flushes = [];
    this.onUpdate = (update, origin) => {
      if (origin === this) return;
      this.send(MSG_SYNC, (e) => syncProtocol.writeUpdate(e, update));
      this.edits++;
      this.confirm();
    };
    this.onAwareness = ({ added, updated, removed }, origin) => {
      if (origin === this) return;
      const changed = added.concat(updated, removed);
      this.send(MSG_AWARENESS, (e) => encoding.writeVarUint8Array(e, awarenessProtocol.encodeAwarenessUpdate(awareness, changed)));
    };
    doc.on('update', this.onUpdate);
    awareness.on('update', this.onAwareness);
  }

  send(type, write) {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) return;
    const e = encoding.createEncoder();
    encoding.writeVarUint(e, type);
    write(e);
    this.ws.send(encoding.toUint8Array(e));
  }

  // Resolves true once the server has persisted every edit sent before the
  // call: it handles a socket's messages in order and persists an update
  // before reading the next one, so the reply to this SyncStep1 comes last.
  flush() {
    if (!this.synced || !this.ws || this.ws.readyState !== WebSocket.OPEN) return Promise.resolve(false);
    return new Promise((resolve) => {
      const w = { resolve };
      // It stays in the list: its late reply must not answer the next call.
      w.timer = setTimeout(() => resolve(false), 10000);
      this.flushes.push(w);
      this.send(MSG_SYNC, (e) => syncProtocol.writeSyncStep1(e, this.doc));
    });
  }

  // "Saved" is said only once the server has answered for the last edit.
  confirm() {
    if (!this.storePrefix) return;
    if (!this.pending) report(this.host, { pending: (this.pending = true) });
    clearTimeout(this.timer);
    this.timer = setTimeout(async () => {
      this.keepUnsaved();
      const seen = this.edits;
      const ok = await this.flush();
      if (this.destroyed || seen !== this.edits) return;
      if (ok) {
        this.savedState = Y.encodeStateVector(this.doc);
        this.forgetUnsaved();
        report(this.host, { pending: (this.pending = false) });
      } else if (this.synced) this.confirm();
    }, 400);
  }

  keepUnsaved() {
    if (!this.storePrefix || !this.pending) return;
    try {
      const update = Y.encodeStateAsUpdate(this.doc, this.savedState);
      if (update.length <= UNSAVED_MAX) localStorage.setItem(this.storePrefix + this.doc.clientID, b64(update));
    } catch (e) {
      console.warn('[pnexDoc] unsaved edits not kept', e);
    }
  }

  forgetUnsaved() {
    try {
      localStorage.removeItem(this.storePrefix + this.doc.clientID);
    } catch (e) {}
  }

  // Edits left by a tab closed too early. Each entry is removed before it is
  // applied: one the server refuses never comes back.
  restoreUnsaved() {
    if (!this.storePrefix) return;
    try {
      for (const key of Object.keys(localStorage).filter((k) => k.startsWith(this.storePrefix))) {
        const update = unb64(localStorage.getItem(key));
        localStorage.removeItem(key);
        Y.applyUpdate(this.doc, update, 'unsaved');
      }
    } catch (e) {
      console.warn('[pnexDoc] unsaved edits not restored', e);
    }
  }

  settleFlushes(ok, all) {
    const done = all ? this.flushes.splice(0) : this.flushes.splice(0, 1);
    for (const w of done) {
      clearTimeout(w.timer);
      w.resolve(ok);
    }
  }

  connect(url) {
    if (this.ws) this.ws.close();
    this.synced = false;
    const ws = new WebSocket(url);
    ws.binaryType = 'arraybuffer';
    this.ws = ws;
    report(this.host, { status: 'connecting' });
    ws.onopen = () => {
      this.send(MSG_SYNC, (e) => syncProtocol.writeSyncStep1(e, this.doc));
      if (this.awareness.getLocalState() !== null) {
        this.send(MSG_AWARENESS, (e) => encoding.writeVarUint8Array(e, awarenessProtocol.encodeAwarenessUpdate(this.awareness, [this.doc.clientID])));
      }
    };
    ws.onmessage = (ev) => {
      const dec = decoding.createDecoder(new Uint8Array(ev.data));
      const type = decoding.readVarUint(dec);
      if (type === MSG_SYNC) {
        const reply = encoding.createEncoder();
        encoding.writeVarUint(reply, MSG_SYNC);
        const kind = syncProtocol.readSyncMessage(dec, reply, this.doc, this);
        if (kind === syncProtocol.messageYjsSyncStep2) {
          if (this.synced) this.settleFlushes(true, false);
          else {
            this.synced = true;
            if (!this.restored) this.restoreUnsaved();
            this.restored = true;
            if (this.pending) this.confirm();
          }
          report(this.host, { status: 'synced', closeCode: null });
        }
        if (encoding.length(reply) > 1) ws.send(encoding.toUint8Array(reply));
      } else if (type === MSG_AWARENESS) {
        awarenessProtocol.applyAwarenessUpdate(this.awareness, decoding.readVarUint8Array(dec), this);
        report(this.host, { peers: this.awareness.getStates().size - 1 });
      } else if (type === MSG_COMMENTS_CHANGED) {
        report(this.host, { commentsSeq: ++seq });
      } else if (type === MSG_QUERY_AWARENESS) {
        this.send(MSG_AWARENESS, (e) => encoding.writeVarUint8Array(e, awarenessProtocol.encodeAwarenessUpdate(this.awareness, [this.doc.clientID])));
      }
    };
    ws.onclose = (ev) => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.synced = false;
      this.settleFlushes(false, true);
      const others = Array.from(this.awareness.getStates().keys()).filter((id) => id !== this.doc.clientID);
      awarenessProtocol.removeAwarenessStates(this.awareness, others, this);
      const final = FINAL.has(ev.code);
      // Nothing typed from now on would reach the server: stop accepting it.
      if (final && this.onFinal) this.onFinal();
      if (final) {
        clearTimeout(this.timer);
        this.forgetUnsaved();
        this.storePrefix = '';
        this.pending = false;
      }
      report(this.host, {
        status: ev.code === 4422 ? 'refused' : ev.code === 4413 ? 'toolarge' : final ? 'closed' : 'offline',
        closeCode: ev.code,
        peers: 0,
        pending: this.pending,
        needTicket: final || this.destroyed ? (window.__pnexDoc[this.host] || {}).needTicket : ++seq,
      });
    };
  }

  destroy() {
    this.keepUnsaved();
    clearTimeout(this.timer);
    this.destroyed = true;
    // Clear our presence for the others while the socket is still open.
    awarenessProtocol.removeAwarenessStates(this.awareness, [this.doc.clientID], 'local');
    this.doc.off('update', this.onUpdate);
    this.awareness.off('update', this.onAwareness);
    if (this.ws) this.ws.close();
  }
}

// ── Live blocks ──────────────────────────────────────────────────────────
// Rust computes each block and hands the result over with setLiveResult:
// {status: 'loading'|'done'|'error', note, columns, rows, more}. Text only
// (textContent), never HTML.
const liveResults = {};
const liveViews = {};

class LiveView {
  constructor(node, host, labels, editable) {
    this.node = node;
    this.host = host;
    this.labels = labels;
    this.dom = el('div', 'pnex-live');
    this.dom.contentEditable = 'false';
    const head = el('div', 'pnex-live-head');
    this.title = el('span', 'pnex-live-title');
    this.note = el('span', 'pnex-live-note');
    this.note.setAttribute('aria-live', 'polite');
    const ask = (kind, text) => {
      const b = el('button', 'pnex-live-btn', text);
      b.type = 'button';
      b.onclick = () => report(host, { request: { seq: ++seq, kind, bid: this.node.attrs.bid } });
      return b;
    };
    const actions = el('div', 'pnex-live-actions');
    actions.append(ask('live-refresh', labels.liveRefresh || ''));
    if (editable) actions.append(ask('live-edit', labels.liveEdit || ''));
    head.append(this.title, actions);
    this.body = el('div', 'pnex-live-body');
    this.dom.append(head, this.note, this.body);
    (liveViews[host] = liveViews[host] || new Set()).add(this);
    this.render();
  }
  update(node) {
    if (node.type !== this.node.type) return false;
    this.node = node;
    this.render();
    return true;
  }
  render() {
    const a = this.node.attrs;
    this.title.textContent = a.title || this.labels.liveUntitled || '';
    const r = (liveResults[this.host] || {})[a.bid];
    this.note.textContent = r ? r.note || '' : this.labels.liveWaiting || '';
    this.dom.classList.toggle('is-error', !!r && r.status === 'error');
    this.dom.classList.toggle('is-loading', !r || r.status === 'loading');
    if (!r || r.status !== 'done') {
      if (!r || r.status === 'error') this.body.replaceChildren();
      return;
    }
    if (!r.rows.length) {
      this.body.replaceChildren(el('p', 'pnex-live-empty', this.labels.liveNoRows || ''));
      return;
    }
    // One number: shown as a figure, not a one-cell table.
    if (r.rows.length === 1 && r.columns.length === 1) {
      this.body.replaceChildren(el('div', 'pnex-live-figure', r.rows[0][0]), el('div', 'pnex-live-caption', r.columns[0]));
      return;
    }
    const wrap = el('div', 'pnex-live-scroll');
    const table = el('table', 'pnex-live-table');
    const thead = el('thead');
    const hr = el('tr');
    r.columns.forEach((c) => hr.append(el('th', null, c)));
    thead.append(hr);
    const tbody = el('tbody');
    r.rows.forEach((row) => {
      const tr = el('tr');
      // Numbers stay on one line, aligned right.
      row.forEach((c) => tr.append(el('td', /^[-+]?[\d\s.,]+(?:\s?[A-Z]{3})?$/.test(c) ? 'is-num' : null, c)));
      tbody.append(tr);
    });
    table.append(thead, tbody);
    wrap.append(table);
    this.body.replaceChildren(wrap);
    if (r.more) this.body.append(el('p', 'pnex-live-empty', r.more));
  }
  stopEvent() {
    return true;
  }
  ignoreMutation() {
    return true;
  }
  destroy() {
    const set = liveViews[this.host];
    if (set) set.delete(this);
  }
}

// Reports the live blocks of the page to Rust when they change.
function livePlugin(host) {
  let last = '';
  const send = (view) => {
    const list = [];
    view.state.doc.descendants((n) => {
      if (n.type === S.live_block) list.push({ ...n.attrs });
      return n.isBlock && !n.isTextblock;
    });
    const key = JSON.stringify(list);
    if (key !== last) {
      last = key;
      report(host, { blocks: list });
    }
  };
  return new Plugin({
    view: (view) => {
      send(view);
      return { update: send };
    },
  });
}

// Reports the headings of the page to Rust (outline) when they change.
function outlinePlugin(host) {
  let doc = null;
  let last = '';
  const send = (view) => {
    if (view.state.doc === doc) return;
    doc = view.state.doc;
    const headings = headingsOf(doc).map(({ node }) => ({ level: node.attrs.level, text: node.textContent.slice(0, 200) }));
    const key = JSON.stringify(headings);
    if (key !== last) report(host, { headings });
    last = key;
  };
  return new Plugin({
    view: (view) => {
      send(view);
      return { update: send };
    },
  });
}

function headingsOf(doc) {
  const out = [];
  doc.descendants((node, pos) => {
    if (node.type === S.heading && node.content.size) out.push({ node, pos });
    return !node.isTextblock;
  });
  return out;
}

// One line of Markdown for a table cell.
const mdCell = (c) => mdSerializer.serialize(c).replace(/\\?\n+/g, ' ').replace(/\|/g, '\\|').trim();

// Markdown: a live block becomes a fence (`liveOf`), a mention
// a link to its object titled with its type. Same form as `services/pages/pdf.rs`.
const mdSerializer = new MarkdownSerializer(
  {
    ...defaultMarkdownSerializer.nodes,
    live_block(state, node) {
      const { source, sql, query, title } = node.attrs;
      const body = source === 'sql' ? sql : query;
      const fence = '`'.repeat(Math.max(2, ...(body.match(/`+/g) || []).map((t) => t.length)) + 1);
      state.write(`${fence}live-${source} ${title.replace(/[`\n]/g, ' ')}`.trimEnd() + '\n');
      state.text(body, false);
      state.ensureNewLine();
      state.write(fence);
      state.closeBlock(node);
    },
    mention: (state, node) => state.write('[' + state.esc(node.attrs.label) + '](/ontology/object/' + node.attrs.object + ' "' + node.attrs.kind + '")'),
    list_item(state, node) {
      if (node.attrs.checked !== null) state.write(node.attrs.checked ? '[x] ' : '[ ] ');
      state.renderContent(node);
    },
    blockquote(state, node) {
      state.wrapBlock('> ', null, node, () => {
        if (node.attrs.callout) {
          state.write('[!' + node.attrs.callout.toUpperCase() + ']');
          state.ensureNewLine();
        }
        state.renderContent(node);
      });
    },
    table(state, node) {
      const rows = [];
      node.forEach((row) => {
        const cells = [];
        row.forEach((c) => {
          cells.push(mdCell(c));
          for (let i = 1; i < c.attrs.colspan; i++) cells.push('');
        });
        rows.push(cells);
      });
      const width = Math.max(...rows.map((r) => r.length));
      rows.forEach((r, i) => {
        state.write('| ' + Array.from({ length: width }, (_, c) => r[c] || '').join(' | ') + ' |');
        state.ensureNewLine();
        if (i === 0) {
          state.write('|' + ' --- |'.repeat(width));
          state.ensureNewLine();
        }
      });
      state.closeBlock(node);
    },
  },
  {
    ...defaultMarkdownSerializer.marks,
    strike: { open: '~~', close: '~~', mixable: true, expelEnclosingWhitespace: true },
    underline: { open: '<u>', close: '</u>', mixable: true, expelEnclosingWhitespace: true },
    highlight: { open: '<mark>', close: '</mark>', mixable: true, expelEnclosingWhitespace: true },
  },
);

// ── Editor ───────────────────────────────────────────────────────────────
function makeView(host, doc, opts, extra) {
  const el = document.getElementById(host);
  if (!el) return null;
  el.innerHTML = '';
  const fragment = doc.getXmlFragment('prosemirror');
  const labels = opts.labels || {};
  const plugins = [ySyncPlugin(fragment), ...extra, linkGuard, lostPlugin(host, labels)];
  if (opts.editable) {
    const ask = (kind) => (state) => {
      if (!state.selection.empty) report(host, { request: { seq: ++seq, kind } });
      return true;
    };
    plugins.push(
      slashPlugin(labels),
      mentionPlugin(host, labels),
      yUndoPlugin(),
      rules(),
      tableEditing(),
      keymap({
        'Mod-z': undo,
        'Mod-y': redo,
        'Mod-Shift-z': redo,
        'Mod-b': toggleMark(schema.marks.strong),
        'Mod-i': toggleMark(schema.marks.em),
        'Mod-u': toggleMark(schema.marks.underline),
        'Mod-Shift-x': toggleMark(schema.marks.strike),
        'Mod-Shift-h': toggleMark(schema.marks.highlight),
        'Mod-`': toggleMark(schema.marks.code),
        'Mod-k': ask('link'),
        'Mod-Alt-m': ask('comment'),
        'Mod-Alt-0': COMMANDS.paragraph(),
        'Mod-Alt-1': COMMANDS.h1(),
        'Mod-Alt-2': COMMANDS.h2(),
        'Mod-Alt-3': COMMANDS.h3(),
        'Mod-Shift-7': COMMANDS.ordered(),
        'Mod-Shift-8': COMMANDS.bullet(),
        'Mod-Shift-9': taskList,
        'Mod-Enter': toggleTask,
        'Alt-ArrowUp': moveBlock(-1),
        'Alt-ArrowDown': moveBlock(1),
        Enter: splitItem,
        Tab: chainCommands(nextCell, sinkListItem(S.list_item)),
        'Shift-Tab': chainCommands(goToNextCell(-1), liftListItem(S.list_item)),
      }),
      keymap(baseKeymap),
      placeholderPlugin(labels.placeholder),
      bubblePlugin(host, labels),
      tablePlugin(labels),
      handlePlugin(labels),
    );
  }
  plugins.push(livePlugin(host), outlinePlugin(host));
  return new EditorView(el, {
    state: EditorState.create({ schema, plugins }),
    nodeViews: {
      live_block: (node) => new LiveView(node, host, labels, !!opts.editable),
      mention: (node) => new MentionView(node, host, labels),
      list_item: itemView(labels),
      blockquote: quoteView(labels),
    },
    // Ctrl or Cmd + click follows a link of a page being written.
    handleClick(view, pos, ev) {
      const link = (ev.ctrlKey || ev.metaKey) && view.state.doc.resolve(pos).marks().find((m) => m.type === schema.marks.link);
      if (!link || !linkAllowed(link.attrs.href)) return false;
      window.open(link.attrs.href, '_blank', 'noopener');
      return true;
    },
    editable: () => !!opts.editable,
    attributes: { class: 'pnex-doc-content', spellcheck: 'true' },
  });
}

function docOfState(b64) {
  const doc = new Y.Doc();
  const bin = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  Y.applyUpdate(doc, bin);
  return doc;
}

function pmDocOf(ydoc) {
  return yXmlFragmentToProseMirrorRootNode(ydoc.getXmlFragment('prosemirror'), schema);
}

// Leaf blocks (paragraphs, headings, list item lines, rules), so a change in
// one list item shows as that item, not as the whole list.
function blocksOf(pm) {
  const out = [];
  pm.descendants((n) => {
    if (n.isTextblock || n.isLeaf) {
      out.push(n.type.name + '\u0000' + (n.type === S.live_block ? n.attrs.title : n.textContent));
      return false;
    }
    return true;
  });
  return out;
}

// Block-level LCS diff: [{op: 'eq'|'add'|'del', kind, text}].
function diffBlocks(a, b) {
  const n = a.length, m = b.length;
  const dp = Array.from({ length: n + 1 }, () => new Int32Array(m + 1));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const out = [];
  const push = (op, s) => { const [kind, text] = s.split('\u0000'); out.push({ op, kind, text }); };
  let i = 0, j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) { push('eq', a[i]); i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) push('del', a[i++]);
    else push('add', b[j++]);
  }
  while (i < n) push('del', a[i++]);
  while (j < m) push('add', b[j++]);
  return out;
}

window.pnexDoc = {
  // Live page: {wsUrl, editable, user: {name, color}, labels, storeKey} → bool.
  mount(host, opts) {
    try {
      this.unmount(host);
      const doc = new Y.Doc();
      const awareness = new awarenessProtocol.Awareness(doc);
      if (opts.user) awareness.setLocalStateField('user', opts.user);
      const view = makeView(host, doc, opts, [yCursorPlugin(awareness, { cursorBuilder }), commentsPlugin(host)]);
      if (!view) return false;
      const provider = new Provider(host, doc, awareness, opts.editable ? opts.storeKey : '');
      provider.onFinal = () => view.setProps({ editable: () => false });
      editors[host] = { doc, awareness, view, provider };
      report(host, { status: 'connecting', closeCode: null, peers: 0, request: null, needTicket: 0, pending: false });
      provider.connect(opts.wsUrl);
      return true;
    } catch (e) {
      console.error('[pnexDoc] mount', e);
      return false;
    }
  },
  // Frozen version, read-only, no websocket.
  mountStatic(host, b64) {
    try {
      this.unmount(host);
      const doc = docOfState(b64);
      const view = makeView(host, doc, { editable: false }, []);
      if (!view) return false;
      editors[host] = { doc, view };
      return true;
    } catch (e) {
      console.error('[pnexDoc] mountStatic', e);
      return false;
    }
  },
  reconnect(host, wsUrl) {
    const ed = editors[host];
    if (ed && ed.provider) ed.provider.connect(wsUrl);
  },
  unmount(host) {
    const ed = editors[host];
    if (!ed) return;
    if (ed.provider) ed.provider.destroy();
    if (ed.awareness) ed.awareness.destroy();
    // The cursor plugin updates its views in a later task: this one is gone by then.
    ed.view.dispatch = () => {};
    ed.view.destroy();
    ed.doc.destroy();
    delete editors[host];
    delete window.__pnexDoc[host];
    delete liveResults[host];
    delete liveViews[host];
    delete mentionTitles[host];
    delete mentionViews[host];
  },
  // Answer to a `mentionQuery`: [{object, kind, label, type}].
  setMentionResults(host, n, list) {
    if (mentionMenus[host]) mentionMenus[host](n, Array.isArray(list) ? list : []);
    return true;
  },
  // Objects and pages the text cites, once each: [{id, page}].
  cited(host) {
    const ed = editors[host];
    const out = new Map();
    if (ed) {
      ed.view.state.doc.descendants((node) => {
        if (node.type === S.mention) out.set(node.attrs.object, false);
        for (const m of node.marks) {
          const id = m.type === schema.marks.link && linkedPage(m);
          if (id && !out.has(id)) out.set(id, m.attrs.href.startsWith('/pages'));
        }
      });
    }
    return [...out].map(([id, page]) => ({ id, page }));
  },
  // Current titles of what is cited, by id; `null` = not found.
  setMentionTitles(host, titles) {
    mentionTitles[host] = { ...mentionTitles[host], ...titles };
    (mentionViews[host] || new Set()).forEach((v) => v.render());
    const ed = editors[host];
    if (ed) ed.view.dispatch(ed.view.state.tr.setMeta(lostKey, true).setMeta('addToHistory', false));
    return true;
  },
  // Shows the n-th heading of the outline.
  focusHeading(host, n) {
    const ed = editors[host];
    const h = ed && headingsOf(ed.view.state.doc)[n];
    if (!h) return false;
    const dom = ed.view.nodeDOM(h.pos);
    if (dom) dom.scrollIntoView({ block: 'start', behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
    ed.view.dispatch(ed.view.state.tr.setSelection(TextSelection.create(ed.view.state.doc, h.pos + 1)));
    return true;
  },
  // Header command (undo, redo).
  command(host, name) {
    const ed = editors[host];
    const make = COMMANDS[name];
    if (!ed || !make) return false;
    const view = ed.view;
    const ok = make()(view.state, view.dispatch, view);
    view.focus();
    return ok;
  },
  // Link on the selection; refused (false) outside the allowlist.
  link(host, href) {
    const ed = editors[host];
    if (!ed || !linkAllowed(href)) return false;
    const { state, dispatch } = ed.view;
    if (state.selection.empty) return false;
    dispatch(state.tr.addMark(state.selection.from, state.selection.to, schema.marks.link.create({ href: href.trim() })));
    return true;
  },
  // Anchor of the current selection: {anchor, quote}, or null.
  selectionAnchor(host) {
    const ed = editors[host];
    if (!ed) return null;
    const { state } = ed.view;
    const b = binding(state);
    const { from, to, empty } = state.selection;
    if (!b || empty) return null;
    const rel = (pos) => b64(Y.encodeRelativePosition(absolutePositionToRelativePosition(pos, b.type, b.mapping)));
    return { anchor: rel(from) + '.' + rel(to), quote: state.doc.textBetween(from, to, ' ').slice(0, 300) };
  },
  // Comments to highlight: [{id, anchor, resolved}].
  setComments(host, list) {
    const ed = editors[host];
    if (!ed) return false;
    ed.view.dispatch(ed.view.state.tr.setMeta(commentsKey, Array.isArray(list) ? list : []));
    return true;
  },
  // Selects and shows the text a comment is anchored on; false if it is gone.
  focusAnchor(host, anchor) {
    const ed = editors[host];
    if (!ed) return false;
    const r = anchorRange(ed.view.state, anchor);
    if (!r) return false;
    const { state, dispatch } = ed.view;
    dispatch(state.tr.setSelection(TextSelection.create(state.doc, r.from, r.to)).scrollIntoView());
    ed.view.focus();
    return true;
  },
  exportMarkdown(host) {
    const ed = editors[host];
    return ed ? mdSerializer.serialize(ed.view.state.doc) : '';
  },
  // Result of a live block, computed by Rust.
  setLiveResult(host, bid, result) {
    (liveResults[host] = liveResults[host] || {})[bid] = result;
    (liveViews[host] || new Set()).forEach((v) => {
      if (v.node.attrs.bid === bid) v.render();
    });
    return true;
  },
  // New settings of a live block (an ordinary, undoable edit).
  setLive(host, bid, attrs) {
    const ed = editors[host];
    if (!ed) return false;
    let at = -1;
    ed.view.state.doc.descendants((n, pos) => {
      if (at < 0 && n.type === S.live_block && n.attrs.bid === bid) at = pos;
      return at < 0;
    });
    if (at < 0) return false;
    const node = ed.view.state.doc.nodeAt(at);
    ed.view.dispatch(ed.view.state.tr.setNodeMarkup(at, null, { ...node.attrs, ...attrs, bid }));
    return true;
  },
  // Appends the parsed Markdown at the end of the page.
  importMarkdown(host, md) {
    const ed = editors[host];
    if (!ed) return false;
    try {
      const parsed = mdParser.parse(String(md || ''));
      const { state, dispatch } = ed.view;
      dispatch(state.tr.insert(state.doc.content.size, parsed.content).scrollIntoView());
      return true;
    } catch (e) {
      console.error('[pnexDoc] importMarkdown', e);
      return false;
    }
  },
  // Replaces the live content with a version (a normal, undoable edit).
  restore(host, b64) {
    const ed = editors[host];
    if (!ed || !ed.provider) return false;
    try {
      const pm = pmDocOf(docOfState(b64));
      const { state, dispatch } = ed.view;
      dispatch(state.tr.replaceWith(0, state.doc.content.size, pm.content));
      return true;
    } catch (e) {
      console.error('[pnexDoc] restore', e);
      return false;
    }
  },
  // Waits until the server has persisted the local edits → Promise<bool>.
  flush(host) {
    const ed = editors[host];
    return ed ? ed.provider.flush() : Promise.resolve(false);
  },
  // Diff of two frozen versions (b64 states), block level.
  diff(b64a, b64b) {
    try {
      return diffBlocks(blocksOf(pmDocOf(docOfState(b64a))), blocksOf(pmDocOf(docOfState(b64b))));
    } catch (e) {
      console.error('[pnexDoc] diff', e);
      return null;
    }
  },
};

// Closing the tab: what the server has not confirmed is kept, and the browser
// asks first.
function unsavedProviders() {
  return Object.values(editors).map((e) => e.provider).filter((p) => p && p.pending);
}
window.addEventListener('pagehide', () => unsavedProviders().forEach((p) => p.keepUnsaved()));
window.addEventListener('beforeunload', (e) => {
  if (unsavedProviders().length) e.preventDefault();
});

// Base editor styles (ProseMirror needs white-space rules; y-prosemirror
// draws remote cursors).
(function injectStyle() {
  if (document.getElementById('pnex-doc-style')) return;
  const s = document.createElement('style');
  s.id = 'pnex-doc-style';
  s.textContent = `
:root{--pd-ink:#37352f;--pd-ink-rgb:55,53,47;--pd-surface:#fff;--pd-code:#f7f6f3;--pd-comment:#fef08a;--pd-mark:#fdecc8;--pd-sel:rgba(35,131,226,.14);--pd-note:#2563eb;--pd-tip:#15803d;--pd-important:#7c3aed;--pd-warning:#b45309;--pd-caution:#b91c1c}
:root[data-theme="dark"]{--pd-ink:#e6ebf0;--pd-ink-rgb:230,235,240;--pd-surface:#1b2631;--pd-code:#0f161d;--pd-comment:rgba(234,179,8,.3);--pd-mark:rgba(202,138,4,.4);--pd-sel:rgba(96,165,250,.22);--pd-note:#7db4ff;--pd-tip:#6ee7a0;--pd-important:#c4a7ff;--pd-warning:#fbbf24;--pd-caution:#fca5a5}
.ProseMirror{position:relative;word-wrap:break-word;white-space:pre-wrap;white-space:break-spaces;font-variant-ligatures:none;outline:none;min-height:12rem}
.ProseMirror pre{white-space:pre-wrap}
.ProseMirror li{position:relative}
.pnex-doc-comment{background:var(--pd-comment);border-bottom:2px solid #eab308;cursor:pointer}
.ProseMirror-hideselection *::selection{background:transparent}
.ProseMirror-selectednode{outline:2px solid #8cf}
.ProseMirror-separator,.ProseMirror-gapcursor{display:none}
.ProseMirror-yjs-cursor{position:relative;margin-left:-1px;margin-right:-1px;border-left:1px solid;border-right:1px solid;word-break:normal;pointer-events:none}
.ProseMirror-yjs-cursor>div{position:absolute;top:-1.05em;left:-1px;font-size:11px;line-height:normal;font-weight:600;user-select:none;color:#fff;padding:0 3px;border-radius:3px 3px 3px 0;white-space:nowrap}
.pnex-doc-content{color:var(--pd-ink);font-size:16px;line-height:1.5;padding-bottom:30vh}
.pnex-doc-content>*{margin:0}
.pnex-doc-content p{margin:1px 0;padding:3px 2px}
.pnex-doc-content h1,.pnex-doc-content h2,.pnex-doc-content h3{font-weight:600;line-height:1.3;padding:3px 2px;margin:0}
.pnex-doc-content h1{font-size:1.875em;margin-top:1.4em}
.pnex-doc-content h2{font-size:1.5em;margin-top:1.1em}
.pnex-doc-content h3{font-size:1.25em;margin-top:1em}
.pnex-doc-content>:first-child{margin-top:0}
.pnex-doc-content ul,.pnex-doc-content ol{padding-left:1.7em;margin:1px 0}
.pnex-doc-content ul{list-style:disc}
.pnex-doc-content ol{list-style:decimal}
.pnex-doc-content li>p{padding:3px 2px}
.pnex-doc-content blockquote{border-left:3px solid currentColor;padding:3px 14px;margin:4px 0;font-size:1.1em}
.pnex-doc-content blockquote p{padding:0}
.pnex-doc-content pre{background:var(--pd-code);border-radius:4px;padding:24px 24px;margin:4px 0;font:14px/1.6 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;tab-size:2}
.pnex-doc-content code{background:rgba(135,131,120,.15);color:#eb5757;border-radius:4px;padding:.2em .4em;font:85% ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
.pnex-doc-content pre code{background:none;color:inherit;padding:0;font-size:inherit}
.pnex-doc-content mark{background:var(--pd-mark);color:inherit;border-radius:2px;padding:0 1px}
.pnex-doc-content li.pnex-task{list-style:none;display:flex;gap:8px;margin-left:-1.4em}
.pnex-doc-content li.pnex-task>input{width:16px;height:16px;margin:7px 0 0;flex:none;cursor:pointer;accent-color:var(--color-signal,#2383e2)}
.pnex-doc-content li.pnex-task>div{flex:1;min-width:0}
.pnex-doc-content li.pnex-task.is-done>div>p:first-child{color:rgba(var(--pd-ink-rgb),.55);text-decoration:line-through}
.pnex-doc-content blockquote[data-callout]{--pd-kind:var(--pd-note);border:1px solid rgba(var(--pd-ink-rgb),.12);border-radius:8px;padding:10px 14px;font-size:1em;background:color-mix(in srgb,var(--pd-kind) 7%,transparent)}
.pnex-doc-content blockquote[data-callout=tip]{--pd-kind:var(--pd-tip)}
.pnex-doc-content blockquote[data-callout=important]{--pd-kind:var(--pd-important)}
.pnex-doc-content blockquote[data-callout=warning]{--pd-kind:var(--pd-warning)}
.pnex-doc-content blockquote[data-callout=caution]{--pd-kind:var(--pd-caution)}
.pnex-callout-kind{display:inline-flex;align-items:center;gap:6px;border:0;background:transparent;margin:0 0 2px -4px;padding:1px 4px;border-radius:4px;font:inherit;font-size:13px;font-weight:600;color:var(--pd-kind)}
.pnex-callout-kind:not(:disabled){cursor:pointer}
.pnex-callout-kind:not(:disabled):hover{background:rgba(var(--pd-ink-rgb),.06)}
.pnex-callout-icon{display:inline-flex;align-items:center;justify-content:center;width:16px;height:16px;border-radius:50%;border:1.5px solid currentColor;font-size:10px;line-height:1}
.pnex-doc-content table{border-collapse:collapse;margin:8px 0;max-width:100%;display:block;overflow-x:auto}
.pnex-doc-content th,.pnex-doc-content td{position:relative;border:1px solid rgba(var(--pd-ink-rgb),.16);padding:4px 8px;min-width:7rem;vertical-align:top;text-align:left;font-size:.94em}
.pnex-doc-content th{background:rgba(var(--pd-ink-rgb),.04);font-weight:600}
.pnex-doc-content .selectedCell::after{content:'';position:absolute;inset:0;background:var(--pd-sel);pointer-events:none}
.pnex-mention{border-radius:4px;padding:1px 4px;background:rgba(var(--pd-ink-rgb),.06);text-decoration:none!important;font-weight:500;cursor:pointer}
.pnex-doc-content .is-lost{color:rgba(var(--pd-ink-rgb),.5);text-decoration:line-through!important}
.pnex-lost{display:inline-block;margin-left:4px;font-size:.8em;color:#b45309;text-decoration:none}
.pnex-mention:hover{background:rgba(var(--pd-ink-rgb),.12)}
.pnex-mention:focus-visible,.pnex-callout-kind:focus-visible,.pnex-doc-content li.pnex-task>input:focus-visible{outline:2px solid #2383e2;outline-offset:1px}
.pnex-mention.ProseMirror-selectednode{outline:2px solid #8cf}
.pnex-doc-menu-hint.is-text{font-family:inherit}
.pnex-doc-menu-label{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.pnex-doc-bubble-btn.is-underline{text-decoration:underline}
.pnex-doc-bubble-btn.is-strike{text-decoration:line-through}
.pnex-doc-bubble.is-table .pnex-doc-bubble-btn{font-size:12px}
.pnex-doc-content hr{border:0;border-top:1px solid rgba(var(--pd-ink-rgb),.16);margin:14px 2px}
.pnex-doc-content a{color:inherit;text-decoration:underline;text-decoration-color:rgba(var(--pd-ink-rgb),.4);text-underline-offset:2px}
.pnex-doc-content strong{font-weight:600}
.pnex-doc-content .is-empty::before{content:attr(data-placeholder);color:rgba(var(--pd-ink-rgb),.35);pointer-events:none;float:left;height:0}
.pnex-doc-handle,.pnex-doc-menu-item,.pnex-doc-bubble-btn{border:0;background:transparent;font-family:inherit;margin:0}
.pnex-doc-handle{position:absolute;width:24px;height:24px;display:flex;align-items:center;justify-content:center;border-radius:4px;color:rgba(var(--pd-ink-rgb),.35);font-size:20px;line-height:1;opacity:0;transition:opacity .15s;cursor:pointer}
.pnex-doc-handle.is-visible{opacity:1}
.pnex-doc-handle:hover{background:rgba(var(--pd-ink-rgb),.08);color:rgba(var(--pd-ink-rgb),.6)}
.pnex-doc-menu{position:fixed;z-index:60;width:300px;max-height:min(340px,60vh);overflow-y:auto;background:var(--pd-surface);border-radius:8px;padding:4px;box-shadow:0 0 0 1px rgba(15,15,15,.05),0 3px 6px rgba(15,15,15,.1),0 9px 24px rgba(15,15,15,.2)}
.pnex-doc-menu-section{padding:8px 10px 4px;font-size:12px;font-weight:500;color:rgba(var(--pd-ink-rgb),.65)}
.pnex-doc-menu-empty{padding:6px 10px;font-size:14px;color:rgba(var(--pd-ink-rgb),.5)}
.pnex-doc-menu-item{display:flex;align-items:center;gap:10px;width:100%;padding:4px 10px;border-radius:6px;text-align:left;font-size:14px;color:var(--pd-ink);cursor:pointer}
.pnex-doc-menu-item.is-active{background:rgba(var(--pd-ink-rgb),.08)}
.pnex-doc-menu-icon{width:22px;height:22px;flex:none;display:flex;align-items:center;justify-content:center;border:1px solid rgba(var(--pd-ink-rgb),.16);border-radius:4px;font-size:11px;font-weight:600;color:rgba(var(--pd-ink-rgb),.75);background:var(--pd-surface)}
.pnex-doc-menu-label{flex:1}
.pnex-doc-menu-hint{font-size:12px;color:rgba(var(--pd-ink-rgb),.45);font-family:ui-monospace,monospace}
.pnex-doc-bubble{position:fixed;z-index:60;display:flex;align-items:center;gap:1px;padding:3px;background:var(--pd-surface);border-radius:6px;box-shadow:0 0 0 1px rgba(15,15,15,.05),0 3px 6px rgba(15,15,15,.1),0 9px 24px rgba(15,15,15,.2)}
.pnex-doc-bubble-btn{min-width:28px;height:28px;padding:0 8px;border-radius:4px;font-size:14px;color:var(--pd-ink);cursor:pointer}
.pnex-doc-bubble-btn:hover{background:rgba(var(--pd-ink-rgb),.08)}
.pnex-doc-bubble-btn.is-active{color:var(--color-signal,#2383e2)}
.pnex-doc-bubble-btn.is-bold{font-weight:700}
.pnex-doc-bubble-btn.is-italic{font-style:italic;font-family:Georgia,serif}
.pnex-doc-bubble-btn.is-code{font:12px ui-monospace,monospace}
.pnex-live{margin:8px 0;border:1px solid rgba(var(--pd-ink-rgb),.14);border-radius:8px;padding:10px 12px;background:var(--pd-surface)}
.pnex-live.ProseMirror-selectednode{outline:2px solid #8cf}
.pnex-live.is-error .pnex-live-note{color:#b91c1c}
.pnex-live.is-loading .pnex-live-body{opacity:.55}
.pnex-live-head{display:flex;align-items:flex-start;gap:10px;font-size:13px}
.pnex-live-title{flex:1;min-width:0;font-weight:600;color:var(--pd-ink);overflow-wrap:break-word}
.pnex-live-actions{display:flex;gap:6px;flex:none}
.pnex-live-note{display:block;margin-top:2px;font-size:12px;color:rgba(var(--pd-ink-rgb),.55);font-variant-numeric:tabular-nums}
.pnex-live-btn{border:1px solid rgba(var(--pd-ink-rgb),.16);background:transparent;border-radius:6px;padding:2px 8px;font:inherit;font-size:12px;color:var(--pd-ink);cursor:pointer}
.pnex-live-btn:hover{background:rgba(var(--pd-ink-rgb),.06)}
.pnex-live-btn:focus-visible{outline:2px solid #2383e2;outline-offset:1px}
.pnex-live-body{margin-top:8px;transition:opacity .15s}
.pnex-live-scroll{overflow-x:auto;max-height:24rem;overflow-y:auto}
.pnex-live-table{border-collapse:collapse;width:100%;font-size:13px;font-variant-numeric:tabular-nums}
.pnex-live-table th{position:sticky;top:0;background:var(--pd-surface);text-align:left;font-weight:600;border-bottom:1px solid rgba(var(--pd-ink-rgb),.2);padding:4px 8px;white-space:nowrap}
.pnex-live-table td{border-bottom:1px solid rgba(var(--pd-ink-rgb),.08);padding:4px 8px;min-width:7rem;max-width:24rem;overflow-wrap:break-word;vertical-align:top}
.pnex-live-table td.is-num{min-width:0;white-space:nowrap;text-align:right}
.pnex-live-figure{font-size:2rem;font-weight:600;line-height:1.1;font-variant-numeric:tabular-nums;color:var(--pd-ink)}
.pnex-live-caption,.pnex-live-empty{font-size:13px;color:rgba(var(--pd-ink-rgb),.55);margin:2px 0 0}
.pnex-doc-bubble-sep{width:1px;height:18px;margin:0 3px;background:rgba(var(--pd-ink-rgb),.16)}
`;
  document.head.appendChild(s);
})();
