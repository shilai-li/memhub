// memhub web UI. Plain JS over the JSON API; no build step.
// Every change goes: build op → dry-run review (diff + lint) → explicit apply.
'use strict';

// Alphabetical by display name.
const AGENTS = ['antigravity', 'claude', 'codex', 'grok', 'hermes', 'opencode'];
const LABEL = { claude: 'Claude', codex: 'Codex', antigravity: 'Antigravity', grok: 'Grok', opencode: 'opencode', hermes: 'Hermes' };
const COLOR = { claude: 'var(--orange)', codex: 'var(--green)', antigravity: 'var(--teal)', grok: 'var(--blue)', opencode: 'var(--yellow)', hermes: 'var(--pink)' };
const SEV_RANK = { error: 3, warn: 2, info: 1 };
const BLOCKING = ['budget', 'privacy', 'secrets', 'format'];

const S = {
  view: 'entries',
  state: null,
  files: [],
  findings: [],
  sel: null,
  filter: { host: null, agent: null, chip: 'all', q: '' },
  drafts: {},           // entry id -> unsaved body (survives view switches)
  editing: false,
  pending: null,        // { req, report, kind }
  lintSev: null,
  hist: { host: null, path: null, commits: [], rev: null, detail: null },
  hosts: { drift: [] },
  hs: { q: '', items: [], error: null },
  themeHash: null,
};

