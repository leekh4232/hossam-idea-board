'use strict';
// 주제마다 두는 자료. 앱이 이 컴퓨터에서 글을 뽑고, 사람이 고르고 고친 발췌만 사본에 「고름」으로 남긴다.
// AI로는 「질문에 활용하기」에서 확인한 발췌만 간다. 보낼 것은 src-tauri/src/evidence.rs가 고른다.
// 자료의 글은 믿을 수 없으므로 언제나 textContent로만 그린다.
const sheet = $('sheet');
const PIECES_SHOWN = 100;
const EDIT_MAX = 4000;  // 발췌 하나가 한 번에 보낼 양(ai.rs의 TALK_MATERIAL)을 넘지 않게 한다
const PIECE_KIND = { text: '', note: '설명', code: '코드', output: '출력' };
const FORMATS = 'MD, TXT, ipynb, PDF, docx';
let sources = [];  // 조각은 고른 것만 들어 있다. 나머지는 자료를 열 때 읽는다
// 지금 보는 면. name: list, paste, detail(발췌 고르기), copy(원본을 복사할지 묻기), pick(여러 자료의 발췌를 이어 고르기), diff(갱신한 것과 견주기), send(보낼 내용 확인). make.js의 make(만들기), draft(편집본). chat.js의 chats(가져온 대화), bundle(묶음의 목록), sessions(이 컴퓨터의 세션 목록), parts(긴 세션의 범위), plan(정리로 보낼 내용), digest(정리), board(보드에 넣은 가져온 글의 확인). folder.js의 folder(등록한 폴더), found(폴더에서 찾은 글)
let panel = { name: 'list' };
// 자료를 읽거나 저장하는 동안의 안내. 그만두면 번호가 바뀌어 늦게 온 결과를 버린다.
let working = '', workRun = 0, workStop = null;
let sourceError = null;  // { text, paste } paste가 있으면 직접 붙여 넣는 길을 함께 보인다

const shownPiece = p => p.edit || p;
const placeAndText = p => { const { place, text } = shownPiece(p); return { place, text }; };
const pickedOf = s => s.pieces.filter(p => p.picked);
const isAllowed = p => p.allowed.includes(conf.ai);
// 가져온 대화와, 원본이 읽지 않기로 한 자리에 있는 자료는 질문과 만들기에 쓰지 않는다.
const inUse = () => sources.filter(s => !s.chat && s.using && !s.blocked && pickedOf(s).length);
const sendable = () => inUse().filter(s => pickedOf(s).some(isAllowed));
const unconfirmed = () => inUse().flatMap(pickedOf).filter(p => !isAllowed(p)).length;
const openEditor = () => sheet.querySelector('.piece textarea');
const isDirty = () => panel.name === 'detail' && (panel.dirty || !!openEditor()) || panel.name === 'pick' && !!openEditor() || panel.name === 'copy' || panel.name === 'diff' && panel.accepted.size > 0 || panel.name === 'found' && panel.chosen.size > 0;
const dayTime = millis => `${dayOf(millis)} ${new Date(millis).toLocaleTimeString('ko', { hour: 'numeric', minute: '2-digit' })}`;

/* ---------- 열고 닫기 ---------- */
const isMaking = () => panel.name === 'make' || panel.name === 'draft';
function showOpened() {
  $('srcOpen').setAttribute('aria-expanded', !sheet.hidden && !isMaking()); $('makeOpen').setAttribute('aria-expanded', !sheet.hidden && isMaking());
}
function openSheet(on) {
  if (on) closePops();
  sheet.hidden = !on; showOpened();
  if (!on) return focusInput();
  if (!holdEditor()) { renderSheet(); sheet.focus(); }
}
// 자료 화면에서 누른 글쇠는 뒤의 보드에 닿지 않게 한다. 다시 그리느라 초점을 잃었을 때도 같다.
function inSheet(e) {
  if (sheet.hidden || !(sheet.contains(e.target) || e.target === document.body)) return false;
  if (e.key === 'Escape' && !composing(e)) openSheet(false);
  return true;
}
// 확인하지 않은 발췌가 있으면 주제를 옮기지 않는다.
function holdSheet() {
  if (!isDirty()) return false;
  openSheet(true); say('자료에 아직 확인하지 않은 변경이 있습니다. 먼저 보관하거나 버려 주세요', 6000);
  return true;
}
function go(next) { panel = next; sourceError = null; renderSheet(); sheet.scrollTop = 0; }
const toList = () => go({ name: 'list' });

async function showSources() {
  const topic = cur;
  stopWork(); sources = []; folders = []; digests = new Map(); resetMaking(); panel = { name: 'list' }; sourceError = null; renderSheet();
  try {
    const list = await invoke('list_sources', { topic });
    if (cur !== topic) return;
    sources = list.items;
    const [kept, places] = await Promise.all([invoke('list_digests', { topic }), invoke('list_folders', { topic })]), problems = [...list.problems, ...kept.problems, ...places.problems];
    if (cur !== topic) return;
    folders = places.items;
    digests = new Map(kept.items.map(d => [d.id, d]));
    problems.push(...await loadPastes(topic));
    if (cur !== topic) return;
    if (problems.length) say(problems.join(' '), 15000);
  } catch (e) { if (cur === topic) say(`자료를 읽지 못했습니다. ${e}`, 15000); }
  renderSheet();
}
function stopWork() {
  workRun++; working = '';
  if (workStop) workStop();
  workStop = null;
}
// 한 번에 하나만 한다. stop은 그만둘 때 부른다. 그만뒀거나 주제를 옮겼으면 undefined, 실패했으면 까닭을 보이고 undefined다.
async function work(text, paste, run, stop = null) {
  if (working) return undefined;
  const mine = ++workRun;
  working = text; workStop = stop; sourceError = null; renderSheet();
  let result, error = null;
  try { result = await run(); } catch (e) { error = { text: String(e), paste }; }
  if (mine !== workRun) return undefined;
  working = ''; workStop = null; sourceError = error; renderSheet();
  // 긴 발췌를 내려 보던 중이면 위의 까닭이 보이지 않는다.
  if (error && (sheet.hidden || !['list', 'chats'].includes(panel.name))) say(error.text, 8000);
  return error ? undefined : result;
}

