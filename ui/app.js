'use strict';
const { invoke } = window.__TAURI__.core;
const $ = id => document.getElementById(id);
const app = $('app'), board = $('board'), world = $('world'), inp = $('inp');
const W = 252, GAP = 24, HEAD = 52, ITEM_W = W - 16, IDLE_MS = 3000;
const KIND = {
  단어: '<circle cx="8" cy="8" r="2.500" fill="currentColor" stroke="none"/>',
  문장: '<path d="M2.500 5h11M2.500 8h11M2.500 11h6"/>',
  질문: '<path d="M5.500 6a2.500 2.500 0 1 1 3.700 2.200c-.8.4-1.200.9-1.200 1.600M8 12.500v.01"/>',
  메모: '<path d="M3.500 8.500 6.500 11.500 12.500 4.500"/>',
};
const X = '<svg class="ic" viewBox="0 0 20 20" aria-hidden="true"><path d="M5 5l10 10M15 5 5 15"/></svg>';

/* ---------- 상태 ---------- */
let state = { title: '새 보드', skin: 'studio', groups: [], pending: [] };
let view = { x: 0, y: 0, k: 1 }, history = [], timer = 0, toastTimer = 0;
let busy = null;    // AI를 기다리는 동안 { count, ids }
let failed = null;  // 마지막 호출이 실패했으면 { text, retry }
// 한 번 보냈거나 되돌려 놓은 글. 이런 글만 남았을 때는 저절로 AI를 부르지 않는다.
const tried = new Set();
const conf = { when: 'auto', ai: 'Claude Code' };
const pos = new Map(), els = new Map();
const uid = p => p + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
const kindOf = s => /[?？]$|(까|나요|는가|는지|을지|ㄹ지)$/.test(s) ? '질문' : /(다|요|죠|자|네)[.!]?$/.test(s) && !/(필요|중요|개요)$/.test(s) && /\s/.test(s) ? '문장' : /\s/.test(s) && s.length > 9 ? '메모' : '단어';
const newItem = text => ({ id: uid('i'), text, pinned: false });
const allItems = () => state.groups.flatMap(g => g.items);
const groupOf = id => state.groups.find(g => g.items.some(i => i.id === id));
// WebKit은 한글을 확정하는 Enter의 isComposing을 false로 주므로 keyCode도 본다.
const composing = e => e.isComposing || e.keyCode === 229;

function newGroup(name, more) {
  const used = [1, 2, 3, 4, 5, 6].map(c => [state.groups.filter(g => g.color === c).length, c]).sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  return Object.assign({ id: uid('g'), name, human: false, color: used[0][1], x: null, y: null, side: 0, items: [] }, more);
}
// 글을 빈 곳에 놓아 만든 그룹의 이름. AI에 맡기기로 하면 이 함수만 바꾼다.
function nameFor(item) {
  const text = item.text.replace(/[?.!]$/, '');
  return text.length > 11 ? text.split(' ').slice(0, 2).join(' ') : text;
}
function save() { history.push(JSON.stringify(state)); if (history.length > 60) history.shift(); }
function undo() {
  if (!history.length) return;
  clearTimeout(timer); state = JSON.parse(history.pop()); failed = null;
  state.pending.forEach(i => tried.add(i.id));
  render(); say('되돌렸습니다');
}

/* ---------- 저장 ---------- */
let canSave = false, lastSaved = '', saving = Promise.resolve();
const toFile = () => ({
  title: state.title, skin: state.skin,
  groups: state.groups.map(g => ({
    id: g.id, name: g.name, named_by: g.human ? 'human' : 'ai', color: g.color,
    note: { x: g.x, y: g.y }, map: { side: g.side },
    items: g.items.map(({ id, text, pinned }) => ({ id, text, pinned })),
  })),
  pending: state.pending.map(({ id, text }) => ({ id, text })),
});
const fromFile = f => ({
  title: f.title, skin: f.skin,
  groups: f.groups.map(g => ({ id: g.id, name: g.name, human: g.named_by === 'human', color: g.color, x: g.note.x, y: g.note.y, side: g.map.side, items: g.items })),
  pending: f.pending.map(i => ({ ...i, pinned: false })),
});
function persist() {
  if (!canSave) return;
  const data = toFile(), text = JSON.stringify(data);
  if (text === lastSaved) return;
  lastSaved = text;
  // 앞의 저장이 끝난 뒤 저장해야 옛 내용이 새 내용을 덮지 않는다.
  saving = saving.then(() => invoke('save_board', { board: data })).catch(e => { lastSaved = ''; say(`저장하지 못했습니다. ${e}`, 15000); });
}
function saveSettings() { invoke('save_settings', { settings: conf }).catch(e => say(`설정을 저장하지 못했습니다. ${e}`, 15000)); }

