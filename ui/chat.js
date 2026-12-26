'use strict';
/* 내려받은 AI 대화와 이 컴퓨터의 Claude Code, Codex 세션. 목록에서 대화를 고르고, 발화마다 말한 쪽과 보낼 내용을 확인해 보관한다.
   확인한 발화를 AI로 정리하고, 길면 조각으로 나눠 합친다. 갈래와 원문 위치의 규칙은 src-tauri/src/digest.rs에 있다.
   자료 화면(source.js)과 같은 자리에 그리고 같은 사본을 쓰되, 질문과 만들기에는 넣지 않는다. */
const CHAT_LIMIT = '발췌 12개, 8,000자';  // src-tauri/src/ai.rs의 TALK_MATERIAL
const PASTE_CHAT = 'chat';  // 실패했을 때 대화를 붙여 넣는 길을 보이라는 표시
let digests = new Map();  // 대화의 번호 -> 정리. 형식은 src-tauri/src/digest.rs의 Digest다
let bundle = null;  // 목록을 보고 있는 묶음 { name, listing }. 앱도 이 묶음의 경로만 기억한다
// 이 컴퓨터의 세션 목록. list가 null이면 찾는 중이거나 도중에 그만둔 것이다. 형식은 src-tauri/src/session.rs의 Page다
let sessions = { words: '', list: null, next: null, files: 0 };
const chatsKept = () => sources.filter(s => s.chat);
const toChats = () => go({ name: 'chats' });
const fullDate = millis => new Date(millis).toLocaleDateString('ko', { year: 'numeric', month: 'long', day: 'numeric' });
const chatInfo = ({ service, time }) => [service, time ? fullDate(time) : '날짜 없음'].filter(Boolean).join(', ');

/* ---------- 넣기 ---------- */
const openRead = source => go(detailOf(source, { fresh: true, dirty: true }));
async function pickChat() {
  const picked = await work('대화를 읽는 중', PASTE_CHAT, () => invoke('pick_chat'));
  if (!picked) return;
  if (picked.source) return openRead(picked.source);
  bundle = picked.bundle; go({ name: 'bundle' });
}
async function readChat(head) {
  const source = await work(`「${head.title}」을 읽는 중`, PASTE_CHAT, () => invoke('read_chat', { head }));
  if (source) openRead(source);
}

const toSessions = () => go({ name: 'sessions' });
// 기록이 몇 GB일 수 있어 한 번에 조금씩 읽는다. from이 0이면 처음부터 다시 찾는다.
async function findSessions(words, from = 0) {
  if (!from) { sessions = { words, list: null, next: null, files: 0 }; toSessions(); }
  const search = nextCall(), into = sessions;
  const page = await work('이 컴퓨터의 세션을 찾는 중', PASTE_CHAT, () => invoke('list_sessions', { search, words, from }), () => invoke('stop_sessions', { search: nextCall() }));
  if (!page) return;
  Object.assign(into, { list: [...(into.list || []), ...page.sessions], next: page.next, files: page.files });
  renderSheet();
}
// 한 번에 읽을 수 있는 양을 넘으면 자르지 않고 범위를 고르게 한다. part는 고른 범위의 차례다.
async function readSession(id, part = null) {
  const picked = await work('세션을 읽는 중', PASTE_CHAT, () => invoke('read_session', { id, part }));
  if (!picked) return;
  if (picked.source) return openRead(picked.source);
  go({ name: 'parts', id, ...picked.long });
}