/* ---------- 넣기, 보관, 갱신, 삭제 ---------- */
// onRead: 읽었을 때, onKept: 확인하고 보관했을 때 그 자료의 번호로 부른다.
async function addSource(text, command, args, onKept, onRead) {
  const source = await work(text, command !== 'paste_chat', () => invoke(command, args));
  if (!source) return;
  if (onRead) onRead(source.id);
  go(detailOf(source, { fresh: true, dirty: true, onKept }));
}
// 낱개로 고른 파일의 원본을 작업 폴더에 복사할지 묻는다. 복사하면 true, 아니면 false, 등록을 그만두면 null이다.
const askCopy = files => new Promise(done => go({ name: 'copy', files, done }));
// 한 번에 여럿을 등록한다. read는 { added, known, missed }(source.rs의 Batch)를 준다.
// 하나만 넣었으면 바로 발췌를 고른다. 여럿이면 하나도 고르지 않은 사본으로 보관해, 고른 표시가 언제나 사람이 고른 것이게 한다.
async function addSources(text, read, onKept) {
  const topic = cur;
  const got = await work(text, true, async () => {
    const got = await read();
    if (got && got.missed.length === 1 && !got.added.length && !got.known.length) throw got.missed[0].why;
    return got;
  });
  if (!got) return;
  const { added, known, missed } = got, files = added.filter(s => s.copyable !== undefined);
  const copy = files.length ? await askCopy(files) : false;
  if (copy === null) { toList(); return say('등록하지 않았습니다. 원본은 그대로입니다'); }
  if (added.length === 1 && !known.length && !missed.length) return go(detailOf(added[0], { fresh: true, dirty: true, onKept, copy }));
  if (files.length) toList();
  const keptIds = [];
  const result = await work('자료를 보관하는 중', true, async () => {
    const mine = workRun;
    if (added.length && !await stored()) throw '주제를 저장하지 못해 자료도 보관하지 않았습니다.';
    for (const source of added) {
      if (mine !== workRun) return null;
      try {
        const { kept } = await saveSource(topic, { ...source, pieces: source.pieces.map(p => ({ ...p, picked: false })) }, copy && source.copyable !== undefined);
        keptIds.push(kept.id); if (onKept) onKept(kept.id);
        // 기다리다 그만뒀어도 보관은 끝나 있으므로 목록에는 넣는다.
        if (cur === topic) putSource(kept);
        if (mine !== workRun && panel.name === 'list') renderSheet();
      } catch (e) { missed.push({ name: source.alias, why: String(e) }); }
    }
    return true;
  });
  if (!result) return;
  const count = keptIds.length, same = known.length && `이미 등록한 자료는 그대로 두었습니다(${known.join(', ')}). 원본이 바뀌었으면 「직접 갱신」을 눌러 주세요`;
  toList(); if (count) await openPick(keptIds[0]);
  showMissed(missed, true);
  say([count && `자료 ${count}개를 등록했습니다. 아직 고른 발췌가 없으니 쓸 곳을 골라 주세요`, same, missed.length && `${missed.length}개는 등록하지 못했습니다`].filter(Boolean).join('. '), 10000);
}
function showMissed(missed, paste) {
  if (!missed.length) return;
  sourceError = { text: missed.map(({ name, why }) => `${name}: ${why}`).join('\n'), paste }; renderSheet();
}
const pickFiles = () => { const topic = cur; return addSources('자료를 읽는 중', () => invoke('pick_source', { topic })); };
// 붙여 넣으려고 적던 글. 주제마다, 일반 글과 AI 대화를 따로 둔다. 보관할 때까지 이 컴퓨터에 저장해 앱을 껐다 켜도 남는다.
// source는 이 글로 만든 자료의 번호다. 등록하자마자 꺼졌어도 다시 켰을 때 같은 글이 남아 두 번 등록되지 않게 한다.
const pastes = new Map();
const newPaste = () => ({ id: `paste-${uid('')}`, title: '', text: '', source: '' });
const filledPastes = chat => pastesOf(chat).filter(p => p.text.trim());
let pasteSaving = Promise.resolve();
const pasteTimers = new Map();  // 글의 번호 -> { timer, run }
const lostPastes = new Map();   // 저장하지 못한 글의 번호 -> run
// 잠깐 멈추면 저장한다. now이면 바로 저장하고, data가 null이면 지운다.
function savePaste(entry, chat, now = false, data = { ...entry, chat }) {
  const topic = cur, { id } = entry;
  clearTimeout(pasteTimers.get(id)?.timer);
  const run = () => {
    pasteTimers.delete(id);
    pasteSaving = pasteSaving.then(() => invoke('save_typing', { topic, id, data })).then(() => { lostPastes.delete(id); }, e => { lostPastes.set(id, run); say(`붙여 넣은 글을 저장하지 못했습니다. 앱을 끄면 사라질 수 있습니다. ${e}`, 10000); });
  };
  if (now) run(); else pasteTimers.set(id, { timer: setTimeout(run, 500), run });
}
// 기다리던 것과 저장하지 못한 것까지 저장한다. 하나라도 저장하지 못했으면 false다.
async function keepPastes() {
  pasteTimers.forEach(({ timer, run }) => { clearTimeout(timer); run(); });
  await pasteSaving;  // 새로 적은 것이 먼저 저장되어야, 앞에 실패한 옛 글이 그것을 덮지 않는다
  lostPastes.forEach(run => run());
  await pasteSaving; return !lostPastes.size;
}
// 화면에 적던 글이 있으면 그것이 더 새것이다. 이미 자료가 된 글은 지운다.
async function loadPastes(topic) {
  await pasteSaving;
  const kept = await invoke('load_pastes', { topic });
  if (cur !== topic) return [];
  for (const { chat, ...entry } of kept.items) {
    if (sources.some(s => s.id === entry.source)) { savePaste(entry, chat, true, null); continue; }
    const entries = pastesOf(chat);
    if (entries.some(p => p.id === entry.id)) continue;
    if (entries.length === 1 && !entries[0].title && !entries[0].text) entries.pop();
    entries.push({ ...newPaste(), ...entry, source: '' });
  }
  return kept.problems;
}
function pastesOf(chat) {
  const key = `${cur}:${chat ? 'chat' : 'text'}`;
  if (!pastes.has(key)) pastes.set(key, [newPaste()]);
  return pastes.get(key);
}
function markPaste(entry, chat, source) { entry.source = source; savePaste(entry, chat, true); }
function dropPaste(entries, entry, chat) {
  const at = entries.indexOf(entry);
  savePaste(entry, chat, true, null);
  if (at >= 0) entries.splice(at, 1);
  if (!entries.length) entries.push(newPaste());
}
function addPastes(entries) {
  const filled = entries.filter(p => p.text.trim());
  return addSources('글을 나누는 중', async () => {
    const got = { added: [], known: [], missed: [] };
    for (const [n, entry] of filled.entries()) {
      const name = entry.title.trim() || (filled.length > 1 ? `붙여 넣은 글 ${n + 1}` : '');
      try { const source = await invoke('paste_source', { name, text: entry.text }); markPaste(entry, false, source.id); got.added.push(source); }
      catch (e) { got.missed.push({ name, why: String(e) }); }
    }
    return got;
  }, id => dropPaste(entries, filled.find(p => p.source === id), false));
}
const detailOf = (source, more) => ({ name: 'detail', heading: source.chat && '발화 고르기', source, dirty: false, find: '', only: false, limit: PIECES_SHOWN, ...more });
const loadSource = id => invoke('load_source', { topic: cur, id });
async function openDetail({ id }) {
  const source = await work('자료를 여는 중', false, () => loadSource(id));
  if (source) go(detailOf(source));
}
// 원본이 있는 자리와, 작업 폴더에 복사해 두었는지.
const originNote = ({ from, format, at, copied }) => format === 'session' ? '컴퓨터에 남은 세션 기록에서 읽음' : from === 'paste' ? '붙여 넣은 글' : at + (copied ? ' (원본을 작업 폴더에 복사해 둠)' : '');
const unitOf = source => source.chat ? '발화' : '발췌';
const toListOf = source => source.chat ? toChats() : toList();
// 다른 곳에서도 바뀐 자료면 고르게 한다. 폴더에 있는 것을 골랐으면 kept 대신 그 자료 전체인 other를 준다.
async function saveSource(topic, source, copy) {
  const save = force => invoke('save_source', { topic, source, copy, force }), { ok, conflict } = await save(false);
  if (ok) return { kept: ok };
  if (await settleCopy(`「${source.alias}」 자료가`, conflict) === 'mine') return { kept: (await save(true)).ok };
  return { other: await invoke('load_source', { topic, id: source.id }) };
}
const briefOf = source => ({ ...source, pieces: pickedOf(source), partial: true });
async function keep(source, copy = false) {
  const topic = cur;
  const saved = await work('보관하는 중', false, async () => {
    if (!await stored()) throw '주제를 저장하지 못해 자료도 보관하지 않았습니다.';
    return saveSource(topic, source, copy);
  });
  if (!saved) return null;
  const { kept, other } = saved;
  if (other) { putSource(briefOf(other)); go(detailOf(other)); say('폴더에 있는 자료를 다시 읽었습니다', 6000); return null; }
  putSource(kept); renderSheet();
  return kept;
}
function putSource(source) {
  const at = sources.findIndex(s => s.id === source.id);
  if (at < 0) sources.push(source); else sources[at] = source;
}
// 고치던 글이 있으면 그것부터 마치게 한다. 목록을 다시 그리면 쓰던 글이 사라진다.
function holdEditor() {
  const open = openEditor();
  if (open) { say('고치던 발췌를 먼저 저장하거나 취소해 주세요'); open.focus(); }
  return !!open;
}
async function confirmPieces() {
  if (holdEditor()) return;
  const { source, onKept, copy } = panel, kept = await keep(source, copy);
  if (kept && onKept) onKept(kept.id);
  if (kept && kept.chat) { if (kept.using && pickedOf(kept).length) toPlan(kept); else toChats(); say(`발화 ${pickedOf(kept).length}개를 보관했습니다. 아직 보내지 않았습니다`); }
  else if (kept) { toList(); say(`발췌 ${pickedOf(kept).length}개를 보관했습니다` + (unconfirmed() ? '. 질문에 쓰려면 「보낼 내용 확인」을 눌러 주세요' : ''), 6000); }
}
async function toggleUsing(source) {
  const topic = cur, kept = await work('바꾸는 중', false, () => invoke('use_source', { topic, id: source.id, using: !source.using }));
  if (kept) { putSource(kept); renderSheet(); }
  if (kept && kept.chat) say(kept.using ? '이 대화를 다시 쓸 수 있습니다. 보내기 전에 다시 확인받습니다' : '이제 이 대화를 보내지 않습니다. 사본은 남습니다');
  else if (kept) say(kept.using ? '이 자료를 다시 참조합니다. 질문에 쓰려면 「보낼 내용 확인」을 다시 눌러 주세요' : '다음 질문부터 이 자료의 발췌를 보내지 않습니다. 이 자료를 근거로 한 앞의 질문도 문장을 빼고 보냅니다. 직접 적은 답과 보드는 그대로입니다', 8000);
}
async function removeSource(source) {
  const topic = cur;
  const done = await work('사본을 지우는 중', false, async () => {
    try { await invoke('delete_source', { topic, id: source.id, seen: source.seen }); return true; }
    catch (e) { await loadSource(source.id).then(now => { if (cur === topic) putSource(briefOf(now)); }).catch(() => {}); throw e; }
  });
  if (!done) return;
  sources = sources.filter(s => s.id !== source.id); digests.delete(source.id); renderSheet();
  say(source.chat ? '가져온 대화와 그 정리를 지웠습니다. 원본은 그대로입니다' : '사본을 지웠습니다. ' + (source.origin.copied ? '작업 폴더에 복사했던 원본도 지웠습니다. 원래 자리의 원본과' : '원본과') + ' 보드, 화면의 대화는 그대로이고, 이 자료를 근거로 한 앞의 질문은 문장을 빼고 보냅니다', 8000);
}
const seenOf = s => pickedOf(s).map(p => ({ source: s.id, piece: p.id, name: s.alias, ...placeAndText(p), who: p.who }));
// 화면에 보인 발췌만 보내도 된다고 적는다. 적었으면 true다.
async function allowSeen(ai, seen) {
  const topic = cur, allowed = await work('확인한 내용을 적는 중', false, () => invoke('allow_sources', { topic, ai, seen }));
  if (allowed) sources = allowed;
  return !!allowed;
}
// 질문이 나와 있으면 미루고 자료를 근거로 새로 묻는다.
async function useSources(ai, seen) {
  if (!await allowSeen(ai, seen)) return;
  if (panel.back === 'make') return toMaking();
  toList(); openSheet(false);
  if (talk.status === 'idle') { talk.sourceFirst = true; return say('대화를 시작하면 이 자료를 근거로 묻습니다'); }
  if (talk.status !== 'ask' || conf.ai !== ai) return say('다음에 AI를 부를 때부터 이 자료를 활용합니다');
  postpone(); talk.sourceFirst = true;
  if (pastOpen) showPast(false);
  if (!talkOn()) setWay('talk');
  callTalk(); ans.focus();
}
async function refresh({ id }) {
  const topic = cur, before = '보관한 사본은 그대로입니다.';
  const read = await work('원본을 다시 읽는 중', false, () => Promise.all([loadSource(id), invoke('reread_source', { topic, id })]).catch(e => { throw `${e} ${before}`; }));
  if (!read) return;
  const [source, reading] = read;
  const changes = compare(source.pieces, reading.pieces);
  if (changes.every(c => c.type === 'same')) return say('원본에서 바뀐 곳이 없습니다');
  go({ name: 'diff', source, notes: reading.notes, changes, accepted: new Set() });
}

