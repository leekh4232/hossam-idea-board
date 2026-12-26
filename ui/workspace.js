'use strict';
/* 대화를 담을 작업 폴더를 고르는 화면. 앱을 켤 때와 새 대화를 시작할 때 나온다.
   폴더의 경로는 앱(src-tauri/src/workspace.rs)이 기억하고, 여기에서는 보이기만 한다. 폴더를 정하기 전에는 대화가 시작되지 않는다. */
const gate = $('gate'), RECENT = 5;
let gateDone = null;   // 화면이 끝나면 'new'(새 대화), 'open'(있던 대화), null(닫음)을 받는다
let gateState = null;  // { list, olds, title, asked(다른 화면에서 정해 준 제목), error, note, found, later }
let asking = false;    // choose로 묻는 중이면 true. 그동안 이 화면의 다른 내용은 그리지 않는다
let questions = Promise.resolve();

/* ---------- 여닫기 ---------- */
function openGate() { if (!gate.open) gate.showModal(); }
function endGate(result) {
  const done = gateDone; gateDone = null;
  if (!asking) gate.close();
  if (cur) focusInput(); if (done) done(result);
}
// 폴더를 정하지 않았으면 닫지 않는다. 바깥을 눌러도 닫지 않는다.
gate.oncancel = e => { e.preventDefault(); if (cur && gateDone && !asking && !gateState.note) endGate(null); };
gate.onclose = () => { if (gateDone || asking) openGate(); };
// notices는 켤 때 생긴 일이다. 아래쪽 알림은 이 화면에 가려 보이지 않으므로 이 화면에 적는다.
async function showGate(title = '', notices = []) {
  if (gateDone) endGate(null);
  const answer = new Promise(done => { gateDone = done; });
  gateState = { list: { topics: [], last: null, parent: null }, olds: [], title, asked: title, error: '', note: '대화 목록을 읽는 중입니다', found: null, later: gateState && gateState.later };
  drawGate(); openGate();
  await refreshGate(notices);
  return answer;
}
async function refreshGate(notices = []) {
  const errors = [...notices];
  try { const olds = await invoke('old_topics'); gateState.olds = olds.topics; errors.push(...olds.problems); } catch (e) { errors.push(String(e)); }
  try { gateState.list = await invoke('list_topics'); errors.push(...gateState.list.problems); } catch (e) { errors.push(`대화 목록을 읽지 못했습니다. ${e}`); }
  gateState.note = ''; gateState.error = errors.join('\n'); drawGate(true);
}
// 하는 동안 다른 단추를 막고, 실패하면 까닭을 이 화면에 보인다. 알림은 이 화면에 가려 보이지 않는다.
async function inGate(note, run) {
  if (gateState.note) return undefined;
  Object.assign(gateState, { note, error: '' }); drawGate();
  let result;
  try { result = await run(); } catch (e) { gateState.error = String(e); }
  gateState.note = '';
  if (gateDone) drawGate(true);
  return result;
}
// 고를 것이 있을 때 이 화면으로 묻고, 고른 값을 준다. 앱을 멈춰 두는 질문에만 쓴다. 겹치면 차례로 묻는다.
function choose(...question) { return questions = questions.then(() => ask(...question)); }
function ask(title, lines, options) {
  return new Promise(done => {
    const row = make('div', 'row'); asking = true;
    row.append(...options.map(([value, text], n) => button('btn' + (n ? '' : ' main'), text, () => { asking = false; if (gateDone) drawGate(true); else gate.close(); done(value); })));
    gate.replaceChildren(make('h2', '', title), ...lines.map(line => make('p', '', line)), row, make('div', 'end'));
    openGate(); row.firstChild.focus();
  });
}