/* ---------- 크기 재기 ---------- */
const heights = new Map();
const probe = Object.assign(document.createElement('div'), { className: 'item probe', innerHTML: '<span class="txt"></span>' });
probe.style.width = ITEM_W + 'px';
world.append(probe);
function heightOf(text) {
  if (!heights.has(text)) { probe.firstChild.textContent = text; heights.set(text, probe.offsetHeight); }
  return heights.get(text);
}

/* ---------- 배치 ---------- */
const hit = (a, b) => a.x < b.x + b.w + GAP && b.x < a.x + a.w + GAP && a.y < b.y + b.h + GAP && b.y < a.y + a.h + GAP;
function layoutNotes(fixed) {
  for (const g of state.groups) { g.w = W; g.h = Math.max(112, HEAD + 14 + g.items.reduce((s, i) => s + heightOf(i.text) + 2, 0)); }
  const cols = Math.min(5, Math.max(3, Math.floor((board.clientWidth - 60) / (W + GAP))));
  const placed = [];
  const push = g => { for (let o; (o = placed.find(p => hit(g, p)));) g.y = o.y + o.h + GAP; placed.push(g); };
  const known = state.groups.filter(g => g.x !== null).sort((a, b) => (b === fixed) - (a === fixed) || a.y - b.y);
  known.forEach(push);
  const x0 = known.length ? Math.min(...known.map(g => g.x)) : 0, y0 = known.length ? Math.min(...known.map(g => g.y)) : 0;
  for (const g of state.groups.filter(g => g.x === null)) {
    let best = null;
    for (let c = 0; c < cols; c++) {
      const x = x0 + c * (W + GAP);
      const y = placed.filter(p => p.x < x + W + GAP && x < p.x + p.w + GAP).reduce((m, p) => Math.max(m, p.y + p.h + GAP), y0);
      if (!best || y < best.y - 1) best = { x, y };
    }
    Object.assign(g, best); placed.push(g);
  }
  for (const g of state.groups) {
    pos.set(g.id, { x: g.x, y: g.y, w: g.w, h: g.h });
    let y = g.y + HEAD;
    for (const i of g.items) { const h = heightOf(i.text); pos.set(i.id, { x: g.x + 8, y, w: ITEM_W, h }); y += h + 2; }
  }
}