/* ---------- 갱신한 것과 견주기 ---------- */
// 차례를 지키며 같은 조각끼리 짝짓고, 그 사이에 남은 것은 앞에서부터 짝지어 「바뀜」으로 본다.
function compare(old, now) {
  const same = (a, b) => a.kind === b.kind && a.text === b.text;
  const n = old.length, m = now.length, wide = m + 1;
  const best = new Uint16Array((n + 1) * wide);  // 조각은 자료마다 3,000개까지다
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) {
    best[i * wide + j] = same(old[i], now[j]) ? best[(i + 1) * wide + j + 1] + 1 : Math.max(best[(i + 1) * wide + j], best[i * wide + j + 1]);
  }
  const changes = []; let gone = [], came = [];
  const flush = () => {
    for (let k = 0; k < Math.max(gone.length, came.length); k++) {
      const a = gone[k], b = came[k];
      changes.push(a && b ? { type: 'changed', old: a, now: b } : a ? { type: 'removed', old: a } : { type: 'added', now: b });
    }
    gone = []; came = [];
  };
  let i = 0, j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && same(old[i], now[j])) {
      flush(); changes.push({ type: old[i].place === now[j].place ? 'same' : 'moved', old: old[i++], now: now[j++] });
    } else if (j >= m || i < n && best[(i + 1) * wide + j] >= best[i * wide + j + 1]) gone.push(old[i++]);
    else came.push(now[j++]);
  }
  flush();
  return changes;
}
// 받아들인 것만 바꾼다. 받아들이지 않은 조각은 글도 고친 것도 그대로 둔다.
async function acceptChanges() {
  const { source, notes, changes, accepted } = panel;
  const pieces = changes.map(c => {
    if (!accepted.has(c)) return c.old;
    if (c.type === 'removed') return null;
    if (c.type === 'added') return { ...c.now, id: uid('p'), picked: false, edit: null };
    if (c.type === 'moved') return { ...c.old, place: c.now.place, edit: c.old.edit && { ...c.old.edit, place: c.old.edit.place === c.old.place ? c.now.place : c.old.edit.place } };
    return { ...c.old, ...c.now, edit: null };
  }).filter(Boolean);
  const kept = await keep({ ...source, notes, pieces, read_at: Date.now() });
  if (kept) { await openDetail(kept); say('받아들인 것만 바꿨습니다. 새로 생긴 조각은 직접 골라야 쓰입니다', 6000); }
}