/* ---------- 정리, 나누기, 재개 ---------- */
const SORTS = { idea: '핵심 생각', decision: '결정', suggestion: 'AI 제안', question: '남은 질문' };
const IMPORTED_GROUP = '가져온 대화';  // 대화의 제목이 확인 없이 다른 AI로 가지 않도록 제목을 쓰지 않는다
const RAW_MAX = 300;  // 이보다 긴 발화는 포스트잇에 그대로 넣지 않는다
const isPart = step => !step.parts.length;
const leftSteps = d => d.steps.filter(s => !s.found);
const isWhole = d => !leftSteps(d).length;
const rangeOf = (d, { first, last }) => [...new Set([d.sent[first - 1].place, d.sent[last - 1].place])].join(' ~ ');
const stepName = (d, step) => isPart(step) ? d.steps.length > 1 ? `조각 ${d.steps.indexOf(step) + 1}` : '고른 발화' : '통합';
const chatOf = d => sources.find(s => s.id === d.id);
// 정리한 뒤에 고른 발화나 발화자, 제목이 바뀌었으면 거짓이다.
const isCurrent = d => { const now = chatOf(d), key = p => JSON.stringify([p.name, p.place, p.text, p.who]); return !!now && now.using && seenOf(now).map(key).join() === d.sent.map(key).join(); };
const digestState = id => { const d = digests.get(id); return !d ? '정리하지 않음' : isWhole(d) ? '정리함' : `일부만 정리함(호출 ${d.steps.length - leftSteps(d).length}/${d.steps.length})`; };
function digestButtons(source) {
  const start = button('btn main', '정리하기', () => toPlan(source)), d = digests.get(source.id); start.disabled = !source.using || !pickedOf(source).length;
  return d ? [button('btn main', '정리 보기', () => toDigest(d)), Object.assign(start, { className: 'btn', textContent: '새로 정리하기' })] : [start];
}
const toDigest = digest => go({ name: 'digest', digest, chosen: new Set() });
async function toPlan(source) {
  const topic = cur, plan = await work('보낼 내용을 나누는 중', false, () => invoke('plan_digest', { topic, id: source.id }));
  if (plan) go({ name: 'plan', plan });
}
const isSure = d => pickedOf(chatOf(d)).every(isAllowed);
// 다른 AI로 바꿨거나 확인이 지워졌으면 보낼 내용을 다시 확인받는다.
function resume(digest) {
  if (isSure(digest)) return runDigest(digest, conf.ai);
  go({ name: 'plan', plan: digest });
}
async function startDigest(plan, ai, seen) {
  if (!await allowSeen(ai, seen)) return;
  toDigest(plan); if (isWhole(plan)) return;
  follows.delete(plan.id); runDigest(plan, ai);
}
// 정리가 다른 곳에서도 바뀌었으면 고르게 한다. other이면 화면의 것 대신 폴더에 있던 것이다.
async function settleDigest(topic, { ok, conflict }) {
  if (ok) return { digest: ok };
  const [file, mine] = conflict;
  if (await settleCopy('이 정리가', file) === 'mine') return settleDigest(topic, await invoke('save_digest', { topic, digest: mine }));
  const { items } = await invoke('list_digests', { topic });
  return { digest: items.find(d => d.id === mine.id) || mine, other: true };
}
// 남은 단계를 하나씩 부른다. 끝난 단계는 앱이 바로 보관한다. 멈추거나 실패하면 거기서 끝내고 저절로 다시 부르지 않는다.
async function runDigest(digest, ai) {
  const topic = cur, total = digest.steps.length;
  while (!isWhole(digest)) {
    const now = digest, step = leftSteps(now)[0], call = nextCall();
    const next = await work(`${ai}가 정리하는 중입니다. ${stepName(now, step)}, 호출 ${total}번 가운데 ${now.steps.indexOf(step) + 1}번째`, false, () => {
      calls++; renderTalk();
      return invoke('run_digest', { ai, call, topic, digest: now }).catch(e => { throw `${asFailure(e).text} 끝난 단계는 그대로 남아 있습니다.`; }).then(result => settleDigest(topic, result));
    }, () => stopCall(call));
    if (!next) return;
    digest = next.digest; digests.set(digest.id, digest);
    if (panel.name === 'digest') Object.assign(panel, { digest, chosen: new Set() });
    if (next.other) { renderSheet(); return say('폴더에 있는 정리를 다시 읽었습니다', 6000); }
    // 보내도 된다는 확인은 AI마다 받으므로, 다른 AI로 바꿨으면 다음 단계는 사람이 이어 갈 때 부른다.
    if (conf.ai !== ai && !isWhole(digest)) { renderSheet(); return say(`AI를 바꿔 여기까지만 정리했습니다. 「이어서 정리하기」를 누르면 ${conf.ai}로 이어 갑니다`, 8000); }
  }
  renderSheet(); say('정리했습니다. 원문과 맞는지 확인해 주세요');
}

