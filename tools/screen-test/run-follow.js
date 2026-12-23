'use strict';
// 면을 아래로 내린 채 AI를 부를 때의 안내와, 통합에서 빠지거나 답이 나온 것으로 보이는 질문에서 이어 가는 것만 본다. 쓰는 법은 README.md에 있다.
// 단계마다 상태를 새로 만들어, 한 단계가 멈춰도 나머지를 볼 수 있다.
const fs = require('fs'), path = require('path');
const { Standin, ROOT } = require('./standin');
const { open, uiFile, blocked, bench, report } = require('./browser');
const OUT = path.join(ROOT, 'notes/screen-test/run-follow');

/* ---------- 지어낸 자료와 대역의 답 ---------- */
const HOME = 'bfollow', NAME = '동네 축제 준비', AI = 'Claude Code', ANSWER = '비가 오면 체육관에서 하자', IDEAS = ['체육관을 미리 빌려 두기', '비 오는 날의 순서를 따로 짜기', '천막을 이웃에게 빌리기'];
const WIDE = { width: 1360, height: 860 }, NARROW = { width: 720, height: 520 };
const pieces = Array.from({ length: 30 }, (_, n) => ({
  kind: 'text', place: `발화 ${n + 1}`, who: n % 2 ? 'ai' : 'me',
  text: n % 2 ? `${n + 1}번째 제안: 천막을 ${n + 1}개 놓기` : n === 28 ? '축제는 하루만 하기로 정했어.' : [8, 10, 16, 26].includes(n) ? `${n + 1}번째 고민은 아직 모르겠어.` : `${n + 1}번째 생각: 이웃이 함께 준비하면 좋겠어`,
}));
const askOf = place => `${place}에서 남은 질문은 어떻게 할까?`;
const digested = ({ lines }) => lines.map(({ id, speaker, place, text }) => {
  const sort = speaker === 'AI' ? 'suggestion' : text.includes('정했어') ? 'decision' : text.includes('모르겠어') ? 'question' : 'idea';
  return { sort, text: sort === 'question' ? askOf(place) : `정리: ${text}`, basis: [id] };
});
// 발화 9와 11의 질문은 합치고, 17은 답이 나온 것으로 표시하고, 27은 빠뜨린다.
const merged = ({ items }) => {
  const of = sort => items.filter(i => i.sort === sort), join = (...same) => ({ text: same[0].text, from: same.map(i => i.id) }), [first, second, answered] = of('question');
  return { outdated: [answered.id], items: [join(...of('idea')), join(...of('decision')), join(...of('suggestion')), join(first, second), join(answered)] };
};
const LOST = '통합하면서 빠진 질문', ANSWERED = '답이 나온 것으로 보이는 질문';
// 조각 셋은 0~2번 단계, 통합은 3번 단계다. at은 [단계, 그 안의 차례]다.
const CASES = [
  { name: '통합된 질문', place: '발화 9', at: [3, 3], lines: ['발화 9', '발화 11'] },
  { name: '빠진 질문', fold: LOST, place: '발화 27', at: [2, 2], lines: ['발화 27'] },
  { name: '답이 나온 것으로 보이는 질문', fold: ANSWERED, place: '발화 17', at: [3, 4], lines: ['발화 17'] },
];

