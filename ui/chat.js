'use strict';
/* 내려받은 AI 대화. 묶음의 제목과 날짜에서 대화를 고르고, 발화마다 말한 쪽과 보낼 내용을 확인해 보관한다.
   확인한 발화를 AI로 정리하고, 길면 조각으로 나눠 합친다. 갈래와 원문 위치의 규칙은 src-tauri/src/digest.rs에 있다.
   자료 화면(source.js)과 같은 자리에 그리고 같은 사본을 쓰되, 질문과 만들기에는 넣지 않는다. */
const CHAT_LIMIT = '발췌 12개, 8,000자';  // src-tauri/src/ai.rs의 TALK_MATERIAL
const PASTE_CHAT = 'chat';  // 실패했을 때 대화를 붙여 넣는 길을 보이라는 표시
let digests = new Map();  // 대화의 번호 -> 정리. 형식은 src-tauri/src/digest.rs의 Digest다
let bundle = null;  // 목록을 보고 있는 묶음 { name, listing }. 앱도 이 묶음의 경로만 기억한다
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

/* ---------- 정리, 나누기, 재개 ---------- */
const SORTS = { idea: '핵심 생각', decision: '결정', suggestion: 'AI 제안', question: '남은 질문' };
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
const toDigest = digest => go({ name: 'digest', digest });
async function toPlan(source) {
  const topic = cur, plan = await work('보낼 내용을 나누는 중', false, () => invoke('plan_digest', { topic, id: source.id }));
  if (plan) go({ name: 'plan', plan });
}
// 다른 AI로 바꿨거나 확인이 지워졌으면 보낼 내용을 다시 확인받는다.
function resume(digest) {
  if (pickedOf(chatOf(digest)).every(isAllowed)) return runDigest(digest, conf.ai);
  go({ name: 'plan', plan: digest });
}
async function startDigest(plan, ai, seen) {
  if (!await allowSeen(ai, seen)) return;
  toDigest(plan); runDigest(plan, ai);
}
// 남은 단계를 하나씩 부른다. 끝난 단계는 앱이 바로 보관한다. 멈추거나 실패하면 거기서 끝내고 저절로 다시 부르지 않는다.
async function runDigest(digest, ai) {
  const topic = cur, total = digest.steps.length;
  while (!isWhole(digest)) {
    const now = digest, step = leftSteps(now)[0], call = nextCall();
    const next = await work(`${ai}가 정리하는 중입니다. ${stepName(now, step)}, 호출 ${total}번 가운데 ${now.steps.indexOf(step) + 1}번째`, false, () => {
      calls++; renderTalk();
      return invoke('run_digest', { ai, call, topic, digest: now }).catch(e => { throw `${asFailure(e).text} 끝난 단계는 그대로 남아 있습니다.`; });
    }, () => stopCall(call));
    if (!next) return;
    digest = next; digests.set(digest.id, digest);
    if (panel.name === 'digest') panel.digest = digest;
  }
  renderSheet(); say('정리했습니다. 원문과 맞는지 확인해 주세요');
}

