'use strict';
// 내려받은 AI 대화를 가져와 정리하고, 고른 것을 보드에 넣고, 남은 질문에서 이어 가는 흐름을 한 번 본다. 쓰는 법은 README.md에 있다.
// 바라는 값은 화면의 코드가 아니라 기획의 결정(DESIGN.md)에서 가져왔다.
const fs = require('fs'), path = require('path');
const { Standin, ROOT } = require('./standin');
const { open, uiFile, lowContrast, blocked, bench, report } = require('./browser');
const OUT = path.join(ROOT, 'notes/screen-test/run-chat');

/* ---------- 지어낸 묶음 ---------- */
const HOME = 'bchat', TOPIC = '점심 모임', NOTE = '냉장고 자리 확인';
const noon = (month, day) => new Date(2026, month - 1, day, 12).getTime();
const spoken = said => said.map(([who, text], n) => ({ kind: 'text', who, place: `발화 ${n + 1}`, text }));
const ADDRESS = '우리 집 주소는 나무길 12번지야', FIRST = '점심 도시락 모임을 만들고 싶어. 회사 이름은 느티나무상사야.', FIXED = '점심 도시락 모임을 만들고 싶어. 다섯 명쯤이면 좋겠어.';
const SHORT = {
  head: { file: 'conversations.json', at: 1, service: 'Claude', title: '도시락 모임 이름', time: noon(2, 3) }, notes: [],
  pieces: spoken([
    ['me', FIRST], ['ai', '이름은 「한 칸 도시락」을 제안합니다.'], ['unknown', '수요일마다 모이는 걸로 정했어.'],
    ['ai', '회비는 한 달에 5,000원을 제안합니다.'], ['me', '좋아 보이네요. 장소는 아직 모르겠어.'], ['me', ADDRESS],
  ]),
};
const LONG = {
  head: { file: 'conversations.json', at: 2, service: 'ChatGPT', title: '동네 축제 준비', time: noon(3, 10) }, notes: [],
  pieces: spoken(Array.from({ length: 30 }, (_, n) => n % 2 ? ['ai', `${n + 1}번째 제안: 천막을 ${n + 1}개 놓기`] : ['me', n === 28 ? '축제는 하루만 하기로 정했어.' : [8, 10, 16, 26].includes(n) ? `${n + 1}번째 고민은 아직 모르겠어.` : `${n + 1}번째 생각: 이웃이 함께 준비하면 좋겠어`])),
};
const UNDATED = { head: { file: 'conversations.json', at: 0, service: 'ChatGPT', title: '날짜 없는 대화', time: null }, notes: [], pieces: spoken([['me', '짧은 말']]) };
const BUNDLE = { name: '내보낸 대화.zip', skipped: 1, chats: [UNDATED, SHORT, LONG] };
const SENT_NAME = '점심 모임 대화', ANSWER = '회사 휴게실이면 좋겠어', NEXT_ANSWER = '날이 좋으면 공원에서 먹자', IDEAS = ['휴게실 창가 자리를 미리 맡아 두기', '비 오는 날의 자리를 따로 정하기', '한 달은 휴게실, 한 달은 공원으로 나누기'];
const askOf = place => `${place}에서 남은 질문은 어떻게 할까?`;

/* ---------- 대역의 답 ---------- */
// 발화 하나에서 항목 하나를 뽑는다. 결정은 「나」가 「정했어」라고 한 것뿐이다.
const digested = ({ lines }) => lines.map(({ id, speaker, place, text }) => {
  const mine = speaker === '나', sort = speaker === 'AI' ? 'suggestion' : mine && text.includes('정했어') ? 'decision' : text.includes('모르겠어') ? 'question' : 'idea';
  return { sort, text: sort === 'question' ? askOf(place) : `정리: ${text}`, basis: [id] };
});
// 갈래마다 하나로 합치고, 마지막 제안 하나는 빠뜨린다. 질문 네 개는 앞의 둘을 합치고, 셋째는 답이 나온 것으로 표시하고, 넷째는 빠뜨린다.
const merged = ({ items }) => {
  const of = sort => items.filter(i => i.sort === sort), join = (...same) => ({ text: same[0].text, from: same.map(i => i.id) }), [first, second, answered] = of('question');
  return { outdated: [answered.id], items: [join(...of('idea')), join(...of('decision')), join(...of('suggestion').slice(0, -1)), join(first, second), join(answered)] };
};
const talked = n => ({ to_existing: [], new_groups: [{ name: '답', notes: [`답에서 뽑은 글 ${n}`] }], reflect: '', question: `다음 질문 ${n}은 무엇인가요?`, hints: [], others: [] });
const newAnswers = () => ({ talk: [1, 2, 3, 4].map(talked), make: [], digest: digested, merge: merged, imagine: () => IDEAS });

