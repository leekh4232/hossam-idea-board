'use strict';
const callApp = window.__TAURI__.core.invoke;
// AI를 부른 명령이 끝나면 상태표시줄(usage.js)이 사용량을 다시 본다. 기다리는 동안에는 업데이트(update.js)가 앱을 다시 시작하지 않는다.
const CALLS_AI = new Set(['ask_ai', 'ask_talk', 'make_draft', 'continue_deck', 'run_digest', 'imagine', 'remember']);
let aiCalls = 0;  // 답을 기다리는 AI 호출의 개수
function invoke(name, args) {
  const answer = callApp(name, args);
  if (CALLS_AI.has(name)) {
    const done = () => { aiCalls--; usageMayChange(); };
    aiCalls++; answer.then(done, done);
  }
  return answer;
}
const $ = id => document.getElementById(id);
const app = $('app'), board = $('board'), world = $('world'), linksEl = $('links'), inp = $('inp');
const W = 252, GAP = 24, HEAD = 52, ITEM_W = W - 16, IDLE_MS = 3000, NAIL = 'http://www.w3.org/2000/svg';
const SKINS = [['studio', '스튜디오'], ['chalk', '칠판'], ['night', '밤'], ['mono', '모노']];
const KIND = {
  단어: '<circle cx="8" cy="8" r="2.500" fill="currentColor" stroke="none"/>',
  문장: '<path d="M2.500 5h11M2.500 8h11M2.500 11h6"/>',
  질문: '<path d="M5.500 6a2.500 2.500 0 1 1 3.700 2.200c-.8.4-1.200.9-1.200 1.600M8 12.500v.01"/>',
  메모: '<path d="M3.500 8.500 6.500 11.500 12.500 4.500"/>',
};
const WHO = { me: '나', ai: 'AI', unknown: '불명' };  // 가져온 대화에서 말한 쪽
const SPOKEN = { me: '내 말', ai: 'AI 제안', unknown: '발화자 불명' };  // 그 글을 보드에 넣었을 때의 표시
const X = '<svg class="ic" viewBox="0 0 20 20" aria-hidden="true"><path d="M5 5l10 10M15 5 5 15"/></svg>';

/* ---------- 상태 ---------- */
let cur = '', state, calls = 0;  // 열어 둔 주제의 번호, 되돌릴 수 있는 보드, 이 주제에서 AI를 부른 횟수
let view = { x: 0, y: 0, k: 1 }, history = [], undone = [], timer = 0, toastTimer = 0;
let busy = null;    // 글을 묶는 AI를 기다리는 동안 { count, ids, call, ai }
let failed = null;  // 글 묶기가 실패했으면 { text, retry, ai }
// 한 번 보냈거나 되돌려 놓은 글. 이런 글만 남았을 때는 저절로 AI를 부르지 않는다.
const tried = new Set();
const conf = { when: 'auto', ai: 'Claude Code', skin: 'studio', view: 'note', api_key: false };
const pos = new Map(), els = new Map();
const uid = p => p + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
const kindOf = s => /[?？]$|(까|나요|는가|는지|을지|ㄹ지)$/.test(s) ? '질문' : /(다|요|죠|자|네)[.!]?$/.test(s) && !/(필요|중요|개요)$/.test(s) && /\s/.test(s) ? '문장' : /\s/.test(s) && s.length > 9 ? '메모' : '단어';
const newItem = text => ({ id: uid('i'), text, pinned: false, ai: false, depth: 0 });
// 가져온 대화의 글(imported)은 사람이 고쳐도 표시가 남고, 지금 AI로 보내도 된다고 확인한 것만 보낸다.
const mayGo = i => !i.imported || i.imported.allowed.includes(conf.ai);
const badgeOf = ({ ai, imported }) => imported ? `${SPOKEN[imported.who]} · ${imported.places[0]}${imported.places.length > 1 ? ` 외 ${imported.places.length - 1}곳` : ''}` : ai ? 'AI' : '';
// 같은 글이어도 과거의 AI 제안과 내가 적은 것은 다른 글이다.
const keyOf = ({ text, imported }) => JSON.stringify([text, imported ? imported.who : '']);
const allItems = () => state.groups.flatMap(g => g.items);
const groupOf = id => state.groups.find(g => g.items.some(i => i.id === id));
// WebKit은 한글을 확정하는 Enter의 isComposing을 false로 주므로 keyCode도 본다.
const composing = e => e.isComposing || e.keyCode === 229;
const pause = ms => new Promise(done => setTimeout(done, ms));
const otherAi = () => conf.ai === 'Codex' ? 'Claude Code' : 'Codex';
// 앱은 번호가 커지는 순서로 호출을 멈춘다. 화면을 다시 불러와도 커지도록 시각에서 시작한다.
let lastCall = 0;
const nextCall = () => (lastCall = Math.max(lastCall + 1, Date.now()));
const stopCall = call => invoke('stop_ai', { call });
const asFailure = e => e.text ? e : { kind: 'other', text: String(e) };

function newGroup(name, more) {
  const used = [1, 2, 3, 4, 5, 6].map(c => [state.groups.filter(g => g.color === c).length, c]).sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  return Object.assign({ id: uid('g'), name, human: false, color: used[0][1], x: null, y: null, side: 0, folded: false, items: [] }, more);
}
// 글을 빈 곳에 놓아 만든 그룹의 이름. AI에 맡기기로 하면 이 함수만 바꾼다.
// 가져온 글은 이름으로 옮겨 적지 않는다. 이름은 글과 달리 보내도 되는지 확인받지 않고 AI로 가기 때문이다.
const nameFor = item => item.imported ? IMPORTED_GROUP : shortName(item);
function shortName(item) {
  const text = item.text.replace(/[?.!]$/, '');
  return text.length > 11 ? text.split(' ').slice(0, 2).join(' ') : text;
}

/* ---------- 가지 ----------
   하위 글은 목록에서 상위 바로 뒤에 더 큰 depth로 이어진다. 상위만 빼면 하위가 엉뚱한 글에 붙으므로 언제나 가지째 다룬다. */
const atOf = (items, id) => items.findIndex(i => i.id === id);
// n번째 글의 가지가 끝난 다음 자리.
function endOf(items, n) { let end = n + 1; while (end < items.length && items[end].depth > items[n].depth) end++; return end; }
function parentOf(items, n) { for (let p = n - 1; p >= 0; p--) if (items[p].depth < items[n].depth) return items[p]; return null; }
function cut(items, id) { const n = atOf(items, id); return items.splice(n, endOf(items, n) - n); }
function graft(items, at, branch, depth) {
  const by = depth - branch[0].depth;
  for (const i of branch) i.depth += by;
  items.splice(at, 0, ...branch);
}
// 단계는 사람만 만든다. 직접 옮겼거나, 하위에 있거나, 하위가 있는 글은 AI의 답으로 옮기거나 빼지 않는다.
const settledIds = () => new Set(state.groups.flatMap(({ items }) => items.filter((i, n) => i.pinned || i.depth || endOf(items, n) > n + 1).map(i => i.id)));
const short = text => { const all = [...text]; return all.length > 20 ? all.slice(0, 20).join('') + '…' : text; };
// AI에 알릴 바로 위의 글. 가져온 글은 알리지 않는다. 확인하지 않은 글이 나가거나 과거의 AI 제안이 내 말로 읽힐 수 있다.
function aboveOf(id) {
  const g = groupOf(id), up = g && parentOf(g.items, atOf(g.items, id));
  return up && !up.imported ? short(up.text) : '';
}

function save() { history.push(JSON.stringify(state)); if (history.length > 60) history.shift(); undone = []; }
const undo = () => step(history, undone, '되돌렸습니다'), undoUndo = () => step(undone, history, '다시 실행했습니다');
function step(from, to, told) {
  if (!from.length) return;
  to.push(JSON.stringify(state));
  clearTimeout(timer); state = JSON.parse(from.pop()); failed = null;
  state.pending.forEach(i => tried.add(i.id));
  render(); say(told);
}

/* ---------- 저장 ---------- */
let lastSaved = '', lastTyped = '', saving = Promise.resolve();
let rescued = false;  // 작업 폴더에 쓰지 못한 글을 앱이 이 컴퓨터에 따로 두었으면 true
let clash = false;    // 바깥에서도 바뀌어 사람이 고르는 동안에는 저장하지 않는다
const toFile = () => ({
  title: state.title, skin: state.skin,
  groups: state.groups.map(g => ({
    id: g.id, name: g.name, named_by: g.human ? 'human' : 'ai', color: g.color,
    note: { x: g.x, y: g.y }, map: { side: g.side }, folded: g.folded,
    items: g.items.map(({ id, text, pinned, ai, imported, depth, folded, named_by }) => ({ id, text, pinned, ai, imported, depth, folded, named_by })),
  })),
  pending: state.pending.map(({ id, text, ai, imported }) => ({ id, text, ai, imported })),
  calls, draft: ans.value,
  talk: talk.status === 'idle' ? null : { topic: talk.topic, skipped: talk.skipped, skipped_sourced: talk.skipped_sourced, turns: talk.turns, now: talk.now, past: talk.past, queue: talk.queue },
});
// 앞 버전의 앱이 모르는 단계가 있으면 true다. src-tauri/src/store.rs의 is_deep과 같다.
const isDeep = ({ groups }) => groups.some(g => g.items.some(i => i.depth || i.named_by));
// 단계를 건너뛴 글은 앞 글의 바로 아래로 본다. 작업 폴더는 남이 준 것일 수도 있다.
function leveled(items) {
  let deepest = 0;
  return items.map(i => { const depth = Math.min(i.depth || 0, deepest); deepest = depth + 1; return { ...i, depth }; });
}
function fromFile(f) {
  state = {
    title: f.title, skin: f.skin,
    groups: f.groups.map(g => ({ id: g.id, name: g.name, human: g.named_by === 'human', color: g.color, x: g.note.x, y: g.note.y, side: g.map.side, folded: !!g.folded, items: leveled(g.items) })),
    pending: f.pending.map(i => ({ ...i, pinned: false, depth: 0 })),
  };
  // 0.0.4까지는 가져온 글을 빈 곳에 놓으면 그 글이 이름이 되었다. 그 글이 보드에 그대로 있을 때만 알아볼 수 있다.
  const leaked = new Set([...allItems(), ...state.pending].filter(i => i.imported).map(shortName));
  for (const g of state.groups) if (!g.human && leaked.has(g.name)) g.name = IMPORTED_GROUP;
  calls = f.calls; ans.value = f.draft;
  // 기다리다가 꺼진 주제에는 질문이 없다. 저절로 다시 부르지 않고 멈춘 것으로 보여 준다.
  talk = Object.assign(newTalk(), f.talk, f.talk && (f.talk.now ? { status: 'ask' } : { status: 'fail', why: STOPPED }));
}
// 적는 중인 답은 작업 폴더가 아니라 이 컴퓨터에 따로 둔다. 답을 보냈으면 문답을 저장한 뒤에 비운다.
function persist() {
  if (!cur || clash) return;
  const id = cur, data = toFile(), removed = [...talk.gone], text = JSON.stringify({ ...data, draft: '' }), typed = ans.value;
  // 앞의 저장이 끝난 뒤 저장해야 옛 내용이 새 내용을 덮지 않는다.
  if (text !== lastSaved) {
    lastSaved = text;
    saving = saving.then(() => clash ? null : invoke('save_topic', { id, topic: data, removed, force: false })).then(result => {
      if (!result) return;
      if (result.conflict) {
        if (cur !== id) return say(`다른 곳에서도 바뀐 대화라, 이 화면의 글을 그 폴더의 「idea-board/${result.conflict}」로 따로 저장했습니다`, 15000);
        lastSaved = ''; settleClash(id, result.conflict);
      } else if (result.rescued) { if (cur === id) { lastSaved = ''; rescued = true; showSaved(false); } say(result.rescued, 15000); }
      else if (cur === id) { rescued = false; showSaved(true); }
    }).catch(e => { if (cur === id) { lastSaved = ''; rescued = false; showSaved(false); } say(`저장하지 못했습니다. ${e}`, 15000); });
  }
  if (typed !== lastTyped) {
    lastTyped = typed;
    saving = saving.then(() => { if (cur !== id || lastSaved || typed) return invoke('save_typing', { topic: id, id: 'answer', data: { text: typed } }); lastTyped = null; }).catch(e => { lastTyped = null; say(`적는 중인 답을 저장하지 못했습니다. ${e}`, 15000); });
  }
}
// 작업 폴더에 다 썼으면 true다.
async function stored() { persist(); await saving; return lastSaved !== '' && !clash; }
function showSaved(ok) {
  $('savedNote').hidden = false;
  $('savedNote').textContent = ok ? '대화와 보드를 작업 폴더에 저장했습니다. 다음에 켤 때 맨 위에서 이어 갈 수 있습니다.' : rescued ? '작업 폴더에 쓰지 못해 이 컴퓨터에 따로 두었습니다. 폴더를 되돌린 뒤 더 적거나 고치면 다시 저장합니다.' : '저장하지 못했습니다. 더 적거나 고치면 다시 저장합니다. 그 전에 앱을 끄면 저장하지 못한 글이 사라집니다.';
}
// 잇달아 바꿔도 앞의 저장이 끝난 뒤 저장해 마지막에 고른 값이 남는다.
let settingsSaving = Promise.resolve();
// 저장했으면 true다.
function saveSettings() { return settingsSaving = settingsSaving.then(() => invoke('save_settings', { settings: conf })).then(() => true, e => { say(`설정을 저장하지 못했습니다. ${e}`, 15000); return false; }); }