/* ---------- 그리기 ---------- */
function planPanel() {
  const { plan } = panel, source = chatOf(plan), ai = conf.ai, left = leftSteps(plan), again = left.length < plan.steps.length;
  const parts = left.filter(isPart).length, merges = left.length - parts, split = plan.steps.length > 1, old = !again && digests.has(plan.id);
  const list = make('div', 'pieces'), foot = make('footer', 'sheet-f'), row = make('div', 'row'), seen = seenOf(source);
  list.append(...pickedOf(source).map(sentEl));
  const run = button('btn main', again ? '확인하고 이어서 정리하기' : split ? '확인하고 나누어 정리하기' : '확인하고 정리하기', () => startDigest(plan, ai, seen));
  row.append(run, button('btn', split && !again ? '직접 범위 줄이기' : '고르거나 고치기', () => openDetail(source)), button('btn', '목록으로', toChats));
  const calling = `${again ? '남은 호출은 ' : ''}${[parts && `조각 정리 ${parts}번`, merges && `통합 ${merges}번`].filter(Boolean).join(' + ')}, 모두 ${left.length}번입니다.`;
  foot.append(make('p', '', `발화 ${seen.length}개, ${seen.reduce((sum, p) => sum + p.text.length, 0).toLocaleString()}자. ` + (split ? `한 번에 보낼 수 있는 양(${CHAT_LIMIT})을 넘습니다. 범위를 줄이거나, ${plan.steps.filter(isPart).length}조각으로 나누어 정리할 수 있습니다. 나누면 ${calling}` : 'AI를 1번 부릅니다.')), row);
  return [
    make('p', '', `아래의 제목, 위치, 발화자, 글이 ${ai}를 거쳐 ${SENT[ai]} 전송됩니다. 단추를 누르기 전에는 보내지 않습니다.`),
    make('p', '', '정리한 뒤 남은 질문으로 아이디어를 내면 누를 때마다 1번 더 부릅니다. 실패해도 저절로 다시 부르지 않습니다.'),
    ...(old ? [make('p', 'warn', '이 대화에는 앞서 정리한 것이 있습니다. 새 정리의 첫 단계가 끝나면 앞의 정리는 사라집니다.')] : []),
    make('p', 'warn', MASK_NOTE), make('h3', 'part', source.alias), list, foot,
  ];
}
function digestPanel() {
  const { digest: d } = panel, source = chatOf(d), left = leftSteps(d), row = make('div', 'row'), state = [], unsent = source.pieces.length - pickedOf(source).length;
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
  ];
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
  const el = make('article', 'piece'), head = make('header'), body = make('div');
  head.append(make('b', '', f.text)); if (f.outdated) head.append(make('i', '', '뒤의 말에서 바뀌었거나 답이 나옴'));
  body.append(...f.basis.map(n => { const p = d.sent[n - 1]; return make('p', '', `[${p.place}, ${WHO[p.who]}] ${p.text}`); }));
  el.append(head, fold('basis', f, `원문: ${placesOf(d, f).join(' / ')}`, body));
  return el;
}
function chatsPanel() {
  const row = make('div', 'row'), list = make('div', 'sources'), kept = chatsKept();
  row.append(button('btn main', '파일 고르기', pickChat), button('btn', '대화 붙여 넣기', () => go({ name: 'paste', chat: true })), button('btn', '자료 목록으로', toList));
  if (bundle) row.append(button('btn', `「${bundle.name}」의 목록 보기`, () => go({ name: 'bundle' })));
  list.append(...kept.map(sourceEl));
  return [
    make('p', '', 'ChatGPT나 Claude에서 내보낸 묶음(ZIP이나 그 안의 대화 JSON), 대화를 적은 MD와 TXT 파일을 읽습니다. 묶음은 이 컴퓨터 안에서만 읽고 고른 대화만 사본으로 보관합니다. 묶음에서 대화가 아닌 파일은 열지 않습니다.'),
    make('p', '', '가져온 대화는 일반 자료와 달리 대화하기와 만들기에 저절로 쓰이지 않습니다.'),
    row, kept.length ? list : make('p', '', '아직 가져온 대화가 없습니다.'),
  ];
}
function bundlePanel() {
  const { name, listing } = bundle, find = make('input', 'find'), list = make('div', 'picks'), row = make('div', 'row');
  const chats = [...listing.chats].sort((a, b) => (b.time || 0) - (a.time || 0));
  let limit = PIECES_SHOWN;
  const fill = () => {
    const words = find.value.trim().toLowerCase(), found = chats.filter(c => c.title.toLowerCase().includes(words));
    list.replaceChildren(...found.slice(0, limit).map(head => {
      const el = button('pick', '', () => readChat(head)), body = make('span');
      body.append(head.title, make('small', '', chatInfo(head))); el.append(body); return el;
    }));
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
Object.assign(PANELS, { chats: ['AI 대화 가져오기', chatsPanel], bundle: ['대화 고르기', bundlePanel], plan: ['정리로 보낼 내용', planPanel], digest: ['대화 정리', digestPanel] });