/* ---------- 그리기 ---------- */
function place(el, p) { el.style.transform = `translate(${p.x}px,${p.y}px)`; el.style.width = p.w + 'px'; }
function makeGroup(g) {
  const el = document.createElement('div');
  el.dataset.g = g.id;
  el.innerHTML = '<div class="g-title" tabindex="0" role="button"></div><button class="g-act" title="그룹 풀고 미분류로 보내기" aria-label="그룹 풀기">' + X + '</button>';
  return el;
}
function makeItem(i) {
  const el = document.createElement('div');
  el.dataset.i = i.id; el.tabIndex = 0;
  el.innerHTML = '<svg class="ic kind" viewBox="0 0 16 16" aria-hidden="true"></svg><span class="txt"></span><button class="del" title="지우기" aria-label="지우기" tabindex="-1">' + X + '</button>';
  return el;
}
// from: 미분류에서 날아올 글의 처음 자리. fixed: 방금 놓아서 자리를 지킬 그룹.
function render({ from, fixed } = {}) {
  const live = new Set();
  layoutNotes(fixed);
  state.groups.forEach((g, n) => {
    live.add(g.id);
    let el = els.get(g.id); const fresh = !el;
    if (fresh) { el = makeGroup(g); els.set(g.id, el); world.append(el); }
    el.className = `group c${g.color}`;
    const t = el.firstChild;
    if (t.contentEditable !== 'plaintext-only') t.textContent = g.name;
    t.setAttribute('aria-label', `그룹 이름 ${g.name}, 눌러서 바꾸기`);
    el.style.zIndex = n * 2 + 1;
    const p = pos.get(g.id);
    if (fresh) { el.style.transition = 'none'; el.style.opacity = 0; }
    place(el, p); el.style.height = p.h + 'px';
    if (fresh) { void el.offsetWidth; el.style.transition = ''; el.style.opacity = 1; }
    for (const i of g.items) {
      live.add(i.id);
      let it = els.get(i.id); const born = !it;
      if (born) { it = makeItem(i); els.set(i.id, it); world.append(it); }
      it.className = `item c${g.color}`;
      const kind = kindOf(i.text);
      it.firstChild.innerHTML = KIND[kind];
      if (it.children[1].contentEditable !== 'plaintext-only') it.children[1].textContent = i.text;
      it.setAttribute('aria-label', `${kind}: ${i.text}`);
      it.style.zIndex = n * 2 + 2;
      const start = from && from.get(i.id);
      if (born && start) { it.style.transition = 'none'; place(it, { ...pos.get(i.id), ...start }); void it.offsetWidth; it.style.transition = ''; }
      place(it, pos.get(i.id));
    }
  });
  for (const [id, el] of els) if (!live.has(id)) { el.remove(); els.delete(id); }
  if (document.activeElement !== $('title')) $('title').value = state.title;
  $('empty').hidden = !!(state.groups.length || state.pending.length);
  $('undo').disabled = !history.length;
  renderDock();
  persist();
}
function renderDock() {
  const n = state.pending.length;
  $('again').disabled = !!busy || !state.groups.length;
  $('tray').hidden = !n && !busy && !failed;
  $('chips').replaceChildren(...state.pending.map(i => Object.assign(document.createElement('div'), { className: busy && busy.ids.has(i.id) ? 'chip sent' : 'chip', textContent: i.text })));
  $('chips').scrollTop = 1e5;
  const h = $('trayH');
  if (failed) {
    const other = conf.ai === 'Codex' ? 'Claude Code' : 'Codex';
    h.innerHTML = '<span class="bad"></span><span class="act"><button class="small" id="swap"></button></span>';
    h.firstChild.textContent = failed.text + (n ? ` 글 ${n}개는 여기 그대로 있습니다.` : ' 보드의 글은 그대로 있습니다.');
    $('swap').textContent = `${other}로 바꿔 정리`;
    $('swap').onclick = () => { const { retry } = failed; failed = null; conf.ai = other; showSettings(); saveSettings(); retry(); };
  } else {
    h.innerHTML = '<b></b><span></span>';
    h.children[0].textContent = busy ? `${conf.ai}가 묶는 중` : `미분류 ${n}`;
    h.children[1].textContent = busy ? `글 ${busy.count}개` : conf.when === 'auto' && hasUntried() ? '입력을 멈추면 3초 뒤 정리합니다' : '';
  }
  $('go').disabled = !n || !!busy; $('go').textContent = busy ? '묶는 중' : n ? `${n}개 정리하기` : '정리하기';
}
function say(text, ms = 3200) {
  $('live').textContent = text; $('toast').textContent = text; $('toast').hidden = false;
  clearTimeout(toastTimer); toastTimer = setTimeout(() => { $('toast').hidden = true; }, ms);
}

