'use strict';
/* 만들기. 고른 글을 AI로 보내 초안을 받고, 사람이 고친 편집본을 보관한다.
   자료 화면(source.js)과 같은 자리에 그린다. 마크다운은 여기에서 짜고, AI가 준 글은 언제나 글자로만 넣는다. */
const MAKES = {
  prompt: { name: 'AI 작업 프롬프트', about: '다른 AI에 붙여 넣을 지시문', asks: [['작업을 맡길 AI의 역할', '예: 초급 데이터 분석 강사'], ['원하는 결과 분량', '예: 1쪽 분량']] },
  doc: { name: '마크다운 문서', about: '읽는 사람이 결정할 수 있게 하는 글', asks: [['문서를 읽을 사람', '예: 교육 담당자'], ['결정을 요청할 사람', '예: 교육팀장']] },
  slides: { name: 'Slidev용 마크다운 슬라이드', about: '장마다 제목, 본문, 발표 노트', asks: [['발표 청중', '예: 특강 개설 담당자'], ['발표 시간', '예: 5분']] },
  deck: { name: 'Slidev 이어 쓰기', about: '등록한 폴더의 슬라이드 뒤에 이어질 장', asks: [['이어서 다룰 내용', '예: 결측치 처리 실습'], ['더할 장 수', '예: 4장']] },
};
const MAKE_LIMIT = { chars: 12000, pieces: 200 };  // src-tauri/src/make.rs의 LIMIT와 같게 둔다
const LOOSE = 'pending';  // 미분류를 그룹처럼 고를 때의 번호
const DECK = 'deck';  // 이어 쓸 슬라이드에서 온 글의 표시. src-tauri/src/deck.rs의 DECK와 같게 둔다
const UNSENT_QUESTION = '(보내지 않는 자료를 근거로 한 질문)';
let drafts = [], form;  // 이 주제의 편집본과, 고르던 것
// flipped: 기본과 다르게 고른 것. 그룹과 자료는 고른 채로, 미분류와 대화와 지난 작업은 뺀 채로 시작한다.
function resetMaking() { drafts = []; form = { kind: 'prompt', flipped: new Set(), left: new Set(), answers: {}, deck: null }; }
resetMaking();
const isChosen = (key, byDefault) => byDefault !== form.flipped.has(key);

/* ---------- 보낼 글 ---------- */
const boardParts = () => [...state.groups, ...(state.pending.length ? [{ id: LOOSE, name: '미분류', items: state.pending }] : [])];
const chosenParts = () => boardParts().filter(g => isChosen(`g:${g.id}`, g.id !== LOOSE));
const doneTurns = () => talk.turns.filter(t => t.done);
const isSentNow = ({ source, text }) => inUse().some(s => s.id === source && pickedOf(s).some(p => isAllowed(p) && shownPiece(p).text === text));
const questionOf = t => basisOf(t.ask).every(isSentNow) ? t.ask.question : UNSENT_QUESTION;
// 화면에 보이는 것과 보내는 것이 이 목록 하나다. 근거의 번호는 이 차례를 따른다.
function candidates() {
  const own = (key, name, place, text) => ({ key, source: '', name, place, text });
  // 위치의 「 」 아래는 src-tauri/src/make.rs의 is_nested가 찾는 모양이다.
  const onBoard = (g, i) => {
    const above = aboveOf(i.id), place = [`「${g.name}」`, above && `「${above}」 아래`, originOf(i)].filter(Boolean).join(', ');
    return { ...own(`i:${i.id}`, '보드', place, i.text), ...(i.imported ? { who: i.imported.who } : {}) };
  };
  return [
    ...(form.kind === 'deck' && form.deck && form.deck.plan ? form.deck.plan.passages : []).map((p, n) => ({ key: `d:${n}`, ...p })),
    ...chosenParts().flatMap(g => g.items.filter(mayGo).map(i => onBoard(g, i))),
    ...sendable().filter(s => isChosen(`s:${s.id}`, true)).flatMap(s => pickedOf(s).filter(isAllowed).map(p => ({ key: `p:${s.id}:${p.id}`, source: s.id, name: s.alias, ...placeAndText(p) }))),
    ...doneTurns().filter(t => isChosen(`t:${t.id}`, false)).map(t => own(`t:${t.id}`, '대화의 답', questionOf(t), t.answer)),
    ...talk.past.filter(w => isChosen(`w:${w.id}`, false)).map(w => own(`w:${w.id}`, '지난 작업', `${w.title}, ${w.from}`, w.lines.join('\n'))),
    ...MAKES[form.kind].asks.filter(([ask]) => form.answers[ask]).map(([ask]) => own(`a:${ask}`, '만들기에서 적은 답', ask, form.answers[ask])),
  ];
}
// 만든 뒤에 고른 그룹의 이름이나 글, 단계가 바뀌었는지 견주는 값. 단계가 없는 글은 앞 버전의 편집본과 같은 모양으로 둔다.
const boardOf = ids => JSON.stringify(ids.map(id => { const g = boardParts().find(o => o.id === id); return g ? [g.name, g.items.map(i => i.depth ? [i.depth, i.text] : i.text)] : null; }));
const isStale = d => boardOf(d.groups) !== d.board || d.sent.some(p => p.source && p.source !== DECK && !inUse().some(s => s.id === p.source && s.alias === p.name && pickedOf(s).some(q => shownPiece(q).place === p.place && shownPiece(q).text === p.text)));

