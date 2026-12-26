'use strict';
// 고친 결함이 되살아나지 않는지 본다. 쓰는 법은 README.md에 있다. 장면마다 화면을 따로 열어 함께 돌린다.
const fs = require('fs'), path = require('path');
const { Standin, ROOT } = require('./standin');
const { open, uiFile, bench, report } = require('./browser');
const OUT = path.join(ROOT, 'notes/screen-test/run-fixes');

/* ---------- 지어낸 대화와 자료 ---------- */
const HOME = 'bfix', TITLE = '봄 나들이 계획', SETTINGS = { when: 'button', ai: 'Claude Code', skin: 'studio', view: 'note', api_key: false };
const TOPIC = {
  title: TITLE, skin: 'studio', calls: 0, draft: '', pending: [],
  groups: [{ id: 'g1', name: '여행', named_by: 'human', color: 1, note: { x: 0, y: 0 }, map: { side: 0 }, items: [{ id: 'i1', text: '교토에서 이틀', pinned: false, ai: false }] }],
  talk: { topic: TITLE, skipped: [], turns: [{ id: 't1', ask: { reflect: '', question: '어디로 갈까요?', hints: [], others: [] }, answer: '교토', done: true, notes: [] }], now: { reflect: '', question: '무엇부터 정할까요?', hints: [], others: [] } },
};
const piece = (id, text, more) => ({ id, kind: 'text', place: `${id.slice(1)}줄`, text, picked: true, edit: null, allowed: [], ...more });
const source = (id, alias, more) => ({ id, origin: { from: 'paste', format: 'txt', at: '' }, alias, using: true, read_at: 1, notes: [], pieces: [piece('p1', '회의 기록'), piece('p2', '다른 글', { picked: false })], ...more });
const NFD = '회의'.normalize('NFD');