/* ---------- 크기 재기 ---------- */
const cache = new Map();
const probe = Object.assign(document.createElement('div'), { innerHTML: '<span class="txt"></span><button class="ai">AI</button><button class="more"></button>' });
const probeT = Object.assign(document.createElement('div'), { className: 'probe-t' });
world.append(probe, probeT);
// shape: 마인드맵의 leaf, 들어간 단계의 card, 포스트잇에 적힌 한 줄이면 빈 글자. more: 글 끝에 적을 하위의 개수.
function sizeOf(item, shape, more = 0) {
  const { text } = item, badge = badgeOf(item), leaf = shape === 'leaf', key = `${shape} ${more} ${badge}\n${text}`;
  if (!cache.has(key)) {
    probe.className = `item probe ${shape}`;
    probe.style.width = leaf ? 'max-content' : (shape ? W : ITEM_W) + 'px'; probe.style.maxWidth = leaf ? '260px' : 'none';
    const [txt, ai, count] = probe.children;
    txt.textContent = text; ai.textContent = badge; ai.hidden = !badge; count.textContent = `+${more}`; count.hidden = !more;
    cache.set(key, { w: probe.offsetWidth + (leaf ? 1 : 0), h: probe.offsetHeight });
  }
  return cache.get(key);
}
function titleWidth(text, big) {
  const cs = getComputedStyle(app);
  probeT.style.font = big ? '700 17px/24px ' + cs.getPropertyValue('--f-ui') : `${cs.getPropertyValue('--title-weight')} ${cs.getPropertyValue('--title-size')}/28px ${cs.getPropertyValue('--f-title')}`;
  probeT.textContent = text;
  return probeT.offsetWidth + 4;
}

/* ---------- 배치 ---------- */
const hit = (a, b) => a.x < b.x + b.w + GAP && b.x < a.x + a.w + GAP && a.y < b.y + b.h + GAP && b.y < a.y + a.h + GAP;
// 포스트잇에서 들어간 자리. 그룹이나 글의 번호이고, 전체이면 null이다. 저장하지 않는다.
let entered = null;
// 들어간 자리 { g, i }. 마인드맵이거나, 전체이거나, 그 글이 없어졌으면 null이다.
function levelAt() {
  const g = !isMap() && entered && (state.groups.find(o => o.id === entered) || groupOf(entered));
  return g ? { g, i: g.items.find(o => o.id === entered) } : null;
}
// 바로 아래의 글과 그 글에 딸린 하위의 개수. i가 없으면 그룹 바로 아래의 글이다.
function kidsOf({ items }, i) {
  const list = [], at = i ? atOf(items, i.id) : -1, end = i ? endOf(items, at) : items.length;
  for (let n = at + 1, next; n < end; n = next) { next = endOf(items, n); list.push({ i: items[n], count: next - n - 1 }); }
  return list;
}
// 지금 보기에 그릴 상자 { id, g, i, kids, more }. 그리기, 끌기, 키보드, 내보내기가 함께 쓴다.
// i: 글. 그룹의 상자에는 없다. kids: 하위가 있으면 true. more: 보이지 않는 하위 글의 개수.
// card: 들어간 단계에서 글 하나가 포스트잇 한 장이면 true. brief: 그 포스트잇에 한 줄로 줄여 적은 글이면 true.
let shown = [];
const boxOf = id => shown.find(b => b.id === id);
const columns = () => Math.min(5, Math.max(3, Math.floor((board.clientWidth - leftPad() - 60) / (W + GAP))));
const LINES = 3, LINE = 32, FOOT = 38;  // 들어간 단계의 포스트잇에 적을 하위의 줄 수, 한 줄의 높이, 단추가 놓일 아래쪽
// 들어간 단계의 포스트잇은 자리를 저장하지 않고 차례대로 늘어놓는다.
function layoutLevel({ g, i }) {
  const cols = columns();
  let y = 0, tall = 0;
  shown = [];
  kidsOf(g, i).forEach(({ i: card, count }, n) => {
    const lines = kidsOf(g, card).slice(0, LINES), x = n % cols * (W + GAP), head = sizeOf(card, 'card').h;
    if (n && !(n % cols)) { y += tall + GAP; tall = 0; }
    const h = Math.max(112, head + lines.length * (LINE + 2) + FOOT);
    shown.push({ id: card.id, g, i: card, card: true, kids: count > 0, more: lines.reduce((left, l) => left - 1 - l.count, count) });
    pos.set(card.id, { x, y, w: W, h }); tall = Math.max(tall, h);
    lines.forEach((l, at) => {
      shown.push({ id: l.i.id, g, i: l.i, brief: true, kids: l.count > 0, more: l.count });
      pos.set(l.i.id, { x: x + 8, y: y + head + at * (LINE + 2), w: ITEM_W, h: LINE });
    });
  });
}
function layoutNotes(fixed) {
  const at = levelAt();
  if (at) return layoutLevel(at);
  shown = [];
  const lines = new Map(state.groups.map(g => [g, kidsOf(g).map(({ i, count }) => ({ id: i.id, g, i, kids: count > 0, more: count, h: sizeOf(i, '', count).h }))]));
  for (const g of state.groups) { g.w = W; g.h = Math.max(112, HEAD + 14 + lines.get(g).reduce((s, l) => s + l.h + 2, 0)); }
  const cols = columns();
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
    shown.push({ id: g.id, g, kids: true, more: 0 }, ...lines.get(g));
    for (const { id, h } of lines.get(g)) { pos.set(id, { x: g.x + 8, y, w: ITEM_W, h }); y += h + 2; }
  }
}
function layout(fixed) { layoutNotes(fixed); if (isMap()) layoutMap(); }
const mapLinks = [], zones = new Map();  // zones: 마인드맵에서 그룹마다 글을 받는 자리
const REACH = 46, BADGE = 44;  // 상위와 하위 사이의 가로 간격, 접힌 개수를 적을 자리
// 그룹에서 펼쳐진 글과 그 크기. below는 바로 아래 하위의 높이를 더한 값, span은 하위까지 차지하는 높이다.
// 뒤에서 앞으로 한 번만 더하므로 아주 깊은 가지도 멈추지 않는다.
function planOf(g) {
  const list = [], under = [];
  for (let n = 0; n < g.items.length && !g.folded;) {
    const i = g.items[n], end = endOf(g.items, n), kids = end - n - 1;
    list.push({ id: i.id, g, i, kids: kids > 0, more: i.folded ? kids : 0, ...sizeOf(i, 'leaf') });
    n = i.folded ? end : n + 1;
  }
  for (const b of [...list].reverse()) {
    const d = b.i.depth;
    b.below = (under[d + 1] || 0) - 8; under[d + 1] = 0;
    b.span = Math.max(b.h, b.below); under[d] = (under[d] || 0) + b.span + 8;
  }
  const below = (under[0] || 0) - 8;
  return { list, below, h: Math.max(38, below) };
}
function layoutMap() {
  mapLinks.length = 0; shown = [];
  const rw = titleWidth(state.title, true) + 48;
  pos.set('root', { x: -rw / 2, y: -26, w: rw, h: 52 });
  const plans = new Map(state.groups.map(g => [g, planOf(g)])), need = g => plans.get(g).h;
  const load = { '-1': 0, 1: 0 };
  for (const g of state.groups) if (g.side) load[g.side] += need(g) + 34;
  for (const g of state.groups) if (!g.side) { g.side = load[1] <= load[-1] ? 1 : -1; load[g.side] += need(g) + 34; }
  for (const side of [1, -1]) {
    const groups = state.groups.filter(g => g.side === side);
    let y = -(groups.reduce((s, g) => s + need(g) + 34, -34)) / 2;
    for (const g of groups) {
      const { list, below, h } = plans.get(g), pw = titleWidth(g.name) + 38, cy = y + h / 2, near = rw / 2 + 84;
      // 가로 자리는 가운데에서 떨어진 거리로 셈하고, 왼쪽 가지는 뒤집어 놓는다.
      const flip = (from, to) => side > 0 ? from : -to;
      const more = g.folded ? g.items.length : 0, color = 'c' + g.color;
      shown.push({ id: g.id, g, kids: true, more }, ...list);
      pos.set(g.id, { x: flip(near, near + pw), y: cy - 19, w: pw, h: 38 });
      mapLinks.push({ id: g.id, color, main: true, a: [side * rw / 2, 0], b: [side * near, cy] });
      // 단계마다: 상위의 바깥쪽 끝, 상위의 가운데, 다음 하위가 놓일 높이
      const edge = [near + pw], mid = [cy], top = [cy - below / 2];
      let far = near + pw + (more ? BADGE : 0);
      for (const b of list) {
        const d = b.i.depth, from = edge[d] + REACH, to = from + b.w, center = top[d] + b.span / 2;
        pos.set(b.id, { x: flip(from, to), y: center - b.h / 2, w: b.w, h: b.h });
        mapLinks.push({ id: b.id, color, a: [side * edge[d], mid[d]], b: [side * from, center] });
        top[d] += b.span + 8;
        edge[d + 1] = to; mid[d + 1] = center; top[d + 1] = center - b.below / 2;
        far = Math.max(far, to + (b.more ? BADGE : 0));
      }
      zones.set(g.id, { x: flip(near, far) - 14, y: y - 14, w: far - near + 28, h: h + 28 });
      y += h + 34;
    }
  }
}

