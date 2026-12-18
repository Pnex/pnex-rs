// A `<select>` with many options opens a search box instead of the browser's
// list: type, pick among a few matches (audit 2026-12-12, L12-L17 and L22).
// The select stays in the page and receives the choice as a normal `change`,
// so every select of the app is covered and none has code for it.
// `window.__pnexSelectTexts` (components/select_search.rs) holds the texts.
(() => {
  if (window.__pnexSelectSearch) return;
  window.__pnexSelectSearch = true;
  // iOS opens its own wheel whatever the page does: two lists would show.
  if (CSS.supports('-webkit-touch-callout', 'none')) return;

  const LIMIT = 12; // up to here the browser's list is quicker
  const SHOWN = 8;
  let open = null; // { select, close }

  const fold = (s) => s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
  const el = (tag, className, text) => {
    const node = document.createElement(tag);
    node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const isLong = (s) =>
    s instanceof HTMLSelectElement && !s.disabled && !s.multiple && s.size <= 1 && s.options.length > LIMIT;

  // The label may wrap the select: its options are not part of the name.
  const nameOf = (select) => {
    const label = select.labels?.[0]?.cloneNode(true);
    label?.querySelectorAll('select').forEach((s) => s.remove());
    return select.getAttribute('aria-label') || label?.textContent.trim() || window.__pnexSelectTexts.search;
  };

  function show(select, typed) {
    open?.close();
    select.focus();
    const texts = window.__pnexSelectTexts;
    const box = el('div', 'fixed z-[100] flex flex-col rounded-lg border border-line bg-surface p-2 text-ink shadow-lg');
    box.dataset.testid = 'select-search';
    const input = el(
      'input',
      'w-full rounded-md border border-line-strong bg-surface px-3 py-2 text-sm text-ink placeholder:text-gray-500 focus:border-signal focus:outline-none focus:ring-3 focus:ring-signal-200',
    );
    const list = el('ul', 'mt-1 min-h-0 overflow-y-auto');
    const note = el('p', 'px-3 py-1.5 text-xs text-gray-500');
    input.type = 'search';
    input.autocomplete = 'off';
    input.placeholder = texts.search;
    input.value = typed;
    list.id = 'pnex-select-search';
    list.setAttribute('role', 'listbox');
    note.setAttribute('role', 'status');
    input.setAttribute('role', 'combobox');
    input.setAttribute('aria-expanded', 'true');
    input.setAttribute('aria-controls', list.id);
    for (const node of [input, list]) node.setAttribute('aria-label', nameOf(select));
    box.append(input, list, note);

    let rows = [];
    let active = 0;

    const mark = (index) => {
      active = index;
      [...list.children].forEach((li, i) => li.classList.toggle('bg-signal-soft', i === active));
      const li = list.children[active];
      li?.scrollIntoView({ block: 'nearest' });
      if (li) input.setAttribute('aria-activedescendant', li.id);
      else input.removeAttribute('aria-activedescendant');
    };

    const pick = (option) => {
      if (!option || option.disabled) return;
      const index = option.index;
      close(true);
      if (index === select.selectedIndex) return;
      select.selectedIndex = index;
      select.dispatchEvent(new Event('input', { bubbles: true }));
      select.dispatchEvent(new Event('change', { bubbles: true }));
    };

    const render = () => {
      const words = fold(input.value).split(/\s+/).filter(Boolean);
      const found = [...select.options].filter((o) => {
        if (o.disabled && !o.value) return false; // "Choose…" line
        const label = fold(o.label);
        return words.every((w) => label.includes(w));
      });
      rows = found.slice(0, SHOWN);
      // Without a search, the current choice always shows.
      const current = select.selectedOptions[0];
      if (!words.length && found.includes(current) && !rows.includes(current)) {
        rows = [current, ...rows.slice(0, SHOWN - 1)];
      }
      list.replaceChildren(
        ...rows.map((o, i) => {
          const li = el(
            'li',
            'flex cursor-pointer items-baseline justify-between gap-2 rounded-md px-3 py-2 text-sm hover:bg-gray-50 aria-selected:font-semibold aria-disabled:cursor-not-allowed aria-disabled:opacity-50',
          );
          li.id = `${list.id}-${i}`;
          li.setAttribute('role', 'option');
          li.setAttribute('aria-selected', String(o === current));
          if (o.disabled) li.setAttribute('aria-disabled', 'true');
          li.append(el('span', 'min-w-0 wrap-anywhere', o.label));
          const group = o.parentElement instanceof HTMLOptGroupElement ? o.parentElement.label : '';
          if (group) li.append(el('span', 'shrink-0 text-xs text-gray-500', group));
          li.addEventListener('click', () => pick(o));
          return li;
        }),
      );
      const more = found.length - rows.length;
      note.textContent = found.length ? texts.more.replace('#', more) : texts.none;
      note.hidden = found.length > 0 && more === 0;
      mark(words.length ? 0 : Math.max(0, rows.indexOf(current)));
      place();
    };

    function place() {
      if (!select.isConnected) return close(false);
      const r = select.getBoundingClientRect();
      const view = window.visualViewport ?? { width: innerWidth, height: innerHeight };
      const width = Math.min(Math.max(r.width, 288), view.width - 16);
      const below = view.height - r.bottom - 12;
      const up = below < 280 && r.top - 12 > below;
      box.style.width = `${width}px`;
      box.style.left = `${Math.max(8, Math.min(r.left, view.width - width - 8))}px`;
      box.style.maxHeight = `${Math.max(160, up ? r.top - 12 : below)}px`;
      box.style.top = up ? 'auto' : `${r.bottom + 4}px`;
      box.style.bottom = up ? `${innerHeight - r.top + 4}px` : 'auto';
    }

    const outside = (e) => {
      if (!box.contains(e.target) && e.target !== select) close(false);
    };
    const onScroll = (e) => {
      if (!box.contains(e.target)) place();
    };
    // Options that load, or change, while the box is open.
    const watch = new MutationObserver(render);

    function close(refocus) {
      if (open?.select !== select) return;
      open = null;
      watch.disconnect();
      document.removeEventListener('pointerdown', outside, true);
      document.removeEventListener('focusin', outside, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', place);
      box.remove();
      if (refocus) select.focus();
    }

    box.addEventListener('keydown', (e) => {
      // The dialog or the editor behind has its own keys.
      e.stopPropagation();
      if (e.isComposing) return;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const step = e.key === 'ArrowDown' ? 1 : -1;
        if (rows.length) mark((active + step + rows.length) % rows.length);
      } else if (e.key === 'Enter') {
        e.preventDefault();
        pick(rows[active]);
      } else if (e.key === 'Escape') {
        e.preventDefault();
        close(true);
      } else if (e.key === 'Tab') {
        close(true);
      }
    });
    // A click on a row must not take the focus from the input.
    list.addEventListener('mousedown', (e) => e.preventDefault());
    input.addEventListener('input', render);

    open = { select, close };
    document.body.append(box);
    render();
    input.focus({ preventScroll: true });
    watch.observe(select, { childList: true, subtree: true, characterData: true });
    document.addEventListener('pointerdown', outside, true);
    document.addEventListener('focusin', outside, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', place);
  }

  document.addEventListener(
    'mousedown',
    (e) => {
      if (e.button !== 0 || !isLong(e.target)) return;
      e.preventDefault();
      if (open?.select === e.target) open.close(true);
      else show(e.target, '');
    },
    true,
  );
  document.addEventListener(
    'keydown',
    (e) => {
      if (!isLong(e.target) || e.ctrlKey || e.metaKey || e.isComposing) return;
      const typed = e.key.length === 1 && e.key !== ' ' ? e.key : '';
      if (!typed && ![' ', 'F4', 'ArrowDown', 'ArrowUp'].includes(e.key)) return;
      e.preventDefault();
      e.stopPropagation();
      show(e.target, typed);
    },
    true,
  );
})();