/* ---------- 흐름 ---------- */
async function flow() {
  fs.mkdirSync(OUT, { recursive: true });
  const standin = new Standin({ answers: newAnswers(), bundle: BUNDLE });
  const troubles = [], results = [], began = Date.now();
  await prepare(1);
  const { page, shot, close } = await open(standin, uiFile, troubles, OUT);
  page.setDefaultTimeout(9000);  // 알림이 단추를 덮는 동안을 기다린다
  const { at, check, equal, until, sheet, press, title, calls, last, texts, closeSheet } = bench(page, standin, results);
  const topicId = () => last('list_sources').args.topic, topic = (id = topicId()) => standin.get(`topics/${id}`);
  const chats = () => standin.kept('sources', HOME), aiCalls = () => ['ask_ai', 'ask_talk', 'run_digest', 'imagine', 'make_draft'].reduce((n, name) => n + calls(name).length, 0);
  const itemsOf = (name, id) => { const data = topic(id), g = data && data.groups.find(o => o.name === name); return g ? g.items : []; };
  const boardTexts = id => JSON.stringify(topic(id).groups.map(g => [g.name, g.items.map(i => i.text)]));
  const onBoard = async () => (await texts(page.locator('#world .item:not(.probe) .txt'))).sort();
  const piece = place => sheet.locator('article.piece').filter({ has: page.getByText(place, { exact: true }) });
  const found = text => sheet.locator('article.piece').filter({ has: page.locator('label.found', { hasText: text }) });
  const chatRow = name => sheet.locator('article.source').filter({ has: page.getByRole('heading', { name, exact: true }) });
  const says = async (name, ...words) => { const all = await sheet.innerText(); for (const word of words) check(`${name}: 「${word}」`, all.includes(word), all.slice(0, 900)); };
  const heading = () => sheet.locator('h2').textContent();

  // 어느 면에 있든 가져온 대화의 목록으로 간다.
  const toChats = async () => {
    if (!await sheet.isVisible()) await page.locator('#srcOpen').click();
    for (let n = 0; n < 5 && await heading() !== 'AI 대화 가져오기'; n++) {
      if (await heading() === '자료') { await press('AI 대화 가져오기'); continue; }
      for (const name of ['버리고 목록으로', '가져온 대화 목록으로', '목록으로', '확인하지 않고 돌아가기']) {
        const back = sheet.getByRole('button', { name, exact: true }); if (await back.count()) { await back.click(); break; }
      }
    }
    await title('AI 대화 가져오기');
  };
  const openDigest = async name => { await toChats(); await press('정리 보기', chatRow(name)); await title('대화 정리'); };
  const openBundle = async () => { await toChats(); await press('파일 고르기'); await title('대화 고르기'); };
  const setAi = async name => { await closeSheet(); await page.locator('[data-pop=set]').click(); await page.locator(`input[name=ai][value="${name}"]`).check(); await page.locator('[data-pop=set]').click(); };
  const reply = async text => {
    const n = calls('ask_talk').length; await closeSheet(); await page.locator('#ans').click(); await page.keyboard.type(text); await page.locator('#send').click();
    await until('대화의 답', async () => calls('ask_talk').length > n && last('ask_talk').reply && await page.locator('#now h2').count()); return last('ask_talk');
  };
  const digestedBy = n => until(`정리 호출 ${n}번째`, () => calls('run_digest').length === n && (last('run_digest').reply || last('run_digest').error));
  const ready = () => until('시작', () => page.locator('#ans').isEnabled());
  const reopen = async () => { const n = calls('list_digests').length; await page.reload(); await ready(); await until('자료 읽음', () => calls('list_digests').length > n && last('list_digests').reply); await page.waitForTimeout(100); };

  // 앞 단계까지 마친 상태를 대역의 명령으로 만든다. 앞 단계가 멈췄을 때 뒤 단계를 따로 볼 수 있게 한다.
  async function prepare(next) {
    const did = async (command, args) => { const { ok, err } = await standin.invoke(command, args); if (err) throw new Error(`준비하다 멈춤: ${command} ${JSON.stringify(err)}`); return ok; };
    const ai = 'Claude Code', wait = standin.wait;
    Object.assign(standin, { answers: newAnswers(), mishaps: [], wait: 0 }); standin.disk.clear();
    const bring = async (chat, change) => {
      const read = await did('read_chat', { head: chat.head }); change(read);
      const kept = await did('save_source', { topic: HOME, source: read }), id = kept.id;
      await did('allow_sources', { topic: HOME, ai, seen: kept.pieces.filter(p => p.picked).map(p => ({ source: id, piece: p.id, name: kept.alias, ...(p.edit || { place: p.place, text: p.text }), who: p.who })) });
      let digest = await did('plan_digest', { topic: HOME, id });
      while (digest.steps.some(s => !s.found)) digest = await did('run_digest', { ai, call: 1, topic: HOME, digest });
      return digest;
    };
    let imported = [];
    if (next > 2) {
      const { id, sent } = await bring(SHORT, read => { read.alias = SENT_NAME; read.pieces[0].edit = { place: '발화 1', text: FIXED }; read.pieces[2].who = 'me'; read.pieces[5].picked = false; });
      const line = n => ({ id: `m${n}`, text: `정리: ${sent[n].text}`, pinned: false, ai: false, imported: { who: sent[n].who, chat: id, name: SENT_NAME, places: [sent[n].place], allowed: [ai] } });
      if (next > 3) imported = [line(1), line(2)];
    }
    if (next > 6) await bring(LONG, () => {});
    const group = (id, name, color, items) => ({ id, name, named_by: 'ai', color, note: { x: (color - 1) * 276, y: 0 }, map: { side: 1 }, items });
    await did('save_topic', { id: HOME, topic: {
      title: TOPIC, skin: 'studio', pending: [], calls: 0, draft: '',
      groups: [group('g1', '준비', 1, [{ id: 'i1', text: NOTE, pinned: false, ai: false }]), ...(imported.length ? [group('g2', '가져온 대화', 2, imported)] : [])],
      talk: { topic: TOPIC, skipped: [], turns: [], now: { reflect: '', question: '언제 모이면 좋을까요?', hints: [], others: [] } },
    } });
    standin.wait = wait;
  }
  let broken = false;
  const run = async (name, work) => {
    at.step = name;
    try { if (broken) { broken = false; await prepare(Number(name[0])); await page.setViewportSize({ width: 1360, height: 860 }); await reopen(); check('앞 단계가 멈춰 준비해 둔 상태에서 시작함', true); } await work(); }
    catch (e) { broken = true; check('끝까지 감', false, String(e.message).split('\n').slice(0, 6).join(' / ')); await shot(`${name[0]}-멈춤`).catch(() => {}); }
  };

  await run('1 묶음의 목록에서 고르기', async () => {
    await ready(); await toChats(); await shot('1-가져오기'); await openBundle(); await shot('1-목록');
    const listed = await sheet.locator('button.pick').evaluateAll(all => all.map(el => [el.querySelector('span').firstChild.data, el.querySelector('small').textContent]));
    equal('제목과 서비스와 날짜가 보임', [...listed].sort(), [['날짜 없는 대화', 'ChatGPT, 날짜 없음'], ['도시락 모임 이름', 'Claude, 2026년 2월 3일'], ['동네 축제 준비', 'ChatGPT, 2026년 3월 10일']].sort());
    await says('알아볼 수 없는 대화를 알림', '1개는 넣지 않았습니다');
    check('고르기 전에는 본문을 읽지 않고, 보관하지 않고, AI를 부르지 않음', !calls('read_chat').length && !chats().length && !aiCalls());
    await sheet.getByLabel('제목에서 찾기').fill('도시락'); equal('제목으로 찾음', await sheet.locator('button.pick').count(), 1);
    await sheet.locator('button.pick').first().click(); await title('발화 고르기');
    equal('고른 대화 하나만 읽음', calls('read_chat').map(e => e.args.head.title), [SHORT.head.title]);
    check('확인하기 전에는 보관하지 않음', !chats().length); await shot('1-발화');
  });

  await run('2 발화자와 글을 고치고 보내기', async () => {
    if (!await sheet.isVisible() || await heading() !== '발화 고르기') { await openBundle(); await sheet.locator('button.pick', { hasText: SHORT.head.title }).click(); await title('발화 고르기'); }
    equal('발화마다 발화자가 보임', await sheet.locator('.piece select').evaluateAll(all => all.map(el => el.selectedOptions[0].textContent)), ['나', 'AI', '불명', 'AI', '나', '나']);
    await piece('발화 3').getByRole('combobox').selectOption({ label: '나' });
    await piece('발화 6').getByRole('checkbox').uncheck();
    await press('고치기', piece('발화 1')); await sheet.getByLabel('보낼 글', { exact: true }).fill(FIXED); await press('고친 글 저장'); await sheet.getByText(FIXED, { exact: true }).waitFor();
    await sheet.getByLabel('보낼 대화 제목').fill(SENT_NAME); await page.keyboard.press('Tab'); await shot('2-고침');
    await press('확인하고 보관'); await title('정리로 보낼 내용');
    const [kept] = chats();
    equal('고친 발화자를 보관함', kept.pieces.map(p => p.who), ['me', 'ai', 'me', 'ai', 'me', 'me']);
    check('보관만 해서는 보내도 된다는 확인이 없음', kept.pieces.every(p => !p.allowed.length)); equal('보관만 해서는 AI를 부르지 않음', aiCalls(), 0);
    const seen = await sheet.locator('.piece').evaluateAll(all => all.map(el => ({ place: el.querySelector('b').textContent, speaker: el.querySelector('i').textContent, text: el.querySelector('.body').textContent })));
    equal('뺀 발화는 보낼 내용에 없음', seen.map(p => p.place), ['발화 1', '발화 2', '발화 3', '발화 4', '발화 5']);
    await says('보낼 곳과 횟수를 알림', 'Anthropic', 'AI를 1번 부릅니다'); check('보낼 제목이 보임', (await sheet.innerText()).includes(SENT_NAME)); await shot('2-보낼내용');
    await press('확인하고 정리하기'); await digestedBy(1); await title('대화 정리');
    const { toAi, args } = last('run_digest'), all = JSON.stringify(toAi);
    equal('실제 요청이 화면에 보인 것과 같음', toAi.lines.map(({ place, speaker, text }) => ({ place, speaker, text })), seen);
    check('고친 제목으로 보냄', toAi.lines.every(l => l.name === SENT_NAME), toAi.lines);
    check('뺀 발화와 고치기 전의 글과 제목은 보내지 않음', ![ADDRESS, FIRST, '느티나무상사', SHORT.head.title].some(s => all.includes(s)), all); equal('화면에 보인 AI로 보냄', args.ai, 'Claude Code');
    await sheet.getByText('핵심 생각', { exact: false }).first().waitFor(); await shot('2-정리');
  });

  await run('3 고른 것만 보드에 추가', async () => {
    if (!await sheet.isVisible() || await heading() !== '대화 정리') await openDigest(SENT_NAME);
    const parts = await texts(sheet.locator('h3.part'));
    for (const name of ['핵심 생각', '결정', 'AI 제안', '남은 질문']) check(`갈래 「${name}」이 보임`, parts.some(p => p.startsWith(name)), parts);
    const rows = await sheet.locator('article.piece:has(label.found)').evaluateAll(all => all.map(el => [el.querySelector('label b').textContent, el.querySelector('label i').textContent, el.querySelector('summary').textContent]));
    check('항목마다 원문의 위치가 있음', rows.length === 5 && rows.every(([, , from]) => /발화 \d/.test(from)), rows);
    check('AI의 말은 AI 제안으로 보임', rows.filter(([text]) => text.includes('제안합니다')).every(([, who]) => who === 'AI 제안'), rows);
    equal('저절로 추가하지 않음', await onBoard(), [NOTE]); check('고르지 않으면 단추가 꺼져 있음', await sheet.getByRole('button', { name: '보드에 추가', exact: true }).isDisabled());
    await found('한 칸 도시락').getByRole('checkbox').check(); await found('수요일마다').getByRole('checkbox').check(); await shot('3-고름');
    await press('고른 2개를 보드에 추가'); await until('보드 저장', () => itemsOf('가져온 대화').length === 2);
    await found('5,000원').locator('summary').click(); await press('이 발화를 그대로 보드에 추가', found('5,000원')); await until('발화 저장', () => itemsOf('가져온 대화').length === 3);
    const kept = itemsOf('가져온 대화');
    equal('발화자와 원문 위치를 함께 보관함', kept.map(i => [i.imported.who, i.imported.places, i.imported.name]), [['ai', ['발화 2'], SENT_NAME], ['me', ['발화 3'], SENT_NAME], ['ai', ['발화 4'], SENT_NAME]]);
    equal('그대로 넣은 발화는 원문과 같음', kept[2].text, SHORT.pieces[3].text);
    equal('고른 것만 보드에 있음', await onBoard(), [NOTE, ...kept.map(i => i.text)].sort());
    check('넣은 것은 다시 고를 수 없음', await found('한 칸 도시락').getByRole('checkbox').isDisabled()); await closeSheet(); await shot('3-보드');
    const badge = text => page.locator('#world .item:not(.probe)').filter({ hasText: text }).locator('.ai');
    const [suggested, decided] = [await badge('한 칸 도시락').textContent(), await badge('수요일마다').textContent()];
    check('보드의 AI 제안에 발화자와 위치가 보임', suggested.includes('AI') && suggested.includes('발화 2'), suggested); check('보드의 내 말에 발화자와 위치가 보임', decided.includes('내 말') && decided.includes('발화 3'), decided);
    await badge('한 칸 도시락').click(); await title('발화 고르기'); check('표시를 누르면 원문이 열림', await sheet.getByText(SHORT.pieces[1].text, { exact: true }).count() === 1); await shot('3-원문');
    const { toAi } = await reply('수요일이면 좋겠어'), sent = toAi.board.find(g => g.name === '가져온 대화');
    equal('다음 대화에 말한 쪽을 붙여 보냄', sent && sent.imported.map(i => i.speaker), ['AI', '나', 'AI']); check('내가 적은 글에 섞지 않음', toAi.board.every(g => !g.notes.some(n => n.includes('도시락'))), toAi.board);
  });

  await run('4 다른 AI로 바꾼 뒤', async () => {
    const kept = itemsOf('가져온 대화').map(i => i.text), has = request => kept.filter(text => JSON.stringify(request).includes(JSON.stringify(text).slice(1, -1)));
    check('볼 글이 있음', kept.length > 1, kept);
    await setAi('Codex'); const notice = page.locator('#usingSrc button', { hasText: '가져온 글' });
    check('확인할 글이 있다고 알림', (await notice.textContent()).includes(`Codex로 보내기 전에 확인할 가져온 글 ${kept.length}개`), await notice.textContent()); await shot('4-알림');
    const { args, toAi } = await reply('점심은 가볍게 먹자'); equal('바꾼 AI로 보냄', args.ai, 'Codex'); equal('확인하지 않은 글은 보내지 않음', has(toAi), []);
    check('화면이 앱에 넘긴 요청에도 없음', !has(args.request).length); equal('보드에는 그대로 있음', itemsOf('가져온 대화').map(i => i.text), kept);
    const before = aiCalls(); await openDigest(SENT_NAME); await says('정리도 다시 확인받음', '이 대화를 Codex로 보내도 되는지 확인하지 않았습니다'); equal('확인 전에는 아이디어를 낼 수 없음', await sheet.getByRole('button', { name: '아이디어 내기', exact: true }).count(), 0); equal('AI를 부르지 않음', aiCalls(), before); await shot('4-정리');
    await closeSheet(); await notice.click(); await title('가져온 글 확인'); equal('확인할 글이 그대로 보임', await texts(sheet.locator('.piece .body')), kept); await says('보낼 곳을 알림', 'OpenAI'); await shot('4-확인');
    await press('보내도 된다고 확인'); equal('확인한 글을 보냄', has((await reply('과일도 있으면 좋겠어')).toAi), kept); await setAi('Claude Code');
  });

  await run('5 남은 질문에서 이어 가기', async () => {
    const question = askOf('발화 5'), before = await onBoard(), answer = sheet.getByLabel('고른 질문의 답'), n = calls('imagine').length; await openDigest(SENT_NAME);
    check('답을 적기 전에는 단추가 꺼져 있음', await sheet.getByRole('button', { name: '아이디어 내기', exact: true }).isDisabled());
    await sheet.getByRole('radio', { name: question }).check(); await sheet.getByRole('radio', { name: /^지금 주제/ }).check(); await answer.fill(ANSWER); await says('보내는 것과 횟수를 알림', 'AI를 1번 부릅니다'); await shot('5-지금주제');
    await press('아이디어 내기'); await until('아이디어', () => calls('imagine').length === n + 1 && last('imagine').reply); await sheet.getByText(IDEAS[0], { exact: true }).waitFor();
    const here = last('imagine').toAi; equal('고른 질문과 적은 답을 보냄', [here.question, here.answer, here.topic], [question, ANSWER, TOPIC]);
    equal('질문의 원문을 발화자와 함께 보냄', here.lines.map(l => [l.place, l.speaker]), [['발화 5', '나']]); check('지금 주제이면 보드도 보냄', JSON.stringify(here.board).includes(NOTE), here.board);
    equal('아이디어를 보드에 저절로 넣지 않음', await onBoard(), before); await shot('5-아이디어');
    await press('내 답으로 가져오기', sheet.locator('article.piece').filter({ hasText: IDEAS[1] })); equal('가져온 아이디어는 답 칸에만 들어감', await answer.inputValue(), `${ANSWER}\n${IDEAS[1]}`);
    await answer.fill(ANSWER); await press('내 답을 보드에 추가'); await until('답 저장', () => itemsOf('더 생각해 볼 것').length); equal('내가 적은 답만 보드에 추가함', await onBoard(), [...before, ANSWER].sort());
    check('내 답에는 가져온 표시가 없음', itemsOf('더 생각해 볼 것').every(i => !i.imported && !i.ai)); const old = boardTexts(HOME);
    await sheet.getByRole('radio', { name: '새 주제에서', exact: true }).check(); await answer.fill(NEXT_ANSWER); await press('아이디어 내기'); await until('둘째 아이디어', () => calls('imagine').length === n + 2 && last('imagine').reply);
    const fresh = last('imagine').toAi; check('새 주제이면 지금 주제와 보드를 보내지 않음', fresh.topic === null && !fresh.board.length && !JSON.stringify(fresh).includes(NOTE), fresh); await page.waitForTimeout(100);
    await press('내 답을 보드에 추가'); await until('새 주제 저장', () => topicId() !== HOME && topic() && itemsOf('더 생각해 볼 것').length);
    equal('새 주제의 이름이 질문임', topic().title, question); equal('새 주제에는 내 답만 있음', topic().groups.flatMap(g => g.items.map(i => i.text)), [NEXT_ANSWER]); equal('앞의 주제는 그대로임', boardTexts(HOME), old); await shot('5-새주제');
  });

  await run('6 긴 대화를 나누어 정리', async () => {
    if (topicId() !== HOME) { await closeSheet(); await page.locator('[data-pop=boards]').click(); await page.locator('#boards button').filter({ has: page.getByText(TOPIC, { exact: true }) }).click(); await until('앞의 주제로 옮김', () => topicId() === HOME && last('list_digests').args.topic === HOME && last('list_digests').reply); }
    const first = calls('run_digest').length, name = LONG.head.title, done = n => `호출 4번 가운데 ${n}번이 끝났습니다`;
    await openBundle(); await sheet.locator('button.pick', { hasText: name }).click(); await title('발화 고르기'); await press('확인하고 보관'); await title('정리로 보낼 내용');
    await says('한도를 넘으면 조각과 통합의 횟수를 알림', '3조각으로 나누어', '조각 정리 3번 + 통합 1번', '모두 4번'); const split = sheet.getByRole('button', { name: '확인하고 나누어 정리하기', exact: true });
    check('줄이기와 나누기를 모두 고를 수 있음', await split.isEnabled() && await sheet.getByRole('button', { name: '직접 범위 줄이기', exact: true }).isEnabled()); await shot('6-한도넘음');
    await press('직접 범위 줄이기'); await title('발화 고르기'); await press('모두 빼기'); for (const n of [1, 2, 3]) await piece(`발화 ${n}`).getByRole('checkbox').check(); await press('확인하고 보관'); await title('정리로 보낼 내용');
    await says('줄이면 한 번만 부름', '발화 3개', 'AI를 1번 부릅니다'); await press('고르거나 고치기'); await title('발화 고르기'); await press('모두 고르기'); await press('확인하고 보관'); await split.waitFor(); equal('고르는 동안 AI를 부르지 않음', calls('run_digest').length, first);

    standin.mishaps = [null, 'hold']; await split.click(); await until('둘째 호출', () => calls('run_digest').length === first + 2); await says('몇 번째 호출인지 알림', '4번 가운데 2번째'); await shot('6-기다림');
    await press('그만두기'); await until('멈춤', () => last('run_digest').error); equal('그 호출을 멈춤', last('stop_ai').args.call, last('run_digest').args.call);
    await says('멈춘 뒤', '아직 완성된 정리가 아닙니다', done(1), '조각 2(발화 13 ~ 발화 24)', '조각 3(발화 25 ~ 발화 30)', '남은 통합 1번'); equal('일부만 끝났으면 이어 가기를 보이지 않음', await sheet.getByText('남은 질문에서 이어 가기', { exact: true }).count(), 0); await shot('6-멈춤');
    await page.waitForTimeout(900); equal('멈춘 뒤 저절로 다시 부르지 않음', calls('run_digest').length, first + 2);

    standin.mishaps = [null, '시험으로 일으킨 실패']; await press('이어서 정리하기 (남은 호출 3번)'); await digestedBy(first + 4); await sheet.getByText('시험으로 일으킨 실패', { exact: false }).waitFor();
    await says('실패한 뒤', '끝난 단계는 그대로', done(2), '조각 3(발화 25 ~ 발화 30)'); await page.waitForTimeout(900); equal('실패한 뒤 저절로 다시 부르지 않음', calls('run_digest').length, first + 4); await shot('6-실패');

    await reopen(); await toChats(); const row = await chatRow(name).innerText(); check('다시 열어도 일부만 끝났다고 보임', row.includes('일부만') && row.includes('2/4'), row); equal('다시 여는 것만으로는 부르지 않음', calls('run_digest').length, first + 4); await shot('6-다시열기');
    await setAi('Codex'); await openDigest(name); await press('이어서 정리하기 (남은 호출 2번)'); await title('정리로 보낼 내용'); await says('다른 AI로 이어 가면 다시 확인받음', 'OpenAI', '남은 호출은 조각 정리 1번 + 통합 1번'); equal('확인 전에는 부르지 않음', calls('run_digest').length, first + 4);
    await setAi('Claude Code'); await openDigest(name); await press('이어서 정리하기 (남은 호출 2번)'); await digestedBy(first + 6); await sheet.getByText('남은 질문에서 이어 가기', { exact: true }).waitFor();
    const tries = calls('run_digest').slice(first), merge = tries.at(-1).toAi;
    equal('끝난 조각은 다시 보내지 않고 남은 것부터 보냄', tries.map(e => e.toAi.lines ? `${e.toAi.lines[0].place} ~ ${e.toAi.lines.at(-1).place}` : '통합'), ['발화 1 ~ 발화 12', '발화 13 ~ 발화 24', '발화 13 ~ 발화 24', '발화 25 ~ 발화 30', '발화 25 ~ 발화 30', '통합']);
    equal('통합은 모든 조각의 정리를 받음', merge.items.length, 30); check('통합할 때도 AI의 말은 제안임', merge.items.filter(i => i.text.includes('번째 제안')).every(i => i.sort === 'suggestion'));
    const all = await sheet.innerText(); check('다 끝나면 미완성 표시가 사라짐', !all.includes('아직 완성된 정리가 아닙니다')); check('합치며 빠진 것을 알림', all.includes('합치면서 빠진 항목이 2개'), all.slice(0, 900)); check('조각별 정리도 볼 수 있음', all.includes('조각 1의 정리')); await shot('6-완성');

    const radios = within => within.locator('input[name=followAsk]').evaluateAll(els => els.map(el => el.nextSibling.firstChild.textContent)), folded = name => sheet.locator('details.basis').filter({ has: page.locator('summary', { hasText: name }) });
    const lost = folded('통합하면서 빠진 질문'), answered = folded('답이 나온 것으로 보이는 질문');
    equal('통합된 질문이 먼저 보이고, 이미 합쳐진 질문은 다시 보이지 않음', await radios(sheet), ['발화 9', '발화 27', '발화 17'].map(askOf)); equal('빠진 질문을 나눠 보임', await radios(lost), [askOf('발화 27')]); equal('답이 나온 것으로 보이는 질문을 나눠 보임', await radios(answered), [askOf('발화 17')]);
    equal('두 가지 모두 접혀 있음', [await lost.evaluate(el => el.open), await answered.evaluate(el => el.open)], [false, false]);
    for (const [box, place] of [[lost, '발화 27'], [answered, '발화 17']]) {
      const n = calls('imagine').length; await box.locator('summary').click(); await box.getByRole('radio').check(); await says('고른 질문을 알림', `고른 질문: ${askOf(place)}`);
      await sheet.getByLabel('고른 질문의 답').fill(ANSWER); await shot(`6-${place}`); await press('아이디어 내기'); await until('아이디어', () => calls('imagine').length === n + 1 && last('imagine').reply);
      const { toAi } = last('imagine'); equal(`${place}의 질문과 원문을 보냄`, [toAi.question, toAi.lines.map(l => l.place)], [askOf(place), [place]]); await sheet.locator('.ideas').waitFor();
    }
  });

  await run('7 스킨과 좁은 창', async () => {
    // 일부만 끝난 정리의 면도 보도록 긴 대화의 통합만 하지 않은 것으로 되돌린다.
    const long = standin.kept('digests', HOME).find(d => d.steps.length > 1); Object.assign(long.steps.at(-1), { found: null, lost: 0, dropped: null, ai: null }); standin.put(`digests/${HOME}/${long.id}`, long); await setAi('Claude Code'); await reopen();
    const panels = {
      가져오기: toChats, 목록: openBundle,
      발화: async () => { await toChats(); await press('발화 고르기', chatRow(SENT_NAME)); await title('발화 고르기'); },
      보낼내용: async () => { await toChats(); await press('새로 정리하기', chatRow(SENT_NAME)); await title('정리로 보낼 내용'); },
      정리: () => openDigest(SENT_NAME), 일부정리: () => openDigest(LONG.head.title),
      글확인: async () => { await setAi('Codex'); await page.locator('#usingSrc button', { hasText: '가져온 글' }).click(); await title('가져온 글 확인'); },
    };
    // 앞에서 Codex로도 확인했으면 확인할 글이 없으므로 확인을 비운다.
    const data = topic(HOME); for (const i of data.groups.flatMap(g => g.items)) if (i.imported) i.imported.allowed = ['Claude Code']; await closeSheet(); standin.put(`topics/${HOME}`, data); await reopen();
    for (const [id, name] of [['studio', '스튜디오'], ['night', '밤']]) {
      await page.setViewportSize({ width: 1360, height: 860 }); await closeSheet(); await page.locator('[data-pop=skin]').click(); await page.locator(`.skin[data-skin=${id}]`).click(); await page.locator('[data-pop=skin]').click();
      equal(`${name} 스킨으로 바뀜`, await page.locator('#app').getAttribute('data-skin'), id);
      for (const [width, height] of [[1360, 860], [720, 520]]) {
        await page.setViewportSize({ width, height }); await closeSheet(); await shot(`7-${id}-${width}-보드`); const where = `${name} ${width}x${height}`;
        for (const [panel, go] of Object.entries(panels)) {
          // 한 면이 어긋나도 나머지 면은 이어 본다.
          try {
            await go(); await page.locator('#toast').waitFor({ state: 'hidden' }); await shot(`7-${id}-${width}-${panel}`);
            const hidden = await page.evaluate(blocked, '.top,#sheet'); check(`${where} ${panel}의 단추`, !hidden.length, hidden.join(', '));
            if (width === 1360) { const low = await page.evaluate(lowContrast, '#sheet'); check(`${where} ${panel}의 글자 대비`, !low.length, low.join(', ')); }
          } catch (e) { check(`${where} ${panel}을 엶`, false, String(e.message).split('\n').slice(0, 4).join(' / ')); }
        }
        await setAi('Claude Code');
      }
    }
  });

  at.step = '전체'; check('화면 오류, CSP 위반, 밖으로 나간 요청이 없음', !troubles.length, troubles.join('\n'));
  const refused = standin.log.filter(e => e.error && !e.mishap); check('대역이 거절한 요청이 없음', !refused.length, refused.map(e => `${e.command}: ${JSON.stringify(e.error)}`).join('\n'));
  await close(); report(OUT, standin, results, troubles, began);
}
flow().catch(e => { console.error(e); process.exit(1); });
