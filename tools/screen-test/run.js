'use strict';
// 앱의 화면(ui/)을 고치지 않고 보이지 않는 WebKit에서 열어 자료, 대화, 만들기의 흐름을 한 번 본다. 쓰는 법은 README.md에 있다.
const fs = require('fs'), http = require('http'), path = require('path');
const { Standin, SHAPES, COMMANDS, LEFT_OUT, WITHHELD, ROOT, read } = require('./standin');
const CHECK_ONLY = process.argv.includes('--check');
const { webkit } = require(process.env.PLAYWRIGHT_CORE || 'playwright-core');
const CSP = JSON.parse(read('src-tauri/tauri.conf.json')).app.security.csp;
const OUT = path.join(ROOT, 'notes/screen-test', CHECK_ONLY ? 'check' : 'run');
const json = file => JSON.parse(read(file));

/* ---------- 대역의 답 ---------- */
const TALKS = 'tools/measure-talk/results/20261223-180700/claude-sonnet-5-6-', MATERIAL = 'tools/measure-talk/results/material-20261223-200605/claude-sonnet-5-6-1.json';
const first = json(`${TALKS}1.json`).answer, second = json(`${TALKS}2.json`).answer, third = json(`${TALKS}3.json`).answer, sourced = json(MATERIAL).answer;
const slides = json('tools/measure-make/results/20261223-202036/claude-sonnet-5-6-slides.json').answer;
const readings = Object.fromEntries(json('notes/read-test/result.json').map(r => [r.name, r.result.Ok && r.result.Ok.pieces]));
const MEMO = read('notes/read-test/files/특강메모.md').trim();
const NOTEBOOK = '카페매출.ipynb', TOPIC = '작은 반찬 가게를 열어 볼까';
const ANSWERS = ['주말마다 반찬을 넉넉히 해서 이웃한테 나눠 줬는데 다들 팔아 보래. 근데 그냥 하는 말인지 진짜 돈 주고 살 건지는 모르겠어. 회사는 당장 그만둘 생각 없고.', '시장 갔다가 박물관 보고 야경까지 다 보는 날.'];
const newStandin = () => new Standin({
  answers: { talk: [first, sourced, second, third].map(a => structuredClone(a)), make: [structuredClone(slides)] },
  picks: [{ name: NOTEBOOK, origin: { from: 'file', format: 'ipynb', at: `/시험/${NOTEBOOK}` }, pieces: readings[NOTEBOOK] }],
  pastes: new Map([[MEMO, readings['특강메모.md']]]),
});

/* ---------- 브라우저 ---------- */
const TYPES = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8' };
function serve(files) {
  const server = http.createServer((req, res) => {
    const name = path.basename(new URL(req.url, 'http://x').pathname) || 'index.html', body = files(name);
    if (body === null) { res.writeHead(404); return res.end(); }
    res.writeHead(200, { 'Content-Type': TYPES[path.extname(name)] || 'application/octet-stream', 'Content-Security-Policy': CSP }); res.end(body);
  });
  return new Promise(done => server.listen(0, '127.0.0.1', () => done(server)));
}
const uiFile = name => { const file = path.join(ROOT, 'ui', name); return fs.existsSync(file) ? fs.readFileSync(file) : null; };
// 화면의 코드보다 먼저 돈다. 복사는 주인의 클립보드에 닿지 않게 글만 받아 두고 성공했다고 답한다.
function before() {
  window.__TAURI__ = { core: { invoke: async (command, args) => {
    const raw = args instanceof Uint8Array ? { bytes: [...args] } : args;
    const { ok, err } = JSON.parse(await window.__standin(command, JSON.stringify(raw === undefined ? null : raw)));
    if (err !== undefined) throw err;
    return ok;
  } } };
  window.__copied = [];
  const real = document.execCommand.bind(document);
  document.execCommand = (name, ...rest) => {
    if (!/^(copy|cut|paste)$/i.test(name)) return real(name, ...rest);
    const el = document.activeElement; window.__copied.push(el && el.value !== undefined ? el.value.slice(el.selectionStart, el.selectionEnd) : String(getSelection()));
    return true;
  };
  document.addEventListener('securitypolicyviolation', e => window.__note('CSP', `${e.effectiveDirective} ${e.blockedURI} ${e.sourceFile}:${e.lineNumber}`));
}
async function open(standin, files, troubles) {
  const server = await serve(files), browser = await webkit.launch({ headless: true });
  const page = await (await browser.newContext({ viewport: { width: 1360, height: 860 }, locale: 'ko-KR' })).newPage();
  page.setDefaultTimeout(4000);
  // Playwright는 그림을 찍을 때 빈 스타일을 넣어 CSP에 걸린다. 찍는 동안의 그 알림만 거른다.
  let shooting = false;
  const note = line => { if (!(shooting && /style-src-elem inline|Refused to apply a stylesheet/.test(line))) troubles.push(line); };
  const shot = async name => { shooting = true; await page.screenshot({ path: path.join(OUT, `${name}.png`), caret: 'initial', animations: 'allow' }); await page.waitForTimeout(30); shooting = false; };
  page.on('pageerror', e => troubles.push(`화면 오류: ${e.message}`));
  page.on('console', m => { if (m.type() === 'error' || m.type() === 'warning') note(`콘솔 ${m.type()}: ${m.text()}`); });
  page.on('request', r => { if (!r.url().startsWith(`http://127.0.0.1:${server.address().port}/`)) troubles.push(`밖으로 나간 요청: ${r.url()}`); });
  await page.exposeBinding('__standin', async (_, command, raw) => JSON.stringify(await standin.invoke(command, JSON.parse(raw))));
  await page.exposeBinding('__note', (_, kind, detail) => { note(`${kind}: ${detail}`); });
  await page.addInitScript(before);
  await page.goto(`http://127.0.0.1:${server.address().port}/index.html`);
  return { page, shot, close: async () => { await browser.close(); server.close(); } };
}