/* ---------- 흐름 ---------- */
async function flow() {
  fs.mkdirSync(OUT, { recursive: true });
  const standin = new Standin({ answers: { talk: [], make: [], digest: digested, merge: merged, imagine: () => IDEAS }, bundle: { name: '내보낸 대화.zip', skipped: 0, chats: [{ head: { file: 'conversations.json', at: 0, service: 'ChatGPT', title: NAME, time: null }, notes: [], pieces }] } });
  const real = standin.invoke.bind(standin), troubles = [], results = [], began = Date.now();
  // held에 든 명령은 letGo를 부를 때까지 붙잡고, 앞의 화면이 늦게 보낸 것은 새 화면이 뜰 때까지 버린다.
  let held = '', letGo = null, leaving = false;
  standin.invoke = async (command, args) => {
    if (command === 'load_settings') leaving = false;
    if (leaving) return { ok: null };
    if (command !== held) return real(command, args);
    await new Promise(done => { letGo = done; });
    return { err: '시험이 붙잡았다가 놓은 호출' };
  };
  const did = async (command, args) => { const { ok, err } = await real(command, args); if (err) throw new Error(`준비하다 멈춤: ${command} ${JSON.stringify(err)}`); return ok; };
  const keep = async read => {
    const source = await did('save_source', { topic: HOME, source: read });
    await did('allow_sources', { topic: HOME, ai: AI, seen: source.pieces.map(p => ({ source: source.id, piece: p.id, name: source.alias, place: p.place, text: p.text, who: p.who })) });
    return source.id;
  };
  // kind가 chat이면 확인만 한 대화, digest면 정리까지 끝난 대화, old면 빠진 항목을 적지 않던 앞 버전의 정리, papers면 자료 네 개다.
  async function prepare(kind) {
    leaving = true; held = ''; Object.assign(standin, { mishaps: [], wait: 0 }); standin.disk.clear(); standin.stopped.clear();
    if (kind === 'papers') for (const n of [1, 2, 3, 4]) await keep(standin.add({ from: 'file', format: 'md', at: `/시험/메모 ${n}.md` }, `메모 ${n}`, [{ kind: 'note', place: '1~2줄', text: `지어낸 메모 ${n}` }]));
    else {
      const id = await keep(await did('read_chat', { head: standin.bundle.chats[0].head }));
      if (kind !== 'chat') {
        let digest = await did('plan_digest', { topic: HOME, id });
        while (digest.steps.some(s => !s.found)) digest = await did('run_digest', { ai: AI, call: 1, topic: HOME, digest });
        if (kind === 'old') { for (const step of digest.steps) delete step.dropped; standin.put(`digests/${HOME}/${id}`, digest); }
      }
    }
    await did('save_topic', { id: HOME, topic: {
      title: '축제', skin: 'studio', pending: [], calls: 0, draft: '',
      groups: [{ id: 'g1', name: '준비', named_by: 'ai', color: 1, note: { x: 0, y: 0 }, map: { side: 1 }, items: [{ id: 'i1', text: '장소 알아보기', pinned: false, ai: false }] }],
      talk: { topic: '축제', skipped: [], turns: [], now: { reflect: '', question: '언제 하면 좋을까요?', hints: [], others: [] } },
    } });
    standin.wait = 400;
  }
  await prepare('chat');
  const { page, shot, close } = await open(standin, uiFile, troubles, OUT);
  page.setDefaultTimeout(6000);
  const { at, check, equal, until, sheet, press, title, calls, last, texts, closeSheet } = bench(page, standin, results);
  const start = async (kind, size) => {
    await prepare(kind); await page.setViewportSize(size); const n = calls('list_digests').length; await page.reload();
    await until('시작', async () => await page.locator('#ans').isEnabled() && calls('list_digests').length > n && last('list_digests').reply); await page.waitForTimeout(100);
  };
  const drawn = () => page.evaluate(() => new Promise(done => requestAnimationFrame(() => setTimeout(done, 60))));
  const toBottom = async () => { await sheet.evaluate(el => { el.scrollTop = el.scrollHeight; }); await drawn(); };
  const scrolled = () => sheet.evaluate(el => el.scrollTop);
  // 스크롤하지 않은 그대로 보이고 다른 것에 가리지 않았으면 빈 글이다.
  const hiddenBy = locator => locator.evaluate(el => {
    const r = el.getBoundingClientRect(), box = document.getElementById('sheet').getBoundingClientRect(), hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    const where = [r.left, r.top, r.right, r.bottom].map(Math.round).join(', ');
    if (!r.height || r.top < box.top - 1 || r.bottom > Math.min(box.bottom, innerHeight) + 1 || r.left < 0 || r.right > innerWidth + 1) return `보이는 범위 밖 ${where}`;
    return hit && el.contains(hit) ? '' : `가려짐 ${where}: ${hit && (hit.id || hit.className || hit.tagName)}`;
  });
  const inPlace = async (name, locator) => { const why = await hiddenBy(locator); check(name, !why, why); };
  // 자리를 옮기지 않고 그 자리를 그대로 누른다.
  const clickThere = async locator => { const box = await locator.boundingBox(); await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2); };
  const notice = sheet.locator('.sheet-h p'), stop = sheet.locator('.sheet-h').getByRole('button', { name: '그만두기', exact: true });
  const noticed = async (where, words) => {
    await stop.waitFor(); await drawn(); const top = await scrolled(); check(`${where}: 면이 아래로 내려가 있음`, top > 0, `scrollTop ${top}`);
    const said = await notice.textContent(); check(`${where}: 진행 안내의 글`, said.includes(words), said); await inPlace(`${where}: 진행 안내가 보임`, notice); await inPlace(`${where}: 「그만두기」가 보임`, stop); await shot(`${where}-진행`);
  };
  const stopped = async (where, command) => {
    await clickThere(stop); await until('멈춤', () => last(command).error); equal(`${where}: 「그만두기」로 그 호출을 멈춤`, last('stop_ai').args.call, last(command).args.call); await drawn(); equal(`${where}: 멈추면 안내가 사라짐`, await stop.count(), 0);
  };
  const chatRow = sheet.locator('article.source').filter({ has: page.getByRole('heading', { name: NAME, exact: true }) });
  const toChats = async () => { await page.locator('#srcOpen').click(); await press('AI 대화 가져오기'); await title('AI 대화 가져오기'); };
  const openDigest = async () => { await toChats(); await press('정리 보기', chatRow); await title('대화 정리'); };
  const answer = sheet.getByLabel('고른 질문의 답'), chosen = sheet.locator('p', { hasText: '고른 질문:' });
  const folded = name => sheet.locator('details.basis').filter({ has: page.locator('summary', { hasText: name }) });
  const radios = within => within.locator('input[name=followAsk]').evaluateAll(all => all.map(el => el.nextSibling.firstChild.textContent));
  const pick = place => sheet.getByRole('radio', { name: askOf(place) });
  const getIdeas = async () => { const n = calls('imagine').length; await press('아이디어 내기'); await until('아이디어', () => calls('imagine').length === n + 1 && last('imagine').reply); await sheet.locator('.ideas').waitFor(); await drawn(); return last('imagine'); };
  const run = async (name, work) => {
    at.step = name;
    try { await work(); } catch (e) { check('끝까지 감', false, String(e.message).split('\n').slice(0, 6).join(' / ')); await shot(`${name}-멈춤`).catch(() => {}); }
  };

  for (const size of [WIDE, NARROW]) {
    await run(`정리 ${size.width}`, async () => {
      await start('chat', size); await toChats(); await press('정리하기', chatRow); await title('정리로 보낼 내용'); await toBottom();
      const n = calls('run_digest').length; standin.mishaps = [null, 'hold'];
      await clickThere(sheet.getByRole('button', { name: '확인하고 나누어 정리하기', exact: true })); await until('둘째 호출', () => calls('run_digest').length === n + 2); await toBottom();
      await noticed(`정리-${size.width}`, '호출 4번 가운데 2번째'); await stopped(`정리-${size.width}`, 'run_digest');
    });
    await run(`아이디어 ${size.width}`, async () => {
      await start('digest', size); await openDigest(); await answer.fill(ANSWER); await toBottom(); standin.mishaps = ['hold'];
      const n = calls('imagine').length; await press('아이디어 내기'); await until('아이디어 호출', () => calls('imagine').length === n + 1);
      await noticed(`아이디어-${size.width}`, '아이디어를 내는 중'); await stopped(`아이디어-${size.width}`, 'imagine'); equal('멈춰도 적은 답이 남음', await answer.inputValue(), ANSWER);
      await getIdeas(); await inPlace('받은 아이디어의 제목이 보임', sheet.locator('.ideas')); await inPlace('첫 아이디어가 보임', sheet.getByText(IDEAS[0], { exact: true })); await shot(`아이디어-${size.width}-받음`);
    });
  }

  for (const { name, fold, place, at: [step, question], lines } of CASES) await run(name, async () => {
    await start('digest', WIDE); await openDigest(); equal('두 가지 모두 접힌 채로 시작함', await sheet.locator('details.basis').filter({ has: page.locator('input[name=followAsk]') }).evaluateAll(all => all.map(el => el.open)), [false, false]);
    equal('통합된 질문이 먼저이고 합쳐진 것은 다시 나오지 않음', await radios(sheet), ['발화 9', '발화 27', '발화 17'].map(askOf));
    // 처음부터 골라져 있는 질문도 다른 것을 골랐다가 다시 고른다.
    await folded(fold || LOST).locator('summary').click(); if (!fold) await pick('발화 27').check(); await pick(place).check();
    equal('「고른 질문」이 고른 것과 같음', await chosen.textContent(), `고른 질문: ${askOf(place)}`); await answer.fill(ANSWER); await shot(`질문-${place}`);
    const { args, toAi } = await getIdeas(); equal('요청의 step과 question', [args.step, args.question], [step, question]); equal('AI가 받을 질문과 원문', [toAi.question, toAi.lines.map(l => l.place)], [askOf(place), lines]);
    equal('아이디어를 받은 뒤에도 고른 질문이 그대로임', [await pick(place).isChecked(), await chosen.textContent()], [true, `고른 질문: ${askOf(place)}`]);
    await press('내 답을 보드에 추가'); const topic = () => { const { topic: id } = last('list_sources').args; return id !== HOME && standin.get(`topics/${id}`); };
    await until('새 주제 저장', () => topic() && topic().groups.length); equal('새 주제의 제목이 고른 질문임', topic().title, askOf(place)); equal('새 주제에는 내 답만 있음', topic().groups.flatMap(g => g.items.map(i => i.text)), [ANSWER]);
  });

  await run('좁은 창의 질문', async () => {
    await start('digest', NARROW); await openDigest(); for (const name of [LOST, ANSWERED]) await folded(name).locator('summary').click(); await drawn();
    const hidden = await page.evaluate(blocked, '#sheet'); check('펴도 가리거나 넘치는 단추가 없음', !hidden.length, hidden.join(', '));
    for (const { place } of [...CASES].reverse()) { await pick(place).click(); equal(`${place}이 눌림`, await chosen.textContent(), `고른 질문: ${askOf(place)}`); await shot(`좁은창-${place}`); }
    await sheet.getByRole('radio', { name: /^지금 주제/ }).click(); await answer.fill(ANSWER); const { args } = await getIdeas(); equal('좁은 창에서도 고른 질문을 보냄', [args.step, args.question], CASES[0].at);
  });

  await run('앞 버전의 정리', async () => {
    await start('old', WIDE); const before = [...standin.disk].filter(([file]) => file.startsWith('digests/')); await openDigest();
    check('빠진 항목의 자리가 없는 정리임', before.length === 1 && !before[0][1].includes('dropped')); equal('글이 똑같은 것만 뺀 조각별 질문을 보임', await radios(folded(LOST)), ['발화 11', '발화 27'].map(askOf)); equal('답이 나온 것으로 보이는 질문도 보임', await radios(folded(ANSWERED)), [askOf('발화 17')]);
    await folded(LOST).locator('summary').click(); const note = folded(LOST).locator('p', { hasText: '앞 버전에서 정리한 것이라' }); await note.scrollIntoViewIfNeeded(); await drawn(); await inPlace('섞여 있을 수 있다는 안내가 보임', note); await shot('앞버전');
    await pick('발화 27').check(); await answer.fill(ANSWER); const { args } = await getIdeas(); equal('고른 질문의 자리를 보냄', [args.step, args.question], [2, 2]);
    equal('보관한 정리를 바꾸지 않음', [...standin.disk].filter(([file]) => file.startsWith('digests/')), before);
  });

  await run('자료와 만들기의 안내', async () => {
    await start('papers', NARROW); await page.locator('#srcOpen').click(); await title('자료'); held = 'reread_source'; letGo = null;
    await press('직접 갱신', sheet.locator('article.source').last()); await until('자료 호출', () => letGo); await noticed('자료', '원본을 다시 읽는 중'); await clickThere(stop); await drawn(); equal('자료: 멈추면 안내가 사라짐', await stop.count(), 0); letGo();
    await closeSheet(); await page.locator('#makeOpen').click(); await title('만들기'); held = 'make_draft'; letGo = null; await toBottom();
    await press('초안 만들기'); await until('만들기 호출', () => letGo); await noticed('만들기', '초안을 만드는 중'); await clickThere(stop); await drawn(); equal('만들기: 멈추면 안내가 사라짐', await stop.count(), 0); letGo();
  });

  at.step = '전체'; check('화면 오류, CSP 위반, 밖으로 나간 요청이 없음', !troubles.length, troubles.join('\n'));
  const refused = standin.log.filter(e => e.error && !e.mishap); check('대역이 거절한 요청이 없음', !refused.length, refused.map(e => `${e.command}: ${JSON.stringify(e.error)}`).join('\n'));
  await close(); report(OUT, standin, results, troubles, began);
}
flow().catch(e => { console.error(e); process.exit(1); });