/* ---------- 그리기 ---------- */
// 면의 이름 -> [제목, 그리는 함수]
const PANELS = { list: ['자료', listPanel], paste: ['글 붙여 넣기', pastePanel], detail: ['발췌 고르기', detailPanel], diff: ['원본에서 바뀐 곳', diffPanel], send: ['보낼 내용 확인', sendPanel], copy: ['원본 복사', copyPanel], pick: ['발췌 이어 고르기', pickPanel] };
function renderSheet() {
  const count = inUse().length;
  $('srcCount').hidden = !count; $('srcCount').textContent = count;
  renderUsingSources(); showOpened();
  if (sheet.hidden) return;
  const [title, draw] = PANELS[panel.name];
  const head = make('header', 'sheet-h');
  const close = button('icon', '', () => openSheet(false)); close.innerHTML = X; close.title = '닫기'; close.setAttribute('aria-label', '닫기');
  head.append(make('h2', '', panel.heading || title), close);
  const body = draw();
  const state = [];
  if (working) {
    const row = make('div', 'row'), cancel = button('btn', '그만두기', () => { stopWork(); renderSheet(); });
    row.append(make('p', '', working)); if (['list', 'chats', 'bundle', 'sessions', 'parts', 'paste'].includes(panel.name) || workStop) row.append(cancel);
    head.append(row);  // 아래로 내려 보던 중에도 보이게 붙어 있는 머리에 둔다
  }
  if (sourceError) {
    state.push(...sourceError.text.split('\n').map(line => make('p', 'bad', line)));
    if (sourceError.paste && panel.name !== 'paste') { const row = make('div', 'row'); row.append(button('btn', '글을 직접 붙여 넣기', () => go({ name: 'paste', chat: sourceError.paste === PASTE_CHAT }))); state.push(row); }
  }
  sheet.replaceChildren(head, ...state, ...body);
  if (working) sheet.querySelectorAll('button:not(.icon), input, textarea, select').forEach(el => { if (!head.contains(el)) el.disabled = true; });
}
// 답 칸 위에 지금 AI로 보내는 자료를 보인다. 확인이 남은 발췌는 보내지 않으므로 따로 알린다.
function renderUsingSources() {
  const el = $('usingSrc'), left = unconfirmed(), used = sendable(), unsure = unsureItems().length;
  const open = (text, next) => button('', text, () => { openSheet(true); if (!isDirty()) next(); });
  el.hidden = !left && !used.length && !unsure;
  if (used.length) el.replaceChildren('활용하는 자료', ...used.map(s => open(s.alias, toList))); else el.replaceChildren('자료');
  if (left) el.append(open(`${conf.ai}로 보내기 전에 확인할 발췌 ${left}개`, () => toSend()));
  if (unsure) el.append(open(`${conf.ai}로 보내기 전에 확인할 가져온 글 ${unsure}개`, () => toBoardCheck()));
}
// 받을 회사가 바뀌면 확인도 다시 받아야 한다. 고치던 발췌는 다시 그리지 않는다.
function renderAiInSources() {
  if (!['detail', 'pick', 'diff', 'paste', 'bundle', 'sessions', 'draft'].includes(panel.name)) renderSheet(); else renderUsingSources();
}
function sentEl(piece) {
  const el = make('article', 'piece'), title = make('header'), { place, text } = placeAndText(piece), sure = isAllowed(piece);
  title.append(make('b', '', place), ...(piece.who ? [make('i', '', WHO[piece.who])] : []), make('i', sure ? '' : 'edited', sure ? '확인함' : '확인 전')); el.append(title, make('p', 'body', text));
  return el;
}
// back이 make면 확인만 하고 만들기로 돌아간다.
const toSend = back => go({ name: 'send', back });
function sendPanel() {
  const ai = conf.ai, used = inUse(), left = unconfirmed(), list = make('div', 'pieces'), foot = make('footer', 'sheet-f'), row = make('div', 'row');
  const seen = used.flatMap(seenOf);
  for (const s of used) {
    const head = make('div', 'row'); head.append(make('h3', '', s.alias), button('btn', '고르거나 고치기', () => openDetail(s)));
    list.append(head, ...pickedOf(s).map(sentEl));
  }
  const fromMake = panel.back === 'make', use = button('btn main', fromMake ? '확인하고 만들기로' : '질문에 활용하기', () => useSources(ai, seen)); use.disabled = !seen.length;
  row.append(use, fromMake ? button('btn', '확인하지 않고 돌아가기', toMaking) : button('btn', '목록으로', toList));
  foot.append(make('p', '', `발췌 ${seen.length}개, ${seen.reduce((sum, p) => sum + p.text.length, 0).toLocaleString()}자` + (left ? `. 확인 전 ${left}개` : '')), row);
  return [
    make('p', '', `아래의 이름, 위치, 글이 ${ai}를 거쳐 ${SENT[ai]} 전송됩니다. ` + (fromMake ? '「확인하고 만들기로」를 눌러도 바로 보내지 않지만, 그 뒤로는' : '「질문에 활용하기」를 누르면 바로, 그 뒤로는') + ` 참조를 중단할 때까지 AI가 질문을 만들 때마다 보내고, 만들기에서도 고를 수 있습니다. 질문에는 양이 많으면 이 가운데 주제와 최근 문답에 관련된 것만 골라 보내고, 질문마다 무엇을 보냈는지 보여 줍니다.`),
    make('p', '', '글이나 위치, 이름이 바뀌거나 발췌를 새로 고르면, 또는 다른 AI로 바꾸면 다시 확인받습니다.'),
    make('p', 'warn', MASK_NOTE), list, foot,
  ];
}
// 자료를 넣는 길. 글을 붙여 넣는 면에도 두어 언제든 옮겨 갈 수 있다.
function addButtons(chat) {
  const here = panel.name === 'paste', paste = button('btn', chat ? '대화 붙여 넣기' : '글 붙여 넣기', () => go({ name: 'paste', chat })); paste.disabled = here;
  return [button(here ? 'btn' : 'btn main', '파일 고르기', chat ? pickChat : pickFiles), chat ? button('btn', '이전 세션 고르기', () => findSessions('')) : button('btn', '폴더 등록', pickFolder), paste];
}
function listPanel() {
  const row = make('div', 'row'), form = make('form', 'row url'), address = make('input', 'find');
  row.append(...addButtons());
  Object.assign(address, { placeholder: 'https://로 시작하는 공개 주소', autocomplete: 'off', spellcheck: false, value: panel.address || '' });
  address.setAttribute('aria-label', '웹페이지 주소'); address.oninput = () => { panel.address = address.value; };
  form.append(address, make('button', 'btn', '가져오기'));
  form.onsubmit = e => { e.preventDefault(); if (address.value.trim()) addSource('페이지를 가져와 읽는 중', 'fetch_source', { address: address.value }); };
  const unsure = unsureItems().length, board = make('div', 'row');
  if (unsure) board.append(button('btn', '가져온 글 확인', () => toBoardCheck()), make('p', '', `보드에 넣은 가져온 글 가운데 ${conf.ai}로 보내도 되는지 확인하지 않은 것이 ${unsure}개 있습니다.`));
  const list = make('div', 'sources'), papers = sources.filter(s => !s.chat); list.append(...papers.map(sourceEl));
  const unfiled = filledPastes(false).length, waiting = make('div', 'row'), many = make('div', 'row');
  if (unfiled) waiting.append(button('btn', '이어서 등록', () => go({ name: 'paste', chat: false })), make('p', '', `등록하지 않은 글 ${unfiled}개가 있습니다.`));
  if (pickable().length > 1) many.append(button('btn', '발췌 이어 고르기', () => openPick()), make('p', '', unpickedNote()));
  const places = make('div', 'sources'); places.append(...folders.map(folderEl));
  const left = unconfirmed(), send = make('div', 'row'), chats = make('div', 'row'), count = chatsKept().length;
  chats.append(button('btn', 'AI 대화 가져오기', toChats), make('p', '', count ? `가져온 대화 ${count}개` : 'ChatGPT나 Claude에서 내려받은 대화와 이전 세션을 정리합니다.'));
  if (inUse().length) send.append(button('btn' + (left ? ' main' : ''), '보낼 내용 확인', () => toSend()), make('p', '', left ? `${conf.ai}로 보내도 되는지 확인하지 않은 발췌가 ${left}개 있습니다.` : `고른 발췌를 모두 확인해 ${conf.ai}의 질문에 활용하고 있습니다.`));
  return [
    make('p', '', `이 주제에서 참고할 ${FORMATS} 파일이나 그런 파일이 든 폴더, 로그인 없이 볼 수 있는 웹페이지를 넣습니다. 파일과 폴더, 붙여 넣는 글은 한 번에 여러 개를 넣을 수 있습니다. 앱이 이 컴퓨터에서 글만 뽑아 사본으로 보관하고, 원본은 읽기만 합니다. 보관만 해서는 AI로 보내지 않고, 「보낼 내용 확인」에서 「질문에 활용하기」를 누른 발췌만 보냅니다.`),
    row, form, waiting, chats, board, many, send, ...(folders.length ? [places] : []), papers.length ? list : make('p', '', '아직 넣은 자료가 없습니다.'),
  ];
}
function sourceEl(source) {
  const el = make('article', 'source'), row = make('div', 'row'), { from, copied } = source.origin, picked = pickedOf(source).length;
  const unit = unitOf(source), parts = [`고른 ${unit} ${picked}개 / 전체 ${source.total}개`, `${conf.ai}로 보내도 된다고 확인한 ${unit} ${pickedOf(source).filter(isAllowed).length}개`, `${dayTime(source.read_at)}에 읽음`];
  if (source.chat) parts.unshift(chatInfo(source.chat), digestState(source.id));
  if (!source.using) parts.unshift('참조 중단됨');
  el.append(make('h3', '', source.alias), make('small', '', parts.join(', ')), make('small', '', originNote(source.origin)));
  if (source.blocked) el.append(make('p', 'bad', `${source.blocked} 다시 읽지 않고 AI로도 보내지 않습니다. 사본은 지울 때까지 남습니다.`));
  row.append(button('btn', `${unit} 고르기`, () => openDetail(source)), ...(source.chat ? digestButtons(source) : []));
  if (from !== 'paste' && !source.chat && !source.blocked) row.append(button('btn', '직접 갱신', () => refresh(source)));
  row.append(button('btn', source.using ? '참조 중단' : '다시 참조', () => toggleUsing(source)));
  if (panel.removing === source.id) {
    row.append(make('span', 'bad', source.chat ? '사본과 정리한 결과는 되살릴 수 없습니다.' : '사본은 되살릴 수 없습니다. ' + (copied ? '작업 폴더에 복사한 원본도 지우고, 원래 자리의 원본은 그대로 둡니다. ' : '') + '이미 나온 질문에 근거로 붙은 발췌는 이 컴퓨터의 대화에 남지만 더 보내지 않습니다.'), button('btn', '지우기', () => { panel.removing = null; removeSource(source); }), button('btn', '취소', () => { panel.removing = null; renderSheet(); }));
  } else row.append(button('btn', '사본 삭제', () => { panel.removing = source.id; renderSheet(); }));
  el.append(row);
  return el;
}
function pastePanel() {
  const { chat } = panel, called = chat ? '대화의 제목' : '자료의 이름', entries = pastesOf(chat), ways = make('div', 'row'), foot = make('footer', 'sheet-f'), row = make('div', 'row');
  const next = button('btn main', '', () => chat ? addSource('글을 나누는 중', 'paste_chat', { name: entries[0].title, text: entries[0].text }, () => dropPaste(entries, entries[0], true), id => markPaste(entries[0], true, id)) : addPastes(entries));
  const fill = () => { const count = entries.filter(p => p.text.trim()).length; next.disabled = !count; next.textContent = chat ? '발화 고르기로' : count > 1 ? `글 ${count}개 등록` : '발췌 고르기로'; };
  const boxes = entries.flatMap(entry => {
    const name = make('input', 'find'), text = make('textarea', 'find');
    Object.assign(name, { placeholder: called, autocomplete: 'off', value: entry.title }); name.setAttribute('aria-label', called);
    Object.assign(text, { placeholder: '여기에 글을 붙여 넣으세요', spellcheck: false, value: entry.text }); text.setAttribute('aria-label', '붙여 넣을 글');
    const typed = () => { Object.assign(entry, { title: name.value, text: text.value, source: '' }); savePaste(entry, !!chat); fill(); };
    name.oninput = text.oninput = typed;
    return [name, text, ...(entries.length > 1 ? [button('text', '이 글 빼기', () => { dropPaste(entries, entry, !!chat); renderSheet(); })] : [])];
  });
  ways.append(...addButtons(chat)); fill(); row.append(next);
  if (!chat) row.append(button('btn', '글 하나 더', () => { entries.push(newPaste()); renderSheet(); [...sheet.querySelectorAll('textarea')].pop().focus(); }));
  row.append(button('btn', '목록으로', chat ? toChats : toList)); foot.append(row);
  return [ways, make('p', '', chat ? '필요한 대화만 복사해 붙여 넣으세요. 「나:」, 「AI:」, 「ChatGPT:」처럼 줄 앞에 적힌 표시로 발화자를 나누고, 없으면 문단마다 나눕니다.' : '읽지 못하는 자료는 사용해도 되는 글만 복사해 붙여 넣으세요. # 으로 시작하는 제목이 있으면 제목마다, 없으면 문단마다 나눕니다.'), make('p', '', '적던 글은 등록할 때까지 이 컴퓨터에만 저장해, 앱을 껐다 켜도 여기에 남습니다. 비밀번호 같은 값을 가리기 전의 글이니 쓰지 않을 글은 빼 주세요.'), ...boxes, foot];
}