/* ---------- 보드에 추가 ---------- */
const whoOf = (d, f) => { const all = f.basis.map(n => d.sent[n - 1].who); return all.includes('ai') ? 'ai' : all.every(who => who === 'me') ? 'me' : 'unknown'; };
const lineOf = (d, text, who, places) => ({ text: text.replace(/\s+/g, ' ').trim(), imported: { who, chat: d.id, name: d.sent[0].name, places } });
const foundLine = (d, f) => lineOf(d, f.text, whoOf(d, f), placesOf(d, f));
const isOnBoard = line => [...allItems(), ...state.pending].some(i => keyOf(i) === keyOf(line));
// 단추 옆에 받을 회사를 보이므로 지금 AI로 보내는 것까지 확인한 것으로 본다.
function addLines(lines) {
  const fresh = lines.filter(line => !isOnBoard(line)), first = !isSplit();
  if (!fresh.length) return say('이미 보드에 있는 글입니다');
  save();
  putInGroup(IMPORTED_GROUP, fresh.map(({ text, imported }) => ({ ...newItem(text), imported: { ...imported, allowed: [conf.ai] } })));
  if (panel.chosen) panel.chosen.clear();
  render(); if (first) fit(); else fitIfHidden();
  renderSheet(); say(`고른 글 ${fresh.length}개를 보드의 「${IMPORTED_GROUP}」에 넣었습니다`);
}
function putInGroup(name, items) {
  let g = state.groups.find(o => o.name === name);
  if (!g) state.groups.push(g = newGroup(name));
  g.items.push(...items);
}
// 보드의 표시를 누르면 원문의 발화를 연다.
function showOrigin({ who, chat, name, places }) {
  const source = sources.find(s => s.id === chat), about = `가져온 대화 「${name}」의 ${places.join(', ')}, ${SPOKEN[who]}`;
  if (!source) return say(`${about}. 이 대화의 사본은 지웠습니다`, 6000);
  if (holdSheet() || working) return;
  go(detailOf(structuredClone(source), { find: places[0] })); openSheet(true); say(about, 6000);
}
// 다른 AI로 바꾸면 보드에 넣은 가져온 글도 다시 확인받는다. 그 전까지는 보내지 않는다.
const unsureItems = () => [...allItems(), ...state.pending].filter(i => !mayGo(i));
const toBoardCheck = back => go({ name: 'board', back });
function boardPanel() {
  const ai = conf.ai, items = unsureItems(), list = make('div', 'pieces'), foot = make('footer', 'sheet-f'), row = make('div', 'row');
  const leave = () => panel.back === 'make' ? toMaking() : toList();
  list.append(...items.map(i => { const el = make('article', 'piece'); el.append(make('b', '', originOf(i)), make('p', 'body', i.text)); return el; }));
  const use = button('btn main', '보내도 된다고 확인', () => { for (const i of items) i.imported.allowed.push(ai); render(); leave(); say(`이제 이 글도 ${ai}로 보낼 수 있습니다`); }); use.disabled = !items.length;
  row.append(use, button('btn', '확인하지 않고 돌아가기', leave)); foot.append(row);
  return [make('p', '', items.length ? `보드에 넣은 가져온 대화의 글 가운데 ${ai}로 보내도 되는지 확인하지 않은 것입니다. 확인하면 대화하기, 글 묶기, 만들기에서 ${ai}를 거쳐 ${SENT[ai]} 전송될 수 있습니다. 확인하지 않으면 보드에만 남습니다.` : '확인할 글이 없습니다.'), list, foot];
}

