'use strict';
// 하위 단계를 쌓고 들어가고 내보내는 것을 한 번에 본다. 쓰는 법은 README.md에 있다. 보드는 여기에서 지어낸 것이고 AI를 부르지 않는다.
const fs = require('fs'), path = require('path');
const { Standin, ROOT } = require('./standin');
const { open, uiFile, bench, report } = require('./browser');
const OUT = path.join(ROOT, 'notes/screen-test/run-deep');

/* ---------- 지어낸 보드 ---------- */
// 단계의 칸이 없는 앞 버전의 모양이다.
const HOME = 'bdeep', TITLE = '봄 나들이 계획', SAID = '대화에만 있는 답', LOOSE = '아직 묶지 않은 글';
const item = (id, text, more) => ({ id, text, pinned: false, ai: false, ...more });
const from = (allowed, who) => ({ imported: { who, chat: 'c1', name: '지난 상담 기록', places: ['발화 3'], allowed } });
const group = (id, name, named_by, color, x, items) => ({ id, name, named_by, color, note: { x, y: 0 }, map: { side: 0 }, items });
const BOARD = {
  title: TITLE, skin: 'studio', calls: 0, draft: '',
  groups: [
    group('g1', '여행', 'human', 1, 0, [item('i1', '교토에서 이틀'), item('i2', '숙소 정하기'), item('i3', '역에서 가까운 곳'), item('i4', '짐은 가볍게'), item('i5', '3월에는 비가 올까?', { ai: true }), item('i6', '걸어서 다닐 수 있는 거리에 시장과 절이 함께 있으면 좋겠다는 이야기를 나눔')]),
    group('g2', '준비물', 'ai', 3, 276, [item('j1', '우산'), item('j2', '여권 사본'), item('j3', '보조 배터리 챙기기', from(['Claude Code'], 'ai')), item('j4', '확인하지 않은 가져온 글', from([], 'me'))]),
    group('g3', '예산', 'ai', 4, 552, [item('k1', '항공권 40만 원'), item('k2', '식비 하루 5만 원')]),
  ],
  pending: [{ id: 'p1', text: LOOSE }],
  talk: {
    topic: TITLE, skipped: [], turns: [{ id: 't1', ask: { reflect: '', question: '대화에만 있는 질문은?', hints: [], others: [] }, answer: SAID, done: true, notes: [{ id: 'i5', text: '3월에는 비가 올까?', group: '여행' }] }],
    now: { reflect: '', question: '무엇부터 정할까요?', hints: [], others: [] },
  },
};
const ADDED = ['조식 포함', '금연 방', '취소 무료', '욕조 있음'];

