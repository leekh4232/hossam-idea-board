'use strict';
/* 내려받은 AI 대화. 묶음의 제목과 날짜에서 대화를 고르고, 발화마다 말한 쪽과 보낼 내용을 확인해 보관한다.
   자료 화면(source.js)과 같은 자리에 그리고 같은 사본을 쓰되, 질문과 만들기에는 넣지 않는다. */
const PASTE_CHAT = 'chat';  // 실패했을 때 대화를 붙여 넣는 길을 보이라는 표시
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

/* ---------- 그리기 ---------- */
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
Object.assign(PANELS, { chats: ['AI 대화 가져오기', chatsPanel], bundle: ['대화 고르기', bundlePanel] });