/* ---------- 화면 이동 ---------- */
function applyView(ease) {
  world.classList.toggle('ease', !!ease);
  world.style.transform = `translate(${view.x}px,${view.y}px) scale(${view.k})`;
  $('zPct').textContent = Math.round(view.k * 100) + '%';
}
function bounds() {
  const z = state.groups.map(g => pos.get(g.id));
  if (!z.length) return null;
  const x = Math.min(...z.map(r => r.x)), y = Math.min(...z.map(r => r.y));
  return { x, y, w: Math.max(...z.map(r => r.x + r.w)) - x, h: Math.max(...z.map(r => r.y + r.h)) - y };
}
const dockTop = () => $('dock').offsetHeight + 40;
function fit(ease = true) {
  const b = bounds(), bw = board.clientWidth, bh = board.clientHeight - dockTop();
  if (!b) { view = { x: bw / 2, y: bh / 2, k: 1 }; return applyView(ease); }
  const k = Math.max(.35, Math.min(1.1, (bw - 72) / b.w, (bh - 56) / b.h));
  view = { k, x: (bw - b.w * k) / 2 - b.x * k, y: Math.max(28, (bh - b.h * k) / 2) - b.y * k };
  applyView(ease);
}
function fitIfHidden() {
  const b = bounds(); if (!b) return;
  const l = b.x * view.k + view.x, t = b.y * view.k + view.y;
  if (l < 0 || t < 0 || l + b.w * view.k > board.clientWidth || t + b.h * view.k > board.clientHeight - dockTop()) fit();
}
function zoomAt(cx, cy, f, ease) {
  const k = Math.max(.25, Math.min(2.5, view.k * f));
  view.x = cx - (cx - view.x) * k / view.k; view.y = cy - (cy - view.y) * k / view.k; view.k = k; applyView(ease);
}
function toWorld(cx, cy) { const r = board.getBoundingClientRect(); return { x: (cx - r.left - view.x) / view.k, y: (cy - r.top - view.y) / view.k }; }