// ── helpers ────────────────────────────────────────────────────────────────
const $ = (s) => document.querySelector(s);
const esc = (v) => String(v ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const safeHttpUrl = (u) => {
  if (typeof u !== 'string') return null;
  try {
    const parsed = new URL(u);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:' ? parsed.href : null;
  } catch {
    return null;
  }
};
const n = (x) => (x ?? 0).toLocaleString('en-US');
const icon = (d, size = 20, w = 2) => `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
const I = {
  edit: '<path d="M4 20h4L19 9l-4-4L4 16z"/><path d="M13.5 6.5l4 4"/>',
  diff: '<path d="M8 4v16M16 4v16"/><path d="M3 9h5M16 15h5"/>',
  copy: '<rect x="8" y="8" width="12" height="12" rx="2.5"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  trash: '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/>',
  up: '<path d="M12 19V5M6 11l6-6 6 6"/>',
  down: '<path d="M12 5v14M6 13l6 6 6-6"/>',
  star: '<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/>',
  rename: '<path d="M4 7V5h16v2M9 19h6M12 5v14"/>',
  check: '<path d="m5 12 5 5 9-10"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  refresh: '<path d="M20 12a8 8 0 1 1-2.3-5.6M20 4v5h-5"/>',
};

async function api(path, opts = {}) {
  const r = await fetch(path, { credentials: 'same-origin', headers: { 'Content-Type': 'application/json' }, ...opts });
  let body = null;
  try { body = await r.json(); } catch { body = null; }
  if (!r.ok) {
    const e = new Error((body && body.error) || `${r.status} ${r.statusText}`);
    e.kind = body && body.kind; e.status = r.status;
    throw e;
  }
  return body;
}
const post = (path, data) => api(path, { method: 'POST', body: JSON.stringify(data) });

let toastTimer = null;
function toast(msg, isErr = false, action = null) {
  const t = $('#toast');
  t.className = 'toast' + (isErr ? ' err' : '');
  t.innerHTML = `<span>${esc(msg)}</span>` + (action ? `<button class="btn sm" data-a="${esc(action.a)}">${esc(action.label)}</button>` : '');
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, isErr ? 9000 : 4000);
}
function fail(e) {
  if (e.kind === 'conflict') toast(`${e.message}. Rescan to load the current file.`, true, { a: 'rescan', label: 'Rescan' });
  else toast(e.message, true);
}

// ── data ───────────────────────────────────────────────────────────────────
async function loadAll() {
  const [st, en, li] = await Promise.all([api('/api/state'), api('/api/entries'), api('/api/lint')]);
  S.state = st; S.files = en.files; S.findings = li;
  if (S.sel && !entryById(S.sel)) S.sel = null;
  render();
}
function allEntries() {
  const out = [];
  for (const f of S.files) for (const x of f.entries) out.push({ file: f, e: x.entry, findings: x.findings });
  // Host order from the config, then agents alphabetically; files keep scan order (stable sort).
  const hosts = (S.state?.hosts || []).map((h) => h.name);
  return out.sort((a, b) => hosts.indexOf(a.e.host) - hosts.indexOf(b.e.host) || AGENTS.indexOf(a.e.agent) - AGENTS.indexOf(b.e.agent));
}
function entryById(id) { return allEntries().find((r) => r.e.id === id) || null; }
function fileOf(row) { return row.file; }

function visibleRows() {
  const { host, agent, chip, q } = S.filter;
  const terms = q.toLowerCase().split(/\s+/).filter(Boolean);
  return allEntries().filter((r) => {
    if (host && r.e.host !== host) return false;
    if (agent && r.e.agent !== agent) return false;
    if (chip === 'any' && r.findings.length === 0) return false;
    if (chip === 'unsaved' && !(r.e.id in S.drafts)) return false;
    if (!['all', 'any', 'unsaved'].includes(chip) && !r.findings.some((f) => f.rule === chip)) return false;
    if (terms.length) {
      const hay = `${r.e.title}\n${r.e.anchor}\n${r.e.rel_path}\n${r.e.body}`.toLowerCase();
      if (!terms.every((t) => hay.includes(t))) return false;
    }
    return true;
  });
}

// ── chrome ─────────────────────────────────────────────────────────────────
function renderNav() {
  const errs = S.findings.filter((f) => f.severity === 'error').length;
  const tabs = [
    ['entries', 'Entries', ''],
    ['lint', 'Lint', errs ? `<span class="count">${errs}</span>` : ''],
    ['history', 'History', ''],
    ['hosts', 'Hosts', ''],
  ];
  if (S.state && S.state.hindsight) tabs.push(['hindsight', 'Hindsight', '']);
  $('#nav').innerHTML = tabs.map(([k, l, extra]) => `<a href="#${k}" ${S.view === k ? 'aria-current="page"' : ''}>${l} ${extra}</a>`).join('');
  const drafts = Object.keys(S.drafts).length;
  const st = S.state;
  $('#pills').innerHTML =
    (drafts ? `<span class="pill warn"><span class="dot"></span>${drafts} UNSAVED</span>` : `<span class="pill ok"><span class="dot"></span>DRY-RUN FIRST</span>`) +
    (st ? `<span class="pill mono">${esc(st.host)} · v${esc(st.version)}</span>` : '');
  const keys = {
    entries: [['/', 'search'], ['j k', 'move'], ['e', 'edit'], ['d', 'review'], ['l', 'lint'], ['?', 'shortcuts']],
    lint: [['j k', 'move'], ['↵', 'open entry'], ['r', 'rescan'], ['esc', 'back']],
    history: [['j k', 'move'], ['esc', 'back']],
    hosts: [['r', 'rescan'], ['esc', 'back']],
    hindsight: [['/', 'search'], ['esc', 'back']],
  }[S.view] || [];
  const scanned = st && st.scanned_at ? new Date(st.scanned_at * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : '–';
  $('#keys').innerHTML = keys.map(([k, l]) => `<span><kbd>${k}</kbd>${l}</span>`).join('') + `<span>${allEntries().length} entries · scanned ${scanned}</span>`;
}

function render() {
  renderNav();
  const v = { entries: viewEntries, lint: viewLint, history: viewHistory, hosts: viewHosts, hindsight: viewHindsight }[S.view] || viewEntries;
  $('#view').innerHTML = v();
  const ta = $('#editor');
  if (ta && document.activeElement !== ta && S.focusEditor) { ta.focus(); S.focusEditor = false; }
}

// ── entries view ───────────────────────────────────────────────────────────
function viewEntries() {
  const rows = visibleRows();
  if (S.sel === null && rows.length) S.sel = rows[0].e.id;
  return `<div class="cols">${sidebar()}${list(rows)}<section class="right scroll tall" aria-label="Inspector">${inspector()}</section></div>`;
}

function sidebar() {
  const st = S.state || { hosts: [] };
  const hostRows = st.hosts.map((h) => {
    const cls = { local: 'ok', online: '', offline: 'err', timeout: 'warn', error: 'err', version_mismatch: 'warn' }[h.status] || '';
    const dot = { local: 'var(--green)', online: 'var(--green)', offline: 'var(--fg-dim)', timeout: 'var(--yellow)' }[h.status] || 'var(--red)';
    return `<button class="row" data-a="host" data-v="${esc(h.name)}" aria-pressed="${S.filter.host === h.name}" title="${esc(h.message || '')}">
      <span class="dot8" style="background:${dot}"></span><span class="grow">${esc(h.name)}</span><span class="pill ${cls}">${esc(h.status.replace('_', ' '))}</span></button>`;
  }).join('');
  const base = allEntries().filter((r) => !S.filter.host || r.e.host === S.filter.host);
  const agentRow = (key, name, color, count, initial) =>
    `<button class="row" data-a="agent" data-v="${key}" aria-pressed="${(S.filter.agent || '') === key}">
      <span class="ini" style="background:${color}">${initial}</span><span class="grow">${name}</span><span class="n">${count}</span></button>`;
  const agents = agentRow('', 'All agents', 'var(--t40)', base.length, '∗') +
    // Only agents that have files on the selected host (keep the selected one visible).
    AGENTS.map((a) => [a, base.filter((r) => r.e.agent === a).length])
      .filter(([a, c]) => c > 0 || S.filter.agent === a)
      .map(([a, c]) => agentRow(a, LABEL[a], COLOR[a], c, LABEL[a][0].toUpperCase())).join('');
  return `<aside class="side scroll tall" aria-label="Hosts and agents">
    <section class="pane box"><h2 class="h">Hosts</h2>${hostRows}</section>
    <section class="pane box"><h2 class="h">Agents</h2>${agents}</section>
    <button class="btn sm" data-a="new-memory">${icon(I.plus, 16)} New Claude memory</button>
  </aside>`;
}

// Character budget of a file (Hermes MEMORY.md / USER.md), shown where the file is.
function budgetBar(file, big = false) {
  if (!file.budget) return '';
  const pct = Math.min(100, Math.round((file.chars * 100) / file.budget));
  const color = file.chars > file.budget ? 'var(--red)' : pct >= 90 ? 'var(--yellow)' : 'var(--green)';
  const state = file.chars > file.budget ? `${n(file.chars - file.budget)} over` : `${n(file.budget - file.chars)} left`;
  return `<div style="display:flex;flex-direction:column;gap:6px;padding:${big ? '0' : '0 8px 6px'}">
    <span class="lbl" style="padding:0 2px"><span>Budget · ${esc(file.rel_path.split('/').pop())}</span><span style="color:${color};font-variant-numeric:tabular-nums">${n(file.chars)} / ${n(file.budget)} · ${state}</span></span>
    <span class="cap${big ? ' big' : ''}" role="img" aria-label="${pct} percent of budget"><span style="width:${pct}%;background:${color}"></span></span></div>`;
}

function list(rows) {
  // Chip counts follow the host and agent filters, like the list below them.
  const scope = allEntries().filter((r) => (!S.filter.host || r.e.host === S.filter.host) && (!S.filter.agent || r.e.agent === S.filter.agent));
  const counts = {};
  for (const r of scope) for (const f of r.findings) counts[f.rule] = (counts[f.rule] || 0) + 1;
  if (!['all', 'any', 'unsaved'].includes(S.filter.chip) && !(S.filter.chip in counts)) counts[S.filter.chip] = 0;
  const drafts = scope.filter((r) => r.e.id in S.drafts).length;
  const chipDefs = [['all', 'All', scope.length], ['any', 'Has findings', scope.filter((r) => r.findings.length).length]];
  if (drafts || S.filter.chip === 'unsaved') chipDefs.push(['unsaved', 'Unsaved', drafts]);
  for (const r of Object.keys(counts).sort()) chipDefs.push([r, r, counts[r]]);
  const chips = chipDefs.map(([k, l, c]) => `<button class="chip" data-a="chip" data-v="${esc(k)}" aria-pressed="${S.filter.chip === k}">${esc(l)} <span class="c">${c}</span></button>`).join('');
  const byFile = new Map();
  for (const r of rows) {
    const key = r.file.host + '\u0000' + r.file.rel_path;
    if (!byFile.has(key)) byFile.set(key, { file: r.file, rows: [] });
    byFile.get(key).rows.push(r);
  }
  const multi = (S.state?.hosts.length || 1) > 1;
  const groups = [...byFile.values()].map(({ file, rows }) => {
    const count = `${file.entries.length} ${file.entries.length === 1 ? 'entry' : 'entries'}`;
    const meta = file.budget ? count : `${n(file.chars)} ch · ${count}`;
    const items = rows.map((r) => {
      const pills = r.findings.map((f) => `<span class="pill tag ${f.severity === 'error' ? 'err' : f.severity === 'warn' ? 'warn' : 'info'}">${f.severity.toUpperCase()} · ${esc(f.rule)}</span>`).join('');
      return `<button class="entry" data-a="sel" data-v="${r.e.id}" aria-pressed="${S.sel === r.e.id}">
        <span class="l1">${r.e.id in S.drafts ? '<span class="unsaved" title="unsaved draft"></span>' : ''}<span class="t">${esc(r.e.title)}</span><span class="dim" style="font-size:11px">${n(r.e.chars)} ch</span></span>
        <span class="l2"><span class="a">${esc(r.e.anchor)}</span>${pills}</span></button>`;
    }).join('');
    return `<section><div class="group-h"><span class="dot8" style="background:${COLOR[file.agent]}"></span><b style="font-size:12px">${LABEL[file.agent]}</b>
      <span class="path">${multi ? esc(file.host) + ':' : ''}~/${esc(file.rel_path)}</span><span class="meta">${meta}</span></div>${budgetBar(file)}${items}</section>`;
  }).join('');
  return `<main class="pane mid scroll tall" aria-label="Entries"><div class="chips">${chips}</div>${groups || '<p class="empty">No entries match. Clear the search or pick another filter.</p>'}</main>`;
}

function findingCard(f) {
  const sev = f.severity;
  return `<div class="finding sev-${sev}"><span class="fi">!</span><span class="ft"><b>${sev.toUpperCase()} · ${esc(f.rule)}</b><span>${esc(f.message)}</span></span>
    <span class="pill">${f.blocks ? 'blocks new' : 'advisory'}</span></div>`;
}

// A MEMORY.md index can go when it is empty or no memory files remain beside it.
function indexDeletable(file) {
  const dir = file.rel_path.slice(0, file.rel_path.lastIndexOf('/'));
  const siblings = S.files.some((f) => f.host === file.host && f.kind !== 'index' && f.rel_path.startsWith(dir + '/'));
  return !(file.entries[0]?.entry.body || '').trim() || !siblings;
}

function inspector() {
  const row = S.sel && entryById(S.sel);
  if (!row) return `<p class="empty">Select an entry.</p>`;
  const { e, file } = row;
  const head = `<div class="card"><span class="ini big" style="background:${COLOR[e.agent]}">${LABEL[e.agent][0]}</span>
    <div style="flex:1;min-width:0;display:flex;flex-direction:column;gap:2px"><h1>${esc(e.title)}</h1><span class="sub">${LABEL[e.agent]} · ${esc(e.kind)} · ${esc(e.scope)} · ${esc(e.host)}</span></div>
    <span class="pill">${n(e.chars)} ch</span></div>`;
  if (S.editing) return head + editor(row);
  const isMem = file.adapter === 'claude_auto_memory' && file.kind !== 'index';
  const multiEntry = ['markdown_sections', 'hermes_memory'].includes(file.adapter);
  const idx = file.entries.findIndex((x) => x.entry.id === e.id);
  const tile = (a, ic, title, sub, cls = '', dis = false) => `<button class="tile ${cls}" data-a="${a}" ${dis ? 'disabled' : ''}><span class="ic">${icon(ic)}</span><span class="tx"><b>${title}</b><span>${sub}</span></span></button>`;
  const tiles = [
    tile('edit', I.edit, e.id in S.drafts ? 'Resume edit' : 'Edit', '<kbd>e</kbd>', 'primary'),
    tile('review', I.diff, 'Review', e.id in S.drafts ? '<kbd>d</kbd>draft vs disk' : '<kbd>d</kbd>no draft', '', !(e.id in S.drafts)),
    tile('copy', I.copy, 'Copy to', 'another agent'),
    multiEntry ? tile('add', I.plus, 'Add after', 'new entry') : '',
    multiEntry ? tile('move-up', I.up, 'Move up', '', '', idx <= 0) : '',
    multiEntry ? tile('move-down', I.down, 'Move down', '', '', idx >= file.entries.length - 1) : '',
    isMem ? tile('rename', I.rename, 'Rename', 'memory file') : '',
    tile('promote', I.star, 'Promote', S.state?.hindsight ? 'Hindsight / AGENTS.md' : 'to AGENTS.md'),
    file.kind !== 'index' ? tile('delete', I.trash, 'Delete', isMem ? 'file + index line' : 'entry', 'danger')
      : indexDeletable(file) ? tile('delete', I.trash, 'Delete', e.body.trim() ? 'unused index' : 'empty file', 'danger') : '',
  ].join('');
  const fileFindings = S.findings.filter((f) => f.host === e.host && f.rel_path === e.rel_path && !f.entry);
  const all = [...row.findings, ...fileFindings].sort((a, b) => SEV_RANK[b.severity] - SEV_RANK[a.severity]);
  const meta = [['Host', e.host], ['Anchor', e.anchor], ['Path', '~/' + e.rel_path], ['Modified', file.modified || '–'], ['File', file.budget ? `${n(file.chars)} / ${n(file.budget)} chars` : `${n(file.chars)} chars`], ['Entry id', e.id]];
  return head + `<div class="tiles">${tiles}</div>
    <dl class="meta">${meta.map(([k, v]) => `<div><dt>${k}</dt><dd>${esc(v)}</dd></div>`).join('')}</dl>
    ${budgetBar(file, true)}
    ${all.length ? all.map(findingCard).join('') : `<div class="note"><span style="color:var(--green)">${icon(I.check, 18, 2.4)}</span>No lint findings for this entry.</div>`}
    ${e.id in S.drafts ? `<div class="note" style="color:var(--yellow)">This entry has an unsaved draft. Press <kbd>e</kbd> to continue or <kbd>d</kbd> to review it.</div>` : ''}
    <span class="lbl"><span>Body</span><span>exact bytes on disk</span></span><pre class="body">${esc(e.body)}</pre>`;
}

function editor(row) {
  const { e, file } = row;
  const draft = S.drafts[e.id] ?? e.body;
  const len = [...draft].length;
  const fileAfter = file.chars - e.chars + len;
  let budget = '';
  if (file.budget) {
    const pct = Math.min(100, Math.round((fileAfter * 100) / file.budget));
    const color = fileAfter > file.budget ? 'var(--red)' : pct >= 90 ? 'var(--yellow)' : 'var(--green)';
    budget = `<div style="display:flex;flex-direction:column;gap:6px"><span class="lbl"><span>File budget · ${esc(file.rel_path.split('/').pop())}</span>
      <span id="budget-num" style="color:${color};font-variant-numeric:tabular-nums">${n(fileAfter)} / ${n(file.budget)} · ${fileAfter > file.budget ? n(fileAfter - file.budget) + ' over' : n(file.budget - fileAfter) + ' left'}</span></span>
      <span class="cap big" role="img" aria-label="${pct} percent of budget"><span id="budget-bar" style="width:${pct}%;background:${color}"></span></span>
      <span class="lbl" style="font-weight:400">Counted the way Hermes counts: all entries joined with “\\n§\\n”.</span></div>`;
  }
  const hermes = file.adapter === 'hermes_memory' ? `<div class="note">${icon(I.clock, 18)}Hermes reads memory when a session starts. This change takes effect in its next session.</div>` : '';
  return `<label class="field"><span class="lbl"><span>Body</span><span id="len" style="font-variant-numeric:tabular-nums">${n(len)} ch${len !== e.chars ? ` · ${len > e.chars ? '+' : ''}${len - e.chars}` : ''}</span></span>
    <textarea id="editor" class="editor" spellcheck="false">${esc(draft)}</textarea></label>${budget}${hermes}
    <div class="btns"><button class="btn primary" data-a="review">Review <kbd>ctrl ↵</kbd></button>
    <button class="btn" data-a="stop-edit">Keep draft</button><button class="btn ghost" data-a="discard">Discard <kbd>esc</kbd></button></div>`;
}

// ── review / apply ─────────────────────────────────────────────────────────
function diffHtml(d) {
  if (!d) return '<pre><span class="ctx">no change</span></pre>';
  return '<pre>' + d.split('\n').map((l) => {
    const c = l.startsWith('+++') || l.startsWith('---') ? 'ctx' : l.startsWith('+') ? 'add' : l.startsWith('-') ? 'del' : l.startsWith('@@') ? 'hunk' : 'ctx';
    return `<span class="${c}">${esc(l) || ' '}</span>`;
  }).join('') + '</pre>';
}

function reviewModal() {
  const { report, title } = S.pending;
  const files = report.files.map((f) => {
    const blocked = new Set(f.blocking.map((b) => b.rule));
    const checks = BLOCKING.map((r) => {
      const b = f.blocking.find((x) => x.rule === r);
      return `<li><span class="${b ? 'no' : 'ok'}">${b ? '!' : '✓'}</span><span><b>${r}</b><small>${b ? esc(b.message) : r === 'budget' && f.budget ? `${n(f.chars_after)} ≤ ${n(f.budget)}` : 'nothing new'}</small></span></li>`;
    }).join('');
    const advisory = f.findings.filter((x) => !blocked.has(x.rule) && x.severity !== 'info').slice(0, 6).map(findingCard).join('');
    const tag = f.created ? '<span class="pill ok">NEW FILE</span>' : f.deleted ? '<span class="pill err">DELETE FILE</span>' : '';
    return `<div style="display:flex;flex-direction:column;gap:10px">
      <div class="lbl" style="align-items:center"><span class="mono" style="color:var(--fg)">${esc(f.host)}:~/${esc(f.rel_path)}</span><span>${tag} ${n(f.chars_before)} → ${n(f.chars_after)} ch${f.budget ? ` / ${n(f.budget)}` : ''}</span></div>
      <div class="diff">${diffHtml(f.diff)}</div><ul class="checks">${checks}</ul>${advisory}
      ${f.note ? `<div class="note">${icon(I.clock, 18)}${esc(f.note)}</div>` : ''}</div>`;
  }).join('');
  const blocked = report.blocked;
  return `<div class="modal" role="dialog" aria-modal="true" aria-label="Review">
    <div style="display:flex;flex-wrap:wrap;align-items:center;gap:10px;padding:0 4px"><h2 style="margin:0;flex:1;font-size:16px">${esc(title || 'Review')}</h2>
      <span class="pill ${blocked ? 'err' : ''}">${blocked ? 'BLOCKED BY LINT' : 'DRY RUN · nothing written'}</span></div>
    ${files}
    <div class="btns"><button class="btn primary" data-a="apply" ${blocked ? 'disabled' : ''}>Apply change <kbd>ctrl ↵</kbd></button>
      <button class="btn" data-a="close-review">${S.editing ? 'Keep editing' : 'Back'}</button>
      <button class="btn ghost" data-a="cancel-review">${S.editing ? 'Discard' : 'Cancel'} <kbd>esc</kbd></button></div></div>`;
}

async function review(req, title) {
  try {
    const report = await post('/api/op', { ...req, apply: false });
    S.pending = { req, report, title };
    openModal(reviewModal());
  } catch (e) { fail(e); }
}

async function applyPending() {
  if (!S.pending || S.pending.report.blocked) return;
  const p = S.pending;
  try {
    const rep = p.req.op === 'revert'
      ? await post('/api/revert', { ...p.req.body, apply: true })
      : await post('/api/op', { ...p.req, apply: true });
    closeModal();
    if (p.req.id) delete S.drafts[p.req.id];
    S.editing = false; S.pending = null;
    toast(`Applied${rep.history && rep.history.length ? ' · history ' + rep.history.join(', ') : ''}`);
    await loadAll();
    if (p.after) p.after();
  } catch (e) { fail(e); }
}

// ── modals ─────────────────────────────────────────────────────────────────
function openModal(html) { const m = $('#modal'); m.innerHTML = html; m.hidden = false; const f = m.querySelector('input,textarea,select,button.primary'); if (f) f.focus(); }
function closeModal() { const m = $('#modal'); m.hidden = true; m.innerHTML = ''; }
function modalShell(title, body, okLabel, okAction) {
  return `<div class="modal small" role="dialog" aria-modal="true" aria-label="${esc(title)}"><h2 style="margin:0 4px;font-size:16px">${esc(title)}</h2>${body}
    <div class="btns" style="grid-template-columns:2fr 1fr"><button class="btn primary" data-a="${okAction}">${okLabel}</button><button class="btn ghost" data-a="close">Cancel <kbd>esc</kbd></button></div></div>`;
}
const val = (id) => ($('#' + id) || {}).value || '';

function confirmLeave(nextId) {
  openModal(modalShell('Unsaved changes', `<p style="margin:0 4px" class="dim">This entry has unsaved changes. Keep them as a draft (marked in the list) or discard them?</p>
    <div class="btns" style="grid-template-columns:1fr 1fr"><button class="btn" data-a="leave-keep" data-v="${nextId}">Keep draft</button><button class="btn ghost" data-a="leave-discard" data-v="${nextId}">Discard</button></div>`, 'Stay here', 'close'));
}

// ── lint view ──────────────────────────────────────────────────────────────
function viewLint() {
  const f = S.findings;
  const count = (s) => f.filter((x) => x.severity === s).length;
  const hosts = S.state?.hosts || [];
  const up = hosts.filter((h) => ['local', 'online', 'version_mismatch'].includes(h.status)).length;
  const down = hosts.filter((h) => !['local', 'online', 'version_mismatch'].includes(h.status)).map((h) => `${h.name} ${h.status}`).join(' · ');
  const stat = (num, label, note, color) => `<div class="stat"><span class="num" style="background:${color}">${num}</span><span style="display:flex;flex-direction:column;gap:2px"><b>${label}</b><span class="dim" style="font-size:12px">${esc(note)}</span></span></div>`;
  const rulesOf = (s) => [...new Set(f.filter((x) => x.severity === s).map((x) => x.rule))].join(', ') || 'none';
  const shown = f.filter((x) => !S.lintSev || (S.lintSev === 'blocks' ? x.blocks : x.severity === S.lintSev));
  const chip = (k, l, c) => `<button class="chip" data-a="lint-sev" data-v="${k}" aria-pressed="${(S.lintSev || '') === k}">${l} <span class="c">${c}</span></button>`;
  const rows = shown.map((x, i) => `<tr class="click" data-a="goto" data-v="${esc(x.entry || '')}" data-path="${esc(x.host + '\u0000' + x.rel_path)}" tabindex="0" data-i="${i}">
    <td><span class="pill tag ${x.severity === 'error' ? 'err' : x.severity === 'warn' ? 'warn' : 'info'}">${x.severity.toUpperCase()}</span></td>
    <td style="font-weight:600">${esc(x.rule)}</td><td>${esc(x.host)}</td>
    <td><span style="display:inline-flex;align-items:center;gap:6px"><span class="dot8" style="background:${COLOR[x.agent]}"></span>${LABEL[x.agent]}</span></td>
    <td class="mono" style="font-size:12px">~/${esc(x.rel_path)}${x.anchor ? ' › ' + esc(x.anchor) : ''}</td>
    <td>${esc(x.message)}</td><td><span class="pill ${x.blocks ? 'err' : ''}">${x.blocks ? 'blocks new' : 'advisory'}</span></td></tr>`).join('');
  return `<div style="display:flex;flex-direction:column;gap:14px">
    <div style="display:flex;flex-wrap:wrap;align-items:center;gap:10px;padding:0 4px"><h1 style="margin:0;flex:1;font-size:20px">Lint findings</h1>
      <span class="dim mono" style="font-size:11px">same as memhub lint --json</span><button class="btn sm" data-a="rescan">${icon(I.refresh, 16)} Rescan all hosts</button></div>
    <div class="stats">${stat(count('error'), 'Errors', rulesOf('error'), 'var(--red)')}${stat(count('warn'), 'Warnings', rulesOf('warn'), 'var(--yellow)')}${stat(count('info'), 'Info', rulesOf('info'), 'var(--teal)')}${stat(`${up}/${hosts.length}`, 'Hosts scanned', down || 'all reachable', 'var(--t60)')}</div>
    <div class="chips">${chip('', 'All', f.length)}${chip('error', 'error', count('error'))}${chip('warn', 'warn', count('warn'))}${chip('info', 'info', count('info'))}${chip('blocks', 'Blocks writes', f.filter((x) => x.blocks).length)}</div>
    <div class="pane" style="overflow-x:auto;padding:6px">${shown.length ? `<table class="grid"><thead><tr><th>Severity</th><th>Rule</th><th>Host</th><th>Agent</th><th>File › anchor</th><th>Reason</th><th>Writes</th></tr></thead><tbody>${rows}</tbody></table>` : '<p class="empty">No findings.</p>'}</div></div>`;
}

// ── history view ───────────────────────────────────────────────────────────
async function loadHistory() {
  const h = S.hist;
  h.host = h.host || S.state?.host;
  const q = new URLSearchParams({ host: h.host });
  if (h.path) q.set('path', h.path);
  try { h.commits = (await api('/api/history?' + q)).commits; } catch (e) { fail(e); h.commits = []; }
  if (h.rev && !h.commits.some((c) => c.rev === h.rev)) h.rev = null;
  if (!h.rev && h.commits.length) h.rev = h.commits[0].rev;
  await loadCommit();
}
async function loadCommit() {
  const h = S.hist;
  h.detail = null;
  const c = h.commits.find((x) => x.rev === h.rev);
  const path = h.path || (c && c.files[0] ? c.files[0].split('/').slice(1).join('/') : null);
  if (c && path) {
    try { h.detail = { ...(await api('/api/history/show?' + new URLSearchParams({ host: h.host, rev: h.rev, path }))), path, commit: c }; } catch (e) { fail(e); }
  }
  if (S.view === 'history') render();
}
function viewHistory() {
  const h = S.hist;
  const files = S.files.filter((f) => f.host === h.host);
  const fileRows = [`<button class="row" data-a="hist-file" data-v="" aria-pressed="${!h.path}"><span class="grow">All changes</span></button>`]
    .concat(files.map((f) => `<button class="row" data-a="hist-file" data-v="${esc(f.rel_path)}" aria-pressed="${h.path === f.rel_path}" style="min-height:44px">
      <span class="ini" style="background:${COLOR[f.agent]}">${LABEL[f.agent][0]}</span><span class="grow mono" style="font-size:12px;font-weight:400;white-space:normal;overflow-wrap:anywhere">${esc(f.rel_path)}</span></button>`)).join('');
  const hostSel = (S.state?.hosts || []).length > 1 ? `<label class="field" style="padding:0 8px 8px"><span class="sr">Host</span><select data-a="hist-host">${S.state.hosts.map((x) => `<option ${x.name === h.host ? 'selected' : ''}>${esc(x.name)}</option>`).join('')}</select></label>` : '';
  const tagOf = (m) => m.startsWith('before:') ? ['BEFORE', ''] : m.startsWith('baseline') ? ['BASELINE', 'info'] : m.startsWith('revert') ? ['REVERT', 'warn'] : ['AFTER', 'ok'];
  const commits = h.commits.map((c) => { const [t, cls] = tagOf(c.message); return `<button class="row" data-a="hist-rev" data-v="${c.rev}" aria-pressed="${h.rev === c.rev}" style="min-height:52px">
    <span style="flex:1;min-width:0;display:flex;flex-direction:column;gap:2px"><span style="font-weight:600;overflow-wrap:anywhere">${esc(c.message.replace(/^before: /, ''))}</span><span class="dim" style="font-size:11px"><span class="mono">${c.rev}</span> · ${esc(c.date.replace('T', ' ').slice(0, 16))}</span></span>
    <span class="pill tag ${cls}">${t}</span></button>`; }).join('');
  const d = h.detail;
  const detail = d ? `<div class="card"><div style="flex:1;min-width:0"><h2 style="font-size:16px">${esc(d.commit.message)}</h2><span class="sub"><span class="mono">${d.commit.rev}</span> · ${esc(d.commit.date)} · ~/${esc(d.path)}</span></div></div>
    <div class="diff">${diffHtml(d.patch)}</div>
    <div class="note">${icon(I.refresh, 18)}Restoring is a new change: it opens in Review, passes the same lint and write steps, then adds its own commit.</div>
    <div class="btns" style="grid-template-columns:1fr"><button class="btn primary" data-a="restore">Restore ~/${esc(d.path)} to this version…</button></div>`
    : `<p class="empty">${h.commits.length ? 'Select a commit that touches one file.' : 'No history yet. memhub records history on the first scan and on every apply.'}</p>`;
  return `<div class="cols"><aside class="pane box side scroll tall" style="flex:1 1 260px"><h2 class="h">Files</h2>${hostSel}${fileRows}</aside>
    <section class="pane box scroll tall" style="flex:999 1 340px;min-width:0"><h2 class="h">Timeline${h.path ? ' · ' + esc(h.path.split('/').pop()) : ''}</h2>${commits || '<p class="empty">No commits.</p>'}</section>
    <section class="right scroll tall">${detail}</section></div>`;
}

// ── hosts view ─────────────────────────────────────────────────────────────
async function loadDrift() { try { S.hosts.drift = (await api('/api/drift')).drift; } catch (e) { fail(e); } if (S.view === 'hosts') render(); }
function viewHosts() {
  const hosts = (S.state?.hosts || []).map((h) => {
    const color = { local: 'var(--green)', online: 'var(--green)', offline: 'var(--fg-dim)', timeout: 'var(--yellow)', version_mismatch: 'var(--yellow)' }[h.status] || 'var(--red)';
    return `<div class="stat"><span class="num" style="background:${color};font-size:13px">${esc(h.status === 'version_mismatch' ? 'ver' : h.status.slice(0, 4))}</span>
      <span style="display:flex;flex-direction:column;gap:2px;min-width:0"><b>${esc(h.name)}</b><span class="dim" style="font-size:12px">${h.version ? 'memhub ' + esc(h.version) + ' · ' : ''}${n(h.entries)} entries</span>${h.message ? `<span class="dim" style="font-size:12px;overflow-wrap:anywhere">${esc(h.message)}</span>` : ''}</span></div>`;
  }).join('');
  const missing = (S.state?.missing || []).map((m) => `<li><span class="mono">${esc(m.host)}:${esc(m.path)}</span> <span class="dim">not present</span></li>`).join('');
  const errors = (S.state?.errors || []).map((m) => `<li><span class="mono">${esc(m.host)}:${esc(m.path)}</span> <span style="color:var(--red)">${esc(m.error)}</span></li>`).join('');
  const drift = S.hosts.drift.map((x) => `<div class="pane" style="padding:12px;display:flex;flex-direction:column;gap:8px">
    <div class="lbl"><span class="mono" style="color:var(--fg)">${esc(x.finding.host)}:~/${esc(x.finding.rel_path)} › ${esc(x.finding.anchor || '')}</span><span>${esc(x.finding.message)}</span></div>
    <div class="diff">${diffHtml(x.diff)}</div></div>`).join('');
  return `<div style="display:flex;flex-direction:column;gap:14px">
    <div style="display:flex;align-items:center;gap:10px;padding:0 4px"><h1 style="margin:0;flex:1;font-size:20px">Hosts</h1><button class="btn sm" data-a="rescan">${icon(I.refresh, 16)} Rescan</button></div>
    <div class="stats">${hosts}</div>
    <h2 class="h" style="margin-top:6px">Drift between hosts</h2>${drift || '<p class="dim" style="margin:0 8px">No drift: entries with the same file and anchor match on every host that has them.</p>'}
    ${missing ? `<h2 class="h">Expected files not present</h2><ul style="margin:0">${missing}</ul>` : ''}
    ${errors ? `<h2 class="h">Unreadable files</h2><ul style="margin:0">${errors}</ul>` : ''}</div>`;
}

// ── hindsight view ─────────────────────────────────────────────────────────
async function loadHindsight() {
  try { S.hs.items = (await api('/api/hindsight?' + new URLSearchParams({ q: S.hs.q }))).memories; S.hs.error = null; }
  catch (e) { S.hs.error = e.message; S.hs.items = []; }
  if (S.view === 'hindsight') render();
}
function viewHindsight() {
  const h = S.state?.hindsight;
  const cpUrl = safeHttpUrl(h?.control_plane_url);
  const items = S.hs.items.map((m) => `<div class="pane" style="padding:12px 14px;display:flex;flex-direction:column;gap:6px">
    <div class="lbl"><span class="mono">${esc(m.id || '')}</span><span>${esc(m.created || '')}</span></div><div style="white-space:pre-wrap">${esc(m.text)}</div>
    ${m.tags.length ? `<div class="chips">${m.tags.map((t) => `<span class="pill">${esc(t)}</span>`).join('')}</div>` : ''}</div>`).join('');
  return `<div style="display:flex;flex-direction:column;gap:14px">
    <div style="display:flex;flex-wrap:wrap;align-items:center;gap:10px;padding:0 4px"><h1 style="margin:0;flex:1;font-size:20px">Hindsight · ${esc(h?.bank || '')}</h1>
      ${cpUrl ? `<a class="btn sm" href="${esc(cpUrl)}" target="_blank" rel="noopener noreferrer">Open Control Plane</a>` : ''}</div>
    <form class="search" data-a="hs-search" style="flex:none"><input id="hsq" value="${esc(S.hs.q)}" placeholder="Recall from Hindsight (empty = recent)"><button class="btn sm" type="submit">Search</button></form>
    ${S.hs.error ? `<div class="finding sev-error"><span class="fi">!</span><span class="ft"><b>Hindsight</b><span>${esc(S.hs.error)}</span></span></div>` : ''}
    ${items || '<p class="empty">No memories.</p>'}
    <p class="dim" style="margin:0 4px">memhub only reads Hindsight and sends reviewed drafts. Curate and edit memories in the Control Plane.</p></div>`;
}

// ── actions ────────────────────────────────────────────────────────────────
function selectEntry(id) {
  if (S.editing && S.sel && S.sel !== id) {
    const row = entryById(S.sel);
    if (row && S.drafts[S.sel] !== undefined && S.drafts[S.sel] !== row.e.body) return confirmLeave(id);
    delete S.drafts[S.sel];
    S.editing = false;
  }
  S.sel = id;
  render();
  const el = document.querySelector(`.entry[data-v="${CSS.escape(id)}"]`);
  if (el) el.scrollIntoView({ block: 'nearest' });
}
function startEdit() {
  const row = S.sel && entryById(S.sel);
  if (!row) return;
  if (S.drafts[row.e.id] === undefined) S.drafts[row.e.id] = row.e.body;
  S.editing = true; S.focusEditor = true;
  if (S.view !== 'entries') go('entries'); else render();
}
function reviewDraft() {
  const row = S.sel && entryById(S.sel);
  if (!row) return;
  const body = S.drafts[row.e.id];
  if (body === undefined) return toast('No unsaved changes for this entry.');
  if (body === row.e.body) return toast('The draft matches the file on disk.');
  review({ op: 'replace', id: row.e.id, body }, `Review · ${row.e.title}`);
}
function discardDraft() {
  if (S.sel) delete S.drafts[S.sel];
  S.editing = false;
  render();
}
function moveBy(delta) {
  const row = entryById(S.sel); if (!row) return;
  const ids = row.file.entries.map((x) => x.entry.id);
  const i = ids.indexOf(row.e.id);
  const j = i + delta;
  if (j < 0 || j >= ids.length) return;
  const rest = ids.filter((x) => x !== row.e.id);
  const after = j === 0 ? '^' : rest[j - 1];
  review({ op: 'move', id: row.e.id, after }, `Move · ${row.e.title}`);
}
function go(view) {
  if (location.hash !== '#' + view) location.hash = view;
  else onHash();
}
function onHash() {
  const v = (location.hash || '#entries').slice(1);
  S.view = ['entries', 'lint', 'history', 'hosts', 'hindsight'].includes(v) ? v : 'entries';
  render();
  if (S.view === 'history') loadHistory();
  if (S.view === 'hosts') loadDrift();
  if (S.view === 'hindsight') loadHindsight();
}

const ACTIONS = {
  host: (v) => { S.filter.host = S.filter.host === v ? null : v; render(); },
  agent: (v) => { S.filter.agent = v || null; render(); },
  chip: (v) => { S.filter.chip = v; render(); },
  sel: (v) => selectEntry(v),
  edit: startEdit,
  review: () => { const ta = $('#editor'); if (ta) S.drafts[S.sel] = ta.value; reviewDraft(); },
  'stop-edit': () => { const ta = $('#editor'); if (ta) S.drafts[S.sel] = ta.value; S.editing = false; render(); },
  discard: discardDraft,
  apply: applyPending,
  'close-review': () => { S.pending = null; closeModal(); if (S.editing) S.focusEditor = true; render(); },
  'cancel-review': () => { S.pending = null; closeModal(); if (S.editing) discardDraft(); },
  close: closeModal,
  rescan: async () => { toast('Rescanning…'); try { await post('/api/rescan', {}); await loadAll(); toast('Rescanned.'); } catch (e) { fail(e); } },
  'leave-keep': (v) => { const ta = $('#editor'); if (ta) S.drafts[S.sel] = ta.value; S.editing = false; closeModal(); S.sel = v; render(); },
  'leave-discard': (v) => { delete S.drafts[S.sel]; S.editing = false; closeModal(); S.sel = v; render(); },
  copy: () => {
    const row = entryById(S.sel); if (!row) return;
    const hosts = (S.state?.hosts || []).filter((h) => ['local', 'online'].includes(h.status));
    openModal(modalShell('Copy to another agent', `<p class="dim" style="margin:0 4px">“${esc(row.e.title)}” is added as a new entry at the end of the agent's main file. Headings are adjusted to the target's level.</p>
      <label class="field"><span class="lbl">Agent</span><select id="copy-agent">${AGENTS.filter((a) => a !== row.e.agent).map((a) => `<option value="${a}">${LABEL[a]}</option>`).join('')}</select></label>
      ${hosts.length > 1 ? `<label class="field"><span class="lbl">Host</span><select id="copy-host">${hosts.map((h) => `<option ${h.name === row.e.host ? 'selected' : ''}>${esc(h.name)}</option>`).join('')}</select></label>` : ''}`, 'Review', 'copy-go'));
  },
  'copy-go': () => { const row = entryById(S.sel); closeModal(); review({ op: 'copy', id: row.e.id, to_agent: val('copy-agent'), to_host: val('copy-host') || null }, `Copy · ${row.e.title}`); },
  add: () => {
    openModal(modalShell('Add an entry after this one', `<label class="field"><span class="lbl">Body</span><textarea id="add-body" spellcheck="false" placeholder="## Heading&#10;&#10;- rule"></textarea></label>`, 'Review', 'add-go'));
  },
  'add-go': () => { const row = entryById(S.sel); const body = val('add-body'); closeModal(); if (body.trim()) review({ op: 'insert', file_host: row.file.host, rel_path: row.file.rel_path, after: row.e.id, body }, 'Add entry'); },
  'move-up': () => moveBy(-1),
  'move-down': () => moveBy(1),
  delete: () => { const row = entryById(S.sel); if (row) review({ op: 'delete', id: row.e.id }, `Delete · ${row.e.title}`); },
  rename: () => {
    const row = entryById(S.sel);
    openModal(modalShell('Rename memory file', `<label class="field"><span class="lbl">New name (letters, digits, - and _)</span><input id="rn" value="${esc(row.e.anchor.replace(/\.md$/, ''))}"></label>
      <p class="dim" style="margin:0 4px">The frontmatter name and the MEMORY.md link are updated in the same change.</p>`, 'Review', 'rename-go'));
  },
  'rename-go': () => { const row = entryById(S.sel); const v = val('rn').trim(); closeModal(); review({ op: 'memory_rename', id: row.e.id, new_name: v }, 'Rename memory'); },
  promote: () => {
    const row = entryById(S.sel);
    const hs = S.state?.hindsight;
    openModal(modalShell('Promote entry', `${hs ? `<div class="tiles"><button class="tile primary" data-a="promote-hs"><span class="ic">${icon(I.star)}</span><span class="tx"><b>Hindsight draft</b><span>review before retain</span></span></button></div>` : ''}
      <label class="field"><span class="lbl">Project folder for AGENTS.md</span><input id="pd" value="" placeholder="~/path/to/project"></label>
      <label class="check"><input type="checkbox" id="pd-rm"> Remove the original entry in the same change</label>
      <p class="dim" style="margin:0 4px">“${esc(row.e.title)}” becomes a section of that project's AGENTS.md.</p>`, 'Review AGENTS.md change', 'promote-md'));
  },
  'promote-md': () => { const row = entryById(S.sel); const dir = val('pd').trim(); if (!dir) { toast('Enter a project folder path.', true); return; } const rm = $('#pd-rm').checked; closeModal(); review({ op: 'promote_agents_md', id: row.e.id, project_dir: dir, remove_original: rm }, 'Promote to AGENTS.md'); },
  'promote-hs': async () => {
    const row = entryById(S.sel);
    try {
      const d = await post('/api/hindsight/draft', { id: row.e.id });
      S.hsDraft = d;
      const f = (k, label, area) => `<label class="field"><span class="lbl">${label}</span>${area ? `<textarea id="hd-${k}">${esc(d[k])}</textarea>` : `<input id="hd-${k}" value="${esc(d[k])}">`}</label>`;
      openModal(modalShell('Hindsight draft', `${f('symptom', 'Symptom')}${f('cause', 'Cause')}${f('fix', 'Fix', true)}${f('verified', 'Verified')}${f('status', 'Status')}
        <label class="field"><span class="lbl">Tags (comma separated)</span><input id="hd-tags" value="${esc(d.tags.join(', '))}"></label>
        <label class="check"><input type="checkbox" id="hd-rm"> Then remove the original entry (reviewed write)</label>
        <p class="dim" style="margin:0 4px">Nothing is sent until you press Retain.</p>`, 'Retain in Hindsight', 'promote-hs-go'));
    } catch (e) { fail(e); }
  },
  'promote-hs-go': async () => {
    const d = { ...S.hsDraft };
    for (const k of ['symptom', 'cause', 'fix', 'verified', 'status']) d[k] = val('hd-' + k);
    d.tags = val('hd-tags').split(',').map((s) => s.trim()).filter(Boolean);
    const rm = $('#hd-rm').checked ? S.sel : null;
    try { await post('/api/hindsight/retain', { draft: d, confirm: true, remove_original: rm }); closeModal(); toast('Retained in Hindsight.'); if (rm) await loadAll(); } catch (e) { fail(e); }
  },
  'new-memory': () => {
    const dirs = [...new Set(S.files.filter((f) => f.adapter === 'claude_auto_memory' && f.host === S.state.host).map((f) => f.rel_path.split('/')[2]))];
    openModal(modalShell('New Claude memory', `<label class="field"><span class="lbl">Project</span><select id="nm-p">${dirs.map((d) => `<option>${esc(d)}</option>`).join('')}</select></label>
      <label class="field"><span class="lbl">File name</span><input id="nm-n" placeholder="prefer-system-settings"></label>
      <label class="field"><span class="lbl">Title (index link)</span><input id="nm-t"></label>
      <label class="field"><span class="lbl">Description (one line)</span><input id="nm-d"></label>
      <label class="field"><span class="lbl">Type</span><select id="nm-y"><option>project</option><option>feedback</option><option>user</option><option>reference</option></select></label>
      <label class="field"><span class="lbl">Body</span><textarea id="nm-b"></textarea></label>`, 'Review', 'new-memory-go'));
  },
  'new-memory-go': () => {
    const req = { op: 'memory_new', project: val('nm-p'), name: val('nm-n').trim(), title: val('nm-t').trim() || val('nm-n').trim(), description: val('nm-d').trim(), mem_type: val('nm-y'), body: val('nm-b') };
    closeModal(); review(req, 'New memory');
  },
  'lint-sev': (v) => { S.lintSev = v || null; render(); },
  goto: (v, el) => {
    if (v) { S.sel = v; S.filter = { host: null, agent: null, chip: 'all', q: '' }; $('#q').value = ''; go('entries'); return; }
    const [host, rel] = el.dataset.path.split('\u0000');
    const f = S.files.find((x) => x.host === host && x.rel_path === rel);
    if (f && f.entries[0]) { S.sel = f.entries[0].entry.id; go('entries'); }
  },
  'hist-file': (v) => { S.hist.path = v || null; S.hist.rev = null; loadHistory(); },
  'hist-rev': (v) => { S.hist.rev = v; loadCommit(); },
  restore: async () => {
    const d = S.hist.detail; if (!d) return;
    const body = { rev: d.commit.rev, path: d.path, host: S.hist.host };
    try {
      const report = await post('/api/revert', { ...body, apply: false });
      S.pending = { req: { op: 'revert', body }, report, title: `Restore ~/${d.path} to ${d.commit.rev}`, after: () => loadHistory() };
      openModal(reviewModal());
    } catch (e) { fail(e); }
  },
};