/* ---------- 하는 일 ---------- */
async function enter(id, kind, seed = '') {
  if (await openTopic({ id }, seed)) return endGate(kind);
  if (id === cur) return endGate(kind);
  throw gateState.error || '대화를 열지 못했습니다.';
}
const startNew = title => inGate('폴더를 만드는 중입니다', async () => {
  if (!gateState.list.parent && !await changeParent()) return;
  await enter(await invoke('create_topic', { title }), 'new', title);
});
async function changeParent() {
  const parent = await invoke('pick_parent');
  if (parent) gateState.list.parent = parent;
  return parent;
}
// 이미 대화가 든 폴더와 빈 폴더 가운데 무엇을 고르려 했는지에 따라 바로 열거나 한 번 묻는다.
const pickFolderFor = kind => inGate('폴더를 고르는 중입니다', async () => {
  const found = await invoke('pick_workspace');
  if (!found) return;
  if ((found.title !== null) === (kind === 'open')) return useFound(kind, found);
  gateState.found = { ...found, kind };
});
async function useFound(kind, { files }) {
  gateState.found = null;
  await enter(await invoke(kind === 'open' ? 'open_here' : 'start_here'), kind);
  if (kind === 'new' && files) say('이 폴더의 파일을 참고하려면 「자료」의 「폴더 등록」에서 이 폴더를 골라 주세요. 저절로 등록하지 않습니다', 8000);
}
async function copyOlds() {
  const failed = [], { olds } = gateState; let done = 0;
  await inGate('폴더를 고르는 중입니다', async () => {
    if (!await changeParent()) return;
    for (const old of olds) {
      gateState.note = `앞 버전의 대화 ${olds.length}개 가운데 ${done + failed.length + 1}번째 「${old.title}」을 복사하는 중입니다`; drawGate();
      try { await invoke('copy_old_topic', { id: old.id }); done++; } catch (e) { failed.push(`${old.title}: ${e}`); }
    }
  });
  if (!done && !failed.length) return;
  gateState.note = '대화 목록을 읽는 중입니다'; await refreshGate();
  gateState.error = [`대화 ${done}개를 복사했습니다. 앞 버전의 원본은 그대로 있습니다.`, ...failed, gateState.error].filter(Boolean).join('\n'); drawGate(true);
}
// 옮긴 폴더를 다시 찾거나 목록에서 뺀다. 목록이 있는 두 곳에서 함께 쓴다.
async function findFolder(t, after) { try { if (await invoke('find_workspace', { id: t.id })) await after(); } catch (e) { return String(e); } return ''; }
async function forgetFolderOf(t, after) { try { await invoke('forget_topic', { id: t.id }); await after(); } catch (e) { return String(e); } return ''; }