/* ---------- 화면 안에서 재는 것 ---------- */
// 글자와 바탕의 대비가 4.5보다 낮은 글
function lowContrast(root) {
  const color = s => { const n = (s.match(/-?[\d.]+(?:e-?\d+)?/g) || []).map(Number), k = s.startsWith('color(') ? 255 : 1; return { rgb: n.slice(0, 3).map(v => v * k), a: n.length > 3 ? n[3] : 1 }; };
  const light = rgb => { const [r, g, b] = rgb.map(v => { v /= 255; return v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4; }); return .2126 * r + .7152 * g + .0722 * b; };
  const over = (top, a, under) => top.map((v, n) => v * a + under[n] * (1 - a));
  const found = [];
  for (const el of document.querySelector(root).querySelectorAll('*')) {
    const own = [...el.childNodes].some(n => n.nodeType === 3 && n.data.trim()) || el.matches('input:not([type=checkbox],[type=radio]),textarea');
    if (!own || el.disabled || !el.getClientRects().length) continue;
    const layers = []; for (let p = el; p; p = p.parentElement) layers.unshift(color(getComputedStyle(p).backgroundColor));
    const back = layers.reduce((under, { rgb, a }) => over(rgb, a, under), [255, 255, 255]), ink = color(getComputedStyle(el).color);
    const [x, y] = [light(over(ink.rgb, ink.a, back)), light(back)].sort((a, b) => b - a), ratio = (x + .05) / (y + .05);
    if (ratio < 4.5) found.push(`${ratio.toFixed(2)} 「${(el.value || el.textContent).trim().slice(0, 24)}」`);
  }
  return found;
}
// 스크롤해도 화면 밖이거나 다른 것에 가려 누를 수 없는 단추와 칸, 잘린 글, 옆으로 넘치는 칸
function blocked(roots) {
  const found = [];
  for (const root of document.querySelectorAll(roots)) {
    if (!root.getClientRects().length) continue;
    if (root.scrollWidth > root.clientWidth + 1) found.push(`${root.id || root.className}: 옆으로 ${root.scrollWidth - root.clientWidth}px 넘침`);
    const top = root.scrollTop, middle = el => { const r = el.getBoundingClientRect(), box = root.getBoundingClientRect(); return r.top + r.height / 2 - box.top - box.height / 2; };
    for (const el of root.querySelectorAll('button,input,textarea,summary')) {
      if (!el.getClientRects().length || getComputedStyle(el).visibility === 'hidden') continue;
      if (root.scrollHeight > root.clientHeight) root.scrollTop += middle(el);
      const r = el.getBoundingClientRect(), name = el.getAttribute('aria-label') || el.textContent.trim() || el.type, hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      if (r.left < 0 || r.right > innerWidth + .5 || r.top < 0 || r.bottom > innerHeight + .5) found.push(`「${name.slice(0, 30)}」 화면 밖 ${[r.left, r.top, r.right, r.bottom].map(Math.round)}`);
      else if (!hit || !(el.contains(hit) || hit.contains(el) && hit.tagName === 'LABEL')) found.push(`「${name.slice(0, 30)}」 가려짐: ${hit && (hit.id || hit.getAttribute('class') || hit.tagName)}`);
      if (el.tagName === 'BUTTON' && el.scrollWidth > el.clientWidth + 1) found.push(`「${name.slice(0, 30)}」 글이 잘림`);
    }
    root.scrollTop = top;
  }
  return found;
}