const MASK_NOTE = '비밀번호, 토큰, 이메일, 전화번호처럼 모양으로 찾을 수 있는 값은 (가림)으로 바꿨지만 빠진 것이 있을 수 있습니다. 이름, 점수, 회사 안의 수치처럼 모양으로 찾을 수 없는 값은 가려지지 않습니다. 고른 글과 위치, 보낼 이름을 직접 읽고 고쳐 주세요.';
function detailPanel() {
  const { source, fresh } = panel;
  const alias = make('input', 'find'), label = make('label', 'field', source.chat ? '보낼 대화 제목' : '보낼 이름'), tools = make('div', 'row'), find = make('input', 'find'), only = make('label', 'only'), onlyBox = make('input');
  const list = make('div', 'pieces'), foot = make('footer', 'sheet-f');
  Object.assign(alias, { value: source.alias, autocomplete: 'off', spellcheck: false, maxLength: 120 });
  alias.oninput = () => { source.alias = alias.value.trim() || '이름 없는 자료'; touch(); };
  // 이름도 보관하기 전에 가려 보인다.
  alias.onchange = async () => { const [name] = await invoke('hide_in', { texts: [source.alias] }); source.alias = alias.value = name; };
  label.append(alias);
  Object.assign(find, { placeholder: `${unitOf(source)}에서 찾기`, autocomplete: 'off', spellcheck: false, value: panel.find }); find.setAttribute('aria-label', find.placeholder);
  find.oninput = () => { if (holdEditor()) { find.value = panel.find; return; } panel.find = find.value; panel.limit = PIECES_SHOWN; fillPieces(list); };
  onlyBox.type = 'checkbox'; onlyBox.checked = panel.only; onlyBox.onchange = () => { if (holdEditor()) { onlyBox.checked = panel.only; return; } panel.only = onlyBox.checked; fillPieces(list); };
  only.append(onlyBox, '고른 것만'); tools.append(find, only);
  if (source.chat) for (const [text, on] of [['모두 고르기', true], ['모두 빼기', false]]) tools.append(button('btn', text, () => { if (holdEditor()) return; for (const p of foundPieces()) p.picked = on; touch(); fillPieces(list); }));
  fillPieces(list); fillFoot(foot);
  const notes = source.notes.map(n => make('p', 'warn', n));
  return [make('p', '', originNote(source.origin)), ...(fresh ? [make('p', '', '아직 보관하지 않았습니다. 쓸 조각을 고르고 확인해 주세요.')] : []), ...notes, label, make('p', 'warn', MASK_NOTE), tools, list, foot];
}
function touch() {
  if (panel.name === 'pick') return savePick(panel.source);
  panel.dirty = true; panel.leaving = false; fillFoot(sheet.querySelector('.sheet-f'));
}
function fillFoot(foot) {
  const { source, dirty, leaving } = panel, picked = pickedOf(source), row = make('div', 'row');
  const chars = picked.reduce((sum, p) => sum + shownPiece(p).text.length, 0);
  if (leaving) row.append(make('span', 'bad', '확인하지 않은 변경이 사라집니다.' + (panel.onKept ? ' 붙여 넣은 글은 남습니다.' : '')), button('btn', '버리고 목록으로', () => toListOf(source)), button('btn main', '계속 고르기', () => { panel.leaving = false; fillFoot(foot); }));
  else {
    const back = button('btn', '목록으로', () => { if (holdEditor()) return; if (!dirty) return toListOf(source); panel.leaving = true; fillFoot(foot); });
    const done = button('btn main', '확인하고 보관', confirmPieces); done.disabled = !dirty;
    row.append(done, back);
  }
  foot.replaceChildren(make('p', '', picked.length ? `고른 ${unitOf(source)} ${picked.length}개, ${chars.toLocaleString()}자` : `고른 ${unitOf(source)}가 없습니다. 보관해도 쓰이지 않습니다.`), row);
}
function foundPieces() {
  const { source, find, only, related } = panel, words = plainWords(find.trim()), near = related && (related[source.id] || []);
  return source.pieces.filter(p => (!only || p.picked) && (!near || near.includes(p.id)) && plainWords(`${shownPiece(p).place}\n${shownPiece(p).text}`).includes(words));
}
function fillPieces(list) {
  const { limit } = panel, found = foundPieces();
  list.replaceChildren(...found.slice(0, limit).map(pieceEl));
  if (!found.length) list.append(make('p', '', '보일 조각이 없습니다.'));
  if (found.length > limit) list.append(button('btn', `${found.length - limit}개 더 있습니다. 더 보기`, () => { if (holdEditor()) return; panel.limit += PIECES_SHOWN; fillPieces(list); }));
}
function pieceEl(piece) {
  const el = make('article', 'piece'), { place, text } = shownPiece(piece);
  const label = make('label'), box = make('input'), acts = make('div', 'acts');
  box.type = 'checkbox'; box.checked = piece.picked; box.onchange = () => { piece.picked = box.checked; touch(); };
  label.append(box, make('b', '', place));
  if (PIECE_KIND[piece.kind]) label.append(make('i', '', PIECE_KIND[piece.kind]));
  if (piece.edit) label.append(make('i', 'edited', '고침'));
  const redraw = () => { touch(); el.replaceWith(pieceEl(piece)); };
  acts.append(button('text', '고치기', () => editPiece(el, piece)));
  if (piece.edit) acts.append(button('text', '뽑은 글로 되돌리기', () => { piece.edit = null; redraw(); }));
  if (piece.who) { const head = make('div', 'said'); head.append(label, speakerSelect(piece)); el.append(head); } else el.append(label);
  el.append(make('p', 'body', text), acts);
  return el;
}
function editPiece(el, piece) {
  const now = shownPiece(piece), place = make('input', 'find'), text = make('textarea', 'find'), row = make('div', 'row');
  place.value = now.place; place.setAttribute('aria-label', '보낼 위치'); text.value = now.text; text.setAttribute('aria-label', '보낼 글'); text.spellcheck = false;
  const save = async () => {
    if (!text.value.trim()) return say('빈 글은 저장할 수 없습니다. 쓰지 않으려면 고르지 않으면 됩니다');
    if (text.value.length > EDIT_MAX) return say(`발췌 하나는 ${EDIT_MAX.toLocaleString()}자까지 저장할 수 있습니다. 필요한 부분만 남겨 주세요`, 6000);
    // 보관할 때와 같은 가리기를 먼저 거쳐, 화면에 보인 글이 그대로 보관되게 한다.
    const [p, t] = await invoke('hide_in', { texts: [place.value.trim() || piece.place, text.value.trim()] });
    piece.edit = p === piece.place && t === piece.text ? null : { place: p, text: t };
    touch(); el.replaceWith(pieceEl(piece));
  };
  row.append(button('btn main', '고친 글 저장', save), button('btn', '취소', () => el.replaceWith(pieceEl(piece))));
  place.hidden = !!piece.who;  // 발화의 원문 위치는 고치지 않는다
  el.replaceChildren(place, text, row);
  text.style.height = Math.min(420, text.scrollHeight + 4) + 'px'; text.focus();
}