async function flow() {
  fs.mkdirSync(OUT, { recursive: true });
  const standin = new Standin({ answers: { talk: [], make: [] } }), troubles = [], results = [], began = Date.now();
  standin.put(`topics/${HOME}`, BOARD); standin.put('settings', { when: 'button', ai: 'Claude Code', skin: 'studio', view: 'note', api_key: false });
  const { page, shot, close } = await open(standin, uiFile, troubles, OUT);
  const { at, check, equal, until } = bench(page, standin, results);
  const step = async (name, run) => {
    at.step = name;
    try { await run(); } catch (e) { check('끝까지 감', false, String(e.stack || e).slice(0, 900)); await shot(`멈춤-${results.length}`); }
  };

  /* ---------- 손잡이 ---------- */
  const settle = () => page.waitForTimeout(650);  // 움직임은 0.5초다
  const tree = () => page.evaluate(() => state.groups.map(g => [g.name, ...g.items.map(i => `${i.id}:${i.depth}`)].join(' ')));
  const el = id => page.locator(`#world [data-i="${id}"], #world [data-g="${id}"]`);
  const box = async id => { const b = await el(id).boundingBox(); if (!b) throw new Error(`보이지 않음: ${id}`); return b; };
  const texts = selector => page.locator(selector).allTextContents();
  const openHome = async () => {
    await page.locator('#gate .recent button.file').first().click();
    await until('대화 열기', () => page.evaluate(id => cur === id && !document.getElementById('gate').open, HOME)); await settle();
  };
  // spot은 놓을 화면의 자리 또는 { id, x, y }(상자 안의 비율)다. before는 놓기 직전에 볼 것이다.
  const drag = async (id, spot, before) => {
    await page.evaluate(() => { document.getElementById('toast').hidden = true; });
    const a = await box(id), sx = id.startsWith('g') ? a.x + a.width / 2 : a.x + Math.min(12, a.width * .15), sy = a.y + a.height / 2;
    let to = spot;
    if (spot.id) { const b = await box(spot.id); to = { x: b.x + b.width * (spot.x ?? .5), y: b.y + b.height * (spot.y ?? .5) }; }
    await page.mouse.move(sx, sy); await page.mouse.down(); await page.mouse.move(sx + 8, sy + 8);
    await page.mouse.move(to.x, to.y, { steps: 8 }); await page.waitForTimeout(80);
    if (before) await before();
    await page.mouse.up(); await settle();
  };
  const fitAll = async () => { await page.locator('#zPct').click(); await settle(); };
  const undo = async () => { await page.locator('#undo').click(); await settle(); };
  // 겹친 상자, 상위보다 안쪽에 있는 하위, 계산한 자리와 다르게 그려진 상자
  const misplaced = () => page.evaluate(() => {
    const bad = [], all = shown.map(b => ({ ...b, p: pos.get(b.id) }));
    all.forEach((a, n) => all.slice(n + 1).forEach(b => { if (a.p.x < b.p.x + b.p.w && b.p.x < a.p.x + a.p.w && a.p.y < b.p.y + b.p.h && b.p.y < a.p.y + a.p.h) bad.push(`겹침 ${a.id} ${b.id}`); }));
    for (const { id, g, i, p } of all) {
      const r = els.get(id).getBoundingClientRect(), w = toWorld(r.left, r.top);
      if (Math.abs(w.x - p.x) > 1.5 || Math.abs(w.y - p.y) > 1.5 || Math.abs(r.height / view.k - p.h) > 1.5) bad.push(`자리 다름 ${id}`);
      const up = i && (parentOf(g.items, atOf(g.items, id)) || g), q = up && pos.get(up.id);
      if (q && (g.side > 0 ? p.x < q.x + q.w : p.x + p.w > q.x)) bad.push(`상위보다 안쪽 ${id}`);
    }
    return bad;
  });

  /* ---------- 흐름 ---------- */
  const FLAT = ['여행 i1:0 i2:0 i3:0 i4:0 i5:0 i6:0', '준비물 j1:0 j2:0 j3:0 j4:0', '예산 k1:0 k2:0'];
  const ONE = ['여행 i1:0 i2:0 i3:1 i4:0 i5:0 i6:0', ...FLAT.slice(1)];
  const DEEP = ['여행 i2:0 i3:1 i5:2 i1:3 i6:4 j1:5 i4:0', '준비물 j2:0 j3:0 j4:0', FLAT[2]];
  await step('앞 버전 모양의 보드 열기', async () => {
    await openHome(); equal('글과 묶음이 그대로임', await tree(), FLAT);
    check('열기만 하면 저장하지 않음', !standin.log.some(e => e.command === 'save_topic')); await shot('01-열기');
    await page.locator('#wWrite').click(); await settle(); await shot('02-포스트잇');
  });
  await step('마인드맵에서 옮기기', async () => {
    await page.locator('#mMap').click(); await settle(); equal('배치', await misplaced(), []); await shot('03-마인드맵');
    await drag('i3', { id: 'i2' }, async () => { equal('하위로 들어간다는 표시', await texts('#world .tip:not([hidden])'), ['「숙소 정하기」의 하위로']); await shot('04-끄는 중'); });
    equal('하위로 들어감', await tree(), ONE);
    await drag('i4', { id: 'i1', y: .1 }, async () => check('순서를 알리는 줄', await page.locator('#world .mark').isVisible()));
    equal('순서가 바뀜', await tree(), ['여행 i4:0 i1:0 i2:0 i3:1 i5:0 i6:0', ...FLAT.slice(1)]);
    const SWAPPED = await tree(); await undo(); equal('되돌림', await tree(), ONE);
    await page.keyboard.press('ControlOrMeta+Shift+KeyZ'); await settle(); equal('다시 실행', await tree(), SWAPPED); await undo();
    const depth = await page.evaluate(() => history.length);
    await drag('i1', { id: 'i2', y: .1 }); equal('제자리에 놓으면 그대로임', await tree(), ONE); equal('제자리는 되돌리기에 남지 않음', await page.evaluate(() => history.length), depth);
  });
  await step('묶음을 하위로 넣고 되돌려 놓기', async () => {
    await drag('g3', { id: 'i1' }); check('넣은 뒤에도 모두 보임', await page.evaluate(() => !isOut(bounds()))); await fitAll();
    const top = await page.evaluate(() => { const i = allItems().find(o => o.text === '예산'); return i && { id: i.id, depth: i.depth, ai: i.ai, named_by: i.named_by }; });
    equal('이름이 AI가 지은 글이 됨', top && { ...top, id: '' }, { id: '', depth: 1, ai: true, named_by: 'ai' });
    equal('안의 글은 한 단계 내려감', await tree(), [`여행 i1:0 ${top.id}:1 k1:2 k2:2 i2:0 i3:1 i4:0 i5:0 i6:0`, FLAT[1]]);
    equal('배치', await misplaced(), []); await shot('05-묶음을 하위로');
    const empty = await page.evaluate(() => {
      for (let y = 90; y < innerHeight - 200; y += 12) for (let x = 40; x < innerWidth - 40; x += 12) {
        const w = toWorld(x, y), under = document.elementFromPoint(x, y);
        if (under === board && ![...zones.values()].some(z => inside(z, w, 24))) return { x, y };
      }
      return null;
    });
    await drag(top.id, empty); await fitAll();
    equal('빈 곳에 놓으면 다시 묶음', (await tree()).sort(), [...ONE].sort());
    await undo(); check('되돌리면 다시 하위', (await tree())[0].includes('k1:2'));
    await undo(); equal('한 번 더 되돌리면 처음', await tree(), ONE); await fitAll();
  });
  await step('여섯 단계까지 쌓기', async () => {
    for (const [id, to] of [['i5', 'i3'], ['i1', 'i5'], ['i6', 'i1'], ['j1', 'i6']]) { await drag(id, { id: to }); await fitAll(); }
    equal('여섯 단계가 됨', await tree(), DEEP); equal('배치', await misplaced(), []); await shot('06-여섯 단계');
    await el('i4').focus(); await page.keyboard.press('Alt+ArrowUp'); await settle();
    check('Alt와 화살표로 순서 변경', (await tree())[0].startsWith('여행 i4:0 i2:0')); await undo(); equal('되돌림', await tree(), DEEP);
  });
  await step('접기와 펴기', async () => {
    await el('i3').locator('.more').click(); await settle();
    equal('접힌 개수', await el('i3').locator('.more').textContent(), '+4'); equal('접힌 글은 그리지 않음', await el('i5').count(), 0); await fitAll(); equal('배치', await misplaced(), []); await shot('07-접음');
    await el('i3').locator('.more').click(); await settle(); equal('펴면 다시 보임', await el('j1').count(), 1);
    await el('i3').locator('.more').click(); await settle();
  });
  await step('저장하고 다시 열기', async () => {
    const saved = await until('저장', () => { const t = standin.get(`topics/${HOME}`), i = t.groups[0].items.find(o => o.id === 'i3'); return i && i.folded && t; });
    equal('저장한 단계', saved.groups[0].items.map(i => i.depth), [0, 1, 2, 3, 4, 5, 0]);
    await page.reload(); await openHome(); await page.locator('#wWrite').click(); await settle();
    equal('단계가 남음', await tree(), DEEP); equal('접힘이 남음', await el('i3').locator('.more').textContent(), '+4'); await shot('08-다시 열기');
  });
  await step('포스트잇의 단계', async () => {
    await page.locator('#mNote').click(); await settle();
    equal('하위의 개수', await el('i2').locator('.more').textContent(), '+5'); equal('맨 위에는 첫 단계만', await el('i3').count(), 0); await shot('09-맨 위');
    await el('i2').locator('.more').click(); await settle();
    equal('지나온 길', (await texts('#crumbs')).join(), '전체›여행›숙소 정하기'); equal('하위가 한 장씩', await page.locator('#world .card:not(.probe)').count(), 1);
    for (const text of ADDED) { await page.locator('#inp').fill(text); await page.keyboard.press('Enter'); }
    await settle(); await fitAll();
    equal('들어간 자리에서 적은 글', await page.evaluate(() => kidsOf(state.groups[0], findNote('i2')).map(k => k.i.text)), ['역에서 가까운 곳', ...ADDED]); equal('배치', await page.locator('#world .card:not(.probe)').count(), 5); await shot('10-들어간 단계');
    await page.locator('#crumbs button').nth(1).click(); await settle();
    equal('미리 보기는 세 줄', await page.evaluate(() => shown.filter(b => b.brief && parentOf(b.g.items, atOf(b.g.items, b.id)).id === 'i2').map(b => b.i.text)), ['역에서 가까운 곳', ...ADDED.slice(0, 2)]);
    equal('나머지의 개수', await el('i2').locator('.more').textContent(), '+2'); await shot('11-세 줄 미리 보기');
    const before = await tree();
    await drag('i4', { id: 'i2' }, () => shot('12-포스트잇에서 끄는 중')); check('포스트잇 위에 놓으면 하위', (await tree())[0].endsWith('i4:1')); await undo(); equal('되돌림', await tree(), before);
    await el('i4').hover(); await el('i4').locator('.more').click(); await settle();
    check('빈 단계의 안내', await page.locator('#bare').isVisible()); await shot('13-빈 단계');
    await page.locator('#inp').fill('손가방 하나'); await page.keyboard.press('Enter'); await settle(); check('첫 하위를 적음', (await page.evaluate(() => state.groups[0].items.at(-1))).depth === 1);
    await page.locator('#crumbs button').first().click(); await settle();
    check('전체로 돌아옴', await page.locator('#crumbs').isHidden()); equal('더한 뒤의 개수', await el('i2').locator('.more').textContent(), '+9'); await shot('14-전체');
  });

  /* ---------- 내보내기 ---------- */
  const files = {};
  const save = async (name, kind, withTalk) => {
    const count = standin.saved.length;
    await page.locator('[data-pop=export]').click(); await page.locator('#withTalk').setChecked(!!withTalk); await page.locator(`[data-x=${kind}]`).click();
    await until(`${name} ${kind} 저장`, () => standin.saved.length === count + 1 + !!withTalk);
    const [made, said] = standin.saved.slice(count);
    fs.writeFileSync(path.join(OUT, `${name}.${kind}`), made.bytes); files[`${name}.${kind}`] = made.text; files.said = said;
    for (const e of standin.log) if (e.args && e.args.bytes) e.args = { bytes: e.args.bytes.length };
    await page.waitForTimeout(150); files.told = await page.locator('#live').textContent();
  };
  const shapes = () => page.evaluate(() => shown.filter(b => b.i).map(b => { const p = pos.get(b.id); return [b.i.text, p.x, p.y, p.w, p.h]; }));
  // 파일의 첫 단계에 그려진 글의 자리가 화면과 같은지 본다. 여백만 다르므로 첫 글을 기준으로 견준다.
  const sameShape = async (file, want) => {
    const got = await file.evaluate(texts => { const all = [...document.querySelectorAll('.level.first .item')]; return all.map((el, n) => { const r = el.getBoundingClientRect(); return [texts[n], r.left, r.top, r.width, r.height]; }); }, want.map(w => w[0]));
    const off = want.filter((w, n) => !got[n] || [1, 2].some(k => Math.abs(got[n][k] - got[0][k] - (w[k] - want[0][k])) > 1.5) || [3, 4].some(k => Math.abs(got[n][k] - w[k]) > 1.5));
    check('파일의 글이 화면과 같은 자리와 크기임', got.length === want.length && !off.length, { got: got.length, want: want.length, off });
  };
  // 출처 표시가 글 상자의 위 끝에서 떨어진 거리. 화면은 확대한 만큼 나눈다.
  const badges = () => page.evaluate(() => shown.filter(b => b.i).map(b => {
    const el = document.querySelector(`#world [data-i="${b.id}"]`), r = el.getBoundingClientRect(), ai = el.querySelector('.ai');
    return ai.hidden ? null : (ai.getBoundingClientRect().top - r.top) * pos.get(b.id).h / r.height;
  }));
  const sameBadges = async (file, want) => {
    const got = await file.evaluate(() => [...document.querySelectorAll('.level.first .item')].map(el => { const ai = el.querySelector('.ai:not([hidden])'); return ai && ai.getBoundingClientRect().top - el.getBoundingClientRect().top; }));
    check('출처 표시의 세로 자리가 화면과 같음', want.some(w => w !== null) && got.length === want.length && want.every((w, n) => w === null ? got[n] === null : got[n] !== null && Math.abs(got[n] - w) <= 1), { got, want });
  };
  const view = async (name, run) => {
    const file = await page.context().newPage(); file.setDefaultTimeout(4000); await file.setViewportSize({ width: 1360, height: 860 });
    file.on('console', m => { if (m.type() === 'error') troubles.push(`${name}: ${m.text()}`); }); file.on('request', r => { if (!r.url().startsWith('file:')) troubles.push(`${name}이 밖으로 보냄: ${r.url()}`); });
    try { await file.goto(`file://${path.join(OUT, `${name}.html`)}`); await file.screenshot({ path: path.join(OUT, `${name}-html.png`), fullPage: true }); await run(file); } finally { await file.close(); }
  };
  const clean = html => {
    for (const [what, word] of Object.entries({ 대화의답: SAID, 대화의질문: '대화에만 있는 질문', 미분류: LOOSE, 확인한AI: 'Claude Code', 폴더경로: '/시험/', 스크립트: '<script', 번호속성: 'data-i', 그룹번호: 'data-g' })) check(`HTML에 없음: ${what}`, !html.includes(word));
    check('HTML에 없음: 글의 번호', !/["'>](?:i[1-6]|j[1-4]|k[12]|g[1-3]|bdeep|c1)["'<]/.test(html.replace(/class="[^"]*"/g, '')));
  };
  const detail = (file, name) => file.locator('.level:visible').getByRole('button', { name: `${name}, 상세 보기`, exact: true });
  const opened = peek => peek.evaluate(el => { const d = el.nextElementSibling; return { shown: getComputedStyle(d).display !== 'none', held: d.matches(':popover-open'), text: d.textContent, under: d.querySelectorAll('li').length }; });

  await step('포스트잇 전체 내보내기', async () => {
    const want = await shapes(), marks = await badges();
    await save('포스트잇', 'md', true);
    check('MD는 들여 쓴 목록임', files['포스트잇.md'].includes('- 숙소 정하기\n  - 역에서 가까운 곳\n    - 3월에는 비가 올까?\n      - 교토에서 이틀')); check('MD에 대화가 섞이지 않음', !files['포스트잇.md'].includes(SAID));
    check('대화는 별도 MD임', files.said && files.said.name === `${TITLE} 대화.md` && files.said.text.includes(SAID), files.said && files.said.name);
    await save('포스트잇', 'html', true); check('HTML 옆에도 대화 MD', files.said && files.said.text.includes(SAID)); clean(files['포스트잇.html']);
    await save('포스트잇', 'png'); check('그림에서 빠진 글을 알림', files.told.includes('보이지 않는 글 10개'), files.told);
    await save('포스트잇', 'pdf');
    await view('포스트잇', async file => {
      await sameShape(file, want); await sameBadges(file, marks);
      const peek = detail(file, '숙소 정하기'), mine = detail(file, '보조 배터리 챙기기');
      await peek.hover({ position: { x: 30, y: 12 } }); let now = await opened(peek); check('올리면 상세 보기가 보임', now.shown && !now.held, now); equal('바로 아래 하위', now.under, 5); check('상위의 길', now.text.includes('여행'), now.text);
      await peek.click({ position: { x: 30, y: 12 } }); await file.mouse.move(5, 5); now = await opened(peek); check('누르면 열린 채로 있음', now.shown && now.held, now); await file.screenshot({ path: path.join(OUT, '포스트잇-html-상세.png') });
      await file.keyboard.press('Escape'); check('Esc로 닫힘', !(await opened(peek)).shown);
      await mine.hover({ position: { x: 30, y: 12 } }); now = await opened(mine); check('가져온 글의 출처', ['AI 제안', '지난 상담 기록', '발화 3'].every(word => now.text.includes(word)), now.text);
      await file.locator('.level:visible').getByRole('link', { name: '숙소 정하기, 하위 글 보기', exact: true }).click(); await file.waitForTimeout(100);
      equal('한 단계만 보임', await file.locator('.level:visible').count(), 1); equal('개수를 누르면 그 단계로 감', await file.locator('.level:visible .crumbs').textContent(), '전체›여행›숙소 정하기'); equal('그 단계의 포스트잇', await file.locator('.level:visible .card').count(), 5); await file.screenshot({ path: path.join(OUT, '포스트잇-html-단계.png') });
      await file.locator('.level:visible .crumbs a').first().click(); await file.waitForTimeout(100); check('길로 돌아옴', await file.locator('.level.first').isVisible() && await file.locator('.level:visible').count() === 1);
    });
  });
  await step('들어간 단계 내보내기', async () => {
    await el('i2').locator('.more').click(); await settle(); await fitAll(); await shot('15-내보낼 단계');
    const want = await shapes(), marks = await badges();
    await save('단계', 'html'); clean(files['단계.html']); for (const word of ['짐은 가볍게', '여권 사본', '항공권', '>여행<', '「여행」']) check(`위의 글이 없음: ${word}`, !files['단계.html'].includes(word)); check('단계 밖의 글을 알림', files.told.includes('단계 밖의 글'), files.told);
    await save('단계', 'png'); await save('단계', 'pdf');
    await view('단계', async file => { await sameShape(file, want); await sameBadges(file, marks); });
  });
  await step('마인드맵 내보내기', async () => {
    await page.locator('#mMap').click(); await settle(); await fitAll(); await shot('16-내보낼 마인드맵');
    const want = await shapes(), marks = await badges();
    await save('마인드맵', 'html'); clean(files['마인드맵.html']); check('접힌 글을 알림', files.told.includes('접힌 글 4개'), files.told);
    await save('마인드맵', 'png'); await save('마인드맵', 'pdf');
    await view('마인드맵', async file => {
      await sameShape(file, want); await sameBadges(file, marks);
      const peek = detail(file, '역에서 가까운 곳'); await peek.click(); const now = await opened(peek);
      equal('접힌 글이 상세 보기에 있음', now.under, 4); check('가장 깊은 글까지', now.text.includes('우산'), now.text); await file.screenshot({ path: path.join(OUT, '마인드맵-html-상세.png') });
      for (const name of ['역에서 가까운 곳', '손가방 하나']) {
        await file.keyboard.press('Escape'); const right = detail(file, name); await right.click();
        const [a, b] = await right.evaluate(el => [el, el.nextElementSibling].map(o => { const { left, top, right, bottom } = o.getBoundingClientRect(); return { left, top, right, bottom }; }));
        check(`오른쪽 가지의 상세 보기가 글을 덮지 않음: ${name}`, (await opened(right)).held && (a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top), { a, b });
      }
    });
  });
  at.step = '전체';
  equal('AI를 부르지 않음', standin.log.filter(e => ['ask_ai', 'ask_talk', 'make_draft', 'continue_deck', 'run_digest', 'imagine', 'remember'].includes(e.command)).length, 0);
  equal('명령이 실패하지 않음', standin.log.filter(e => e.error).map(e => [e.command, e.error]), []);
  equal('오류와 경고가 없음', troubles, []);
  await close(); report(OUT, standin, results, troubles, began);
  if (results.some(r => !r.ok)) process.exitCode = 1;
}
flow().catch(e => { console.error(e); process.exitCode = 1; });