/* ---------- 초안 만들기와 보관 ---------- */
// 넷 모두 보낼 내용을 그릴 때의 값이다. 그 뒤에 보드가 바뀌어도 화면에 보인 것만 보낸다.
async function makeDraft({ passages, undecided, groups, board }) {
  const topic = cur, ai = conf.ai, { kind } = form, title = talk.topic || state.title, call = nextCall();
  const sent = passages.map(({ source, name, place, text, who }) => ({ source, name, place, text, who }));
  const made = await work(`${ai}가 초안을 만드는 중입니다. 오래 걸리면 스스로 멈춥니다.`, false, async () => {
    if (!await stored()) throw '주제를 저장하지 못해 초안을 만들지 않았습니다.';
    calls++; renderTalk();
    const asked = { ai, call, topic, title, passages: sent, undecided };
    return (kind === 'deck' ? invoke('continue_deck', asked) : invoke('make_draft', { ...asked, kind }))
      .catch(e => { throw `${asFailure(e).text} 보드와 편집본은 그대로입니다.`; });
  }, () => stopCall(call));
  if (!made) return;
  const draft = { id: uid('d'), kind, title: made.title || title, made_at: Date.now(), ai, text: kind === 'deck' ? toDeck(made) : toDraft(kind, made), sent, groups, board };
  drafts.push(draft); keepDraft(topic, draft);
  openDraft(draft, made.changed); say('초안을 만들었습니다. 읽고 고친 뒤 쓰세요');
}
// 앞의 저장이 끝난 뒤 저장한다. 고치는 동안에는 입력이 멈추면 저장한다.
let draftSaving = Promise.resolve(), waiting = null;
const lostDrafts = new Map();  // 저장하지 못한 편집본 -> 주제의 번호
function keepDraft(topic, draft) {
  draftSaving = draftSaving.then(() => invoke('save_draft', { topic, draft })).then(({ seen, aside }) => {
    draft.seen = seen; lostDrafts.delete(draft);
    if (aside) say(`앱 밖에서 고친 편집본을 「idea-board/drafts/${aside}」로 남기고, 화면의 글을 저장했습니다`, 15000);
  }).catch(e => { lostDrafts.set(draft, topic); say(`편집본을 저장하지 못했습니다. ${e}`, 15000); });
  return draftSaving;
}
function keepSoon(draft) {
  if (waiting) clearTimeout(waiting.timer);
  waiting = { topic: cur, draft, timer: setTimeout(keepNow, 400) };
}
function keepNow() {
  if (!waiting) return;
  const { topic, draft, timer } = waiting;
  clearTimeout(timer); waiting = null; keepDraft(topic, draft);
}
// 기다리던 것과 저장하지 못한 것까지 저장한다. 하나라도 저장하지 못했으면 false다.
async function keepDrafts() {
  keepNow(); lostDrafts.forEach((topic, draft) => keepDraft(topic, draft));
  await draftSaving; return !lostDrafts.size;
}
async function removeDraft(draft) {
  const topic = cur;
  keepNow(); await draftSaving;
  const done = await work('편집본을 지우는 중', false, async () => { await invoke('delete_draft', { topic, id: draft.id, seen: draft.seen }); return true; });
  if (!done) return;
  lostDrafts.delete(draft); drafts = drafts.filter(d => d !== draft); renderSheet(); say('편집본을 지웠습니다. 보드와 자료, 다른 편집본은 그대로입니다');
}