/* ---------- 원본을 복사할지 묻기 ---------- */
const COPY_BIG = 100;  // MB. 이보다 크면 동기화에 오래 걸린다고 알린다
function copyPanel() {
  const { files, done } = panel, list = make('div', 'sources'), row = make('div', 'row'), foot = make('footer', 'sheet-f');
  const mega = bytes => bytes / 1024 / 1024, size = bytes => mega(bytes) < 0.1 ? '0.1MB보다 작음' : `${mega(bytes).toFixed(1)}MB`, total = files.reduce((sum, s) => sum + s.copyable, 0);
  list.append(...files.map(s => { const el = make('article', 'source'); el.append(make('h3', '', s.alias), make('small', '', `${size(s.copyable)}, ${s.origin.at}`)); return el; }));
  const answer = value => () => { panel = { name: 'list' }; done(value); };
  row.append(button('btn main', '복사하고 등록', answer(true)), button('btn', '복사하지 않고 등록', answer(false)), button('btn', '등록하지 않기', answer(null)));
  foot.append(make('p', '', `파일 ${files.length}개, 모두 ${size(total)}`), row);
  return [
    make('p', '', '원본을 이 대화의 작업 폴더에 복사해 두면, 원래 파일이 옮겨지거나 다른 컴퓨터에서 폴더를 열어도 다시 읽을 수 있습니다.'),
    make('p', 'warn', '복사한 원본은 가려지지 않은 그대로 폴더에 남습니다. 비밀번호나 이름, 점수가 들어 있어도 가리지 않습니다. 폴더를 Dropbox 같은 서비스로 동기화하면 그 서비스에도 올라가고, 폴더를 받는 사람도 볼 수 있습니다.'),
    make('p', '', '복사하지 않아도 뽑은 글로 질문하고 만들 수 있습니다. 어느 쪽이든 원본 파일을 AI로 보내지 않습니다.'),
    ...(mega(total) > COPY_BIG ? [make('p', 'warn', `모두 더하면 ${COPY_BIG}MB가 넘습니다. 동기화하는 폴더라면 올리는 데 오래 걸리고 저장 공간을 차지합니다.`)] : []),
    list, foot,
  ];
}