/* ---------- 남은 질문에서 이어 가기 ---------- */
const follows = new Map();  // 대화의 번호 -> 고른 질문과 적던 답, 받은 아이디어. 앱을 끌 때까지만 둔다
// 단계를 합칠 때 빠진 항목. 앞 버전의 정리에는 개수만 있으므로 합친 뒤에 같은 글로 남은 것만 뺀다.
function droppedOf(d, { parts, found, lost, dropped }) {
  if (dropped || !lost) return dropped || [];
  return parts.flatMap(step => d.steps[step].found.map((f, item) => ({ step, item, outdated: f.outdated }))).filter(({ step, item }) => !found.some(f => f.text === d.steps[step].found[item].text));
}
// 고를 수 있는 질문. step과 item은 정리의 몇 번째 단계, 몇 번째 항목인지다.
function asksOf(d) {
  const last = d.steps.length - 1, merged = d.steps[last].found.map((f, item) => ({ step: last, item, outdated: f.outdated }));
  const dropped = d.steps.flatMap(s => droppedOf(d, s)).map(ask => ({ ...ask, dropped: true }));
  return [...merged, ...dropped].map(ask => ({ ...ask, key: `${ask.step}:${ask.item}`, found: d.steps[ask.step].found[ask.item] })).filter(ask => ask.found.sort === 'question');
}
const askedOf = (d, form) => asksOf(d).find(ask => ask.key === form.question);
async function makeIdeas(d, form) {
  const topic = cur, ai = conf.ai, call = nextCall(), here = form.to === 'here', { step, item } = askedOf(d, form);
  const ideas = await work(`${ai}가 아이디어를 내는 중입니다`, false, () => {
    calls++; renderTalk();
    return invoke('imagine', { ai, call, topic, id: d.id, step, question: item, answer: form.answer.trim(), title: here ? talk.topic || state.title : null, board: here ? boardRequest().board : [] })
      .catch(e => { throw `${asFailure(e).text} 적은 답과 보드는 그대로입니다.`; });
  }, () => stopCall(call));
  if (!ideas) return;
  form.ideas = ideas; renderSheet();
  const title = sheet.querySelector('.ideas'); if (title) title.scrollIntoView({ block: 'center' });
}
// 사람이 적은 답만 보드에 넣는다. AI의 아이디어는 넣지 않는다.
async function addAnswer(d, form) {
  const lines = form.answer.split(/\r?\n/).map(s => s.trim()).filter(Boolean), { text } = askedOf(d, form).found;
  if (form.to === 'new') {
    if (!await newTopic(text.slice(0, 40))) return;
    openSheet(false); ans.value = '';
  } else save();
  putInGroup(LOOSE_GROUP, lines.map(newItem)); form.answer = '';
  render(); renderTalk(true); fit(); renderSheet();
  say(form.to === 'new' ? '남은 질문으로 새 주제를 만들고 답을 보드에 넣었습니다' : `답을 보드의 「${LOOSE_GROUP}」에 넣었습니다`, 6000);
}
function followEls(d) {
  const asks = asksOf(d), open = asks.filter(ask => !ask.outdated && !ask.dropped), title = make('h3', 'part', '남은 질문에서 이어 가기');
  if (!asks.length) return [title, make('p', '', '남은 질문이 없습니다.')];
  if (!isSure(d)) { const row = make('div', 'row'); row.append(make('p', '', `이 대화를 ${conf.ai}로 보내도 되는지 확인하지 않았습니다.`), button('btn', '보낼 내용 확인', () => go({ name: 'plan', plan: d }))); return [title, row]; }
  if (!follows.has(d.id)) follows.set(d.id, { to: 'new', question: open.length ? open[0].key : null, answer: '', ideas: [], folds: { dropped: {}, outdated: {} } });
  const form = follows.get(d.id), ai = conf.ai, tos = make('div', 'picks'), questions = make('div', 'picks'), text = make('textarea', 'find answer'), chosen = make('p'), row = make('div', 'row');
  const radio = (group, key, value, label) => { const el = make('label', 'pick'), box = make('input'); Object.assign(box, { type: 'radio', name: group, checked: form[key] === value }); box.onchange = () => { form[key] = value; fill(); }; el.append(box, make('span', '', label)); return el; };
  questions.append(...open.map(ask => radio('followAsk', 'question', ask.key, ask.found.text)));
  const folded = (key, name, list, note) => {
    if (!list.length) return [];
    const body = make('div'), picks = make('div', 'picks');
    picks.append(...list.map(ask => { const el = radio('followAsk', 'question', ask.key, ask.found.text); el.lastChild.append(make('small', '', placesOf(d, ask.found).join(' / '))); return el; }));
    body.append(...(note ? [make('p', '', note)] : []), picks);
    return [fold('basis', form.folds[key], `${name} ${list.length}개`, body)];
  };
  const unsure = d.steps.some(s => s.parts.length && s.lost && !s.dropped);
  const folds = [
    ...folded('dropped', '통합하면서 빠진 질문', asks.filter(ask => ask.dropped && !ask.outdated), unsure && '앞 버전에서 정리한 것이라 위의 질문에 이미 합쳐진 것이 섞여 있을 수 있습니다.'),
    ...folded('outdated', '답이 나온 것으로 보이는 질문', asks.filter(ask => ask.outdated), 'AI의 판단이라 틀릴 수 있습니다. 아직 답이 없으면 골라서 이어 가세요.'),
  ];
  tos.append(radio('followTo', 'to', 'new', '새 주제에서'), radio('followTo', 'to', 'here', `지금 주제 「${state.title}」에서. 주제의 이름과 보드의 글도 함께 보냅니다`));
  Object.assign(text, { value: form.answer, placeholder: '고른 질문에 떠오르는 대로 답해 보세요', maxLength: 2000 }); text.setAttribute('aria-label', '고른 질문의 답');
  const run = button('btn main', '아이디어 내기', () => makeIdeas(d, form)), put = button('btn', '내 답을 보드에 추가', () => addAnswer(d, form));
  const fill = () => { form.answer = text.value; const ask = askedOf(d, form); chosen.textContent = ask ? `고른 질문: ${ask.found.text}` : '이어 갈 질문을 골라 주세요.'; run.disabled = put.disabled = !ask || !text.value.trim(); };
  text.oninput = fill; fill(); row.append(run, put);
  const ideas = make('div', 'pieces');
  ideas.append(...form.ideas.map(idea => { const el = make('article', 'piece'), acts = make('div', 'acts'); acts.append(button('text', '내 답으로 가져오기', () => { text.value = [text.value.trim(), idea].filter(Boolean).join('\n'); fill(); text.focus(); })); el.append(make('p', 'body', idea), acts); return el; }));
  return [
    title, ...(open.length ? [questions] : []), ...folds, tos, chosen, text,
    make('p', '', `「아이디어 내기」를 누르면 고른 질문과 원문, 위의 정리, 적은 답이 ${ai}를 거쳐 ${SENT[ai]} 전송되고 AI를 1번 부릅니다. 보드에는 직접 적은 답만, 단추를 누를 때만 넣습니다.`), row,
    ...(form.ideas.length ? [make('h3', 'part ideas', `${ai}의 아이디어 후보`), ideas] : []),
  ];
}