/* ---------- 장면 ---------- */
const SCENES = {
  async '깨진 설정과 목록을 켤 때 화면 안에서 알림'({ page, standin, check, equal, press, gate, until }) {
    await gate.getByText('/자리/settings.unreadable-1.json', { exact: false }).waitFor();
    check('정하기 전에는 설정을 저장하지 않음', !standin.log.some(e => e.command === 'save_settings'));
    await press('API 키로 부르기', gate);
    await until('설정 저장', () => standin.log.some(e => e.command === 'save_settings'));
    equal('고른 대로 저장함', standin.get('settings').api_key, true);
    await gate.getByText('대화 목록을 읽을 수 없어', { exact: false }).waitFor();
    check('알림이 폴더 화면 안에 있음', await page.evaluate(() => gate.open && gate.textContent.includes('대화 목록을 읽을 수 없어')));
  },
  async '복사한 기록과 목록과 적던 글이 깨졌을 때 알림'({ page, standin, enter, gate, check, until }) {
    await gate.getByText('복사한 기록을 읽을 수 없어', { exact: false }).waitFor();
    await enter();
    standin.problems = ['쓰는 중에 목록이 깨졌습니다.'];
    await page.evaluate(() => openPop('boards')); await page.getByText('쓰는 중에 목록이 깨졌습니다.').first().waitFor();
    await page.evaluate(() => fbShow()); await until('적던 글의 안내', () => page.evaluate(() => $('fbStatus').textContent.includes('/자리/적던 글')));
    check('빈 글로 엶', await page.evaluate(() => fbTitle.value === '' && fbRead));
  },
  async '대화를 고르기 전에는 묻지 않고 닫음'({ askClose, closed, gate, check }) {
    await gate.getByRole('heading').first().waitFor();
    await askClose(); await closed();
    check('묻지 않음', !await gate.getByText('사라지는 것이 있습니다').count());
  },
  async '마지막 0.5초에 적은 답을 저장하고 닫음'({ page, enter, askClose, closed, calls, equal }) {
    await enter(); await page.locator('#ans').fill('방금 적은 답'); await askClose(); await closed();
    equal('적던 답을 저장함', calls('save_typing').at(-1).args.data.text, '방금 적은 답');
  },
  async '사라질 것이 있을 때만 묻고 그래도 닫을 수 있음'({ page, enter, askClose, closed, gate, press, calls, check, until }) {
    await enter(); await page.evaluate(() => { inp.value = '바로 적던 글'; });
    await askClose(); await gate.getByText('「바로 적기」의 입력 칸에 적던 글').waitFor();
    check('창을 앞으로 부름', calls('answer_close').some(e => e.args.step === 'ask'));
    await askClose(); await press('계속 쓰기', gate); await until('물음 닫힘', () => page.evaluate(() => !gate.open));
    check('닫지 않음', !calls('answer_close').some(e => e.args.step === 'close'));
    check('계속 쓴다고 답함', calls('answer_close').at(-1).args.step === 'stay');
    check('적던 글이 그대로임', await page.evaluate(() => inp.value === '바로 적던 글' && !app.inert));
    await askClose(); await press('그래도 닫기', gate); await closed();
  },
  async '저장이 끝나지 않아도 닫을 수 있음'({ page, standin, enter, askClose, closed, gate, press }) {
    await enter(); standin.stuck = 'save_topic';
    await page.evaluate(() => { state.title = '바꾼 제목'; });
    await askClose(); await gate.getByText('작업 폴더에 저장하지 못한 글').waitFor({ timeout: 8000 });
    await press('그래도 닫기', gate); await closed();
  },
  async '이 컴퓨터에 따로 둔 글은 다시 묻지 않음'({ page, standin, enter, askClose, closed }) {
    await enter(); standin.rescue = true;
    await page.evaluate(() => { state.title = '바꾼 제목'; });
    await askClose(); await closed();
  },
  async '자모가 풀린 이름과 글을 찾음'({ page, enter, equal }) {
    await enter();
    equal('자료의 조각', await page.evaluate(([words, source]) => { panel = { name: 'detail', source, find: words, only: false, related: null }; const n = foundPieces().length; panel = { name: 'list' }; return n; }, [NFD, source('s1', '자료')]), 1);
    equal('견주는 모습', await page.evaluate(([a, b]) => plainWords(a) === plainWords(b), [NFD, '회의']), true);
  },
  async '프롬프트에 역슬래시와 &lt;를 붙이지 않음'({ page, equal }) {
    equal('글자 그대로임', await page.evaluate(() => toDraft('prompt', { title: '표 [A] <b>', sections: [{ heading: '1. 할 일', style: 'list', items: [{ text: 'a*b  _c_ & `d` ~', mark: 'suggestion', basis: [] }], notes: [] }] })), '# 표 [A] <b>\n\n## 1. 할 일\n\n- a*b _c_ & `d` ~ 〔AI 제안〕\n');
  },
  async '남은 질문으로 새 주제를 만들 때 고친 이름을 지킴'({ page, enter, equal }) {
    await enter();
    equal('고친 이름', await page.evaluate(async () => {
      newTopic = async () => { state.title = '사람이 고친 이름'; return true; };
      const d = { id: 's1', sent: [], steps: [{ parts: [], found: [{ sort: 'question', text: '원래 질문', basis: [] }] }] };
      await addAnswer(d, { to: 'new', question: '0:0', answer: '답' }); return state.title;
    }), '사람이 고친 이름');
  },
  async '다른 곳에서도 바뀐 자료를 덮지 않고 고르게 함'({ page, standin, enter, gate, press, check, equal, until }) {
    const file = `sources/${HOME}/s1`, elsewhere = alias => standin.put(file, { ...standin.get(file), alias });
    const save = alias => page.evaluate(async alias => { window.__kept = null; const full = await loadSource('s1'); window.__edit = alias => keep({ ...full, alias }).then(kept => { window.__kept = kept ? kept.alias : '없음'; }); }, alias);
    await enter(); await until('자료 목록', () => page.evaluate(() => sources.length === 1));
    await save(); elsewhere('저쪽 이름'); await page.evaluate(() => { __edit('이쪽 이름'); });
    await gate.getByText('자료가 다른 곳에서도 바뀌었습니다', { exact: false }).waitFor();
    equal('묻는 동안 폴더의 것이 그대로임', standin.get(file).alias, '저쪽 이름');
    await press('폴더에 있는 것 쓰기', gate); await until('고름', () => page.evaluate(() => __kept));
    equal('폴더의 것을 보임', await page.evaluate(() => sources[0].alias), '저쪽 이름');
    equal('이쪽 것은 사본에 있음', standin.copies.at(-1).data.alias, '이쪽 이름');
    await save(); elsewhere('저쪽 이름 2'); await page.evaluate(() => { __edit('이쪽 이름 2'); });
    await press('이 화면의 것 쓰기', gate); await until('고름', () => page.evaluate(() => __kept));
    equal('이 화면의 것을 씀', standin.get(file).alias, '이쪽 이름 2');
    equal('폴더에 있던 것은 사본에 있음', standin.copies.at(-1).data.alias, '저쪽 이름 2');
    await save(); await page.evaluate(() => { __edit('한 번 더'); }); await until('저장', () => page.evaluate(() => __kept));
    equal('바깥에서 바뀌지 않았으면 묻지 않음', [standin.get(file).alias, await page.evaluate(() => gate.open)], ['한 번 더', false]);
    elsewhere('지우기 전에 바뀜'); await page.evaluate(() => removeSource(sources[0]));
    check('바뀐 자료를 지우지 않고 새로 읽음', standin.get(file) && await page.evaluate(() => sources[0].alias === '지우기 전에 바뀜'));
    await page.evaluate(() => removeSource(sources[0])); check('다시 누르면 지움', !standin.get(file));
  },
  async '이어서 고른 발췌는 거듭 저장해도 충돌이 아님'({ page, standin, enter, equal, until }) {
    await enter(); await until('자료 목록', () => page.evaluate(() => sources.length === 1));
    await page.evaluate(async () => { const s = await loadSource('s1'); for (const picked of [true, false, true]) { s.pieces[1].picked = picked; savePick(s); await picking; } });
    equal('마지막에 고른 대로임', [standin.get(`sources/${HOME}/s1`).pieces[1].picked, standin.copies.length], [true, 0]);
  },
  async '다른 곳에서도 바뀐 기억을 덮지 않고 고르게 함'({ page, standin, enter, gate, press, equal, until }) {
    const file = `memory/${HOME}`, type = text => page.evaluate(text => { const el = document.querySelector('details.memory textarea'); el.value = text; el.oninput(); [...el.parentElement.querySelectorAll('button')][0].click(); }, text);
    await enter(); await until('기억', () => page.evaluate(() => talk.memory && document.querySelector('details.memory textarea')));
    // 앱이 고치는 동안 뒤에 붙인 것은 충돌이 아니다.
    await page.evaluate(() => { const el = document.querySelector('details.memory textarea'); el.value = '고치는 중'; el.oninput(); });
    standin.put(file, { text: '처음 기억\n\n붙인 글', count: 1 }); await page.evaluate(() => loadMemory());
    await type('고친 기억'); await until('저장', () => standin.get(file).text === '고친 기억');
    equal('앱이 붙인 것은 묻지 않음', await page.evaluate(() => gate.open), false);
    await until('새 기억', () => page.evaluate(() => talk.memory.text === '고친 기억'));
    await page.evaluate(() => { const el = document.querySelector('details.memory textarea'); el.value = '이쪽'; el.oninput(); });
    standin.put(file, { text: '저쪽', count: 1 }); await page.evaluate(() => loadMemory());
    await type('이쪽'); await press('이 화면의 것 쓰기', gate); await until('저장', () => standin.get(file).text === '이쪽');
    equal('저쪽 것은 사본에 있음', standin.copies.at(-1).data.text, '저쪽');
  },
  async '다른 곳에서도 바뀐 정리를 덮지 않고 고르게 함'({ page, standin, enter, gate, press, equal, until }) {
    const file = `digests/${HOME}/c1`;
    await enter(); await until('자료 목록', () => page.evaluate(() => sources.length === 2));
    standin.answers.digest = () => { standin.put(file, { id: 'c1', made_at: 9, sent: [], steps: [] }); return [{ sort: 'idea', text: '이쪽 정리', basis: [1] }]; };
    await page.evaluate(async () => { const plan = await invoke('plan_digest', { topic: cur, id: 'c1' }); runDigest(plan, conf.ai); });
    await press('이 화면의 것 쓰기', gate); await until('저장', () => (standin.get(file).steps[0] || {}).found);
    equal('AI를 다시 부르지 않고 이쪽 것을 씀', [standin.get(file).steps[0].found[0].text, standin.log.filter(e => e.command === 'run_digest').length], ['이쪽 정리', 1]);
    equal('저쪽 것은 사본에 있음', standin.copies.at(-1).data.made_at, 9);
  },
};