/* ---------- 흐름 ---------- */
async function flow() {
  fs.mkdirSync(OUT, { recursive: true });
  const standin = newStandin(), troubles = [], results = [], began = Date.now();
  let step = '';
  const { page, shot, close } = await open(standin, uiFile, troubles);
  const check = (name, ok, detail = '') => { results.push({ step, name, ok: !!ok, detail: ok ? '' : typeof detail === 'string' ? detail : JSON.stringify(detail) }); };
  const equal = (name, got, want) => check(name, JSON.stringify(got) === JSON.stringify(want), { got, want });
  const until = async (what, test) => { for (const end = Date.now() + 4000; ;) { const v = await test(); if (v) return v; if (Date.now() > end) throw new Error(`기다리다 멈춤: ${what}`); await page.waitForTimeout(40); } };
  const sheet = page.locator('#sheet'), press = (name, within = sheet) => within.getByRole('button', { name, exact: true }).click();
  const title = name => sheet.getByRole('heading', { name, exact: true, level: 2 }).waitFor();
  const calls = name => standin.log.filter(e => e.command === name), last = name => calls(name).at(-1);
  const topicId = () => last('list_sources').args.topic, topic = () => standin.get(`topics/${topicId()}`);
  const sources = () => standin.kept('sources', topicId()), drafts = () => standin.kept('drafts', topicId());
  const article = name => sheet.locator('article').filter({ has: page.getByText(name, { exact: true }) });
  const texts = async locator => (await locator.allTextContents()).map(s => s.trim());
  const closeSheet = async () => { if (await sheet.isVisible()) await press('닫기'); };
  const openSources = async () => { await closeSheet(); await page.locator('#srcOpen').click(); await sheet.locator('h2').waitFor(); if (await sheet.locator('h2').textContent() !== '자료') await press('목록으로'); await title('자료'); };
  const openMaking = async () => { await closeSheet(); await page.locator('#makeOpen').click(); await title('만들기'); };
  const asked = n => until(`대화 ${n}번째 답`, async () => calls('ask_talk').length === n && last('ask_talk').reply && await page.locator('#now h2').count());
  const reply = async (value, wait) => { const n = calls('ask_talk').length; await page.locator('#ans').click(); await page.keyboard.type(value); await page.locator('#send').click(); await page.locator('#sec').waitFor(); if (wait) await shot(wait); await asked(n + 1); await page.waitForTimeout(500); };

  let broken = false;
  const run = async (name, work) => {
    step = name;
    try { if (broken) { broken = false; await seed(Number(name[0])); check('앞 단계가 멈춰 준비해 둔 상태에서 시작함', true); } await work(); }
    catch (e) { broken = true; check('끝까지 감', false, String(e.message).split('\n').slice(0, 6).join(' / ')); await shot(`${name[0]}-멈춤`).catch(() => {}); }
  };
  // 앞 단계가 멈췄을 때 뒤 단계를 따로 볼 수 있게 자료, 대화, 편집본이 있는 주제를 넣고 다시 연다.
  async function seed(next) {
    const { id, data, kept, draft } = seeded(), fresh = newStandin(); standin.disk.clear();
    if (next < 4) { Object.assign(data, { groups: [] }); data.talk.turns = []; for (const s of kept) for (const p of s.pieces) p.allowed = []; }
    standin.put(`topics/${id}`, data);
    if (next > 2) for (const s of kept) standin.put(`sources/${id}/${s.id}`, s);
    if (next > 5) standin.put(`drafts/${id}/${draft.id}`, draft);
    Object.assign(standin, { answers: { talk: next < 4 ? fresh.answers.talk.slice(1) : [structuredClone(third)], make: fresh.answers.make }, picks: fresh.picks, saved: [] });
    await page.reload(); await until('다시 열림', () => page.locator('#ans').isEnabled());
  }

  await run('1 새 주제와 첫 질문', async () => {
    await until('시작', () => page.locator('#ans').isEnabled()); await shot('1-처음');
    await page.locator('#ans').click(); await page.keyboard.type(TOPIC); await page.locator('#send').click(); await asked(1);
    equal('첫 질문이 보임', await page.locator('#now h2').textContent(), first.question);
    const { toAi } = last('ask_talk');
    check('주제만 보냄', toAi.topic === TOPIC && !toAi.board.length && !toAi.latest && !toAi.materials, toAi);
    check('부른 횟수가 보임', (await page.locator('#foot').textContent()).includes('1번'));
    await until('저장', () => topic() && topic().talk.now); equal('주제를 저장함', topic().talk.now.question, first.question);
    await shot('1-첫질문');
  });

  await run('2 자료 넣기와 발췌 고르기', async () => {
    await openSources(); await shot('2-자료없음');
    await press('파일 고르기'); await title('발췌 고르기');
    equal('조각 네 개의 글이 읽은 그대로임', await texts(sheet.locator('.piece .body')), readings[NOTEBOOK].map(p => p.text));
    equal('설명 셀만 미리 골라 둠', await sheet.locator('.piece input').evaluateAll(all => all.map(b => b.checked)), [true, false, false, true]);
    await article('셀 2의 텍스트 출력').getByRole('checkbox').check();
    await article('설명 셀 3').getByRole('button', { name: '고치기' }).click();
    const edit = sheet.getByLabel('보낼 글'); await edit.click(); await edit.evaluate(el => el.setSelectionRange(el.value.length, el.value.length));
    await page.keyboard.type(' 문의는 test.user@example.com'); await shot('2-고치는중'); await press('고친 글 저장');
    const fixed = `${readings[NOTEBOOK][3].text} 문의는 (가림)`; await sheet.getByText(fixed, { exact: true }).waitFor();
    check('고침 표시', await article('설명 셀 3').getByText('고침', { exact: true }).count() === 1); await shot('2-발췌고르기');
    await press('확인하고 보관'); await title('자료');
    equal('고른 것만 고른 것으로 보관함', sources()[0].pieces.map(p => p.picked), [true, false, true, true]);
    check('고친 글을 보관하고 보내도 된다는 확인은 비어 있음', sources()[0].pieces[3].edit.text === fixed && sources()[0].pieces.every(p => !p.allowed.length), sources()[0].pieces);

    await press('글 붙여 넣기'); await title('글 붙여 넣기');
    await sheet.getByLabel('자료의 이름').click(); await page.keyboard.type('특강 메모');
    equal('「자료의 이름」 칸에 글이 들어감', await sheet.getByLabel('자료의 이름').inputValue(), '특강 메모');
    check('글이 없으면 단추가 꺼져 있음', await sheet.getByRole('button', { name: '발췌 고르기로' }).isDisabled());
    await sheet.getByLabel('붙여 넣을 글').fill(MEMO); await shot('2-붙여넣기'); await press('발췌 고르기로'); await title('발췌 고르기');
    equal('적은 이름이 보낼 이름이 됨', await sheet.getByLabel('보낼 이름').inputValue(), '특강 메모');
    for (const place of ['수강생 요구, 7~11줄', '운영 조건, 23~25줄']) await article(place).getByRole('checkbox').check();
    await press('목록으로'); await sheet.getByText('확인하지 않은 변경이 사라집니다.').waitFor(); await press('계속 고르기');
    await press('확인하고 보관'); await until('둘째 보관', () => sources().length === 2); await title('자료'); await shot('2-자료둘');
    equal('AI를 더 부르지 않음', calls('ask_talk').length, 1);
  });

  await run('3 질문에 활용하고 답하기', async () => {
    await openSources(); await press('보낼 내용 확인'); await title('보낼 내용 확인');
    const seen = await sheet.locator('.piece').evaluateAll(all => all.map(el => ({ place: el.querySelector('b').textContent, text: el.querySelector('.body').textContent })));
    await shot('3-보낼내용'); const n = calls('ask_talk').length + 1; await press('질문에 활용하기'); await asked(n); await page.waitForTimeout(300);
    const { args, toAi } = last('ask_talk');
    equal('보낸 발췌가 화면에 보인 것과 같음', toAi.materials.map(({ place, text }) => ({ place, text })), seen);
    check('자료로 먼저 묻게 함', args.request.materials_first === true && !args.request.materials, args.request);
    equal('자료를 근거로 한 질문이 보임', await page.locator('#now h2').textContent(), sourced.question);
    const basis = page.locator('#now details').first(); await basis.locator('summary').click();
    equal('펼친 근거가 보낸 발췌와 같음', await basis.locator('p').textContent(), toAi.materials[0].text);
    check('보낸 개수가 보임', (await page.locator('#now details.sent summary').textContent()).includes(`보낸 발췌 ${seen.length}개 (확인한 발췌 ${seen.length}개`)); await shot('3-근거');
    await reply(ANSWERS[0], '3-기다리는중');
    const after = last('ask_talk').toAi, board = await texts(page.locator('#world .item:not(.probe) .txt'));
    check('방금 답한 질문과 답을 보냄', after.latest.question === sourced.question && after.latest.answer === ANSWERS[0], after.latest);
    const notes = last('ask_talk').reply.notes.map(n => n.text);
    equal('보드에는 답에서 뽑은 글만 붙음', [...board].sort(), [...notes].sort());
    const words = [...seen.map(p => p.text), sourced.question, ...sourced.hints];
    check('발췌, 질문, 예시는 보드에 없음', !board.some(b => words.some(w => w.includes(b) || b.includes(w))), board);
    equal('뽑은 글마다 AI 표시', await page.locator('#world .item:not(.probe) .ai:not([hidden])').count(), notes.length);
    equal('미뤄 둔 첫 질문으로 돌아옴', await page.locator('#now h2').textContent(), first.question); await shot('3-답한뒤');
  });

  await run('4 참조 중단', async () => {
    const book = sources()[0], secret = book.pieces.filter(p => p.picked).map(p => (p.edit || p).text);
    await openSources(); await article(NOTEBOOK).getByRole('button', { name: '참조 중단', exact: true }).click();
    await until('중단 저장', () => !sources()[0].using); await shot('4-중단'); await closeSheet();
    await reply(ANSWERS[1]);
    const { toAi, args } = last('ask_talk'), all = JSON.stringify(toAi), cited = args.request.recent_turns.find(t => t.basis.length);
    check('근거의 자료 번호와 글을 앱에 넘김', cited && cited.basis.every(b => b.source === book.id && secret.includes(b.text)), args.request.recent_turns);
    check('중단한 자료의 발췌가 빠짐', secret.every(s => !all.includes(JSON.stringify(s).slice(1, -1))) && toAi.materials.every(m => m.name === '특강 메모'), toAi);
    check('그 자료를 근거로 한 질문의 문장이 빠지고 답은 남음', !all.includes(sourced.question) && toAi.recent_turns.some(t => t.question === WITHHELD && t.answer === ANSWERS[0]), toAi.recent_turns);
    const turn = page.locator('#log .turn').first(); check('화면의 질문은 남음', (await turn.locator('.q').textContent()) === sourced.question);
    const basis = turn.locator('details').first(); if (!await basis.evaluate(el => el.open)) await basis.locator('summary').click();
    equal('화면의 근거도 남음', await basis.locator('p').textContent(), secret[0]); await turn.scrollIntoViewIfNeeded(); await shot('4-남은근거');
  });

  await run('5 만들기', async () => {
    await openSources(); const resume = sheet.getByRole('button', { name: '다시 참조', exact: true });
    if (await resume.count()) { await resume.click(); await until('다시 참조', () => sources()[0].using); check('다시 참조하면 확인이 비워짐', sources()[0].pieces.every(p => !p.allowed.length)); }
    await openMaking(); const confirm = sheet.getByRole('button', { name: '보낼 내용 확인', exact: true }), before = calls('ask_talk').length;
    if (await confirm.count()) { check('확인하지 않은 발췌는 넣지 않음', !(await sheet.textContent()).includes(readings[NOTEBOOK][2].text)); await confirm.click(); await press('확인하고 만들기로'); await title('만들기'); }
    equal('만들기에서 확인해도 질문을 부르지 않음', calls('ask_talk').length, before);
    await sheet.getByRole('radio', { name: /^Slidev용/ }).check();
    await sheet.getByRole('checkbox', { name: /^조건/ }).uncheck();
    await sheet.getByRole('checkbox', { name: new RegExp('^주말마다 반찬을 넉넉히') }).check();
    await sheet.getByLabel('발표 청중').click(); await page.keyboard.type('동네 이웃 열 명');
    const pieces = sheet.locator('.piece'), listed = () => pieces.evaluateAll(all => all.map(el => ({ title: el.querySelector('b').textContent.replace(/^\d+\. /, ''), text: el.querySelector('.body').textContent })));
    const all = await listed(); await pieces.filter({ hasText: '운영 조건' }).getByRole('button', { name: '빼기' }).click();
    const seen = await listed(); check('뺀 글이 목록에서 빠짐', seen.length === all.length - 1 && !seen.some(p => p.title.includes('운영 조건')), seen);
    check('끈 그룹의 글이 목록에 없음', !seen.some(p => p.title.includes('「조건」'))); await shot('5-고르기'); await sheet.evaluate(el => { el.scrollTop = el.scrollHeight; }); await shot('5-고르기-아래');
    await press('초안 만들기'); await title('편집본');
    const { args, reply: made } = last('make_draft');
    equal('보낸 글이 화면에 보인 것과 같음', args.passages.map(p => ({ title: `${p.name}, ${p.place}`, text: p.text })), seen);
    equal('적지 않은 것만 미정으로 보냄', args.undecided, ['발표 시간']);
    const editor = sheet.getByLabel('편집본', { exact: true }), draftText = await editor.inputValue();
    equal('장 수가 AI의 답과 같음', draftText.split('\n\n---\n\n').length, made.sections.length);
    equal('항목과 노트마다 표시가 있음', (draftText.match(/〔[^〕]+〕/g) || []).length, made.sections.flatMap(s => [...s.items, ...s.notes]).length); await shot('5-초안');
    await until('초안 저장', () => drafts().some(d => d.text === draftText));
    await editor.click(); await editor.evaluate(el => { const at = el.value.indexOf(' 〔'); el.setSelectionRange(at, at); }); await page.keyboard.type(' (직접 고침)');
    const edited = await editor.inputValue(); check('고친 글이 칸에 들어감', edited.includes(' (직접 고침) 〔')); await until('고친 것 저장', () => drafts().some(d => d.text === edited));
    await press('복사'); await page.getByText('편집본을 복사했습니다').first().waitFor(); await shot('5-복사');
    await sheet.getByLabel('표시와 출처 넣기').uncheck(); await press('복사'); await press('MD로 저장'); await until('파일 저장', () => standin.saved.length === 1);
    const [marked, plain] = await page.evaluate(() => window.__copied), [file] = standin.saved;
    fs.writeFileSync(path.join(OUT, '표시.md'), marked); fs.writeFileSync(path.join(OUT, '없음.md'), plain);
    const used = [...new Set([...edited.matchAll(/〔원문 근거 ([\d, ]+)〕/g)].flatMap(m => m[1].split(', ').map(Number)))].sort((a, b) => a - b);
    check('표시를 넣은 결과는 편집본 뒤에 출처를 붙인 것', marked.startsWith(edited.trimEnd()) && marked.includes('# 출처'), marked.slice(-400));
    equal('출처의 번호가 글에 쓰인 근거와 같음', [...marked.matchAll(/^- 원문 근거 (\d+): /gm)].map(m => Number(m[1])), used);
    equal('표시를 뺀 결과는 표시만 빠진 것', plain, edited.replace(/ ?〔[^〕]+〕/g, ''));
    equal('저장 요청의 내용이 복사한 것과 같음', file.text, plain); equal('저장할 이름', file.name, `${TOPIC} Slidev용 마크다운 슬라이드.md`);
    equal('편집본에는 표시가 남음', await editor.inputValue(), edited);
    await sheet.locator('details').first().locator('summary').click(); await sheet.evaluate(el => { el.scrollTop = el.scrollHeight; }); await shot('5-근거');
  });

  await run('6 바뀜 알림과 다시 열기', async () => {
    const kept = drafts()[0]; await closeSheet(); await page.locator('#toast').waitFor({ state: 'hidden', timeout: 10000 }); const item = page.locator('#world .item:not(.probe)').filter({ hasText: '다들 팔아 보라고 함' });
    await item.dblclick(); await page.keyboard.type('이웃 넷이 팔아 보라고 함'); await page.keyboard.press('Enter');
    await until('보드 저장', () => topic().groups.some(g => g.items.some(i => i.text === '이웃 넷이 팔아 보라고 함' && !i.ai))); await shot('6-보드');
    await openMaking(); const row = sheet.locator('.source').first(); await row.waitFor();
    check('목록에 바뀜 알림', (await row.innerText()).includes('그 뒤로 보드나 자료가 바뀜'), await row.innerText()); await shot('6-목록알림');
    await row.getByRole('button', { name: '열기' }).click(); await title('편집본');
    check('편집본에 바뀜 알림', await sheet.getByText('이 초안을 만든 뒤 보드나 자료가 바뀌었습니다.', { exact: false }).count() === 1); await shot('6-편집본알림');
    equal('편집본은 그대로임', await sheet.getByLabel('편집본', { exact: true }).inputValue(), kept.text);
    const turns = topic().talk.turns.length; await page.reload(); await until('다시 열림', () => page.locator('#ans').isEnabled()); await until('자료 읽음', async () => (await page.locator('#srcCount').textContent()) === '2');
    equal('다시 열어도 대화가 남음', await page.locator('#log .turn').count(), turns);
    check('다시 열어도 고친 글이 보드에 남음', (await texts(page.locator('#world .item:not(.probe) .txt'))).includes('이웃 넷이 팔아 보라고 함')); await shot('6-다시열기');
    await openSources(); equal('다시 열어도 자료가 남음', await texts(sheet.locator('.source h3')), [NOTEBOOK, '특강 메모']);
    await openMaking(); await sheet.getByRole('button', { name: '열기', exact: true }).first().click(); await title('편집본');
    equal('다시 열어도 편집본이 남음', await sheet.getByLabel('편집본', { exact: true }).inputValue(), kept.text);
    equal('다시 열어도 AI를 부르지 않음', calls('make_draft').length, 1);
  });

  await run('7 스킨과 좁은 창', async () => {
    const panels = {
      자료: openSources,
      발췌: async () => { await openSources(); await sheet.getByRole('button', { name: '발췌 고르기', exact: true }).first().click(); await title('발췌 고르기'); },
      보낼내용: async () => { await openSources(); await press('보낼 내용 확인'); await title('보낼 내용 확인'); },
      붙여넣기: async () => { await openSources(); await press('글 붙여 넣기'); await title('글 붙여 넣기'); },
      만들기: openMaking,
      편집본: async () => { await openMaking(); await sheet.getByRole('button', { name: '열기', exact: true }).first().click(); await title('편집본'); },
    };
    for (const [id, name] of [['studio', '스튜디오'], ['night', '밤']]) {
      await page.setViewportSize({ width: 1360, height: 860 }); await closeSheet();
      await page.locator('[data-pop=skin]').click(); await page.locator(`.skin[data-skin=${id}]`).click(); await page.locator('[data-pop=skin]').click();
      equal(`${name} 스킨으로 바뀜`, await page.locator('#app').getAttribute('data-skin'), id);
      for (const [width, height] of [[1360, 860], [1000, 700], [720, 520]]) {
        await page.setViewportSize({ width, height }); await closeSheet(); const at = `${name} ${width}x${height}`;
        const plain = await page.evaluate(blocked, '.top,#talk .compose'); check(`${at} 위 막대와 답 칸의 단추`, !plain.length, plain.join(', ')); await shot(`7-${id}-${width}-대화`);
        for (const [panel, go] of Object.entries(panels)) {
          await go(); await shot(`7-${id}-${width}-${panel}`);
          const hidden = await page.evaluate(blocked, '.top,#sheet'); check(`${at} ${panel}의 단추`, !hidden.length, hidden.join(', '));
          if (width === 1360) { const low = await page.evaluate(lowContrast, '#sheet'); check(`${at} ${panel}의 글자 대비`, !low.length, low.join(', ')); }
        }
      }
    }
  });

  step = '전체'; check('화면 오류, CSP 위반, 밖으로 나간 요청이 없음', !troubles.length, troubles.join('\n'));
  const refused = standin.log.filter(e => e.error); check('대역이 거절한 요청이 없음', !refused.length, refused.map(e => `${e.command}: ${JSON.stringify(e.error)}`).join('\n'));
  await close();
  fs.writeFileSync(path.join(OUT, 'requests.json'), JSON.stringify(standin.log, null, 1));
  fs.writeFileSync(path.join(OUT, 'result.json'), JSON.stringify({ seconds: (Date.now() - began) / 1000, results, troubles }, null, 1));
  for (const r of results) console.log(`${r.ok ? '맞음' : '다름'}  ${r.step} | ${r.name}${r.ok ? '' : `\n      ${r.detail.slice(0, 1200)}`}`);
  console.log(`${results.filter(r => r.ok).length}/${results.length}, ${((Date.now() - began) / 1000).toFixed(1)}초`);
}
function seeded() {
  const id = 'bseed', piece = (p, n, picked) => ({ id: `p${n + 1}`, ...p, picked, edit: null, allowed: picked ? ['Claude Code'] : [] });
  const kept = [['s1', NOTEBOOK, 'file', readings[NOTEBOOK], [0, 2, 3]], ['s2', '특강 메모', 'paste', readings['특강메모.md'], [1, 3]]].map(([sid, alias, from, pieces, on]) => ({ id: sid, origin: { from, format: 'md', at: '' }, alias, using: true, read_at: 1, notes: [], pieces: pieces.map((p, n) => piece(p, n, on.includes(n))) }));
  const sent = kept.flatMap(s => s.pieces.filter(p => p.picked).map(p => ({ source: s.id, name: s.alias, place: p.place, text: p.text }))), material = { kept: sent.length, sent: sent.map((p, n) => n ? { source: p.source, name: p.name, place: p.place } : p) };
  const groups = second.new_groups.map((g, n) => ({ id: `g${n}`, name: g.name, named_by: 'ai', color: n + 1, note: { x: n * 276, y: 0 }, map: { side: 1 }, items: g.notes.map((text, m) => ({ id: `i${n}${m}`, text, pinned: false, ai: true })) }));
  const notes = groups.flatMap(g => g.items.map(i => ({ id: i.id, text: i.text, group: g.name }))), ask = { reflect: '', question: sourced.question, hints: sourced.hints, others: [], material };
  const data = { title: TOPIC, skin: 'studio', groups, pending: [], calls: 3, draft: '', talk: { topic: TOPIC, skipped: [], skipped_sourced: [], turns: [{ id: 't1', ask, answer: ANSWERS[0], done: true, notes }], now: { reflect: '', question: first.question, hints: first.hints, others: [] }, past: [], queue: [] } };
  const draft = { id: 'd1', kind: 'slides', title: '준비한 초안', made_at: 1, ai: 'Claude Code', text: '---\ntitle: "준비한 초안"\n---\n\n# 첫 장\n\n- 날짜 확인 〔원문 근거 1〕\n', sent, groups: groups.map(g => g.id), board: JSON.stringify(groups.map(g => [g.name, g.items.map(i => i.text)])) };
  return { id, data, kept, draft };
}