/* ---------- 여러 자료의 발췌를 이어 고르기 ---------- */
// 고르면 바로 보관한다. 보내도 된다는 확인은 「보낼 내용 확인」에서 따로 받는다.
const pickable = () => sources.filter(s => !s.chat && s.using && !s.blocked);
function unpickedNote() {
  const none = pickable().filter(s => !pickedOf(s).length).length;
  return none ? `발췌를 하나도 고르지 않은 자료가 ${none}개 있습니다. 이런 자료는 쓰이지 않습니다.` : '모든 자료에서 발췌를 골랐습니다.';
}
let picking = Promise.resolve();
const pickQueued = new Set();
function savePick(source) {
  if (pickQueued.has(source)) return;
  const topic = cur; pickQueued.add(source);
  picking = picking.then(() => { pickQueued.delete(source); return saveSource(topic, source, false); }).then(({ kept, other }) => {
    if (cur !== topic) return;
    // 이 면은 연 자료를 그대로 들고 있으므로, 이어서 고를 것도 새 표시로 저장하게 한다.
    if (kept) source.seen = kept.seen;
    putSource(kept || briefOf(other));
    if (other && panel.loaded) { panel.loaded.set(other.id, other); if (panel.source.id === other.id) { panel.source = other; renderSheet(); } }
    renderUsingSources(); fillPick();
  }).catch(e => say(`고른 발췌를 보관하지 못했습니다. ${e}`, 15000));
}
// 한 번 연 자료는 이 면을 떠날 때까지 그대로 쓴다.
async function loadPick(loaded, id) {
  if (!loaded.has(id)) loaded.set(id, await loadSource(id));
  return loaded.get(id);
}
async function openPick(id) {
  const papers = pickable(), first = papers.find(s => s.id === id) || papers.find(s => !pickedOf(s).length) || papers[0], loaded = new Map();
  if (!first) return;
  await picking;
  const source = await work('자료를 여는 중', false, () => loadPick(loaded, first.id));
  if (source) go({ name: 'pick', loaded, source, find: '', only: false, limit: PIECES_SHOWN, about: talk.topic || state.title, related: null });
}
async function switchPick(id) {
  if (holdEditor()) return;
  const mine = panel, source = await work('자료를 여는 중', false, () => loadPick(mine.loaded, id));
  if (!source || panel !== mine) return;
  Object.assign(panel, { source, limit: PIECES_SHOWN }); renderSheet(); sheet.scrollTop = 0;
}
async function findRelatedPieces() {
  if (holdEditor()) return;
  const mine = panel, topic = cur, { about } = mine;
  await picking;
  const related = await work('관련된 발췌를 찾는 중', false, () => invoke('related_pieces', { topic, about }));
  if (!related || panel !== mine) return;
  const first = pickable().find(s => related[s.id]);
  if (!first) return say('관련된 발췌를 찾지 못했습니다. 다른 낱말로 찾거나 직접 골라 주세요', 6000);
  Object.assign(panel, { related, find: '', only: false });
  await switchPick(first.id);
}
// 지금 자료에서는 보이는 조각만 고르거나 뺀다.
function pickShown(on) {
  if (holdEditor()) return;
  for (const p of foundPieces()) p.picked = on;
  savePick(panel.source); fillPieces(sheet.querySelector('.pieces'));
}
async function pickAll() {
  if (holdEditor()) return;
  const mine = panel, all = await work('모든 자료를 여는 중', false, async () => {
    const all = [];
    for (const { id } of pickable()) all.push(await loadPick(mine.loaded, id));
    return all;
  });
  if (!all || panel !== mine) return;
  for (const source of all) { source.pieces.forEach(p => { p.picked = true; }); savePick(source); }
  Object.assign(panel, { related: null, find: '', only: false }); renderSheet();
}
// 목록과 개수만 다시 그려, 고르던 자리를 잃지 않게 한다.
function fillPick() {
  const side = sheet.querySelector('.pick-side'), foot = sheet.querySelector('.sheet-f');
  if (panel.name !== 'pick' || !side || !foot) return;
  const { source, related } = panel, row = make('div', 'row'), chosen = inUse().flatMap(pickedOf);
  side.replaceChildren(...pickable().map(s => {
    const el = button('pick', '', () => switchPick(s.id)), body = make('span'), near = related && (related[s.id] || []).length;
    body.append(s.alias, make('small', '', `고른 발췌 ${pickedOf(s).length}개 / 전체 ${s.total}개` + (related ? `, 관련 ${near}개` : '')));
    el.setAttribute('aria-current', s.id === source.id); el.append(body); return el;
  }));
  const leave = next => async () => { if (holdEditor()) return; await picking; next(); };
  const send = button('btn main', '보낼 내용 확인', leave(() => toSend())); send.disabled = !chosen.length;
  row.append(send, button('btn', '목록으로', leave(toList)));
  foot.replaceChildren(make('p', '', `모두 고른 발췌 ${chosen.length}개, ${chosen.reduce((sum, p) => sum + shownPiece(p).text.length, 0).toLocaleString()}자. ${unpickedNote()}`), row);
}
function pickPanel() {
  const { source, related } = panel, main = make('div'), side = make('nav', 'pick-side'), both = make('div', 'pick-both'), list = make('div', 'pieces'), foot = make('footer', 'sheet-f');
  const search = make('form', 'row url'), about = make('input', 'find'), tools = make('div', 'row'), find = make('input', 'find');
  side.setAttribute('aria-label', '자료');
  Object.assign(about, { value: panel.about, autocomplete: 'off', maxLength: 200 }); about.setAttribute('aria-label', '찾을 낱말');
  about.oninput = () => { panel.about = about.value; };
  search.append(about, make('button', 'btn', '관련된 발췌 찾기'));
  if (related) search.append(Object.assign(button('btn', '모두 보기', () => { if (holdEditor()) return; panel.related = null; renderSheet(); }), { type: 'button' }));
  search.onsubmit = e => { e.preventDefault(); findRelatedPieces(); };
  Object.assign(find, { placeholder: '이 자료에서 찾기', autocomplete: 'off', spellcheck: false, value: panel.find }); find.setAttribute('aria-label', find.placeholder);
  find.oninput = () => { if (holdEditor()) { find.value = panel.find; return; } panel.find = find.value; panel.limit = PIECES_SHOWN; fillPieces(list); };
  tools.append(find, button('btn', '이 자료 모두', () => pickShown(true)), button('btn', '모두 빼기', () => pickShown(false)));
  fillPieces(list);
  main.append(make('h3', '', source.alias), ...source.notes.map(n => make('p', 'warn', n)), tools, list); both.append(side, main);
  const all = make('div', 'row'); all.append(button('btn', '모든 자료 모두 고르기', pickAll));
  queueMicrotask(fillPick);
  return [
    make('p', '', '왼쪽에서 자료를 바꿔 가며 쓸 발췌를 고릅니다. 고르면 바로 보관하고, 아직 보내지 않습니다. 앱이 저절로 고르지는 않습니다.'),
    make('p', 'warn', MASK_NOTE), search, ...(related ? [make('p', '', '적은 낱말과 겹치는 발췌만 보이고 있습니다. 「이 자료 모두」도 보이는 것만 고릅니다.')] : []), all, both, foot,
  ];
}