/* ---------- AI로 묶기 ---------- */
function add(text) {
  const lines = text.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
  if (!lines.length) return;
  save(); failed = null;
  for (const l of lines) state.pending.push(newItem(l));
  render(); schedule();
}
const hasUntried = () => state.pending.some(i => !tried.has(i.id));
function schedule() {
  clearTimeout(timer);
  if (busy || failed || !hasUntried()) return;
  if (conf.when === 'auto') timer = setTimeout(organize, IDLE_MS);
  if (conf.when === 'each') organize();
}
// 글을 AI에 한 번 보내고, 글 id마다 갈 곳 { gid } 또는 { name }을 돌려준다. 실패하면 null이다.
async function askAi(groups, items, retry) {
  const itemIds = new Map(), groupIds = new Map();
  const number = i => { const n = itemIds.size + 1; itemIds.set(n, i.id); return { id: n, text: i.text }; };
  const request = {
    groups: groups.map((g, n) => { groupIds.set(`g${n + 1}`, g.id); return { id: `g${n + 1}`, name: g.name, items: g.items.map(number) }; }),
    new_items: items.map(number),
  };
  const ids = new Set(items.map(i => i.id));
  busy = { count: items.length, ids }; failed = null; renderDock();
  let answer = null;
  try { answer = await invoke('ask_ai', { ai: conf.ai, request }); } catch (e) { failed = { text: String(e), retry }; }
  // 끄는 중에 보드를 다시 그리면 손에 든 글이 튄다.
  while (drag) await new Promise(r => setTimeout(r, 100));
  busy = null;
  if (!answer) { renderDock(); return null; }

  const targets = new Map();
  const aim = (numbers, target) => { for (const n of numbers) { const id = itemIds.get(n); if (ids.has(id) && !targets.has(id)) targets.set(id, target); } };
  for (const e of answer.to_existing) if (groupIds.has(e.group_id)) aim(e.item_ids, { gid: groupIds.get(e.group_id) });
  for (const e of answer.new_groups) {
    const name = e.name.replace(/\s+/g, ' ').trim() || '새 그룹', same = state.groups.find(g => g.name === name);
    aim(e.item_ids, same ? { gid: same.id } : { name });
  }
  return targets;
}
// 기다리는 동안 사람이 없앤 그룹이면 undefined다.
function targetGroup(target) {
  if (!target.gid) { const g = newGroup(target.name); state.groups.push(g); target.gid = g.id; }
  return state.groups.find(g => g.id === target.gid);
}
async function organize() {
  clearTimeout(timer);
  if (busy || !state.pending.length) return;
  const seen = new Set(allItems().map(i => i.text)), sent = [], doubles = [];
  for (const i of state.pending) { (seen.has(i.text) ? doubles : sent).push(i); seen.add(i.text); tried.add(i.id); }
  const targets = sent.length ? await askAi(state.groups, sent, organize) : new Map();
  if (!targets) return;

  // 늦게 온 답은 아직 미분류에 있는 글에만 쓴다. 그동안 되돌렸거나 옮긴 것은 건드리지 않는다.
  const from = new Map(), chips = [...$('chips').children];
  state.pending.forEach((i, n) => { const r = chips[n].getBoundingClientRect(); from.set(i.id, toWorld(r.left, r.top)); });
  save();
  let moved = 0, same = 0, left = 0;
  const take = id => { const n = state.pending.findIndex(i => i.id === id); return state.pending.splice(n, 1)[0]; };
  const waiting = id => state.pending.some(i => i.id === id);
  for (const { id } of sent) {
    if (!waiting(id)) continue;
    const g = targets.has(id) && targetGroup(targets.get(id));
    if (g) { g.items.push(take(id)); moved++; } else left++;
  }
  for (const { id, text } of doubles) {
    if (waiting(id) && [...allItems(), ...state.pending].some(i => i.id !== id && i.text === text)) { take(id); same++; }
  }
  if (!moved && !same) history.pop();
  render({ from }); fitIfHidden(); schedule();
  say(`글 ${moved}개를 묶었습니다` + (same ? `. 같은 글 ${same}개는 합쳤습니다` : '') + (left ? `. ${left}개는 미분류에 남았습니다` : ''));
}
async function regroup() {
  if (busy) return;
  clearTimeout(timer);
  const home = new Map(), loose = [];
  for (const g of state.groups) for (const i of g.items) if (!i.pinned) { home.set(i.id, g.id); loose.push(i); }
  if (!loose.length) { say('모두 직접 옮긴 글이라 다시 묶을 글이 없습니다'); return schedule(); }
  // 사람이 손댄 그룹만 갈 곳으로 알려 준다. 나머지는 AI가 처음부터 새로 묶는다.
  const kept = state.groups.map(g => ({ ...g, items: g.items.filter(i => i.pinned) })).filter(g => g.human || g.items.length);
  const targets = await askAi(kept, loose, regroup);
  if (!targets) return;

  // 기다리는 동안 사람이 옮기거나 지우거나 고친 글은 빼고, 보낼 때 그대로인 글만 옮긴다.
  let moves = loose.map(({ id, text }) => {
    const g = groupOf(id), item = g && g.items.find(i => i.id === id), target = targets.get(id);
    return target && g && g.id === home.get(id) && !item.pinned && item.text === text && target.gid !== g.id ? { item, g, target } : null;
  }).filter(Boolean);
  // 사람이 이름 지은 그룹이 비어 사라지게 되면 그 그룹의 글은 옮기지 않는다.
  // 한 그룹의 이동을 물리면 다른 그룹이 빌 수 있어, 더 없을 때까지 본다.
  const emptied = g => g.human && moves.filter(m => m.g === g).length === g.items.length && !moves.some(m => m.target.gid === g.id);
  for (let g; (g = state.groups.find(emptied));) moves = moves.filter(m => m.g !== g);
  save(); let moved = 0;
  for (const { item, g, target } of moves) {
    const to = targetGroup(target); if (!to) continue;
    g.items.splice(g.items.indexOf(item), 1); to.items.push(item); moved++;
  }
  state.groups = state.groups.filter(g => g.items.length);
  if (!moved) history.pop();
  const pinned = allItems().filter(i => i.pinned).length;
  render(); fitIfHidden(); schedule();
  say(`글 ${moved}개를 옮겼습니다` + (pinned ? `. 직접 옮긴 글 ${pinned}개는 그대로 두었습니다` : ''));
}