/* ---------- 그리기 ---------- */
const whenOf = t => Date.now() - t.modified < 60000 ? '방금' : dayOf(t.modified);
// open은 대화를 여는 함수, after는 폴더를 다시 찾거나 뺀 뒤에 할 일, tell은 까닭을 보이는 함수다.
// 폴더가 있는지는 줄마다 따로 확인한다. 끊긴 네트워크 폴더가 하나 있어도 나머지는 바로 쓸 수 있다.
function topicRow(t, ...acts) {
  if (!t.checked) {
    t.checked = true;
    invoke('check_topic', { id: t.id }).then(now => {
      const old = t.row, focused = old.contains(document.activeElement);
      old.replaceWith(topicRow(Object.assign(t, now), ...acts));
      if (focused) (t.row.matches('button') ? t.row : t.row.querySelector('button')).focus();
    }).catch(() => {});
  }
  return t.row = rowEl(t, ...acts);
}
function rowEl(t, open, after, tell) {
  if (!t.missing) {
    const el = button('file', '', () => open(t)), s = make('span'); el.setAttribute('aria-current', t.id === cur); el.title = t.path;
    s.append(make('b', '', t.title), `답 ${t.answers}개, ${whenOf(t)}${t.first ? ' · Enter로 이어 가기' : ''}`); el.append(s); return el;
  }
  const el = make('div', 'lost'), row = make('div', 'row');
  row.append(button('small', '다시 찾기', async () => tell(await findFolder(t, after))), button('small', '목록에서 빼기', async () => tell(await forgetFolderOf(t, after))));
  el.append(make('b', '', t.title), make('p', '', t.missing), row);
  return el;
}
function drawGate(first) {
  if (asking) return;
  const { list, olds, title, asked, error, note, found, later } = gateState, { topics, last, parent } = list;
  const reload = async () => { gateState.note = '대화 목록을 읽는 중입니다'; await refreshGate(); }, tell = why => { if (why) { gateState.error = why; drawGate(); } };
  const open = t => inGate('대화를 여는 중입니다', () => enter(t.id, 'open'));
  const head = make('h2', '', topics.length ? '어느 대화를 이어 갈까요?' : '대화를 담을 폴더를 정해 주세요'); head.id = 'gateName';
  const body = [head, make('p', '', '대화 하나를 폴더 하나에 저장합니다. 앱은 고른 폴더 안에 idea-board 폴더를 만들어 거기에만 쓰고, 원래 있던 파일은 고치지 않습니다.')];
  if (note) body.push(make('p', 'warn', note));
  if (error) body.push(...error.split('\n').map(line => make('p', 'warn', line)));
  if (found) {
    const card = make('div', 'card'), row = make('div', 'row'), other = button('btn', '다른 폴더 고르기', () => { gateState.found = null; pickFolderFor(found.kind); });
    const has = found.title !== null;
    card.append(make('p', '', has ? `「${found.name}」 폴더에는 이미 대화 「${found.title}」이 있습니다. 덮어쓰지 않습니다.` : `「${found.name}」 폴더에는 대화가 없습니다.`));
    row.append(button('btn main', has ? '그 대화 열기' : '이 폴더에서 새 대화 시작', () => inGate('여는 중입니다', () => useFound(has ? 'open' : 'new', found))), other);
    card.append(row); body.push(card);
  }
  const recent = [...topics.filter(t => t.id === last), ...topics.filter(t => t.id !== last)].slice(0, RECENT);
  let focus = null;
  if (recent.length && !asked) {
    recent[0].first = recent[0].id === last;
    const rows = make('div', 'recent'); rows.append(...recent.map(t => topicRow(t, open, reload, tell)));
    if (recent[0].first && !recent[0].missing) focus = rows.firstChild;
    body.push(make('h3', '', '지난 대화'), rows);
    if (topics.length > RECENT) body.push(make('p', '', `나머지 ${topics.length - RECENT}개는 연 뒤에 왼쪽 위 「주제 목록」에서 찾을 수 있습니다.`));
  }
  const form = make('form'), name = make('input', 'find'), row = make('div', 'row'), spot = make('p', '', parent ? `만들 위치: ${parent}` : '새 폴더를 만들 위치를 처음 한 번 고릅니다. 다음부터는 같은 위치에 만듭니다.');
  Object.assign(name, { value: title, placeholder: '예: 봄에 열 강의', autocomplete: 'off', spellcheck: false, maxLength: 80 }); name.setAttribute('aria-label', '새 대화의 주제');
  name.oninput = () => { gateState.title = name.value; };
  row.append(make('button', 'btn' + (focus ? '' : ' main'), '새 폴더를 만들어 시작'), Object.assign(button('btn', '있는 폴더에서 시작', () => pickFolderFor('new')), { type: 'button' }));
  if (parent) row.append(Object.assign(button('btn', '만들 위치 바꾸기', () => inGate('위치를 고르는 중입니다', changeParent)), { type: 'button' }));
  form.append(name, spot, row);
  form.onsubmit = e => { e.preventDefault(); if (name.value.trim()) startNew(name.value.trim()); else name.focus(); };
  body.push(make('h3', '', '새 대화 시작'), form);
  const others = make('div', 'row'); others.append(make('p', '', '다른 컴퓨터에서 받은 폴더나 목록에 없는 폴더를 엽니다.'), button('btn', '다른 폴더 열기', () => pickFolderFor('open')));
  body.push(make('h3', '', '다른 폴더 열기'), others);
  if (olds.length && !later) {
    const card = make('div', 'card'), acts = make('div', 'row'), again = olds.filter(o => o.again).length;
    card.append(make('p', '', `앞 버전에서 쓰던 대화 ${olds.length}개가 있습니다. 상위 폴더 하나를 고르면 대화마다 그 안에 새 폴더를 만들어 복사합니다. 원본은 고치거나 지우지 않습니다.` + (again ? ` ${again}개는 복사한 뒤에 앞 버전에서 고친 것이라 따로 하나가 더 생깁니다.` : '')));
    acts.append(button('btn', '상위 폴더를 골라 복사', copyOlds), button('btn', '나중에', () => { gateState.later = true; drawGate(); })); card.append(acts); body.push(card);
  }
  const foot = make('div', 'row end'); if (cur && gateDone) foot.append(button('btn', '닫기', () => endGate(null)));
  gate.replaceChildren(...body, foot);
  if (note) gate.querySelectorAll('button, input').forEach(el => { el.disabled = true; });
  else if (first) (focus || name).focus();
}