document.addEventListener('click', (ev) => {
  const el = ev.target.closest('[data-a]');
  if (!el || el.tagName === 'FORM' || el.tagName === 'SELECT') return;
  const fn = ACTIONS[el.dataset.a];
  if (fn) { ev.preventDefault(); fn(el.dataset.v, el); }
});
document.addEventListener('change', (ev) => {
  if (ev.target.dataset.a === 'hist-host') { S.hist.host = ev.target.value; S.hist.path = null; S.hist.rev = null; loadHistory(); }
});
document.addEventListener('submit', (ev) => {
  if (ev.target.dataset.a === 'hs-search') { ev.preventDefault(); S.hs.q = val('hsq'); loadHindsight(); }
});
document.addEventListener('input', (ev) => {
  if (ev.target.id === 'q') { S.filter.q = ev.target.value; if (S.view !== 'entries') go('entries'); else { const pos = ev.target.selectionStart; render(); ev.target.focus(); ev.target.setSelectionRange(pos, pos); } }
  if (ev.target.id === 'editor') {
    S.drafts[S.sel] = ev.target.value;
    const row = entryById(S.sel); if (!row) return;
    const len = [...ev.target.value].length;
    const lenEl = $('#len'); if (lenEl) lenEl.textContent = `${n(len)} ch${len !== row.e.chars ? ` · ${len > row.e.chars ? '+' : ''}${len - row.e.chars}` : ''}`;
    if (row.file.budget) {
      const after = row.file.chars - row.e.chars + len;
      const pct = Math.min(100, Math.round((after * 100) / row.file.budget));
      const color = after > row.file.budget ? 'var(--red)' : pct >= 90 ? 'var(--yellow)' : 'var(--green)';
      const num = $('#budget-num'); const bar = $('#budget-bar');
      if (num) { num.textContent = `${n(after)} / ${n(row.file.budget)} · ${after > row.file.budget ? n(after - row.file.budget) + ' over' : n(row.file.budget - after) + ' left'}`; num.style.color = color; }
      if (bar) { bar.style.width = pct + '%'; bar.style.background = color; }
    }
    renderNav();
  }
});