/* ---------- 그리기 ---------- */
const isMap = () => conf.view === 'map';
function place(el, p) { el.style.transform = `translate(${p.x}px,${p.y}px)`; el.style.width = p.w + 'px'; }
function makeGroup(g) {
  const el = document.createElement('div');
  el.dataset.g = g.id;
  el.innerHTML = '<div class="g-title" tabindex="0" role="button"></div><button class="g-act" title="그룹 풀고 미분류로 보내기" aria-label="그룹 풀기">' + X + '</button><button class="more" tabindex="-1"></button>';
  return el;
}
function makeItem(i) {
  const el = document.createElement('div');
  el.dataset.i = i.id; el.tabIndex = 0;
  el.innerHTML = '<svg class="ic kind" viewBox="0 0 16 16" aria-hidden="true"></svg><span class="txt"></span><button class="ai"></button><button class="del" title="지우기" aria-label="지우기" tabindex="-1">' + X + '</button><button class="more" tabindex="-1"></button>';
  return el;
}
// 상자 하나의 모양과 글. 내보내기(export.js)도 이것으로 사본을 만든다.
function dress(el, { g, i, kids, more, card, brief }) {
  const map = isMap(), fold = el.querySelector('.more');
  el.className = `${i ? 'item' : 'group'} c${g.color}${map ? i ? ' leaf' : ' pill' : ''}${map && g.side < 0 ? ' left' : ''}${card ? ' card' : ''}${brief ? ' brief' : ''}`;
  // 포스트잇에서는 접지 않고 안으로 들어간다.
  fold.hidden = !kids && (map || !card); fold.classList.toggle('on', more > 0); fold.textContent = more ? `+${more}` : map ? '−' : i ? '들어가기' : '›';
  fold.title = map ? more ? `접힌 글 ${more}개 펼치기` : '하위 접기' : more ? `더 있는 하위 글 ${more}개를 보러 들어가기` : '들어가기'; fold.setAttribute('aria-label', fold.title);
  const hiding = more ? `, 보이지 않는 하위 ${more}개` : '';
  if (!i) {
    const t = el.firstChild;
    if (t.contentEditable !== 'plaintext-only') t.textContent = g.name;
    return t.setAttribute('aria-label', `그룹 이름 ${g.name}${hiding}, 눌러서 바꾸기`);
  }
  const kind = kindOf(i.text), [icon, text, badge] = el.children;
  icon.innerHTML = KIND[kind];
  if (text.contentEditable !== 'plaintext-only') text.textContent = i.text;
  badge.textContent = badgeOf(i); badge.hidden = !badge.textContent;
  badge.title = i.imported ? `가져온 대화 「${i.imported.name}」의 ${i.imported.places.join(', ')}. 누르면 원문을 보여 줌` : 'AI가 정리한 글. 누르면 어느 답에서 나왔는지 보여 줌';
  el.setAttribute('aria-label', `${kind}${i.imported ? `, 가져온 대화의 ${badge.textContent}` : i.ai ? ', AI가 정리한 글' : ''}${map || card || brief ? `, ${i.depth + 1}단계` : ''}${hiding}: ${i.text}`);
}
let drawnMap = null;  // 마지막에 그린 마인드맵 전체의 자리. 포스트잇이면 null이다.
// from: 미분류에서 날아올 글의 처음 자리. fixed: 방금 놓아서 자리를 지킬 그룹.
function render({ from, fixed } = {}) {
  const map = isMap(), live = new Set(), whole = map && drawnMap && !isOut(drawnMap);
  layout(fixed);
  for (const box of shown) {
    const { id, g, i, card } = box, p = pos.get(id);
    live.add(id);
    let el = els.get(id); const born = !el;
    if (born) { el = i ? makeItem(i) : makeGroup(g); els.set(id, el); world.append(el); }
    dress(el, box);
    el.style.zIndex = state.groups.indexOf(g) * 2 + (i && !card ? 2 : 1);
    if (born) {
      const start = from && from.get(id);
      el.style.transition = 'none';
      if (start) place(el, { ...p, ...start }); else { place(el, p); el.style.opacity = 0; }
      void el.offsetWidth; el.style.transition = ''; el.style.opacity = '';
    }
    place(el, p); el.style.height = i && !card ? '' : p.h + 'px';
  }
  for (const [id, el] of els) if (!live.has(id)) { el.remove(); els.delete(id); }
  if (map) { $('root').textContent = state.title; place($('root'), pos.get('root')); drawLinks(); }
  if (document.activeElement !== $('title')) $('title').value = state.title;
  $('empty').hidden = talkOn() || !!(state.groups.length || state.pending.length);
  $('root').hidden = !$('empty').hidden;
  $('undo').disabled = !history.length;
  renderLevel(); renderDock(); renderTalk();
  drawnMap = map ? bounds() : null;
  // 다 보이던 마인드맵이 바뀌어 화면 밖으로 나가면 다시 맞춘다. 사람이 확대하거나 옮겨 둔 화면은 그대로 둔다.
  if (whole && isOut(drawnMap)) fit();
}
// 들어간 자리까지의 길. 전체, 그룹, 상위의 글들, 지금 글의 차례다.
function trailTo({ g, i }) {
  const ups = [];
  for (let up = i; up; up = parentOf(g.items, atOf(g.items, up.id))) ups.unshift({ id: up.id, name: up.text });
  return [{ id: null, name: '전체' }, { id: g.id, name: g.name }, ...ups];
}
function renderLevel() {
  const at = levelAt(), way = $('crumbs'), bare = !!at && !shown.length;
  way.hidden = !at; $('bare').hidden = !bare;
  inp.placeholder = at ? `「${short(at.i ? at.i.text : at.g.name)}」 안에 적고 Enter` : '생각나는 대로 적고 Enter';
  if (!at) return;
  const trail = trailTo(at), last = trail.length - 1;
  // 길면 가운데를 줄이고 앞뒤 둘씩은 남긴다.
  const skipped = trail.length > 5 ? trail.slice(2, last - 1) : [];
  way.replaceChildren(...trail.filter(step => !skipped.includes(step)).flatMap((step, n) => {
    const el = button('', step.name, () => goInto(step.id)); el.title = step.name;
    if (step === trail[last]) el.setAttribute('aria-current', 'page');
    const gap = make('span', '', n === 2 && skipped.length ? '› … ›' : '›');
    if (n === 2 && skipped.length) gap.title = skipped.map(o => o.name).join(' › ');
    return n ? [gap, el] : [el];
  }));
  if (bare) $('bare').lastChild.textContent = talkOn() ? '「바로 적기」로 바꾸면 여기에 첫 하위 글을 적을 수 있습니다.' : '아래에 적으면 여기의 첫 하위 글이 됩니다. AI를 부르지 않습니다.';
}
function goInto(id) { entered = id; render(); fit(); }
const paths = new Map();
function drawLinks() {
  const live = new Set();
  for (const l of mapLinks) {
    live.add(l.id);
    let p = paths.get(l.id);
    if (!p) { p = document.createElementNS(NAIL, 'path'); paths.set(l.id, p); linksEl.append(p); }
    const [x1, y1] = l.a, [x2, y2] = l.b, mx = (x1 + x2) / 2, d = `M${x1} ${y1}C${mx} ${y1} ${mx} ${y2} ${x2} ${y2}`;
    // 선은 d 속성으로 그린다. 스타일의 d는 지원하는 화면 엔진에서 선을 부드럽게 움직일 뿐이다.
    p.setAttribute('class', l.color + (l.main ? ' main' : '')); p.setAttribute('d', d); p.style.d = `path("${d}")`;
  }
  for (const [id, p] of paths) if (!live.has(id)) { p.remove(); paths.delete(id); }
}
function renderDock() {
  const n = state.pending.length, ready = state.pending.filter(mayGo).length, dropping = talkOn() && !!drag && drag.on && drag.type === 'item', tray = n || busy || failed || dropping;
  $('again').disabled = !!busy || talk.status === 'wait' || !state.groups.length;
  $('dock').hidden = talkOn() && !tray; $('line').hidden = talkOn() && !n; inp.hidden = talkOn();
  $('tray').hidden = !tray;
  $('chips').replaceChildren(...state.pending.map(i => Object.assign(document.createElement('div'), { className: busy && busy.ids.has(i.id) ? 'chip sent' : 'chip', textContent: i.text })));
  $('chips').scrollTop = 1e5;
  const h = $('trayH');
  if (failed) {
    const other = failed.ai === conf.ai ? otherAi() : conf.ai;
    h.innerHTML = '<span class="bad"></span><span class="act"><button class="small" id="swap"></button></span>';
    h.firstChild.textContent = failed.text + (n ? ` 글 ${n}개는 여기 그대로 있습니다.` : ' 보드의 글은 그대로 있습니다.');
    $('swap').textContent = `${other}로 바꿔 정리`;
    $('swap').onclick = () => { const { retry } = failed; failed = null; setAi(other); render(); retry(); };
  } else {
    h.innerHTML = '<b></b><span></span>';
    h.children[0].textContent = busy ? `${busy.ai}가 묶는 중` : n ? `미분류 ${n}` : '여기에 놓으면 미분류로 옮깁니다';
    h.children[1].textContent = busy ? `글 ${busy.count}개` : n > ready ? `「자료」에서 확인하기 전에는 보내지 않을 가져온 글 ${n - ready}개` : owed ? '대화의 답이 오면 정리합니다' : conf.when === 'auto' && hasUntried() ? '입력을 멈추면 3초 뒤 정리합니다' : '';
  }
  $('go').disabled = !ready || !!busy || owed; $('go').textContent = busy ? '묶는 중' : ready ? `${ready}개 정리하기` : '정리하기';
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
const zoneOf = g => (isMap() ? zones : pos).get(g.id);
function bounds() {
  const z = isMap() ? [...state.groups.map(zoneOf), pos.get('root')] : shown.filter(b => b.card || !b.i).map(b => pos.get(b.id));
  if (!z.length) return null;
  const x = Math.min(...z.map(r => r.x)), y = Math.min(...z.map(r => r.y));
  return { x, y, w: Math.max(...z.map(r => r.x + r.w)) - x, h: Math.max(...z.map(r => r.y + r.h)) - y };
}
const dockTop = () => $('dock').offsetHeight + 40; // 숨긴 칸의 높이는 0
function fit(ease = true) {
  const b = bounds(), left = leftPad(), bw = board.clientWidth - left, bh = board.clientHeight - dockTop();
  if (!b) { view = { x: left + bw / 2, y: bh / 2, k: 1 }; return applyView(ease); }
  const k = Math.max(.35, Math.min(1.1, (bw - 72) / b.w, (bh - 56) / b.h));
  view = { k, x: left + (bw - b.w * k) / 2 - b.x * k, y: (isMap() ? (bh - b.h * k) / 2 : Math.max(levelAt() ? 64 : 28, (bh - b.h * k) / 2)) - b.y * k };
  applyView(ease);
}
function isOut(b) {
  const l = b.x * view.k + view.x, t = b.y * view.k + view.y;
  return l < leftPad() || t < 0 || l + b.w * view.k > board.clientWidth || t + b.h * view.k > board.clientHeight - dockTop();
}
function fitIfHidden() { const b = bounds(); if (b && isOut(b)) fit(); }
function zoomAt(cx, cy, f, ease) {
  const k = Math.max(.25, Math.min(2.5, view.k * f));
  view.x = cx - (cx - view.x) * k / view.k; view.y = cy - (cy - view.y) * k / view.k; view.k = k; applyView(ease);
}
function toWorld(cx, cy) { const r = board.getBoundingClientRect(); return { x: (cx - r.left - view.x) / view.k, y: (cy - r.top - view.y) / view.k }; }

/* ---------- AI로 묶기 ---------- */
function add(text) {
  const lines = text.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
  if (!lines.length) return;
  const at = levelAt();
  save();
  // 들어간 단계에서는 놓을 곳을 사람이 정했으므로 AI를 부르지 않는다.
  if (at) {
    for (const l of lines) plant([{ ...newItem(l), pinned: true }], { g: at.g, id: at.i && at.i.id, how: 'in' });
    render(); return fitIfHidden();
  }
  failed = null;
  for (const l of lines) state.pending.push(newItem(l));
  render(); schedule();
}
const hasUntried = () => state.pending.some(i => !tried.has(i.id) && mayGo(i));
// AI에 알려 줄 그룹. 보내면 안 되는 글은 빼고, 그런 글만 든 그룹은 이름도 알리지 않는다.
const openGroups = () => state.groups.map(g => ({ ...g, items: g.items.filter(mayGo) })).filter(g => g.items.length);
function schedule() {
  clearTimeout(timer);
  if (busy || failed || owed || !hasUntried()) return;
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
  const job = busy = { count: items.length, ids, call: nextCall(), ai: conf.ai };
  failed = null; calls++; renderDock();
  let answer = null;
  try { answer = await invoke('ask_ai', { ai: job.ai, call: job.call, request }); } catch (e) { if (busy === job) failed = { text: asFailure(e).text, retry, ai: job.ai }; }
  // 끄는 중에 보드를 다시 그리면 손에 든 글이 튄다.
  while (busy === job && drag) await pause(100);
  // 기다리는 동안 다른 주제로 옮겼으면 버린다.
  if (busy !== job) return null;
  busy = null;
  if (!answer) { render(); return null; }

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
  const ready = state.pending.filter(mayGo);
  if (busy || !ready.length) return;
  // AI는 한 번에 하나만 부른다. 대화가 끝나면 afterTalk가 이어서 부른다.
  if (talk.status === 'wait') { owed = true; return renderDock(); }
  const seen = new Set(allItems().map(keyOf)), sent = [], doubles = [];
  for (const i of ready) { (seen.has(keyOf(i)) ? doubles : sent).push(i); seen.add(keyOf(i)); tried.add(i.id); }
  const targets = sent.length ? await askAi(openGroups(), sent, organize) : new Map();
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
  for (const double of doubles) {
    const { id } = double;
    if (waiting(id) && [...allItems(), ...state.pending].some(i => i.id !== id && keyOf(i) === keyOf(double))) { take(id); same++; }
  }
  if (!moved && !same) history.pop();
  render({ from }); fitIfHidden(); schedule();
  say(`글 ${moved}개를 묶었습니다` + (same ? `. 같은 글 ${same}개는 합쳤습니다` : '') + (left ? `. ${left}개는 미분류에 남았습니다` : ''));
}
async function regroup() {
  if (busy || talk.status === 'wait') return;
  clearTimeout(timer);
  const home = new Map(), loose = [], settled = settledIds();
  for (const g of state.groups) for (const i of g.items) if (!settled.has(i.id) && mayGo(i)) { home.set(i.id, g.id); loose.push(i); }
  if (!loose.length) { say('모두 직접 옮겼거나 단계를 쌓았거나 보내도 되는지 확인하지 않은 글이라 다시 묶을 글이 없습니다'); return schedule(); }
  // 사람이 손댄 그룹만 갈 곳으로 알려 준다. 나머지는 AI가 처음부터 새로 묶는다.
  const kept = openGroups().map(g => ({ ...g, items: g.items.filter(i => settled.has(i.id)) })).filter(g => g.human || g.items.length);
  const targets = await askAi(kept, loose, regroup);
  if (!targets) return;

  // 기다리는 동안 사람이 옮기거나 지우거나 고친 글은 빼고, 보낼 때 그대로인 글만 옮긴다.
  const now = settledIds();
  let moves = loose.map(({ id, text }) => {
    const g = groupOf(id), item = g && g.items.find(i => i.id === id), target = targets.get(id);
    return target && g && g.id === home.get(id) && !now.has(id) && item.text === text && target.gid !== g.id ? { item, g, target } : null;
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
  const left = settledIds().size;
  render(); fitIfHidden(); schedule();
  say(`글 ${moved}개를 옮겼습니다` + (left ? `. 직접 옮기거나 단계를 쌓은 글 ${left}개는 그대로 두었습니다` : ''));
}

/* ---------- 끌어 옮기기 ---------- */
let drag = null;
const mark = Object.assign(document.createElement('div'), { className: 'mark', hidden: true });
const ghost = Object.assign(document.createElement('div'), { className: 'ghost', hidden: true, textContent: '여기에 놓으면 새 그룹' });
const tip = Object.assign(document.createElement('div'), { className: 'tip', hidden: true });
world.append(mark, ghost, tip);
const inside = (r, p, pad = 0) => p.x >= r.x - pad && p.x <= r.x + r.w + pad && p.y >= r.y - pad && p.y <= r.y + r.h + pad;
board.addEventListener('pointerdown', e => {
  if (e.button || e.target.closest('button,[contenteditable=plaintext-only]')) return;
  if (document.activeElement && document.activeElement.isContentEditable) document.activeElement.blur();
  const it = e.target.closest('.item'), gr = e.target.closest('.group');
  drag = { type: it ? 'item' : gr ? 'group' : 'pan', el: it || gr, sx: e.clientX, sy: e.clientY, vx: view.x, vy: view.y, on: false, id: e.pointerId, title: !!e.target.closest('.g-title') };
  if (it) { const p = pos.get(it.dataset.i), w = toWorld(e.clientX, e.clientY); drag.dx = w.x - p.x; drag.dy = w.y - p.y; }
});
board.addEventListener('pointermove', e => {
  if (!drag || e.pointerId !== drag.id) return;
  const mx = e.clientX - drag.sx, my = e.clientY - drag.sy;
  if (!drag.on) { if (Math.hypot(mx, my) < 5) return; startDrag(); }
  if (drag.type === 'pan') { view.x = drag.vx + mx; view.y = drag.vy + my; return applyView(); }
  for (const id of drag.ids) { const p = pos.get(id); els.get(id).style.transform = `translate(${p.x + mx / view.k}px,${p.y + my / view.k}px)`; }
  if (drag.type === 'item' || isMap()) aimDrop(e, toWorld(e.clientX, e.clientY));
});
function startDrag() {
  drag.on = true; board.setPointerCapture(drag.id);
  if (drag.type === 'pan') return board.classList.add('pan');
  const { g, i } = boxOf(drag.el.dataset.i || drag.el.dataset.g), n = i ? atOf(g.items, i.id) : 0;
  const branch = new Set((i ? g.items.slice(n, endOf(g.items, n)) : [g, ...g.items]).map(o => o.id));
  drag.g = g; drag.ids = new Set(shown.filter(b => branch.has(b.id)).map(b => b.id));
  for (const id of drag.ids) { const el = els.get(id); el.classList.add('drag'); el.style.zIndex = el.dataset.g ? 9990 : 9991; hideLink(id); }
  if (i) renderDock();
}
// 끄는 동안 선을 감춘다. 다시 그리면 돌아온다.
function hideLink(id) { const p = paths.get(id); if (p) p.classList.add('off'); }
// 놓을 곳을 정하고 표시한다.
function aimDrop(e, w) {
  const item = drag.type === 'item', under = document.elementFromPoint(e.clientX, e.clientY);
  drag.back = item && !!(under && under.closest('.dock')); drag.out = !(under && under.closest('.board,.dock'));
  const off = drag.back || drag.out, at = levelAt();
  const g = !off && !at && state.groups.find(o => (item || o !== drag.g) && inside(zoneOf(o), w, isMap() ? 0 : 6));
  drag.to = off ? null : at ? spotAmong(w) : g ? spotIn(g, w) : null;
  showSpot(drag.to);
  $('dock').classList.toggle('over', drag.back);
  ghost.hidden = !item || !!drag.to || off || !!at;
  if (!ghost.hidden) { place(ghost, { x: w.x - drag.dx - 8, y: w.y - drag.dy - HEAD, w: W }); ghost.style.height = '132px'; }
}
// 놓을 자리 { g, id, how }. how가 in이면 id의 마지막 하위, before와 after면 id의 앞과 뒤다. id가 없으면 그룹의 맨 끝이다.
// 마인드맵에서는 상자 높이의 가운데 절반이 하위로 들어가는 자리다. 그룹은 그 자리에만 들어가고, 나머지에서는 차례만 바꾼다.
function spotIn(g, w) {
  const boxes = shown.filter(b => b.g === g && b.i && !drag.ids.has(b.id));
  if (isMap()) {
    const middle = id => { const r = pos.get(id); return inside(r, w) && Math.abs(w.y - r.y - r.h / 2) <= r.h / 4; };
    if (middle(g.id)) return { g, how: 'in' };
    const on = boxes.find(b => middle(b.id));
    if (on) return { g, id: on.id, how: 'in' };
    if (drag.type === 'group') return null;
  }
  if (!boxes.length) return { g, how: 'in' };
  const { id } = nearest(boxes, w), r = pos.get(id);
  return { g, id, how: w.y < r.y + r.h / 2 ? 'before' : 'after' };
}
function nearest(boxes, w) {
  const away = ({ id }) => { const r = pos.get(id); return Math.hypot(Math.max(r.x - w.x, 0, w.x - r.x - r.w), Math.max(r.y - w.y, 0, w.y - r.y - r.h)); };
  return boxes.reduce((a, b) => away(b) < away(a) ? b : a);
}
// 들어간 단계에서는 포스트잇 너비의 가운데 절반이 하위로 들어가는 자리고, 나머지는 옆에 놓는 자리다.
function spotAmong(w) {
  const cards = shown.filter(b => b.card && !drag.ids.has(b.id));
  if (!cards.length) return null;
  const { id, g } = nearest(cards, w), r = pos.get(id), side = w.x - r.x - r.w / 2;
  if (!inside(r, w) || Math.abs(side) > r.w / 4) return { g, id, how: side < 0 ? 'before' : 'after' };
  // 적힌 줄을 제 포스트잇 위에 놓은 것은 옮긴 것이 아니다.
  const { items } = g, up = parentOf(items, atOf(items, drag.el.dataset.i));
  return up && up.id === id ? null : { g, id, how: 'in' };
}
const whereOf = ({ g, id, how }) => id ? `「${short(findNote(id).text)}」의 ${{ in: '하위로', before: '앞으로', after: '뒤로' }[how]}` : `「${short(g.name)}」 그룹의 끝으로`;
function showSpot(to) {
  const target = to && (to.id || to.g.id), into = !!to && to.how === 'in', r = to && pos.get(target), among = !!levelAt(), deep = isMap() || among;
  for (const [id, el] of els) { el.classList.toggle('over', !!to && id === to.g.id); el.classList.toggle('into', into && deep && id === target); }
  mark.hidden = !to || into; tip.hidden = !into || !deep;
  if (!mark.hidden) {
    const y = to.how === 'before' ? r.y - (isMap() ? 5 : 2) : r.y + r.h + (isMap() ? 2 : 0);
    mark.className = 'mark c' + to.g.color; mark.style.zIndex = 9998; mark.style.height = among ? r.h + 'px' : '';
    place(mark, among ? { x: to.how === 'before' ? r.x - GAP / 2 - 1 : r.x + r.w + GAP / 2 - 2, y: r.y, w: 3 } : { x: r.x, y, w: r.w });
  }
  if (!tip.hidden) { tip.textContent = whereOf(to); tip.style.transform = `translate(${r.x}px,${r.y - 34}px)`; }
}
function endDrag(e, cancel) {
  if (!drag) return;
  const d = drag; drag = null;
  board.classList.remove('pan'); ghost.hidden = true; $('dock').classList.remove('over'); showSpot(null);
  if (!d.on) { if (!cancel && d.type === 'group' && d.title) editTitle(d.el); return; }
  if (d.type === 'pan') return;
  // 끄는 동안 되돌렸거나 지워 없어진 것은 놓지 않는다.
  if (cancel || d.out || !state.groups.includes(d.g)) return render();
  const w = toWorld(e.clientX, e.clientY);
  if (d.type === 'group') {
    if (d.to) return moveGroup(d.g, d.to);
    save();
    if (isMap()) { state.groups.splice(state.groups.indexOf(d.g), 1); insertBySide(d.g, w); return render(); }
    d.g.x += (e.clientX - d.sx) / view.k; d.g.y += (e.clientY - d.sy) / view.k; return render({ fixed: d.g });
  }
  const { i } = d.el.dataset;
  if (d.to) return moveItem(i, d.to, d.to.how === 'in' && (isMap() || !!d.to.id));
  if (!d.back && levelAt()) return render();
  save();
  const branch = cut(d.g.items, i); let fixed = null, loosened = '';
  if (d.back) loosened = sendBack(branch);
  else {
    const g = toGroup(branch);
    if (isMap()) insertBySide(g, w);
    else { g.x = w.x - d.dx - 8; g.y = w.y - d.dy - HEAD; state.groups.push(g); fixed = g; }
  }
  dropEmpty(); render({ fixed }); if (d.back) schedule();
  if (loosened) say('하위까지 미분류로 보냈습니다' + loosened);
}
const dropEmpty = () => { state.groups = state.groups.filter(g => g.items.length); };
function plant(branch, { g: { items }, id, how }) {
  if (!id) return graft(items, items.length, branch, 0);
  const n = atOf(items, id);
  graft(items, how === 'before' ? n : endOf(items, n), branch, items[n].depth + (how === 'in' ? 1 : 0));
}
// 글을 하위까지 옮긴다. 제자리이면 되돌리기에 남기지 않는다.
function moveItem(id, to, tell) {
  const shapeOf = () => JSON.stringify(state.groups.map(g => [g.id, g.items.map(i => [i.id, i.depth])])), before = shapeOf();
  save();
  const old = groupOf(id), branch = cut(old.items, id), said = `「${short(branch[0].text)}」 글을 ${whereOf(to)} 옮겼습니다`;
  plant(branch, to); if (to.g !== old) branch[0].pinned = true;
  dropEmpty();
  if (shapeOf() === before) { history.pop(); return render(); }
  render(); if (tell) say(said + '. 되돌리기로 되살릴 수 있습니다', 5000);
}
// 그룹을 다른 글의 하위로 넣으면 이름이 글이 된다. 이름을 지은 쪽을 적어 두어, 빈 곳에 놓으면 다시 그룹이 된다.
function moveGroup(g, to) {
  save();
  const top = { ...newItem(g.name), ai: !g.human, folded: g.folded, named_by: g.human ? 'human' : 'ai' };
  for (const i of g.items) i.depth++;
  state.groups.splice(state.groups.indexOf(g), 1);
  plant([top, ...g.items], to);
  render(); say(`「${short(g.name)}」 그룹을 ${whereOf(to)} 옮겼습니다. 되돌리기로 되살릴 수 있습니다`, 5000);
}
function toGroup(branch) {
  const [top, ...under] = branch;
  if (top.named_by && under.length) {
    for (const i of under) i.depth -= top.depth + 1;
    return newGroup(top.text, { human: top.named_by === 'human', folded: !!top.folded, items: under });
  }
  top.pinned = true;
  const g = newGroup(nameFor(top)); graft(g.items, 0, branch, 0);
  return g;
}
// 마인드맵에서 놓은 자리에 맞춰 그룹의 쪽과 차례를 정한다.
function insertBySide(g, p) {
  g.side = p.x < 0 ? -1 : 1;
  const next = state.groups.findIndex(o => o.side === g.side && pos.get(o.id).y + 19 > p.y);
  state.groups.splice(next < 0 ? state.groups.length : next, 0, g);
}
// 미분류에는 단계가 없다. 단계가 풀렸으면 알릴 말을 준다.
function sendBack(items) {
  const deep = items.some(i => i.depth > items[0].depth);
  for (const i of items) { Object.assign(i, { pinned: false, depth: 0, folded: false }); delete i.named_by; tried.delete(i.id); }
  state.pending.push(...items);
  return deep ? '. 쌓은 단계는 풀렸고, 되돌리기로 살릴 수 있습니다' : '';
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
  editable(el.children[1], find().text, v => { const i = find(); if (i) { save(); i.text = v; i.ai = false; if (i.named_by) i.named_by = 'human'; } });
}
function removeItem(id) {
  const g = groupOf(id); if (!g) return;
  save();
  const under = cut(g.items, id).length - 1;
  dropEmpty(); render(); say(`${under ? `하위 ${under}개와 함께 ` : ''}지웠습니다. 되돌리기로 살릴 수 있습니다`);
}
board.addEventListener('dblclick', e => { const it = e.target.closest('.item'); if (it && !e.target.closest('button')) editItem(it); });
board.addEventListener('click', e => {
  const del = e.target.closest('.del'), act = e.target.closest('.g-act');
  if (e.target.closest('.ai')) toSource(e.target.closest('.item').dataset.i);
  const more = e.target.closest('.more');
  if (more) { const { i, g } = more.parentElement.dataset; if (isMap()) toggleFold(boxOf(i || g)); else goInto(i || g); }
  if (del) removeItem(del.parentElement.dataset.i);
  if (act) {
    save(); const g = state.groups.find(o => o.id === act.parentElement.dataset.g);
    const loosened = sendBack(g.items); state.groups = state.groups.filter(o => o !== g);
    render(); schedule(); say('그룹을 풀어 미분류로 보냈습니다' + loosened);
  }
});
board.addEventListener('keydown', e => {
  if (composing(e)) return;
  const it = e.target.closest('.item'), t = e.target.closest('.g-title');
  if (e.key === 'Enter' && it && e.target === it) { e.preventDefault(); editItem(it); }
  if ((e.key === 'Delete' || e.key === 'Backspace') && it && e.target === it) { e.preventDefault(); removeItem(it.dataset.i); focusInput(); }
  if (e.key === 'Enter' && t) { e.preventDefault(); editTitle(t.parentElement); }
  const box = !e.metaKey && !e.ctrlKey && !e.shiftKey && (it ? e.target === it && boxOf(it.dataset.i) : t && boxOf(t.parentElement.dataset.g));
  if (box && e.key.startsWith('Arrow')) { e.preventDefault(); if (e.altKey) nudge(box, e.key); else walk(box, e.key); }
});

/* ---------- 접기와 화살표 ---------- */
// 접고 펴는 일은 저장하되 되돌리기에는 남기지 않는다.
function toggleFold({ g, i }) { const node = i || g; node.folded = !node.folded; render(); }
function focusBox(id) { const el = els.get(id); if (el) { (el.dataset.g ? el.firstChild : el).focus({ preventScroll: true }); showBox(id); } }
// 가운데 주제에서 멀어지는 쪽이 하위다.
const isOuter = (key, g) => key === (isMap() && g.side < 0 ? 'ArrowLeft' : 'ArrowRight');
function walk(box, key) {
  const { id, g, i, kids, more } = box, line = shown.filter(b => !isMap() || b.g.side === g.side), at = line.indexOf(box);
  if (key === 'ArrowUp' || key === 'ArrowDown') { const next = line[at + (key === 'ArrowUp' ? -1 : 1)]; if (next) focusBox(next.id); return; }
  if (!isMap()) {
    const at = levelAt();
    if (isOuter(key, g)) { goInto(id); if (shown.length) focusBox(shown[0].id); else $('crumbs').lastChild.focus(); } else if (at) { goInto(trailTo(at).at(-2).id); focusBox(at.i ? at.i.id : at.g.id); }
    return;
  }
  if (isOuter(key, g)) { if (more) toggleFold(box); else if (kids) focusBox(line[at + 1].id); return; }
  if (kids && !more) return toggleFold(box);
  if (i) focusBox((parentOf(g.items, atOf(g.items, id)) || g).id);
}
// Alt와 화살표로 가지를 옮긴다.
function nudge({ g, i }, key) {
  if (!i) return;
  const { items } = g, n = atOf(items, i.id), next = items[endOf(items, n)], up = parentOf(items, n);
  let p = n - 1; while (p >= 0 && items[p].depth > i.depth) p--;
  const before = p >= 0 && items[p].depth === i.depth ? items[p] : null;
  const to = key === 'ArrowUp' ? before && { id: before.id, how: 'before' }
    : key === 'ArrowDown' ? next && next.depth === i.depth && { id: next.id, how: 'after' }
    : isOuter(key, g) ? before && { id: before.id, how: 'in' }
    : up && { id: up.id, how: 'after' };
  if (!to) return;
  if (isMap() && to.how === 'in') before.folded = false;  // 옮긴 글이 접힌 가지 안으로 사라지지 않게 한다
  moveItem(i.id, { g, ...to }, true);
  // 포스트잇에서는 옮긴 글이 다른 단계로 가서 보이지 않을 수 있다. 받은 글이 보이면 그 글로, 아니면 지나온 길로 초점을 옮긴다.
  if (boxOf(i.id)) showBox(i.id); else if (boxOf(to.id)) focusBox(to.id); else $('crumbs').lastChild.focus();
}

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

const isTyping = el => el.isContentEditable || el.matches('input,textarea,select');
// 한글 자판에서는 key가 ㅋ일 수 있어 code도 본다.
const isUndo = e => (e.metaKey || e.ctrlKey) && (e.key.toLowerCase() === 'z' || e.code === 'KeyZ');
// 앱 메뉴에 실행 취소가 없어 글자 입력의 되돌리기도 직접 부른다.
addEventListener('keydown', e => {
  if (!isUndo(e) || !isTyping(e.target)) return;
  // 빈 입력 칸에서는 보드에 쓴다. 다시 실행할 보드가 없으면 되돌려 비운 글자를 살린다.
  if ((e.target === inp || e.target === ans) && !e.target.value && (!e.shiftKey || undone.length)) return;
  e.preventDefault(); e.stopPropagation(); document.execCommand(e.shiftKey ? 'redo' : 'undo');
}, true);
addEventListener('keydown', e => {
  if (app.inert || $('feedback').open || $('gate').open || inSheet(e)) return;
  if (isUndo(e)) { e.preventDefault(); return e.shiftKey ? undoUndo() : undo(); }
  if (e.key === 'Escape') { if (drag) endDrag(e, true); closePops(); }
  if (!isTyping(e.target) && !e.metaKey && !e.ctrlKey && !e.altKey && e.key.length === 1 && e.key !== ' ') focusInput();
});

/* ---------- 대화 ---------- */
const ans = $('ans'), log = $('log');
const SENT = { 'Claude Code': 'Anthropic으로', Codex: 'OpenAI로' };
const STOPPED = { kind: 'other', text: '기다리기를 멈췄습니다' };
const LOOSE_GROUP = '더 생각해 볼 것';
let talk, runs = 0, tickTimer = 0, draftTimer = 0, hintsOpen = false, nowKey = '';
let owed = false; // 대화를 기다리느라 미룬 정리가 있으면 true
// status: idle(시작 전), ask(질문이 나와 있음), wait(AI를 기다림), fail(why에 까닭)
// earlier: 화면에 아직 올리지 않은 앞의 문답 개수. 저장하지 않는다.
// sourceFirst: 다음 질문은 자료를 근거로 받는다. 저장하지 않는다.
// gone: 사람이 「이 답 고치기」로 뺀 문답의 번호. 앱은 이 번호의 파일만 지운다.
// memory: 오래된 문답을 이어 적은 기억 { text, count, due }. memoryAfter: 이어 적지 못했으면 이만큼 끝난 문답이 쌓일 때까지 다시 부르지 않는다. 저장하지 않는다.
// ai: 마지막으로 부른 AI. 기다리는 동안 설정에서 다른 AI로 바꿔도 이 호출은 그대로 간다. 저장하지 않는다.
const newTalk = () => ({ topic: '', skipped: [], skipped_sourced: [], turns: [], now: null, status: 'idle', why: null, since: 0, run: 0, call: 0, ai: '', resumed: '', past: [], queue: [], sourceFirst: false, earlier: 0, gone: [], memory: null, memoryAfter: 0 });
const talkOn = () => app.dataset.way === 'talk';
const isSplit = () => talkOn() && !!(state.groups.length || state.pending.length || talk.turns.some(t => t.done));
const leftPad = () => isSplit() ? (innerWidth <= 1180 ? 380 : 440) : 0;
// 찾을 때 견주는 모습. 맥의 파일 이름처럼 자모가 풀린 한글도 같은 글로 본다. Rust의 past::fold와 같다.
const plainWords = s => s.normalize('NFC').toLowerCase();
const make = (tag, cls, text) => Object.assign(document.createElement(tag), { className: cls || '', textContent: text || '' });
const button = (cls, text, run) => Object.assign(make('button', cls, text), { onclick: run });
const findNote = id => allItems().find(i => i.id === id) || state.pending.find(i => i.id === id);
const lastTurn = () => talk.turns[talk.turns.length - 1];
const openTurn = () => { const t = lastTurn(); return t && !t.done ? t : null; };
const seconds = () => Math.floor((Date.now() - talk.since) / 1000) + '초';

// 질문이 근거로 든 발췌. 앱이 사본과 견주어, 이제 보내지 않는 것이면 질문의 문장도 보내지 않는다.
const basisOf = ({ material }) => material ? material.sent.filter(p => p.text).map(({ source, text }) => ({ source, text })) : [];
// 보드의 그룹에 짧은 번호를 붙여 보낸다. groups는 답을 반영할 때 번호를 되돌리는 표다.
// 가져온 대화의 글은 말한 쪽을 붙여 따로 담는다. 하위 글은 바로 위의 글을 앞에 붙인다. src-tauri/src/ai.rs의 has_nested가 이 모양을 찾는다.
function boardRequest() {
  const groups = new Map(), noteOf = i => { const above = aboveOf(i.id); return above ? `${above} > ${i.text}` : i.text; };
  const board = openGroups().map((g, n) => {
    const id = `g${n + 1}`, imported = g.items.filter(i => i.imported).map(i => ({ speaker: WHO[i.imported.who], text: i.text }));
    groups.set(id, { id: g.id, name: g.name });
    return { id, name: g.name, notes: g.items.filter(i => !i.imported).map(noteOf), ...(imported.length ? { imported } : {}) };
  });
  return { board, groups };
}
function talkRequest() {
  const fresh = openTurn(), { board, groups } = boardRequest();
  const request = {
    topic: talk.topic || state.title, board,
    recent_turns: talk.turns.filter(t => t !== fresh).map(t => ({ question: t.ask.question, answer: t.answer, basis: basisOf(t.ask) })),
    latest: fresh && { question: fresh.ask.question, answer: fresh.answer, basis: basisOf(fresh.ask) },
    skipped_questions: [...talk.skipped.map(question => ({ question })), ...talk.skipped_sourced.map(q => ({ question: q.question, basis: basisOf(q) }))],
  };
  if (talk.past.length) request.past_work = talk.past.map(({ title, from, lines, fresh: isNew }) => ({ title, from, lines, ask: isNew && !fresh }));
  // 자료의 발췌는 앱이 사본에서 골라 더한다.
  if (talk.sourceFirst && !fresh) request.materials_first = true;
  return { request, groups };
}
async function callTalk() {
  const mine = talk, run = ++runs;
  Object.assign(mine, { status: 'wait', why: null, now: null, since: Date.now(), run, call: 0, ai: '', resumed: '' }); hintsOpen = false;
  clearInterval(tickTimer); tickTimer = setInterval(() => { if ($('sec')) $('sec').textContent = seconds(); }, 1000);
  render(); renderTalk(true); findRelated();
  // 멈추거나, 다시 보내거나, 다른 주제로 옮기면 거짓이 된다. 그 뒤에 온 답은 버린다.
  const current = () => talk === mine && mine.run === run;
  while (current() && busy) await pause(100);
  // 답을 잃지 않도록 저장을 마친 뒤에 부른다.
  const kept = await stored();
  if (!current()) return;
  if (!kept) { clearInterval(tickTimer); Object.assign(mine, { status: 'fail', why: { kind: 'other', text: '답을 작업 폴더에 저장하지 못해 AI를 부르지 않았습니다.' } }); render(); renderTalk(true); return afterTalk(); }
  if (!sendable().length) mine.sourceFirst = false;
  const { request, groups } = talkRequest(), asked = openTurn() ? [] : freshPast();
  mine.call = nextCall(); mine.ai = conf.ai; calls++;
  let reply = null, why = null;
  try { reply = await invoke('ask_talk', { ai: mine.ai, call: mine.call, topic: cur, request }); } catch (e) { why = asFailure(e); }
  while (current() && drag) await pause(100);
  if (!current()) return;
  clearInterval(tickTimer);
  if (reply) { receiveTalk(reply, groups, asked); keepMemory(); }
  else { Object.assign(mine, { status: 'fail', why }); render(); renderTalk(true); }
  afterTalk();
}
function stopTalk() {
  if (talk.status !== 'wait') return;
  clearInterval(tickTimer);
  if (talk.call) stopCall(talk.call);
  Object.assign(talk, { status: 'fail', why: STOPPED, run: 0 });
}

/* ---------- 오래된 문답의 기억 ---------- */
const doneCount = () => talk.earlier + talk.turns.filter(t => t.done).length;
async function loadMemory() {
  const mine = talk;
  try { const memory = await invoke('load_memory', { topic: cur }); if (talk === mine) { mine.memory = memory; renderTalk(); } } catch (e) { if (talk === mine) say(`앞 문답의 기억을 읽지 못했습니다. ${e}`, 8000); }
}
// 문답이 쌓일 때마다 작은 모델이 새 문답의 글을 뒤에 더한다. 한 번에 30개까지 담고 돌아오므로, 더 남았으면 이어서 부른다.
// 실패하면 거기까지 담은 기억을 그대로 쓰고, 저절로 바로 다시 부르지 않는다.
async function keepMemory() {
  const mine = talk, topic = cur;
  if (!await stored() || talk !== mine) return;
  await loadMemory();
  while (talk === mine && mine.memory && mine.memory.due && doneCount() >= mine.memoryAfter) {
    const { count } = mine.memory;
    mine.memoryAfter = doneCount() + 5; calls++; renderTalk();
    try {
      const memory = await invoke('remember', { ai: conf.ai, call: nextCall(), topic });
      if (talk !== mine) return;
      mine.memory = memory;
      if (memory.count > count) mine.memoryAfter = 0;
      renderTalk();
    } catch (e) { if (talk === mine) say(`앞의 문답을 이어 적지 못해 앞의 기억을 그대로 씁니다. ${asFailure(e).text}`, 8000); return; }
  }
}
async function saveMemory(text, { count, seen }) {
  const mine = talk, args = { topic: cur, text, count, seen };
  try {
    let { ok: memory, conflict } = await invoke('save_memory', { ...args, force: false });
    if (conflict) {
      if (await settleCopy('오래된 문답의 기억이', conflict) === 'folder') { if (talk === mine) { delete mine.memoryDraft; await loadMemory(); } return; }
      memory = (await invoke('save_memory', { ...args, force: true })).ok;
    }
    if (talk !== mine) return;
    mine.memory = memory; delete mine.memoryDraft; renderTalk();
    say(memory.text ? '고친 기억을 다음 질문부터 보냅니다' : '기억을 지웠습니다. 다음 질문부터 최근 문답 5개만 보내고, 앞으로 나눌 문답부터 새로 이어 적습니다', 8000);
  } catch (e) { say(`기억을 저장하지 못했습니다. ${e}`, 10000); }
}
function memoryEl() {
  const mine = talk, { memory } = mine;
  // 고치는 동안 새 글이 붙어도, 고친 글이 어디까지 담은 것인지 안다.
  const draft = () => mine.memoryDraft ?? memory;
  if (!memory || !memory.text) return [];
  const body = make('div'), text = make('textarea', 'find'), row = make('div', 'row');
  Object.assign(text, { value: draft().text, spellcheck: false }); text.setAttribute('aria-label', '오래된 문답의 기억');
  // 고치는 동안 앱이 뒤에 붙인 것은 충돌이 아니므로 표시만 새것으로 바꾼다. 앞의 글까지 바뀌었으면 다른 곳에서 고친 것이라 앞의 표시로 둔다.
  const base = () => { const { count, from = memory.text, seen = memory.seen } = draft(); return { count, from, seen: memory.text.startsWith(from) ? memory.seen : seen }; };
  text.oninput = () => { mine.memoryDraft = { ...base(), text: text.value }; };
  row.append(button('btn', '고친 기억 저장', () => { if (text.value.trim()) saveMemory(text.value, base()); else say('비우려면 「기억 지우기」를 눌러 주세요'); }), button('btn', '기억 지우기', () => saveMemory('', memory)));
  body.append(make('small', '', `앞의 문답 ${memory.count}개를 작은 모델이 줄여 적었습니다. 틀릴 수 있으니 고치거나 지워 주세요. 문답이 쌓이면 새로 적은 글만 뒤에 더하고, 적힌 글은 바꾸지 않습니다. 질문을 만들 때 오래된 문답 대신 함께 보내므로, 글이 길수록 AI 사용량이 늘어납니다. 자료를 보낸 질문은 답만 담았습니다.`), text, row);
  return [fold('basis memory', 'memory', '오래된 문답의 기억', body)];
}
function afterTalk() { if (owed) { owed = false; renderDock(); organize(); } }
function receiveTalk(reply, groups, asked) {
  const first = !isSplit(), old = new Set(allItems().map(i => i.id)), a = log.querySelector('.turn:last-child .a'), turn = openTurn();
  if (turn) {
    save(); turn.done = true;
    for (const { group_id, name, text } of reply.notes) {
      if (allItems().some(i => i.text === text && !i.imported)) continue;
      const to = group_id ? groups.get(group_id) : null, note = { id: uid('i'), text, group: to ? to.name : name || LOOSE_GROUP };
      note.group = putNote(note, to && to.id).name; turn.notes.push(note);
    }
    if (!turn.notes.length) history.pop();
  }
  Object.assign(talk, { status: 'ask', now: nextAsk(reply.ask, asked) });
  const from = new Map();
  if (a) { const r = a.getBoundingClientRect(), p = toWorld(r.left, r.top); for (const i of allItems()) if (!old.has(i.id)) from.set(i.id, p); }
  render({ from }); renderTalk(true);
  if (first) fit(); else fitIfHidden();
  $('live').textContent = talk.now.question;
}
// 기다리는 동안 이름을 바꾼 그룹은 번호로 찾고, 없앤 그룹은 같은 이름으로 다시 만든다.
function putNote({ id, text, group }, groupId) {
  let g = state.groups.find(o => o.id === groupId) || state.groups.find(o => o.name === group);
  if (!g) state.groups.push(g = newGroup(group));
  g.items.push({ ...newItem(text), id, ai: true });
  return g;
}
function answer() {
  const v = ans.value.trim();
  if (!v || talk.status === 'wait' || talk.status === 'fail') return;
  if (talk.status === 'idle' && !isSplit()) { talk.topic = v; state.title = v.length > 40 ? v.slice(0, 40) + '…' : v; }
  else talk.turns.push({ id: uid('t'), ask: talk.now || { reflect: '', question: idleText(), hints: [], others: [] }, answer: v, notes: [], done: false });
  ans.value = ''; grow(); callTalk(); ans.focus();
}
function otherQuestion() {
  const { question, material } = talk.now;
  if (basisOf(talk.now).length) talk.skipped_sourced.push({ question, hints: [], material }); else talk.skipped.push(question);
  const o = talk.now.others[0];
  if (!o && !talk.queue.length) { callTalk(); return ans.focus(); }
  talk.now = o ? { ...o, reflect: '', others: talk.now.others.slice(1) } : talk.queue.shift(); talk.resumed = ''; hintsOpen = false; renderTalk(); ans.focus();
}
// 마지막 답을 입력 칸으로 되돌린다. 그 답에서 나온 글은 빼되, 사람이 고치거나 옮기거나 단계를 쌓은 글은 남긴다.
function redo(t) {
  if (t.done) {
    save();
    const ids = new Set(t.notes.map(n => n.id)), settled = settledIds(), keep = i => !ids.has(i.id) || !i.ai || settled.has(i.id);
    state.groups.forEach(g => { g.items = g.items.filter(keep); });
    state.groups = state.groups.filter(g => g.items.length); state.pending = state.pending.filter(keep);
  }
  if (talk.now && talk.now.queued) talk.queue.unshift(talk.now);
  talk.past = talk.past.filter(w => !w.fresh); talk.sourceFirst = false;
  talk.gone.push(talk.turns.pop().id); hintsOpen = false;
  Object.assign(talk, { now: t.ask, status: 'ask', why: null, resumed: '' });
  // 기다리는 동안 미리 적어 둔 글이 있으면 되돌린 답 아래에 남긴다.
  ans.value = [t.answer, ans.value.trim()].filter(Boolean).join('\n');
  render(); renderTalk(true); grow(); ans.focus();
  if (!talk.turns.length) loadEarlier();
}
// 앞의 문답은 필요할 때만 올린다. all이면 모두 올린다. 저장과 엇갈리지 않게 같은 줄에 세운다.
async function loadEarlier(all = false) {
  const mine = talk, id = cur;
  if (!mine.earlier) return;
  const read = saving.then(() => talk === mine ? invoke('load_turns', { id, before: mine.turns.length ? mine.turns[0].id : '', all }) : null);
  saving = read.catch(() => {});
  let page;
  try { page = await read; } catch (e) { return say(String(e), 10000); }
  if (!page || talk !== mine) return;
  const height = log.scrollHeight - log.scrollTop;
  mine.turns.unshift(...page.turns); mine.earlier = page.earlier;
  renderTalk(); log.scrollTop = log.scrollHeight - height;
}

const idleText = () => isSplit() ? '이 보드에서 무엇을 더 생각해 보고 싶으세요?' : '무엇을 정리하고 싶으세요?';
function turnEl(t, last) {
  const el = make('article', 'turn'); el.dataset.t = t.id;
  el.append(make('p', 'q', t.ask.question), ...basisEls(t.ask.material), make('p', 'a', t.answer));
  if (t.notes.length) {
    const got = make('div', 'got'); got.append(make('span', 'cap', '보드에 붙임'));
    for (const n of t.notes) {
      const i = findNote(n.id), g = i && groupOf(n.id);
      const b = button(`bit c${g ? g.color : 6}${i ? '' : ' gone'}`, i ? i.text : n.text, () => { if (i) return locate(n.id); save(); putNote(n); render(); locate(n.id); });
      b.title = i ? '보드에서 찾기' : '보드에서 뺀 글입니다. 누르면 다시 붙입니다'; got.append(b);
    }
    el.append(got);
  }
  if (last && talk.status !== 'wait') el.append(button('text fix', '이 답 고치기', () => redo(t)));
  return el;
}
// 근거의 이름, 위치, 글은 보낼 때 앱이 남긴 값이다. 펼친 것은 다시 그려도 펼친 채로 둔다.
const unfolded = new WeakSet();
function fold(cls, key, title, body) {
  const el = make('details', cls); el.append(make('summary', '', title), body);
  el.open = unfolded.has(key); el.ontoggle = () => { if (el.open) unfolded.add(key); else unfolded.delete(key); };
  return el;
}
function basisEls(material) {
  if (!material) return [];
  const { kept, sent } = material, list = make('ul');
  list.append(...sent.map(p => make('li', '', `${p.name}, ${p.place}`)));
  const cited = sent.filter(p => p.text).map(p => fold('basis', p, `근거: ${p.name}, ${p.place}`, make('p', '', p.text)));
  return [...cited, fold('basis sent', material, `이 질문을 만들 때 보낸 발췌 ${sent.length}개 (확인한 발췌 ${kept}개 가운데)`, list)];
}
function renderTalk(toEnd) {
  const split = isSplit(), { status, now } = talk;
  app.dataset.stage = split || !talkOn() ? 'split' : 'start';
  $('wTalk').setAttribute('aria-pressed', talkOn()); $('wWrite').setAttribute('aria-pressed', !talkOn());
  const top = log.scrollTop;
  log.hidden = pastOpen || !talk.turns.length && !split; $('past').hidden = !pastOpen;
  log.replaceChildren(...memoryEl(), ...(talk.earlier ? [button('text', `앞의 문답 ${talk.earlier}개 더 보기`, () => loadEarlier())] : []), ...talk.turns.map((t, n) => turnEl(t, n === talk.turns.length - 1)));
  log.scrollTop = toEnd ? log.scrollHeight : top;
  renderNow(); $('now').hidden = pastOpen;
  if (pastOpen) renderPastNote();
  const asking = status === 'ask', near = unused(related.get(cur) || []).length;
  $('compose').hidden = pastOpen || status === 'fail';
  $('hint').hidden = !asking || !now.hints.length; $('hint').textContent = hintsOpen ? '예시 닫기' : '예시 보기'; $('hint').setAttribute('aria-expanded', hintsOpen);
  $('other').hidden = !asking;
  $('pastOpen').hidden = !asking; $('pastOpen').textContent = near ? `지난 작업 ${near}` : '지난 작업';
  $('using').hidden = !talk.past.length;
  $('using').replaceChildren('참고하는 지난 작업', ...talk.past.map(w => { const b = button('', w.title, () => dropPast(w.id)); b.title = '누르면 더 참고하지 않습니다'; return b; }));
  renderUsingSources();
  ans.placeholder = status === 'wait' ? '기다리는 동안 다음 생각을 적어 둘 수 있습니다' : status === 'idle' && !split ? '예: 봄에 열 강의, 새 앱 아이디어, 이사 준비' : '떠오르는 대로 답해 보세요';
  $('send').textContent = status === 'wait' ? '기다리는 중' : status === 'idle' ? '시작하기' : '답하기';
  $('send').disabled = status === 'wait' || !ans.value.trim();
  $('foot').textContent = `적은 글은 ${conf.ai}를 거쳐 ${SENT[conf.ai]} 전송됩니다. ` + (calls ? `이 앱이 이 주제에서 AI를 부른 횟수: ${calls}번(계정 사용량과 별개).` : '답할 때마다 AI를 한 번 부릅니다.');
  persist();
}
// 보드를 만질 때마다 질문이 다시 떠오르지 않도록, 내용이 바뀐 때만 새로 그린다.
function renderNow() {
  const { status, now, why, resumed, since } = talk, key = JSON.stringify([cur, status, why, now && now.question, resumed, hintsOpen, conf.ai, idleText(), since]);
  if (key === nowKey) return;
  nowKey = key;
  const box = make('section', 'now'); box.id = 'now';
  if (status === 'idle') {
    box.append(make('h2', '', idleText()), make('p', '', '주제를 적으면 AI가 한 번에 하나씩 묻고, 답하는 동안 옆의 보드가 채워집니다.'));
    if (!isSplit()) box.append(button('text fix', '질문 없이 바로 적기', () => setWay('write')));
  } else if (status === 'wait') {
    const bones = make('div', 'bones'), row = make('div', 'row'), sec = make('b', '', seconds()); sec.id = 'sec';
    bones.append(make('i'), make('i'));
    const line = make('p', '', `${talk.ai || conf.ai}가 ${openTurn() ? '답을 읽고 보드에 붙일 글을 고르는 중 ' : freshPast().length ? '지난 작업을 읽고 질문을 고르는 중 ' : talk.sourceFirst ? '자료의 발췌를 읽고 질문을 고르는 중 ' : '다음 질문을 고르는 중 '}`); line.append(sec);
    row.append(line, button('btn', '멈추기', () => { stopTalk(); render(); renderTalk(true); afterTalk(); }));
    box.append(bones, row);
  } else if (status === 'fail') {
    const swap = otherAi(), limit = why.kind === 'limit' && talk.ai === conf.ai, row = make('div', 'row');
    box.append(make('p', 'bad', why.text));
    box.append(make('p', '', '적은 답은 대화에 그대로 있고, 보드도 바뀌지 않았습니다.' + (limit ? ` ${swap}로 바꿔도 지금까지의 대화가 이어집니다.` : '')));
    const again = button('btn' + (limit || ['login', 'missing', 'key'].includes(why.kind) ? '' : ' main'), '다시 보내기', () => { callTalk(); ans.focus(); });
    const change = button('btn' + (limit ? ' main' : ''), `${swap}로 바꿔 보내기`, () => { setAi(swap); callTalk(); ans.focus(); });
    if (why.kind === 'login') row.append(button('btn main', `${talk.ai} 로그인`, () => { openSetup(); loginTo(talk.ai); }));
    if (why.kind === 'key') row.append(button('btn main', '로그인 상태 보기', openSetup));
    if (why.kind === 'missing') row.append(button('btn main', `${talk.ai} 설치`, openSetup));
    row.append(...(limit ? [change, again] : [again, change]), button('btn', '질문 없이 바로 적기', () => setWay('write'))); box.append(row);
    if ((freshPast().length || talk.sourceFirst) && talk.queue.length && !openTurn()) row.append(button('btn', '미뤄 둔 질문으로 돌아가기', skipNew));
  } else {
    for (const text of [resumed, now.reflect]) if (text) box.append(make('p', '', text));
    box.append(make('h2', '', now.question), ...basisEls(now.material));
    if (hintsOpen) {
      const list = make('div', 'hints'); list.append(make('p', '', '가까운 것을 눌러 가져온 뒤 내 말로 고쳐 보세요. 가져오기만 해서는 보드에 붙지 않습니다.'));
      for (const h of now.hints) list.append(button('', h, () => { ans.value = (ans.value.trim() ? ans.value.trim() + '\n' : '') + h; hintsOpen = false; renderTalk(); grow(); ans.focus(); }));
      box.append(list);
    }
  }
  $('now').replaceWith(box);
}
const flash = (el, gap) => el.animate(['currentColor', 'transparent'].map(color => ({ outline: `3px solid ${color}`, outlineOffset: `${gap}px` })), 1600);
// 화면 밖에 있으면 보이게 한다.
function showBox(id) {
  const p = pos.get(id), x = p.x * view.k + view.x, y = p.y * view.k + view.y;
  if (x < leftPad() || y < 0 || x + p.w * view.k > board.clientWidth || y + p.h * view.k > board.clientHeight) fit();
}
// 접힌 가지 안의 글이면 그 글까지의 상위만 펴고, 포스트잇이면 그 글이 보이는 단계로 옮긴다.
function reveal(id) {
  if (boxOf(id)) return;
  const g = groupOf(id);
  if (!isMap()) { const up = parentOf(g.items, atOf(g.items, id)); return goInto(up ? up.id : null); }
  g.folded = false;
  for (let up = parentOf(g.items, atOf(g.items, id)); up; up = parentOf(g.items, atOf(g.items, up.id))) up.folded = false;
  render();
}
function locate(id) {
  if (!groupOf(id)) return;
  reveal(id); showBox(id);
  // 마인드맵의 글은 벽 위에 바로 놓여, 글자색 테두리가 어두운 벽에 묻히지 않게 안쪽에 그린다.
  flash(els.get(id), isMap() ? -3 : 4);
}
async function toSource(id) {
  const { imported, named_by } = findNote(id);
  if (imported) return showOrigin(imported);
  if (named_by) return say('AI가 이름 지은 그룹을 다른 글의 하위로 옮긴 것입니다');
  if (!talk.turns.some(o => o.notes.some(n => n.id === id))) await loadEarlier(true);
  const t = talk.turns.find(o => o.notes.some(n => n.id === id));
  if (!t) return say('고치기 전의 답에서 나온 글이라 대화에 남아 있지 않습니다');
  if (!talkOn()) setWay('talk');
  const el = log.querySelector(`[data-t="${t.id}"]`);
  log.scrollTo({ top: el.offsetTop - 32, behavior: 'smooth' }); flash(el, 4);
}

function grow() { ans.style.height = 'auto'; ans.style.height = Math.min(180, ans.scrollHeight) + 'px'; $('send').disabled = talk.status === 'wait' || !ans.value.trim(); }
ans.addEventListener('input', () => { grow(); clearTimeout(draftTimer); draftTimer = setTimeout(persist, 500); });
ans.addEventListener('keydown', e => { if (e.key !== 'Enter' || e.shiftKey || composing(e)) return; e.preventDefault(); answer(); });
$('send').onclick = answer; $('other').onclick = otherQuestion;
$('hint').onclick = () => { hintsOpen = !hintsOpen; renderTalk(); };
const focusInput = () => (talkOn() ? ans : inp).focus();
function setWay(w) { app.dataset.way = w; render(); renderTalk(true); fit(); focusInput(); }
$('wTalk').onclick = () => setWay('talk'); $('wWrite').onclick = () => setWay('write');

/* ---------- 지난 작업 ---------- */
// 앱이 이 컴퓨터의 기록에서 찾는다. 「질문에 활용하기」를 누르기 전에는 아무것도 전송하지 않는다.
let pastOpen = false, pastTimer = 0;
const picked = new Map();     // 고른 작업의 번호 -> 작업
const related = new Map();    // 주제의 번호 -> 그 주제와 관련된 작업. 앱을 끌 때까지만 기억한다
let search = { run: 0, words: '', list: null, error: '' };  // 마지막 검색. 찾는 중이면 list가 null이다
const pastWords = () => $('pastFind').value.trim();
const freshPast = () => talk.past.filter(w => w.fresh);

async function searchPast(words) {
  const topicId = cur, run = nextCall();
  search = { run, words, list: null, error: '' };
  let list = [], error = '';
  try { list = await invoke('find_past', { search: run, topic: talk.topic || state.title, words }); } catch (e) { error = `지난 작업을 찾지 못했습니다. ${e}`; }
  if (search.run !== run) return;
  // 보내는 날짜이기도 하므로 「오늘」이라고 적지 않는다.
  search.list = list.map(({ id, title, place, modified, lines }) => ({ id, title, from: `${place}, ${dateOf(modified)}`, lines }));
  search.error = error;
  if (!words && !error) related.set(topicId, search.list);
  if (pastOpen) renderPast();
  renderTalk();
}
function stopSearch() {
  clearTimeout(pastTimer); search = { run: nextCall(), words: '', list: [], error: '' };
  invoke('stop_past', { search: search.run });
}
// 주제마다 한 번만 저절로 찾는다.
function findRelated() {
  if (talk.status === 'idle' || related.has(cur) || (!search.list && !search.words)) return;
  searchPast('');
}
const unused = list => list.filter(w => !talk.past.some(o => o.id === w.id));
function renderPast() {
  const words = pastWords(), ready = words ? search.words === words && search.list : related.get(cur);
  // 고른 작업은 찾는 말을 바꿔도 남겨, 보이지 않는 글이 전송되지 않게 한다.
  const list = unused(ready || []), rest = [...picked.values()].filter(w => !list.some(o => o.id === w.id)), top = $('jobs').scrollTop;
  $('jobs').replaceChildren(...[...rest, ...list].map(w => {
    const el = make('label', 'job'), box = make('input'), body = make('span'), on = picked.has(w.id);
    box.type = 'checkbox'; box.checked = on; box.dataset.p = w.id;
    box.onchange = () => { if (box.checked) picked.set(w.id, w); else picked.delete(w.id); renderPast(); const again = $('jobs').querySelector(`[data-p="${CSS.escape(w.id)}"]`); if (again) again.focus(); };
    body.append(make('b', '', w.title), make('small', '', w.from));
    if (on) { const ul = make('ul'); ul.append(...w.lines.map(l => make('li', '', l))); body.append(make('small', '', '보낼 내용'), ul); }
    el.append(box, body); return el;
  }));
  if (!list.length) $('jobs').append(make('p', '', search.error || (!ready ? '이 컴퓨터의 기록에서 찾는 중입니다. 기록이 많으면 조금 걸립니다.' : words ? '찾는 말이 든 작업이 없습니다.' : '이 주제와 관련된 작업을 찾지 못했습니다. 다른 말로 찾아 보세요.')));
  $('jobs').scrollTop = top;
  $('pastUse').disabled = !picked.size;
  renderPastNote();
}
function renderPastNote() {
  $('pastNote').textContent = picked.size ? `고른 ${picked.size}개의 제목, 출처와 「보낼 내용」이 ${conf.ai}를 거쳐 ${SENT[conf.ai]} 전송됩니다. 작업마다 첫 질문에는 모두 보내고, 그 뒤로는 참고를 그만둘 때까지 답할 때마다 관련된 것 2개씩 보냅니다. 비밀번호나 토큰처럼 보이는 값은 (가림)으로 바꿨지만 빠진 것이 있을 수 있으니, 비밀번호나 개인정보가 없는지 확인해 주세요.` : '작업을 고르면 보낼 내용을 먼저 보여 줍니다.';
}
function showPast(on) {
  pastOpen = on; picked.clear(); $('pastFind').value = ''; clearTimeout(pastTimer);
  findRelated();
  if (on) renderPast();
  renderTalk(true); (on ? $('pastFind') : ans).focus();
}
const postpone = () => talk.queue.unshift({ ...talk.now, queued: talk.now.queued || 'later' });
// 고른 작업에서 나온 질문을 먼저 묻고, 답하지 않은 지금 질문은 그 뒤로 미룬다.
function usePast() {
  if (!picked.size || talk.status !== 'ask') return;
  talk.past.push(...[...picked.values()].map(w => ({ ...w, fresh: true })));
  postpone();
  showPast(false); callTalk(); ans.focus();
}
function dropPast(id) {
  talk.past = talk.past.filter(w => w.id !== id); talk.queue = talk.queue.filter(q => q.queued !== id); renderTalk();
}
// 지난 작업이나 자료에서 질문을 받지 못했을 때, 미뤄 둔 원래 질문으로 돌아간다.
function skipNew() {
  talk.past = talk.past.filter(w => !w.fresh);
  Object.assign(talk, { status: 'ask', why: null, now: talk.queue.shift(), sourceFirst: false }); renderTalk(true); ans.focus();
}
// AI의 답에서 다음에 물을 것을 고른다. 차례를 기다리는 질문이 있으면 AI의 새 질문은 「다른 질문」으로 남긴다.
function nextAsk({ reflect, question, hints, others, material }, asked) {
  const sourceFirst = talk.sourceFirst; talk.sourceFirst = false;
  if (asked.length) {
    const made = [{ question, hints, material }, ...others].slice(0, asked.length);
    const queued = made.map((q, n) => ({ ...q, reflect: !n && reflect || `지난 작업 「${asked[n].title}」에서 나온 질문입니다.`, others: [], queued: asked[n].id }));
    // 기다리는 동안 참고를 그만둔 작업의 질문은 묻지 않는다.
    talk.queue.unshift(...queued.filter(q => talk.past.some(w => w.id === q.queued)));
    asked.forEach(w => { w.fresh = false; });
    return talk.queue.shift();
  }
  const waiting = sourceFirst ? null : talk.queue.shift();
  if (!waiting) return { reflect, question, hints, others, material };
  return { ...waiting, reflect: waiting.queued === 'later' ? reflect : waiting.reflect, others: [...waiting.others, { question, hints, material }] };
}
$('pastOpen').onclick = () => showPast(true); $('pastClose').onclick = () => showPast(false); $('pastUse').onclick = usePast;
$('pastFind').addEventListener('input', () => {
  clearTimeout(pastTimer);
  const words = pastWords();
  if (!words) findRelated();
  // 글자마다 기록 전체를 다시 읽지 않도록 입력이 멈춘 뒤에 찾는다.
  else if (words !== search.words) pastTimer = setTimeout(() => { searchPast(words); renderPast(); }, 400);
  renderPast();
});
$('past').addEventListener('keydown', e => { if (e.key === 'Escape' && !composing(e)) { e.stopPropagation(); showPast(false); } });

/* ---------- 주제마다 보드 하나와 대화 하나 ---------- */
let opening = 0, shelf = [];
const blank = () => ({ title: '새 주제', skin: 'studio', groups: [], pending: [], calls: 0, draft: '', talk: null });
function dateOf(millis) {
  const d = new Date(millis), year = d.getFullYear();
  return `${year === new Date().getFullYear() ? '' : `${year}년 `}${d.getMonth() + 1}월 ${d.getDate()}일`;
}
const dayOf = millis => new Date(millis).toDateString() === new Date().toDateString() ? '오늘' : dateOf(millis);
// 지금 주제를 다 저장했거나 따로라도 두었으면 true다. 그렇지 못한 채 다른 주제로 옮기면 쓴 글이 사라진다.
async function saved() { return await stored() || rescued; }
// seed: 새 대화의 답 칸에 미리 적어 둘 주제. 연 대화가 바뀌었으면 true다.
async function openTopic({ id }, seed = '') {
  const mine = ++opening;
  closePops();
  if (id === cur || holdSheet() || cur && !await saved()) return false;
  let opened;
  try {
    opened = await readTopic(id);
  } catch (e) { say(String(e), 15000); if (gateState) gateState.error = String(e); return false; }
  if (mine !== opening) return false;
  show(id, opened);
  if (seed) { ans.value = seed; grow(); persist(); }
  if (opened.notices.length) say(opened.notices.join(' '), 15000);
  return true;
}
// 새 대화를 시작했으면 true다. 폴더를 먼저 정한다.
async function newTopic(title = '') {
  closePops();
  if (holdSheet()) return false;
  return await showGate(title) === 'new';
}
// 폴더에서 읽은 대화를 화면에 올린다.
function show(id, { topic, earlier, modified, path }) {
  const keepSheet = id === cur && isDirty();  // 같은 대화를 다시 읽을 때 보관하지 않은 발췌를 잃지 않게 한다
  if (cur) {
    if (drag) endDrag(null, true);
    stopTalk(); persist();
    if (busy) { stopCall(busy.call); busy = null; }
  }
  clearTimeout(timer); clearTimeout(draftTimer);
  stopSearch(); picked.clear();
  failed = null; owed = hintsOpen = pastOpen = clash = rescued = false; history = []; undone = [];
  cur = id; entered = null; fromFile(topic); talk.earlier = earlier; lastSaved = JSON.stringify({ ...toFile(), draft: '' }); lastTyped = ans.value; showSaved(true);
  $('folderNow').textContent = path; inp.disabled = ans.disabled = false;
  state.pending.forEach(i => tried.add(i.id));
  if (talk.status === 'ask' && talk.turns.length) { const day = dayOf(modified); talk.resumed = `${day === '오늘' ? day : `${day}에`} 멈춘 질문에서 이어집니다.`; }
  render(); renderTalk(true); grow(); fit(false); focusInput(); findRelated(); if (!keepSheet) showSources(); loadMemory();
}
async function listTopics() {
  await saved();
  try {
    const { topics, problems } = await invoke('list_topics');
    shelf = topics;
    if (problems.length) say(problems.join(' '), 30000);
  } catch (e) { return say(String(e), 15000); }
  findTopics();
}
// 글과 대화의 내용은 앱이 파일을 읽어 찾고, 맞는 대화의 번호만 받는다.
let shelfFound = null, findTimer = 0, finds = 0;
function findTopics() {
  const words = $('boardFind').value.trim(), mine = ++finds;
  clearTimeout(findTimer);
  if (!words) { shelfFound = null; return renderTopics(); }
  findTimer = setTimeout(async () => {
    try { const ids = await invoke('find_topics', { words }); if (mine === finds) { shelfFound = new Set(ids); renderTopics(); } } catch (e) { say(String(e), 10000); }
  }, 300);
}
function renderTopics() {
  const list = shelf.filter(t => !shelfFound || shelfFound.has(t.id));
  if ($('boardSort').value === 'name') list.sort((a, b) => a.title.localeCompare(b.title, 'ko'));
  $('boards').replaceChildren(...list.map(t => topicRow(t, openTopic, listTopics, why => { if (why) say(why, 10000); })));
  if (!list.length) $('boards').append(make('p', '', '찾는 말이 든 주제가 없습니다.'));
}
$('boardFind').addEventListener('input', findTopics); $('boardSort').onchange = renderTopics;
$('newBoard').onclick = () => { newTopic(); };

/* ---------- 설정 ---------- */
function closePops() { document.querySelectorAll('.pop').forEach(p => { p.hidden = true; }); document.querySelectorAll('[data-pop]').forEach(b => b.setAttribute('aria-expanded', 'false')); }
function openPop(name) { const p = $('pop-' + name), was = !p.hidden; closePops(); if (was) return; if (name === 'boards') { $('boardFind').value = ''; listTopics(); } else if (['set', 'ai', 'setup'].includes(name)) showInstalled(); p.hidden = false; document.querySelector(`[data-pop=${name}]`).setAttribute('aria-expanded', 'true'); }
document.querySelectorAll('[data-pop]').forEach(b => { b.onclick = () => openPop(b.dataset.pop); });
// 바깥을 누르면 위에 뜬 것부터 하나씩 닫는다. 펼침 창은 어디를 눌러도, 자료 화면은 빈 곳을 눌렀을 때만 닫는다.
// 자료 화면은 옆에 두고 보드의 글을 옮기거나 답을 적기도 하고, 읽는 중에는 결과를 보여 줄 자리다. 고르거나 적던 것은 다시 열면 그대로 있다.
const NOT_BLANK = 'button,input,textarea,select,summary,label,.item,.group,.sheet,.feedback,.toast';
addEventListener('pointerdown', e => {
  if (e.target.closest('.pop,[data-pop]')) return;
  if (document.querySelector('.pop:not([hidden])')) closePops();
  else if (!sheet.hidden && !working && !e.target.closest(NOT_BLANK)) openSheet(false);
}, true);
document.querySelectorAll('input[name=when]').forEach(r => { r.onchange = () => { conf.when = r.value; saveSettings(); renderDock(); schedule(); }; });
document.querySelectorAll('input[name=ai]').forEach(r => { r.onchange = () => chooseAi(r.value); });
// 설정과 상태표시줄에서 사람이 AI를 고르는 길
function chooseAi(name) { failed = null; setAi(name); render(); }
function setAi(name) { conf.ai = name; showSettings(); saveSettings(); renderAiInSources(); }
function showSettings() {
  for (const name of ['when', 'ai']) document.querySelector(`input[name=${name}][value="${conf[name]}"]`).checked = true;
  showAi();
}
// 스킨과 보기 방식은 주제마다가 아니라 앱 전체에 적용한다.
function showLook() {
  if (!SKINS.some(([id]) => id === conf.skin)) conf.skin = 'studio';
  Object.assign(app.dataset, { skin: conf.skin, mode: conf.view }); $('status').dataset.skin = conf.skin; cache.clear();
  $('mNote').setAttribute('aria-pressed', !isMap()); $('mMap').setAttribute('aria-pressed', isMap());
  $('skins').style.setProperty('--sel', getComputedStyle(app).getPropertyValue('--accent'));
  document.querySelectorAll('.skin').forEach(b => b.setAttribute('aria-pressed', b.dataset.skin === conf.skin));
}
function setSkin(name) { conf.skin = name; showLook(); saveSettings(); render(); fitIfHidden(); }
function setView(name) { conf.view = name; showLook(); saveSettings(); render(); fit(); }
$('mNote').onclick = () => setView('note'); $('mMap').onclick = () => setView('map');
$('skins').append(...SKINS.map(([id, label]) => {
  const b = button('skin', '', () => setSkin(id)); b.dataset.skin = id;
  b.innerHTML = '<i><u class="c1"></u><u class="c3"></u><u class="c4"></u></i><span></span>'; b.lastChild.textContent = label;
  return b;
}));
// 앱에서 쓰는 Codex의 로그인은 터미널의 Codex와 따로다. 전역 지침이 함께 전송되지 않게 홈을 나눴기 때문이다.
let signingIn = 0;  // 로그인을 기다리는 호출의 번호
const SIGNING_IN = '브라우저에서 로그인을 마치면 이어집니다. 10분까지 기다립니다.';
function showCodex() {
  const { version, login: ok } = ais.codex;
  $('codexLogin').hidden = !version;
  $('codexState').textContent = signingIn ? SIGNING_IN : ok ? '이 앱에서 쓸 Codex에 로그인되어 있습니다.' : 'Codex를 쓰려면 이 앱에서 한 번 더 로그인해야 합니다. 터미널에서 쓰는 Codex의 로그인은 읽거나 바꾸지 않습니다.';
  $('codexIn').hidden = !!signingIn || ok; $('codexStop').hidden = !signingIn; $('codexOut').hidden = !!signingIn || !ok;
}
async function codexLogin() {
  if (signingIn) return;
  signingIn = nextCall(); drawSetup();
  let why = '';
  try { await invoke('codex_login', { call: signingIn }); } catch (e) { why = String(e); }
  signingIn = 0; say(why || '이 앱에서 쓸 Codex에 로그인했습니다', 6000);
  await showInstalled(); usageMayChange();
}
$('codexIn').onclick = codexLogin; $('codexStop').onclick = () => { if (signingIn) stopCall(signingIn); };
$('codexOut').onclick = async () => {
  try { await invoke('codex_logout'); say('이 앱의 Codex에서 로그아웃했습니다'); } catch (e) { say(String(e), 8000); }
  await showInstalled(); usageMayChange();
};

/* ---------- 시작 ---------- */
addEventListener('resize', () => fit(false));
async function start() {
  const notices = []; let broken = null;
  try {
    const { data, kept } = await invoke('load_settings');
    if (data) Object.assign(conf, data);
    broken = kept;
  } catch (e) { notices.push(`설정을 읽지 못해 기본값을 씁니다. ${e}`); }
  showSettings(); showLook();
  try {
    const kept = await invoke('move_old_board');
    if (kept) notices.push(`예전 보드를 읽을 수 없어 따로 보존했습니다. ${kept}`);
  } catch (e) { notices.push(`예전 보드를 주제로 옮기지 못했습니다. 원본은 그대로 있습니다. ${e}`); }
  // 폴더를 정하기 전에는 빈 화면만 그려 두고 아무것도 저장하지 않는다.
  fromFile(blank()); render(); fit(false);
  if (broken) {
    // 켜 둔 사람의 글이 말없이 구독으로 가지 않게, 새로 저장하기 전에 정한다.
    const by = await choose('저장된 설정을 읽을 수 없어 기본값으로 시작합니다', [`읽을 수 없는 설정은 따로 보존했습니다. ${broken}`, 'Claude Code를 구독으로 부를지, 이미 해 둔 API 키로 부를지 정해 주세요. API 키로 부르면 구독이 아니라 API 요금이 청구됩니다. 설정에서 언제든 바꿀 수 있습니다.'], [['plan', '구독으로 부르기'], ['key', 'API 키로 부르기']]);
    conf.api_key = by === 'key';
    if (!await saveSettings()) notices.push('설정을 저장하지 못했습니다. 설정에서 다시 정해 주세요.');
  }
  await showGate('', notices);
}
inp.disabled = ans.disabled = true;
// 자료 화면(source.js)까지 다 읽은 뒤에 시작한다.
addEventListener('DOMContentLoaded', start);