/* ---------- 바깥에서 바뀐 것 ---------- */
// 다른 컴퓨터나 앱이 같은 대화를 고쳤을 때. 자동으로 합치지 않고 사람이 고른다.
async function settleClash(id, file) {
  clash = true;
  const mine = toFile(), kept = await choose('이 대화가 다른 곳에서도 바뀌었습니다', [
    `이 화면의 글은 「idea-board/${file}」로 따로 저장했습니다. 어느 쪽으로 이어 갈지 골라 주세요. 어느 쪽을 골라도 두 곳에서 답한 문답은 지우지 않고, 이 화면의 것을 고르면 폴더에 있던 것을 같은 자리에 사본으로 남깁니다.`,
  ], [['folder', '폴더에 있는 것으로 이어 가기'], ['mine', '이 화면의 것으로 이어 가기']]);
  try { if (kept === 'mine') await saveOver(id, mine); } catch (e) { say(String(e), 15000); }
  await reload(id);
}
// 자료, 정리, 기억이 다른 곳에서도 바뀌었을 때. 고른 쪽(folder나 mine)을 준다.
const settleCopy = (what, file) => choose(`${what} 다른 곳에서도 바뀌었습니다`, [
  `이 화면의 것은 「idea-board/${file}」로 따로 저장했습니다. 어느 쪽을 쓸지 골라 주세요. 이 화면의 것을 고르면 폴더에 있던 것을 같은 자리에 사본으로 남깁니다.`,
], [['folder', '폴더에 있는 것 쓰기'], ['mine', '이 화면의 것 쓰기']]);
async function saveOver(id, topic) {
  const result = await invoke('save_topic', { id, topic, removed: [], force: true });
  if (result.rescued) throw result.rescued;
}
// 폴더의 대화를 읽는다. 쓰지 못해 따로 둔 글이 있으면 먼저 되살릴지 묻는다.
async function readTopic(id) {
  const opened = await invoke('load_topic', { id });
  if (!opened.rescue) return opened;
  const kept = await choose('작업 폴더에 저장하지 못했던 글이 있습니다', [`「${opened.topic.title}」의 폴더에 쓰지 못해 이 컴퓨터에 따로 둔 것입니다. 되살리면 그때의 보드로 바꾸고 문답은 더합니다. 폴더에 있던 것은 사본으로 남깁니다.`, ...(isDeep(opened.topic) && !isDeep(opened.rescue) ? ['따로 둔 보드에는 글의 단계가 없어, 되살리면 폴더의 보드에 쌓은 단계가 풀립니다.'] : [])], [['mine', '되살리기'], ['folder', '폴더에 있는 것을 쓰기']]);
  if (kept === 'mine') await saveOver(id, opened.rescue); else await invoke('drop_rescue', { id });
  return invoke('load_topic', { id });
}
async function reload(id) {
  if (cur !== id) return;
  // 읽는 동안 화면의 옛 내용을 쓰지 않고, 새로 적은 것이 사라지지 않게 입력도 막는다.
  const lock = on => { board.inert = inp.disabled = ans.disabled = on; };
  clash = true; lock(true);
  try { const opened = await readTopic(id); if (cur === id) show(id, opened); }
  catch (e) { if (cur === id) clash = false; say(String(e), 15000); }
  lock(false);
}
let looking = false;
async function lookOutside() {
  if (!cur || looking || clash || gate.open || talk.status === 'wait' || busy || drag || working) return;
  const id = cur; looking = true;
  try {
    // 저장하지 못한 것이 있으면 다시 읽지 않고 저장부터 다시 한다. 바깥에서도 바뀌었으면 그때 묻는다.
    if (!await stored()) { looking = false; return; }
    const changed = await invoke('topic_changed', { id });
    if (changed && cur === id && !clash) {
      if (isDirty()) say('이 대화가 다른 곳에서 바뀌었습니다. 자료에서 확인하지 않은 변경을 먼저 보관하거나 버린 뒤 이 창으로 돌아오면 다시 읽습니다', 8000);
      else if (!sheet.hidden) say('이 대화가 다른 곳에서 바뀌었습니다. 자료 화면을 닫고 이 창으로 돌아오면 다시 읽습니다', 8000);
      else { await reload(id); say('다른 곳에서 바뀐 내용을 다시 읽었습니다', 6000); }
    }
  } catch (e) { say(String(e), 10000); }
  looking = false;
}
addEventListener('focus', lookOutside);

/* ---------- 이 대화의 폴더 ---------- */
$('saveOld').onclick = async () => {
  closePops();
  if (!await stored()) return;
  try { await invoke('save_as_old', { id: cur }); say('앞 버전의 앱이 읽는 자리에 새 주제로 저장했습니다. 있던 주제는 그대로입니다' + (isDeep(state) ? '. 글의 단계는 옮겨지지 않아 같은 묶음 안에 나란히 놓입니다' : ''), 8000); } catch (e) { say(`저장하지 못했습니다. ${e}`, 15000); }
};
$('openFolder').onclick = () => { newTopic(); };