/* ---------- 끌어 옮기기 ---------- */
let drag = null;
const mark = Object.assign(document.createElement('div'), { className: 'mark', hidden: true });
const ghost = Object.assign(document.createElement('div'), { className: 'ghost', hidden: true, textContent: '여기에 놓으면 새 그룹' });
world.append(mark, ghost);
const inside = (r, p, pad = 0) => p.x >= r.x - pad && p.x <= r.x + r.w + pad && p.y >= r.y - pad && p.y <= r.y + r.h + pad;
board.addEventListener('pointerdown', e => {
  if (e.button || e.target.closest('button,[contenteditable=plaintext-only]')) return;
  if (document.activeElement && document.activeElement.isContentEditable) document.activeElement.blur();
  closePops();
  const it = e.target.closest('.item'), gr = e.target.closest('.group');
  drag = { type: it ? 'item' : gr ? 'group' : 'pan', el: it || gr, sx: e.clientX, sy: e.clientY, vx: view.x, vy: view.y, on: false, id: e.pointerId, title: !!e.target.closest('.g-title') };
  if (it) { const p = pos.get(it.dataset.i), w = toWorld(e.clientX, e.clientY); drag.dx = w.x - p.x; drag.dy = w.y - p.y; }
});
board.addEventListener('pointermove', e => {
  if (!drag || e.pointerId !== drag.id) return;
  const mx = e.clientX - drag.sx, my = e.clientY - drag.sy;
  if (!drag.on) { if (Math.hypot(mx, my) < 5) return; startDrag(); }
  if (drag.type === 'pan') { view.x = drag.vx + mx; view.y = drag.vy + my; return applyView(); }
  if (drag.type === 'group') {
    for (const id of drag.ids) { const p = pos.get(id); els.get(id).style.transform = `translate(${p.x + mx / view.k}px,${p.y + my / view.k}px)`; }
    return;
  }
  const w = toWorld(e.clientX, e.clientY);
  drag.el.style.transform = `translate(${w.x - drag.dx}px,${w.y - drag.dy}px)`;
  aimDrop(e, w);
});
function startDrag() {
  drag.on = true; board.setPointerCapture(drag.id);
  if (drag.type === 'pan') return board.classList.add('pan');
  drag.el.classList.add('drag');
  if (drag.type === 'item') { drag.el.style.zIndex = 9999; return; }
  const g = state.groups.find(o => o.id === drag.el.dataset.g);
  drag.ids = [g.id, ...g.items.map(i => i.id)];
  drag.ids.forEach((id, n) => { const el = els.get(id); el.classList.add('drag'); el.style.zIndex = 9990 + (n ? 1 : 0); });
}
// 놓을 곳을 정하고 표시한다.
function aimDrop(e, w) {
  const id = drag.el.dataset.i, under = document.elementFromPoint(e.clientX, e.clientY);
  drag.to = null; drag.back = !!(under && under.closest('.dock')); drag.out = !(under && under.closest('.board,.dock'));
  const g = !drag.back && !drag.out && state.groups.find(o => inside(pos.get(o.id), w, 6));
  for (const o of state.groups) els.get(o.id).classList.toggle('over', o === g);
  $('dock').classList.toggle('over', drag.back);
  mark.hidden = !g; ghost.hidden = !!g || drag.back || drag.out;
  if (g) {
    const rest = g.items.filter(i => i.id !== id), n = rest.filter(i => { const p = pos.get(i.id); return p.y + p.h / 2 < w.y; }).length;
    drag.to = { g, n };
    const near = rest[n] ? pos.get(rest[n].id) : null, last = rest.length ? pos.get(rest[rest.length - 1].id) : null, gp = pos.get(g.id);
    const y = near ? near.y - 2 : last ? last.y + last.h : gp.y + HEAD;
    const r = near || last || { x: gp.x + 8, w: gp.w - 16 };
    mark.className = 'mark c' + g.color; place(mark, { x: r.x, y, w: r.w }); mark.style.zIndex = 9998;
  } else if (!ghost.hidden) { place(ghost, { x: w.x - drag.dx - 8, y: w.y - drag.dy - HEAD, w: W }); ghost.style.height = '132px'; }
}
function endDrag(e, cancel) {
  if (!drag) return;
  const d = drag; drag = null;
  board.classList.remove('pan'); mark.hidden = ghost.hidden = true; $('dock').classList.remove('over');
  for (const o of state.groups) { const el = els.get(o.id); if (el) el.classList.remove('over'); }
  if (!d.on) { if (!cancel && d.type === 'group' && d.title) editTitle(d.el); return; }
  if (d.type === 'pan') return;
  if (cancel || d.out) return render();
  const w = toWorld(e.clientX, e.clientY);
  if (d.type === 'group') {
    const g = state.groups.find(o => o.id === d.el.dataset.g); if (!g) return render();
    save();
    g.x += (e.clientX - d.sx) / view.k; g.y += (e.clientY - d.sy) / view.k; return render({ fixed: g });
  }
  const id = d.el.dataset.i, old = groupOf(id); if (!old) return render();
  save();
  const item = old.items.find(i => i.id === id); let fixed = null;
  old.items.splice(old.items.indexOf(item), 1);
  if (d.back) sendBack([item]);
  else if (d.to) { d.to.g.items.splice(d.to.n, 0, item); if (d.to.g !== old) item.pinned = true; }
  else {
    item.pinned = true;
    fixed = newGroup(nameFor(item), { items: [item], x: w.x - d.dx - 8, y: w.y - d.dy - HEAD });
    state.groups.push(fixed);
  }
  state.groups = state.groups.filter(g => g.items.length);
  render({ fixed }); if (d.back) schedule();
}
function sendBack(items) {
  for (const i of items) { i.pinned = false; tried.delete(i.id); }
  state.pending.push(...items);
}
board.addEventListener('pointerup', e => endDrag(e));
board.addEventListener('pointercancel', e => endDrag(e, true));
board.addEventListener('wheel', e => {
  e.preventDefault();
  const r = board.getBoundingClientRect();
  if (e.ctrlKey || e.metaKey) zoomAt(e.clientX - r.left, e.clientY - r.top, Math.exp(-e.deltaY * .008));
  else { view.x -= e.deltaX; view.y -= e.deltaY; applyView(); }
}, { passive: false });