// 대역에 없거나 늘 빈 명령이 까닭과 함께 답한 모습.
const ANSWERS = {
  old_topics: { topics: [], problems: ['앞 버전의 대화를 복사한 기록을 읽을 수 없어 따로 보존했습니다.'] },
  open_feedback: { draft: { title: '', body: '', uncertain: false }, problem: '/자리/적던 글', about: '시험' },
  feedback_login: { signed_in: false, saved: false },
};
async function run(name, scene, results, troubles) {
  const standin = new Standin({ answers: { talk: [], make: [] }, wait: 20 });
  const chat = source('c1', '지난 상담', { chat: { service: null, time: null }, pieces: [piece('p1', '회의를 옮기자', { who: 'me', allowed: ['Claude Code'] })] });
  standin.put(`topics/${HOME}`, TOPIC); standin.put('settings', SETTINGS); standin.put(`memory/${HOME}`, { text: '처음 기억', count: 1 });
  standin.put(`sources/${HOME}/s1`, source('s1', '자료'));
  if (name.includes('정리')) standin.put(`sources/${HOME}/c1`, chat);
  if (name.includes('깨진 설정')) { standin.broken = '/자리/settings.unreadable-1.json'; standin.disk.delete('settings'); standin.problems = ['대화 목록을 읽을 수 없어 따로 보존했습니다.']; }
  const invoke = standin.invoke.bind(standin);
  standin.invoke = async (command, raw) => {
    if (command === standin.stuck) await new Promise(() => {});
    if (name.includes('복사한 기록') && ANSWERS[command]) return { ok: ANSWERS[command] };
    const reply = await invoke(command, raw);
    return command === 'save_topic' && standin.rescue ? { ok: { rescued: '폴더에 쓰지 못했습니다.' } } : reply;
  };
  const { page, shot, close } = await open(standin, uiFile, troubles, OUT), tools = bench(page, standin, results), gate = page.locator('#gate');
  tools.at.step = name;
  const enter = async () => { await gate.locator('.recent button.file').first().click(); await tools.until('대화 열기', () => page.evaluate(id => cur === id && !document.getElementById('gate').open, HOME)); };
  const askClose = () => page.evaluate(() => { window.__channels.watch_close.onmessage(null); });
  const closed = () => tools.until('닫힘', () => tools.calls('answer_close').some(e => e.args.step === 'close'));
  // 뒤의 흐름을 막지 않게 각 장면의 실패를 여기에서 적는다.
  try { await scene({ page, standin, gate, enter, askClose, closed, ...tools }); tools.check('끝까지 감', true); }
  catch (e) { tools.check('끝까지 감', false, String(e.stack || e).slice(0, 700)); await shot(`멈춤-${Object.keys(SCENES).indexOf(name) + 1}`).catch(() => {}); }
  await close();
}
async function flow() {
  fs.mkdirSync(OUT, { recursive: true });
  const troubles = [], began = Date.now(), done = [], waiting = Object.entries(SCENES).filter(([name]) => name.includes(process.argv[2] || ''));
  // 브라우저를 넷까지만 함께 띄운다.
  await Promise.all(Array.from({ length: 4 }, async () => { for (let next; (next = waiting.shift());) { const results = []; done.push(results); await run(...next, results, troubles); } }));
  const results = done.flat(); results.push({ step: '모든 장면', name: '화면 오류와 밖으로 나간 요청이 없음', ok: !troubles.length, detail: troubles.join('\n') });
  report(OUT, { log: [] }, results, troubles, began);
  process.exitCode = results.every(r => r.ok) ? 0 : 1;
}
flow();