const CHANGE = { changed: '바뀜', added: '새로 생김', removed: '원본에서 없어짐' };
function diffPanel() {
  const { source, changes, accepted } = panel, foot = make('footer', 'sheet-f'), list = make('div', 'pieces');
  const real = changes.filter(c => CHANGE[c.type]), moved = changes.filter(c => c.type === 'moved');
  const fill = () => {
    const row = make('div', 'row'), use = button('btn main', '고른 것 받아들이기', acceptChanges); use.disabled = !accepted.size;
    row.append(use, button('btn', '모두 고르기', () => { for (const c of [...real, ...moved]) accepted.add(c); renderSheet(); }), button('btn', '바꾸지 않고 목록으로', toList));
    foot.replaceChildren(row);
  };
  const check = (label, items) => {
    const box = make('input'); box.type = 'checkbox'; box.checked = items.every(c => accepted.has(c));
    box.onchange = () => { for (const c of items) { if (box.checked) accepted.add(c); else accepted.delete(c); } fill(); };
    label.prepend(box);
  };
  if (moved.length) {
    const el = make('article', 'piece'), label = make('label'); label.append(make('b', '', `글은 같고 위치만 바뀐 조각 ${moved.length}개`)); check(label, moved);
    el.append(label, make('p', 'body', moved.slice(0, 5).map(c => `${c.old.place} → ${c.now.place}`).join('\n') + (moved.length > 5 ? `\n그 밖에 ${moved.length - 5}개` : ''))); list.append(el);
  }
  for (const c of real) {
    const el = make('article', 'piece'), label = make('label'), was = c.old && shownPiece(c.old);
    label.append(make('b', '', (c.now || was).place), make('i', '', CHANGE[c.type]));
    if (c.old && c.old.picked) label.append(make('i', 'edited', '고른 발췌'));
    check(label, [c]); el.append(label);
    if (c.old && c.old.edit) el.append(make('p', 'warn', '직접 고친 발췌입니다. 받아들이면 고친 글이 사라집니다.'));
    const [before, after] = was && c.now ? marked(was.text, c.now.text) : [was && [was.text], c.now && [c.now.text]];
    if (before) { const p = make('p', 'body old'); p.append(make('small', '', '지금 발췌'), ...before); el.append(p); }
    if (after) { const p = make('p', 'body new'); p.append(make('small', '', '다시 읽은 글'), ...after); el.append(p); }
    list.append(el);
  }
  fill();
  return [make('p', '', `「${source.alias}」의 원본을 다시 읽었습니다. 받아들인 것만 바뀌고, 나머지는 지금 발췌 그대로 남습니다.`), list, foot];
}
// 앞뒤의 같은 부분을 뺀 가운데를 표시한다.
function marked(a, b) {
  const x = [...a], y = [...b]; let head = 0, tail = 0;
  while (head < x.length && head < y.length && x[head] === y[head]) head++;
  while (tail < x.length - head && tail < y.length - head && x[x.length - 1 - tail] === y[y.length - 1 - tail]) tail++;
  return [x, y].map(t => [t.slice(0, head).join(''), make('mark', '', t.slice(head, t.length - tail).join('')), t.slice(t.length - tail).join('')]);
}

$('srcOpen').onclick = () => { const making = isMaking(); if (making) toList(); openSheet(making || sheet.hidden); };