/* ---------- 고치기 ---------- */
function editable(el, start, done) {
  if (el.contentEditable === 'plaintext-only') return;
  el.contentEditable = 'plaintext-only'; el.focus();
  getSelection().selectAllChildren(el);
  let keep = true;
  const key = e => { e.stopPropagation(); if (composing(e)) return; if (e.key === 'Enter') { e.preventDefault(); el.blur(); } if (e.key === 'Escape') { keep = false; el.blur(); } };
  el.addEventListener('keydown', key);
  el.addEventListener('blur', () => {
    el.removeEventListener('keydown', key); el.contentEditable = 'false'; getSelection().removeAllRanges();
    const v = el.textContent.replace(/\s+/g, ' ').trim();
    if (keep && v && v !== start) done(v); render();
  }, { once: true });
}
function editTitle(el) {
  const { id, name } = state.groups.find(o => o.id === el.dataset.g);
  editable(el.firstChild, name, v => { const g = state.groups.find(o => o.id === id); if (g) { save(); g.name = v; g.human = true; } });
}
function editItem(el) {
  const id = el.dataset.i, find = () => allItems().find(o => o.id === id);
  editable(el.children[1], find().text, v => { const i = find(); if (i) { save(); i.text = v; } });
}
function removeItem(id) { const g = groupOf(id); if (!g) return; save(); g.items = g.items.filter(i => i.id !== id); state.groups = state.groups.filter(o => o.items.length); render(); say('지웠습니다. 되돌리기로 살릴 수 있습니다'); }
board.addEventListener('dblclick', e => { const it = e.target.closest('.item'); if (it && !e.target.closest('button')) editItem(it); });
board.addEventListener('click', e => {
  const del = e.target.closest('.del'), act = e.target.closest('.g-act');
  if (del) removeItem(del.parentElement.dataset.i);
  if (act) {
    save(); const g = state.groups.find(o => o.id === act.parentElement.dataset.g);
    sendBack(g.items); state.groups = state.groups.filter(o => o !== g);
    render(); schedule(); say('그룹을 풀어 미분류로 보냈습니다');
  }
});
board.addEventListener('keydown', e => {
  if (composing(e)) return;
  const it = e.target.closest('.item'), t = e.target.closest('.g-title');
  if (e.key === 'Enter' && it && e.target === it) { e.preventDefault(); editItem(it); }
  if ((e.key === 'Delete' || e.key === 'Backspace') && it && e.target === it) { e.preventDefault(); removeItem(it.dataset.i); inp.focus(); }
  if (e.key === 'Enter' && t) { e.preventDefault(); editTitle(t.parentElement); }
});