/* ---------- 그리기 ---------- */
function planPanel() {
  const { plan } = panel, source = chatOf(plan), ai = conf.ai, left = leftSteps(plan), again = left.length < plan.steps.length;
  const parts = left.filter(isPart).length, merges = left.length - parts, split = plan.steps.length > 1, old = !again && digests.has(plan.id);
  const list = make('div', 'pieces'), foot = make('footer', 'sheet-f'), row = make('div', 'row'), seen = seenOf(source);
  list.append(...pickedOf(source).map(sentEl));
  const run = button('btn main', !left.length ? '확인하고 정리로 돌아가기' : again ? '확인하고 이어서 정리하기' : split ? '확인하고 나누어 정리하기' : '확인하고 정리하기', () => startDigest(plan, ai, seen));
  row.append(run, button('btn', split && !again ? '직접 범위 줄이기' : '고르거나 고치기', () => openDetail(source)), button('btn', '목록으로', toChats));
  const calling = `${again ? '남은 호출은 ' : ''}${[parts && `조각 정리 ${parts}번`, merges && `통합 ${merges}번`].filter(Boolean).join(' + ')}, 모두 ${left.length}번입니다.`;
  foot.append(make('p', '', `발화 ${seen.length}개, ${seen.reduce((sum, p) => sum + p.text.length, 0).toLocaleString()}자. ` + (!left.length ? '정리는 이미 끝나 다시 부르지 않습니다.' : again ? calling : split ? `한 번에 보낼 수 있는 양(${CHAT_LIMIT})을 넘습니다. 범위를 줄이거나, ${plan.steps.filter(isPart).length}조각으로 나누어 정리할 수 있습니다. 나누면 ${calling}` : 'AI를 1번 부릅니다.')), row);
  return [
    make('p', '', `아래의 제목, 위치, 발화자, 글이 ${ai}를 거쳐 ${SENT[ai]} 전송됩니다. 단추를 누르기 전에는 보내지 않습니다.`),
    make('p', '', '정리한 뒤 남은 질문으로 아이디어를 내면 누를 때마다 1번 더 부릅니다. 정리는 한 번에 보통 10~25초 걸리고, 60초 안에 답이 없으면 스스로 멈춥니다. 실패해도 저절로 다시 부르지 않습니다.'),
    ...(old ? [make('p', 'warn', '이 대화에는 앞서 정리한 것이 있습니다. 새 정리의 첫 단계가 끝나면 앞의 정리는 사라집니다.')] : []),
    make('p', 'warn', MASK_NOTE), make('h3', 'part', source.alias), list, foot,
  ];
}
function digestPanel() {
  const { digest: d } = panel, source = chatOf(d), left = leftSteps(d), row = make('div', 'row'), state = [], unsent = source.total - pickedOf(source).length;
  row.append(button('btn', '가져온 대화 목록으로', toChats), button('btn', '발화 고르기', () => openDetail(source)));
  const parts = left.filter(isPart), merges = left.length - parts.length, current = isCurrent(d);
  if (left.length) {
    state.push(make('p', 'bad', `아직 완성된 정리가 아닙니다. 호출 ${d.steps.length}번 가운데 ${d.steps.length - left.length}번이 끝났습니다.`));
    if (parts.length) state.push(make('p', 'warn', `아래에 없는 원문: ${parts.map(s => `${stepName(d, s)}(${rangeOf(d, s)})`).join(', ')}`));
    if (merges) state.push(make('p', '', `남은 통합 ${merges}번. 통합하기 전에는 조각마다 따로 보입니다.`));
    if (current) row.prepend(button('btn main', `이어서 정리하기 (남은 호출 ${left.length}번)`, () => resume(d)));
  }
  if (!current) {
    state.push(make('p', 'warn', source.using ? '이 정리 뒤에 고른 발화나 발화자가 바뀌었습니다.' + (left.length ? ' 앞의 조각과 어긋나므로 이어서 정리할 수 없고, 새로 정리해야 합니다.' : '') : '참조를 중단한 대화입니다. 다시 참조해야 보낼 수 있습니다.'));
    if (source.using && pickedOf(source).length) row.prepend(button('btn', '새로 정리하기', () => toPlan(source)));
  }
  if (unsent) state.push(make('p', '', `고르지 않은 발화 ${unsent}개는 보내지 않아 정리에 없습니다.`));
  // 다른 단계에 이미 합쳐진 것은 뺀 맨 위의 정리. 다 끝났으면 마지막 단계 하나다.
  const joined = new Set(d.steps.filter(s => s.found).flatMap(s => s.parts)), tops = d.steps.filter((s, n) => s.found && !joined.has(n));
  const results = tops.flatMap(step => [...(left.length ? [make('h3', 'part', `${stepName(d, step)} (${rangeOf(d, step)})`)] : []), ...foundEls(d, step)]);
  const below = d.steps.filter((s, n) => isPart(s) && joined.has(n)).map(step => {
    const box = make('div'); box.append(...foundEls(d, step)); return fold('basis', step, `${stepName(d, step)}의 정리 (${rangeOf(d, step)})`, box);
  });
  return [
    make('p', '', `「${source.alias}」, ${chatInfo(source.chat)}. ${[...new Set(d.steps.map(s => s.ai).filter(Boolean))].join('와 ') || conf.ai}가 가려낸 것이라 틀릴 수 있습니다. 항목마다 원문을 펴서 확인해 주세요.`),
    ...state, row, ...results, ...(below.length ? [make('h3', 'part', '통합하기 전의 조각별 정리'), ...below] : []),
    ...(isWhole(d) && current ? followEls(d) : []), addFoot(d),
  ];
}
function addFoot(d) {
  const foot = make('footer', 'sheet-f'), row = make('div', 'row'), { chosen } = panel;
  const add = button('btn main', chosen.size ? `고른 ${chosen.size}개를 보드에 추가` : '보드에 추가', () => addLines([...chosen].map(f => foundLine(d, f)))); add.disabled = !chosen.size;
  row.append(add);
  foot.append(make('p', '', `고른 것만 발화자, 원문 위치와 함께 넣습니다. 넣은 글은 그 뒤로 대화하기, 글 묶기, 만들기에서 ${conf.ai}를 거쳐 ${SENT[conf.ai]} 전송될 수 있습니다.`), row);
  return foot;
}
function foundEls(d, step) {
  const els = Object.entries(SORTS).flatMap(([sort, name]) => {
    const items = step.found.filter(f => f.sort === sort), list = make('div', 'pieces');
    list.append(...items.map(f => foundEl(d, f)));
    return items.length ? [make('h3', 'part', `${name} ${items.length}`), list] : [];
  });
  if (!els.length) els.push(make('p', '', '남길 만한 것을 찾지 못했습니다.'));
  if (step.lost) els.push(make('p', '', isPart(step) ? `원문 위치를 대지 못한 항목 ${step.lost}개는 뺐습니다.` : `합치면서 빠진 항목이 ${step.lost}개 있습니다. 아래의 조각별 정리에 남아 있습니다.`));
  return els;
}
const placesOf = (d, f) => f.basis.map(n => d.sent[n - 1].place);
function foundEl(d, f) {
  const el = make('article', 'piece'), head = make('label', 'found'), body = make('div'), box = make('input'), { chosen } = panel;
  Object.assign(box, { type: 'checkbox', checked: chosen.has(f), disabled: isOnBoard(foundLine(d, f)) });
  box.onchange = () => { if (box.checked) chosen.add(f); else chosen.delete(f); sheet.querySelector('.sheet-f').replaceWith(addFoot(d)); };
  head.append(box, make('b', '', f.text), make('i', '', SPOKEN[whoOf(d, f)])); if (box.disabled) head.append(make('i', 'edited', '보드에 있음'));
  if (f.outdated) head.append(make('i', '', '뒤의 말에서 바뀌었거나 답이 나옴'));
  body.append(...f.basis.flatMap(n => {
    const p = d.sent[n - 1], raw = make('p', '', `[${p.place}, ${WHO[p.who]}] ${p.text}`);
    return p.text.length > RAW_MAX ? [raw] : [raw, button('text', '이 발화를 그대로 보드에 추가', () => addLines([lineOf(d, p.text, p.who, [p.place])]))];
  }));
  el.append(head, fold('basis', f, `원문: ${placesOf(d, f).join(' / ')}`, body));
  return el;
}
function chatsPanel() {
  const row = make('div', 'row'), list = make('div', 'sources'), kept = chatsKept();
  row.append(...addButtons(true), button('btn', '자료 목록으로', toList));
  if (bundle) row.append(button('btn', `「${bundle.name}」의 목록 보기`, () => go({ name: 'bundle' })));
  list.append(...kept.map(sourceEl));
  return [
    make('p', '', 'ChatGPT나 Claude에서 내보낸 묶음(ZIP이나 그 안의 대화 JSON), 대화를 적은 MD와 TXT 파일, 이 컴퓨터에 남은 Claude Code와 Codex의 세션을 읽습니다. 묶음과 세션은 이 컴퓨터 안에서만 읽고 고른 대화만 사본으로 보관합니다. 묶음에서 대화가 아닌 파일은 열지 않습니다.'),
    make('p', '', '가져온 대화는 일반 자료와 달리 대화하기와 만들기에 저절로 쓰이지 않습니다.'),
    row, kept.length ? list : make('p', '', '아직 가져온 대화가 없습니다.'),
  ];
}
function pickRow(title, info, run) {
  const el = button('pick', '', run), body = make('span');
  body.append(title, make('small', '', info)); el.append(body);
  return el;
}
function sessionsPanel() {
  const { words, list: found, next, files } = sessions, form = make('form', 'row url'), find = make('input', 'find'), list = make('div', 'picks'), row = make('div', 'row');
  Object.assign(find, { value: words, placeholder: '제목과 나눈 말에서 찾기', autocomplete: 'off', spellcheck: false }); find.setAttribute('aria-label', find.placeholder);
  form.append(find, make('button', 'btn', '찾기')); form.onsubmit = e => { e.preventDefault(); findSessions(find.value.trim()); };
  row.append(button('btn', '가져온 대화 목록으로', toChats), button('btn', '대화 붙여 넣기', () => go({ name: 'paste', chat: true })));
  if (found) list.append(...found.map(s => pickRow(s.title, [chatInfo(s), s.folder, s.forked && '다른 세션에서 갈라짐'].filter(Boolean).join(', '), () => readSession(s.id))));
  if (next !== null) list.append(button('btn', '더 찾아보기', () => findSessions(words, next)));
  const none = !found ? !working && '목록을 다 만들지 않았습니다. 「찾기」를 누르면 다시 찾습니다.'
    : found.length || next !== null ? ''
    : words ? '찾는 말이 모두 든 세션이 없습니다.'
    : files ? '기록 파일은 있지만 사람과 나눈 대화를 찾지 못했습니다. 자동으로 실행한 기록뿐이거나 기록의 형식이 바뀌었을 수 있습니다. 필요한 대화를 복사해 붙여 넣어 주세요.'
    : '이 컴퓨터에서 Claude Code나 Codex의 기록을 찾지 못했습니다. 아직 쓰지 않았거나 기록이 지워졌을 수 있습니다. 필요한 대화를 복사해 붙여 넣어 주세요.';
  return [
    make('p', '', '이 컴퓨터에 남은 Claude Code와 Codex의 세션을 최근 것부터 보입니다. 하나를 고르면 그 세션만 읽습니다. 기록은 읽기만 하고, 보낼 내용을 확인하기 전에는 AI로 보내지 않습니다.'),
    make('p', '', '지워진 기록과 다른 컴퓨터의 기록은 불러올 수 없습니다. Claude Code는 기본으로 30일이 지난 기록을 지웁니다.'),
    row, form, ...(none ? [make('p', '', none)] : []), list,
  ];
}
function partsPanel() {
  const { id, title, parts } = panel, list = make('div', 'picks'), row = make('div', 'row');
  const days = ({ from, to }) => [...new Set([from, to].filter(Boolean).map(fullDate))].join(' ~ ');
  list.append(...parts.map((p, n) => pickRow(`발화 ${p.first.toLocaleString()} ~ ${p.last.toLocaleString()}`, [days(p), p.opening].filter(Boolean).join(', '), () => readSession(id, n))));
  row.append(button('btn', '세션 목록으로', toSessions));
  return [
    make('p', '', `「${title}」은 발화가 ${parts[parts.length - 1].last.toLocaleString()}개라 한 번에 읽을 수 있는 양을 넘습니다. 읽을 범위를 하나 골라 주세요. 다른 범위도 따로 가져올 수 있습니다.`),
    make('p', '', '다음 화면에서 발화를 더 뺄 수 있고, 정리하기 전에 AI를 몇 번 부르는지 보입니다.'),
    row, list,
  ];
}
function bundlePanel() {
  const { name, listing } = bundle, find = make('input', 'find'), list = make('div', 'picks'), row = make('div', 'row');
  const chats = [...listing.chats].sort((a, b) => (b.time || 0) - (a.time || 0));
  let limit = PIECES_SHOWN;
  const fill = () => {
    const words = plainWords(find.value.trim()), found = chats.filter(c => plainWords(c.title).includes(words));
    list.replaceChildren(...found.slice(0, limit).map(head => pickRow(head.title, chatInfo(head), () => readChat(head))));
    if (!found.length) list.append(make('p', '', '제목에 찾는 말이 든 대화가 없습니다.'));
    if (found.length > limit) list.append(button('btn', `${found.length - limit}개 더 있습니다. 더 보기`, () => { limit += PIECES_SHOWN; fill(); }));
  };
  Object.assign(find, { placeholder: '제목에서 찾기', autocomplete: 'off', spellcheck: false }); find.setAttribute('aria-label', '제목에서 찾기');
  find.oninput = () => { limit = PIECES_SHOWN; fill(); }; fill();
  row.append(button('btn', '가져온 대화 목록으로', toChats));
  return [
    make('p', '', `「${name}」에서 대화 ${chats.length.toLocaleString()}개를 찾았습니다. 하나를 고르면 그 대화만 읽습니다. 아직 아무것도 보관하거나 보내지 않았습니다.`),
    ...(listing.skipped ? [make('p', 'warn', `구조를 알아볼 수 없는 대화 ${listing.skipped}개는 넣지 않았습니다. 필요하면 그 대화를 복사해 붙여 넣어 주세요.`)] : []),
    row, find, list,
  ];
}
// 발화의 말한 쪽. 바꾸면 보내도 된다는 확인을 다시 받는다.
function speakerSelect(piece) {
  const el = make('select');
  for (const [who, name] of Object.entries(WHO)) el.append(Object.assign(make('option', '', name), { value: who }));
  el.value = piece.who; el.setAttribute('aria-label', `${piece.place}의 발화자`);
  el.onchange = () => { piece.who = el.value; touch(); };
  return el;
}
Object.assign(PANELS, { chats: ['AI 대화 가져오기', chatsPanel], bundle: ['대화 고르기', bundlePanel], sessions: ['이전 세션 고르기', sessionsPanel], parts: ['읽을 범위 고르기', partsPanel], plan: ['정리로 보낼 내용', planPanel], digest: ['대화 정리', digestPanel], board: ['가져온 글 확인', boardPanel] });