document.addEventListener('keydown', (ev) => {
  const modalOpen = !$('#modal').hidden;
  const typing = ['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName);
  if (ev.key === 'Escape') {
    if (modalOpen) { if (S.pending) ACTIONS['cancel-review'](); else closeModal(); ev.preventDefault(); return; }
    if (S.editing) { const row = entryById(S.sel); if (row && S.drafts[S.sel] !== row.e.body) confirmLeave(S.sel); else discardDraft(); ev.preventDefault(); return; }
    if (typing) { document.activeElement.blur(); return; }
    if (S.view !== 'entries') go('entries');
    return;
  }
  if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey)) {
    ev.preventDefault();
    if (modalOpen && S.pending) applyPending();
    else if (S.editing) ACTIONS.review();
    return;
  }
  if (typing || modalOpen || ev.ctrlKey || ev.metaKey || ev.altKey) return;
  const k = ev.key;
  if (k === '/') { ev.preventDefault(); $('#q').focus(); return; }
  if (k === '?') { showHelp(); return; }
  if (k === 'l') { go('lint'); return; }
  if (k === 'r' && ['lint', 'hosts'].includes(S.view)) { ACTIONS.rescan(); return; }
  if (S.view === 'entries') {
    if (k === 'j' || k === 'k') {
      const rows = visibleRows(); if (!rows.length) return;
      const i = rows.findIndex((r) => r.e.id === S.sel);
      const j = Math.max(0, Math.min(rows.length - 1, i + (k === 'j' ? 1 : -1)));
      selectEntry(rows[j].e.id);
    } else if (k === 'e') { ev.preventDefault(); startEdit(); }
    else if (k === 'd') reviewDraft();
  } else if ((k === 'j' || k === 'k') && S.view === 'lint') {
    const trs = [...document.querySelectorAll('tr.click')]; if (!trs.length) return;
    const i = trs.indexOf(document.activeElement);
    trs[Math.max(0, Math.min(trs.length - 1, i + (k === 'j' ? 1 : -1)))].focus();
  } else if (k === 'Enter' && document.activeElement?.matches('tr.click')) {
    ACTIONS.goto(document.activeElement.dataset.v, document.activeElement);
  }
});