/* ---------- 입력과 막대 ---------- */
inp.addEventListener('keydown', e => {
  // 한글을 조합하는 중의 Enter는 글자를 확정할 뿐이므로 넘긴다.
  if (e.key !== 'Enter' || composing(e)) return;
  e.preventDefault(); if (!inp.value.trim()) return organize();
  add(inp.value); inp.value = '';
});
inp.addEventListener('input', () => { if (conf.when === 'auto') schedule(); });
inp.addEventListener('paste', e => { const t = e.clipboardData.getData('text'); if (/\n/.test(t.trim())) { e.preventDefault(); add(t); } });
$('go').onclick = () => { organize(); inp.focus(); };
$('undo').onclick = undo; $('again').onclick = regroup;
$('title').addEventListener('change', e => { save(); state.title = e.target.value.trim() || '이름 없는 보드'; render(); });
$('title').addEventListener('keydown', e => { if (e.key === 'Enter' && !composing(e)) e.target.blur(); });
$('zIn').onclick = () => zoomAt(board.clientWidth / 2, board.clientHeight / 2, 1.2, true);
$('zOut').onclick = () => zoomAt(board.clientWidth / 2, board.clientHeight / 2, 1 / 1.2, true);
$('zPct').onclick = () => fit();

const isTyping = el => el.isContentEditable || el.matches('input');
// 한글 자판에서는 key가 ㅋ일 수 있어 code도 본다.
const isUndo = e => (e.metaKey || e.ctrlKey) && (e.key.toLowerCase() === 'z' || e.code === 'KeyZ');
// 앱 메뉴에 실행 취소가 없어 글자 입력의 되돌리기도 직접 부른다.
addEventListener('keydown', e => {
  if (!isUndo(e) || !isTyping(e.target) || (e.target === inp && !inp.value)) return;
  e.preventDefault(); e.stopPropagation(); document.execCommand(e.shiftKey ? 'redo' : 'undo');
}, true);
addEventListener('keydown', e => {
  if (isUndo(e)) { e.preventDefault(); return undo(); }
  if (e.key === 'Escape') { if (drag) endDrag(e, true); closePops(); }
  if (!isTyping(e.target) && !e.metaKey && !e.ctrlKey && !e.altKey && e.key.length === 1 && e.key !== ' ') inp.focus();
});

/* ---------- 설정 ---------- */
function closePops() { document.querySelectorAll('.pop').forEach(p => { p.hidden = true; }); document.querySelectorAll('[data-pop]').forEach(b => b.setAttribute('aria-expanded', 'false')); }
function openPop(name) { const p = $('pop-' + name), was = !p.hidden; closePops(); if (was) return; p.hidden = false; document.querySelector(`[data-pop=${name}]`).setAttribute('aria-expanded', 'true'); }
document.querySelectorAll('[data-pop]').forEach(b => { b.onclick = () => { openPop(b.dataset.pop); showInstalled(); }; });
document.querySelectorAll('input[name=when]').forEach(r => { r.onchange = () => { conf.when = r.value; saveSettings(); renderDock(); schedule(); }; });
document.querySelectorAll('input[name=ai]').forEach(r => { r.onchange = () => { conf.ai = r.value; failed = null; saveSettings(); renderDock(); }; });
function showSettings() {
  for (const name of ['when', 'ai']) document.querySelector(`input[name=${name}][value="${conf[name]}"]`).checked = true;
}
async function showInstalled() {
  const has = await invoke('installed_ais');
  for (const ai of ['claude', 'codex']) $('has-' + ai).textContent = has[ai] ? '이 컴퓨터에 설치됨' : '이 컴퓨터에서 찾지 못함';
}

/* ---------- 시작 ---------- */
addEventListener('resize', () => fit(false));
async function start() {
  let notice = '';
  try {
    const { data, kept } = await invoke('load_settings');
    if (data) Object.assign(conf, data);
    if (kept) notice = `저장된 설정을 읽을 수 없어 따로 보존하고 기본값을 씁니다. ${kept}`;
  } catch (e) { notice = `설정을 읽지 못해 기본값을 씁니다. ${e}`; }
  showSettings();
  try {
    const { data, kept } = await invoke('load_board');
    if (data) { state = fromFile(data); state.pending.forEach(i => tried.add(i.id)); }
    if (kept) notice = `저장된 보드를 읽을 수 없어 따로 보존하고 새 보드를 열었습니다. ${kept}`;
    canSave = true;
  } catch (e) { notice = `저장된 보드를 열지 못했습니다. 원본을 지키려고 이번에는 저장하지 않습니다. ${e}`; }
  inp.disabled = false;
  render(); fit(false); inp.focus();
  if (notice) say(notice, 30000);
}
inp.disabled = true;
start();