/* ---------- 마크다운 짜기 ---------- */
// 표시는 앱만 붙이고, 뺄 때는 글자까지 똑같은 것만 뺀다. 사람이 고친 표시나 다른 글은 건드리지 않는다.
const MARKS = / ?〔(?:AI 제안|미정|원문 근거 \d+(?:, \d+)*)〕/g;
const markOf = ({ mark, basis }) => mark === 'evidence' ? `〔원문 근거 ${basis.join(', ')}〕` : mark === 'undecided' ? '〔미정〕' : '〔AI 제안〕';
const noMark = s => s.replace(/〔/g, '[').replace(/〕/g, ']');
// Slidev는 {{ }}를 실행하고 $를 수식으로, >로 끝나는 주석을 노트의 끝으로 읽는다. 글자로만 남게 한다.
const slideText = s => mdText(s.replace(/\{(?=\{)/g, '{ ')).replace(/\$/g, '\\$').replace(/\\?>/g, '&gt;');
// 프롬프트는 그려 보지 않고 글자 그대로 붙여 넣으므로 \를 붙이지 않는다.
const promptText = s => s.replace(/\s+/g, ' ').trim();
const textFor = kind => s => ({ prompt: promptText, doc: mdText, slides: slideText, deck: slideText })[kind](noMark(s));

function toDraft(kind, { title, sections }) {
  const clean = textFor(kind), line = item => `${clean(item.text)} ${markOf(item)}`;
  const itemsOf = ({ style, items }) => style === 'text' && kind !== 'slides' ? items.map(line).join('\n\n') : items.map((item, n) => `${style === 'steps' ? `${n + 1}.` : '-'} ${line(item)}`).join('\n');
  if (kind !== 'slides') return [`# ${clean(title)}`, ...sections.flatMap(s => [`## ${clean(s.heading)}`, itemsOf(s)])].join('\n\n') + '\n';
  const slides = sections.map(s => [`# ${clean(s.heading)}`, itemsOf(s), ...(s.notes.length ? [`<!--\n${s.notes.map(line).join('\n\n')}\n-->`] : [])].join('\n\n'));
  // 장을 나누는 줄 바로 아래에 글이 오면 그 장의 머리말로 읽히므로 한 줄을 띄운다.
  return `---\ntitle: ${JSON.stringify(title.replace(/[<>{}]/g, ' '))}\n---\n\n${slides.join('\n\n---\n\n')}\n`;
}
// 이어 쓴 장은 본문이 이미 마크다운이고, 실행될 만한 것은 앱(deck.rs)이 글자로 바꿔 준다. 표시는 발표 노트에만 넣는다.
function toDeck({ slides }) {
  return slides.map(s => {
    const marks = [s.basis.length && 'evidence', s.suggested && 'suggested', s.undecided && 'undecided'].filter(Boolean).map(mark => markOf({ mark, basis: s.basis }));
    return `---\nlayout: ${s.layout}\n---\n\n${s.markdown}\n\n<!--\n${[s.notes, marks.join(' ')].filter(Boolean).join('\n\n')}\n-->`;
  }).join('\n\n') + '\n';
}
const usedNumbers = d => { const used = new Set([...d.text.matchAll(MARKS)].flatMap(([mark]) => (mark.match(/\d+/g) || []).map(Number))); return d.sent.map((p, n) => n + 1).filter(n => used.has(n)); };
function toFinal(d, withMarks) {
  if (!withMarks) {
    const text = d.text.replace(MARKS, '');
    // 표시만 있던 노트는 빈 주석으로 남으므로 함께 뺀다.
    return d.kind === 'deck' ? text.replace(/\n*<!--\s*-->/g, '').replace(/\n{2,}-->/g, '\n-->') : text;
  }
  const clean = textFor(d.kind), lines = usedNumbers(d).map(n => `- 원문 근거 ${n}: ${clean(`${d.sent[n - 1].name}, ${d.sent[n - 1].place}`)}`);
  if (!lines.length) return d.text;
  const body = d.text.trimEnd();
  if (!['slides', 'deck'].includes(d.kind)) return `${body}\n\n## 출처\n\n${lines.join('\n')}\n`;
  // 한 장에 다 들어가지 않으면 잘려 보이므로 여덟 줄씩 나눈다.
  const pages = []; for (let n = 0; n < lines.length; n += 8) pages.push(`\n\n---\n\n# 출처\n\n${lines.slice(n, n + 8).join('\n')}`);
  return `${body}${pages.join('')}\n`;
}
// 화면 엔진마다 클립보드 권한이 달라, 고른 글을 복사하는 옛 방법을 쓴다.
function copyText(text) {
  const area = make('textarea', 'sr'); area.value = text; sheet.append(area); area.select();
  const done = document.execCommand('copy'); area.remove();
  return done;
}
async function saveDraftAs(d, withMarks) {
  try {
    if (!await invoke('pick_export', { name: fileName(`${state.title} ${MAKES[d.kind].name}`), kind: 'md' })) return;
    say(`저장했습니다. ${await invoke('write_export', new TextEncoder().encode(toFinal(d, withMarks)))}`, 8000);
  } catch (e) { say(`저장하지 못했습니다. ${e.message || e}`, 15000); }
}

/* ---------- 그리기 ---------- */
const toMaking = () => go({ name: 'make' });
const openDraft = (draft, changed = []) => go({ name: 'draft', draft, marks: true, changed });
async function openMaking() {
  if (holdSheet()) return;
  const topic = cur;
  toMaking(); openSheet(true);
  await loadEarlier(true);
  if (cur !== topic) return;
  try {
    const list = await invoke('list_drafts', { topic });
    if (cur !== topic) return;
    // 저장이 끝나지 않은 것과 고치는 중인 것은 화면의 것이 새롭다.
    drafts = [...list.items.filter(d => !drafts.some(o => o.id === d.id)), ...drafts];
    if (list.problems.length) say(list.problems.join(' '), 15000);
  } catch (e) { if (cur === topic) say(`편집본을 읽지 못했습니다. ${e}`, 15000); }
  if (panel.name === 'make') renderSheet();
}
function draftRow(d) {
  const el = make('article', 'source'), row = make('div', 'row');
  el.append(make('h3', '', d.title), make('small', '', `${MAKES[d.kind].name}, ${dayTime(d.made_at)}에 만듦` + (isStale(d) ? ', 그 뒤로 보드나 자료가 바뀜' : '')));
  if (panel.removing === d.id) row.append(make('span', 'bad', '편집본은 되살릴 수 없습니다.'), button('btn', '지우기', () => { panel.removing = null; removeDraft(d); }), button('btn', '취소', () => { panel.removing = null; renderSheet(); }));
  else row.append(button('btn', '열기', () => openDraft(d)), button('btn', '지우기', () => { panel.removing = d.id; renderSheet(); }));
  el.append(row);
  return el;
}
function choice(key, byDefault, title, about, fill) {
  const el = make('label', 'pick'), box = make('input'), body = make('span');
  box.type = 'checkbox'; box.checked = isChosen(key, byDefault);
  box.onchange = () => { if (box.checked === byDefault) form.flipped.delete(key); else form.flipped.add(key); fill(); };
  body.append(title, make('small', '', about)); el.append(box, body);
  return el;
}
// 누르면 폴더의 파일을 읽기만 하고 AI를 부르지 않는다. 읽은 것은 아래 「보낼 내용」에 모두 보인다.
async function readDeck() {
  const topic = cur, { deck } = form, [[wanted]] = MAKES.deck.asks;
  const plan = await work('슬라이드를 차례대로 읽는 중', false, () => invoke('plan_deck', { topic, id: deck.folder, file: deck.file, title: talk.topic || state.title, wanted: form.answers[wanted] || '' }));
  if (!plan) return;
  deck.plan = plan;
  for (const key of form.left) if (key.startsWith('d:')) form.left.delete(key);
  renderSheet();
}
function deckPart() {
  const found = folders.flatMap(folder => decksOf(folder).map(file => ({ folder, file }))), row = make('div', 'row');
  if (!found.length) { row.append(make('p', '', '이어 쓸 슬라이드가 없습니다. 「자료」에서 Slidev 프로젝트 폴더를 먼저 등록해 주세요.'), button('btn', '자료로', toList)); return [row]; }
  if (!form.deck || !found.some(d => d.folder.id === form.deck.folder && d.file.id === form.deck.file)) form.deck = { folder: found[0].folder.id, file: found[0].file.id, plan: null };
  const { plan } = form.deck, choose = make('select', 'find');
  choose.append(...found.map(({ folder, file }, n) => Object.assign(make('option', '', `${folder.name} / ${file.path}`), { value: n, selected: folder.id === form.deck.folder && file.id === form.deck.file })));
  choose.setAttribute('aria-label', '처음 여는 슬라이드 파일');
  choose.onchange = () => { const { folder, file } = found[choose.value]; form.deck = { folder: folder.id, file: file.id, plan: null }; renderSheet(); };
  row.append(choose, button(plan ? 'btn' : 'btn main', plan ? '다시 읽기' : '차례 읽기', readDeck));
  const about = make('p', '', '처음 여는 파일(보통 slides.md)을 고르면 그 파일이 불러오는 마크다운까지 실제 차례로 읽습니다. 위의 「이어서 다룰 내용」을 먼저 적으면 관련된 앞 슬라이드를 함께 찾습니다.');
  if (!plan) return [about, row];
  return [
    about, row, make('p', '', `이어질 자리: 전체 ${plan.count}장 가운데 마지막 ${plan.last} 뒤`),
    fold('basis', plan, `읽은 파일의 차례 ${plan.parts.length}개`, make('p', '', plan.parts.map(p => `${p.first === p.last ? p.first : `${p.first}~${p.last}`}번: ${p.file}`).join('\n'))),
    ...plan.notes.map(n => make('p', 'warn', n)),
  ];
}
function makePanel() {
  const ai = conf.ai, list = make('div', 'pieces'), foot = make('footer', 'sheet-f');
  // 고르는 동안 초점을 잃지 않게 보낼 내용만 다시 그린다.
  const fill = () => {
    const all = candidates(), passages = all.filter(p => !form.left.has(p.key)), left = all.length - passages.length, groups = chosenParts().map(g => g.id);
    // 이어 쓰기의 빈칸은 미정이 아니라 AI에게 맡긴 것이다.
    const isDeck = form.kind === 'deck', undecided = isDeck ? [] : MAKES[form.kind].asks.map(([ask]) => ask).filter(ask => !passages.some(p => p.key === `a:${ask}`)), board = boardOf(groups);
    const chars = passages.reduce((sum, p) => sum + [...p.name, ...p.place, ...p.text].length, 0), over = chars > MAKE_LIMIT.chars || passages.length > MAKE_LIMIT.pieces;
    list.replaceChildren(make('p', '', `주제: ${talk.topic || state.title}`), ...passages.map((p, n) => {
      const el = make('article', 'piece'), title = make('header');
      title.append(make('b', '', `${n + 1}. ${p.name}, ${p.place}`), button('text', '빼기', () => { form.left.add(p.key); fill(); }));
      el.append(title, make('p', 'body', p.text));
      return el;
    }), ...(undecided.length ? [make('p', '', `미정: ${undecided.join(', ')}`)] : []));
    const row = make('div', 'row'), run = button('btn main', '초안 만들기', () => makeDraft({ passages, undecided, groups, board })); run.disabled = !passages.length || over || isDeck && !passages.some(p => p.source === DECK);
    row.append(run); if (left) row.append(button('btn', `뺀 글 ${left}개 되돌리기`, () => { form.left.clear(); fill(); }));
    foot.replaceChildren(make('p', over ? 'bad' : '', `글 ${passages.length}개, ${chars.toLocaleString()}자` + (over ? `. ${MAKE_LIMIT.pieces}개, ${MAKE_LIMIT.chars.toLocaleString()}자까지 보낼 수 있으니 줄여 주세요` : `. 누르면 ${ai}를 거쳐 ${SENT[ai]} 전송되고 AI를 한 번 부릅니다`)), row);
  };
  const kinds = make('div', 'picks');
  for (const [kind, { name, about }] of Object.entries(MAKES)) {
    const el = make('label', 'pick'), box = make('input'), body = make('span');
    Object.assign(box, { type: 'radio', name: 'kind', checked: form.kind === kind }); box.onchange = () => { form.kind = kind; renderSheet(); };
    body.append(name, make('small', '', about)); el.append(box, body); kinds.append(el);
  }
  const groups = make('div', 'picks'), used = sendable(), unready = unconfirmed(), materials = make('div', 'picks'), more = make('div', 'picks');
  groups.append(...boardParts().map(g => choice(`g:${g.id}`, g.id !== LOOSE, g.name, g.id === LOOSE ? `아직 묶지 않은 글 ${g.items.length}개가 있습니다. 고르지 않으면 넣지 않습니다` : `글 ${g.items.length}개`, fill)));
  materials.append(...used.map(s => choice(`s:${s.id}`, true, s.alias, `확인한 발췌 ${pickedOf(s).filter(isAllowed).length}개`, fill)));
  more.append(...doneTurns().map(t => choice(`t:${t.id}`, false, t.answer, `대화의 답. ${questionOf(t)}`, fill)), ...talk.past.map(w => choice(`w:${w.id}`, false, w.title, `참고하는 지난 작업, ${w.from}`, fill)));
  const asks = MAKES[form.kind].asks.map(([ask, hint]) => {
    const label = make('label', 'field', ask), input = make('input', 'find');
    Object.assign(input, { placeholder: `${hint}. 비워 두면 ${form.kind === 'deck' ? 'AI가 정함' : '「미정」'}`, autocomplete: 'off', maxLength: 200, value: form.answers[ask] || '' });
    input.oninput = () => { form.answers[ask] = input.value.trim(); fill(); };
    label.append(input); return label;
  });
  const wait = make('div', 'row');
  if (unready) wait.append(make('p', '', `${ai}로 보내도 되는지 확인하지 않은 발췌 ${unready}개는 넣지 않았습니다.`), button('btn', '보낼 내용 확인', () => toSend('make')));
  const unsure = unsureItems().length, waitBoard = make('div', 'row');
  if (unsure) waitBoard.append(make('p', '', `${ai}로 보내도 되는지 확인하지 않은 가져온 글 ${unsure}개는 넣지 않았습니다.`), button('btn', '가져온 글 확인', () => toBoardCheck('make')));
  fill();
  const kept = make('div', 'sources'); kept.append(...[...drafts].sort((a, b) => b.made_at - a.made_at).map(draftRow));
  return [
    make('p', '', '고른 글로 고쳐 쓸 초안을 만듭니다. 만든 뒤에도 보드와 자료는 바뀌지 않고, 앱이 결과를 실행하거나 보내지 않습니다.'),
    ...(drafts.length ? [make('h3', 'part', '보관한 편집본'), kept] : []),
    make('h3', 'part', '만들 것'), kinds,
    make('h3', 'part', '보드'), groups.children.length ? groups : make('p', '', '보드에 글이 없습니다.'), waitBoard,
    make('h3', 'part', '자료'), used.length ? materials : make('p', '', '보내도 된다고 확인한 자료가 없습니다.'), wait,
    make('h3', 'part', '대화와 지난 작업'), make('p', '', more.children.length ? '고른 것만 넣습니다.' : '넣을 수 있는 답이나 지난 작업이 없습니다.'), more,
    make('h3', 'part', '빠진 정보'), ...asks,
    ...(form.kind === 'deck' ? [make('h3', 'part', '이어 쓸 슬라이드'), ...deckPart()] : []),
    make('h3', 'part', '보낼 내용'), make('p', 'warn', '아래가 보내는 내용 전체입니다. 이름, 연락처, 회사 안의 수치처럼 보내면 안 되는 것이 있으면 빼 주세요.'), list, foot,
  ];
}
function draftPanel() {
  const { draft } = panel, text = make('textarea', 'find editor'), cited = make('div'), foot = make('footer', 'sheet-f'), row = make('div', 'row');
  const only = make('label', 'only'), box = make('input'), stale = make('div', 'row');
  Object.assign(text, { value: draft.text, spellcheck: false }); text.setAttribute('aria-label', '편집본');
  const fill = () => cited.replaceChildren(...usedNumbers(draft).map(n => { const p = draft.sent[n - 1]; return fold('basis', p, `원문 근거 ${n}: ${p.name}, ${p.place}`, make('p', '', p.text)); }));
  const isDeck = draft.kind === 'deck', slides = make('div', 'pieces');
  // 원본의 글이 섞여 있어 그리지 않고 글자로만 보인다.
  const showSlides = async () => {
    const asked = draft.text, found = await invoke('split_deck', { text: asked });
    if (asked === draft.text) slides.replaceChildren(...found.map((s, n) => { const el = make('article', 'piece'), title = make('header'); title.append(make('b', '', `${n + 1}. ${s.title || '제목 없음'}`), make('i', '', s.layout)); el.append(title, make('p', 'body', s.text)); return el; }));
  };
  if (isDeck) showSlides();
  text.oninput = () => { draft.text = text.value; keepSoon(draft); fill(); if (isDeck) showSlides(); }; text.onblur = keepNow; fill();
  const again = button('btn', '새 초안 만들기', () => { form.kind = draft.kind; toMaking(); });
  if (isStale(draft)) stale.append(make('p', '', '이 초안을 만든 뒤 보드나 자료가 바뀌었습니다. 이 편집본은 그대로 남습니다.'), again);
  Object.assign(box, { type: 'checkbox', checked: panel.marks }); box.onchange = () => { panel.marks = box.checked; };
  only.append(box, '표시와 출처 넣기');
  row.append(
    button('btn main', '복사', () => say(copyText(toFinal(draft, panel.marks)) ? '편집본을 복사했습니다' : '복사하지 못했습니다. 글을 직접 골라 복사해 주세요')),
    button('btn', 'MD로 저장', () => saveDraftAs(draft, panel.marks)), only, button('btn', '목록으로', toMaking));
  foot.append(row);
  return [
    make('p', '', `${MAKES[draft.kind].name}, ${draft.ai}가 ${dayTime(draft.made_at)}에 만듦. 고치는 대로 작업 폴더에 MD 파일로 보관합니다.`), stale,
    ...(isDeck ? [make('p', 'warn', '앱은 원본 slides.md를 고치지 않습니다. 복사해 마지막 슬라이드 뒤에 직접 붙이거나 새 파일로 저장해 불러오세요.')] : []),
    ...(panel.changed.length ? [make('p', 'warn', `앱이 바꾼 것\n${panel.changed.join('\n')}`)] : []), text,
    ...(isDeck ? [make('h3', 'part', '슬라이드별 미리보기'), make('p', '', '실제 모양이 아니라 장마다 나눈 글입니다. 컴포넌트와 그림도 글자로만 보입니다.'), slides] : []),
    make('p', 'warn', '〔원문 근거〕, 〔AI 제안〕, 〔미정〕은 AI가 나눈 것이라 틀릴 수 있습니다. 문장을 고쳤으면 표시도 맞는지 봐 주세요. 「표시와 출처 넣기」를 끄면 복사하거나 저장할 때 이 표시만 빠지고, 편집본에는 남습니다.'),
    make('h3', 'part', '이 글에 쓰인 근거'), make('p', '', '「표시와 출처 넣기」를 켜면 이름과 위치를 글 끝에 붙입니다. 누르면 보낸 원문을 볼 수 있습니다.'), cited, foot,
  ];
}
Object.assign(PANELS, { make: ['만들기', makePanel], draft: ['편집본', draftPanel] });
$('makeOpen').onclick = () => { if (!sheet.hidden && isMaking()) openSheet(false); else openMaking(); };
addEventListener('pagehide', keepNow);