function showHelp() {
  const keys = [['/', 'search'], ['j / k', 'next / previous entry'], ['e', 'edit the selected entry'], ['d', 'review the draft against disk'], ['Ctrl+Enter', 'review, then apply'], ['l', 'lint view'], ['r', 'rescan (lint, hosts)'], ['?', 'this help'], ['Esc', 'cancel / close']];
  openModal(modalShell('Keyboard shortcuts', `<table class="help">${keys.map(([k, d]) => `<tr><td><kbd>${k}</kbd></td><td>${d}</td></tr>`).join('')}</table>`, 'Close', 'close'));
}

// ── theme ──────────────────────────────────────────────────────────────────
async function syncTheme() {
  try {
    const t = await api('/api/theme');
    if (t.hash === S.themeHash) return;
    S.themeHash = t.hash;
    const root = document.documentElement;
    root.dataset.mode = t.mode || 'dark';
    for (const [k, v] of Object.entries(t.vars || {})) root.style.setProperty(k, v);
    if (t.vars && t.vars['--bg-deep'] === undefined && t.vars['--bg-dark']) root.style.setProperty('--bg-deep', t.vars['--bg-dark']);
  } catch { /* keep current colours */ }
}

window.addEventListener('hashchange', onHash);
window.addEventListener('beforeunload', (ev) => { if (Object.keys(S.drafts).some((id) => { const r = entryById(id); return r && S.drafts[id] !== r.e.body; })) { ev.preventDefault(); } });
(async () => {
  await syncTheme();
  setInterval(syncTheme, 5000);
  try { await loadAll(); } catch (e) { fail(e); }
  onHash();
})();