/* ---------- 도구 확인: 앱의 화면은 열지 않는다 ---------- */
async function checkTools() {
  const assert = require('assert/strict'), main = read('src-tauri/src/main.rs');
  const names = [...main.slice(main.indexOf('generate_handler!')).split('])')[0].matchAll(/\w+::(\w+)/g)].map(m => m[1]);
  assert.deepEqual([...Object.keys(COMMANDS), ...LEFT_OUT].sort(), names.sort(), '명령 목록');
  for (const [file, shapes] of Object.entries(SHAPES)) for (const [name, shape] of Object.entries(shapes)) {
    const body = read(`src-tauri/src/${file}`).match(new RegExp(`struct ${name} \\{\\n([\\s\\S]*?)\\n\\}`))[1];
    assert.deepEqual([...shape.fields].sort(), [...body.matchAll(/^    (?:pub )?(\w+): /gm)].map(m => m[1]).sort(), `${file}의 ${name}`);
  }
  // 흐름에서 찾는 글이 화면의 코드에 있는지
  const ui = ['index.html', 'app.js', 'source.js', 'make.js'].map(f => read(`ui/${f}`)).join('\n'), code = fs.readFileSync(__filename, 'utf8'), body = code.slice(code.indexOf('async function flow'), code.indexOf('function seeded'));
  const labels = [...body.matchAll(/(?:press|title|getByLabel)\('([^']+)'|name: '([^']+)'/g)].map(m => m[1] || m[2]);
  for (const label of new Set(labels)) assert.ok(ui.includes(label), `화면에 없는 글: ${label}`);
  // 준비해 둔 상태를 대역의 규칙으로 읽고, 보내기, 중단, 되살리기를 거친다.
  const s = newStandin(), { id, data, kept, draft } = seeded(), ok = async (c, a) => { const r = await s.invoke(c, a); assert.equal(r.err, undefined, `${c}: ${JSON.stringify(r.err)}`); return r.ok; };
  s.wait = 0; await ok('save_topic', { id, topic: data }); for (const k of kept) s.put(`sources/${id}/${k.id}`, k); await ok('save_draft', { topic: id, draft });
  const turn = data.talk.turns[0], request = { topic: TOPIC, board: [], recent_turns: [{ question: turn.ask.question, answer: 'ㄱ', basis: [{ source: 's1', text: kept[0].pieces[0].text }] }], latest: null, skipped_questions: [] };
  const talk = async () => { await ok('ask_talk', { ai: 'Claude Code', call: 1, topic: id, request }); return s.log.at(-1).toAi; };
  assert.equal((await talk()).recent_turns[0].question, turn.ask.question); assert.equal(s.log.at(-1).toAi.materials.length, 5);
  await ok('save_source', { topic: id, source: { ...kept[0], using: false } }); const stopped = await talk(); assert.equal(stopped.recent_turns[0].question, WITHHELD); assert.equal(stopped.materials.length, 2);
  assert.ok((await s.invoke('make_draft', { ai: 'Claude Code', call: 1, topic: id, kind: 'doc', title: 'ㄱ', passages: draft.sent, undecided: [] })).err, '확인하지 않은 발췌를 막아야 한다');
  assert.ok((await s.invoke('save_topic', { id, topic: { ...data, calls: null } })).err, '모양이 다르면 막아야 한다');
  // 시험용 쪽에서 WebKit, CSP, 입력, 복사 대역, 재는 함수를 본다.
  const troubles = [], pageHtml = '<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="c.css"><div id="sheet"><button id="b" aria-label="가린 단추">가</button><label>이름<input id="n"></label><p id="low">흐린 글</p><p id="ok">또렷한 글</p><div id="e">옛 글</div></div><div id="cover"></div><script src="c.js"></script><script>window.bad = 1</script>';
  const css = 'body{background:#fff}#low{color:#bbb}#b{position:absolute;left:300px;top:0}#cover{position:absolute;left:290px;top:0;width:90px;height:60px;background:#000}#e{width:200px}';
  const js = "document.getElementById('e').ondblclick = e => { e.target.contentEditable = 'plaintext-only'; e.target.focus(); getSelection().selectAllChildren(e.target); };";
  const { page, shot, close } = await open(s, name => ({ 'index.html': pageHtml, 'c.css': css, 'c.js': js })[name] ?? null, troubles);
  try {
    assert.equal(await page.evaluate(() => window.bad), undefined, 'CSP가 줄 안 스크립트를 막아야 한다');
    await page.waitForTimeout(100); assert.ok(troubles.some(t => t.startsWith('CSP: script-src')), `CSP 위반을 받아야 한다 ${troubles}`);
    await page.getByLabel('이름').click(); await page.keyboard.type('한글 이름'); assert.equal(await page.getByLabel('이름').inputValue(), '한글 이름');
    await page.locator('#e').dblclick(); await page.keyboard.type('새 글'); assert.equal(await page.locator('#e').textContent(), '새 글');
    assert.deepEqual(await page.evaluate(() => { const n = document.getElementById('n'); n.select(); document.execCommand('copy'); return window.__copied; }), ['한글 이름']);
    assert.deepEqual(await page.evaluate(() => window.__TAURI__.core.invoke('hide_in', { texts: ['a@b.co'] })), ['(가림)']);
    await page.evaluate(() => window.__TAURI__.core.invoke('pick_export', { name: '가', kind: 'md' })); await page.evaluate(() => window.__TAURI__.core.invoke('write_export', new TextEncoder().encode('나'))); assert.deepEqual(s.saved, [{ name: '가.md', text: '나' }]);
    assert.deepEqual((await page.evaluate(lowContrast, '#sheet')).map(t => t.split(' ').slice(1).join(' ')), ['「흐린 글」']);
    assert.deepEqual((await page.evaluate(blocked, '#sheet')).map(t => t.split(':')[0]), ['「가린 단추」 가려짐']);
    fs.mkdirSync(OUT, { recursive: true }); const count = troubles.length; await shot('check');
    assert.equal(troubles.length, count, `그림을 찍다가 위반이 생김 ${troubles.slice(count)}`);
  } finally { await close(); }
  console.log(`도구 확인을 마침. 명령 ${names.length}개, 찾는 글 ${new Set(labels).size}개, ${webkit.name()}`);
}
(CHECK_ONLY ? checkTools() : flow()).catch(e => { console.error(e); process.exit(1); });
