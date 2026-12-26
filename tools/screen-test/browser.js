'use strict';
// 화면 시험들이 함께 쓰는 것. 앱의 화면(ui/)을 고치지 않고 보이지 않는 WebKit에서 열고, 화면 안에서 재고, 맞고 틀린 것을 적는다.
const fs = require('fs'), http = require('http'), path = require('path');
const { ROOT, read } = require('./standin');
const { webkit } = require(process.env.PLAYWRIGHT_CORE || 'playwright-core');
const CSP = JSON.parse(read('src-tauri/tauri.conf.json')).app.security.csp;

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
  // 앱이 화면을 부르는 통로. 시험이 window.__channels의 onmessage를 불러 앱이 알린 것처럼 한다.
  window.__channels = {};
  class Channel { toJSON() { return null; } }
  window.__TAURI__ = { core: { Channel, invoke: async (command, args) => {
    for (const value of Object.values(args || {})) if (value instanceof Channel) window.__channels[command] = value;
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
async function open(standin, files, troubles, out) {
  const server = await serve(files), browser = await webkit.launch({ headless: true });
  const page = await (await browser.newContext({ viewport: { width: 1360, height: 860 }, locale: 'ko-KR' })).newPage();
  page.setDefaultTimeout(4000);
  // Playwright는 그림을 찍을 때 빈 스타일을 넣어 CSP에 걸린다. 찍는 동안의 그 알림만 거른다.
  let shooting = false;
  const note = line => { if (!(shooting && /style-src-elem inline|Refused to apply a stylesheet/.test(line))) troubles.push(line); };
  const shot = async name => { shooting = true; await page.screenshot({ path: path.join(out, `${name}.png`), caret: 'initial', animations: 'allow' }); await page.waitForTimeout(30); shooting = false; };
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
async function blocked(roots) {
  // 스크롤한 바로 뒤에는 붙어 있는 머리와 발의 자리가 옛것일 수 있어, 그려진 뒤에 잰다.
  const drawn = () => new Promise(done => requestAnimationFrame(() => setTimeout(done)));
  const found = [];
  await drawn();
  for (const root of document.querySelectorAll(roots)) {
    if (!root.getClientRects().length) continue;
    if (root.scrollWidth > root.clientWidth + 1) found.push(`${root.id || root.className}: 옆으로 ${root.scrollWidth - root.clientWidth}px 넘침`);
    const top = root.scrollTop, middle = el => { const r = el.getBoundingClientRect(), box = root.getBoundingClientRect(); return r.top + r.height / 2 - box.top - box.height / 2; };
    for (const el of root.querySelectorAll('button,input,select,textarea,summary')) {
      // 접힌 details 안의 단추는 자리가 있어도 그려지지 않으므로 checkVisibility로 가린다.
      if (!el.checkVisibility() || getComputedStyle(el).visibility === 'hidden') continue;
      if (root.scrollHeight > root.clientHeight) { const was = root.scrollTop; root.scrollTop += middle(el); if (root.scrollTop !== was) await drawn(); }
      const r = el.getBoundingClientRect(), name = el.getAttribute('aria-label') || el.textContent.trim() || el.type, hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      if (r.left < 0 || r.right > innerWidth + .5 || r.top < 0 || r.bottom > innerHeight + .5) found.push(`「${name.slice(0, 30)}」 화면 밖 ${[r.left, r.top, r.right, r.bottom].map(Math.round)}`);
      else if (!hit || !(el.contains(hit) || hit.contains(el) && hit.tagName === 'LABEL')) found.push(`「${name.slice(0, 30)}」 가려짐: ${hit && (hit.id || hit.getAttribute('class') || hit.tagName)}`);
      if (el.tagName === 'BUTTON' && el.scrollWidth > el.clientWidth + 1) found.push(`「${name.slice(0, 30)}」 글이 잘림`);
    }
    root.scrollTop = top;
  }
  return found;
}

/* ---------- 흐름에서 쓰는 손잡이 ---------- */
// at.step은 지금 보는 단계의 이름이다. 맞고 틀린 것은 results에 쌓인다.
function bench(page, standin, results) {
  const at = { step: '' };
  const check = (name, ok, detail = '') => { results.push({ step: at.step, name, ok: !!ok, detail: ok ? '' : typeof detail === 'string' ? detail : JSON.stringify(detail) }); };
  const equal = (name, got, want) => check(name, JSON.stringify(got) === JSON.stringify(want), { got, want });
  const until = async (what, test) => { for (const end = Date.now() + 4000; ;) { const v = await test(); if (v) return v; if (Date.now() > end) throw new Error(`기다리다 멈춤: ${what}`); await page.waitForTimeout(40); } };
  const sheet = page.locator('#sheet'), press = (name, within = sheet) => within.getByRole('button', { name, exact: true }).click();
  const title = name => sheet.getByRole('heading', { name, exact: true, level: 2 }).waitFor();
  const calls = name => standin.log.filter(e => e.command === name), last = name => calls(name).at(-1);
  const texts = async locator => (await locator.allTextContents()).map(s => s.trim());
  const closeSheet = async () => { if (await sheet.isVisible()) await press('닫기'); };
  return { at, check, equal, until, sheet, press, title, calls, last, texts, closeSheet };
}
function report(out, standin, results, troubles, began) {
  const seconds = (Date.now() - began) / 1000;
  fs.writeFileSync(path.join(out, 'requests.json'), JSON.stringify(standin.log, null, 1));
  fs.writeFileSync(path.join(out, 'result.json'), JSON.stringify({ seconds, results, troubles }, null, 1));
  for (const r of results) console.log(`${r.ok ? '맞음' : '다름'}  ${r.step} | ${r.name}${r.ok ? '' : `\n      ${r.detail.slice(0, 1200)}`}`);
  console.log(`${results.filter(r => r.ok).length}/${results.length}, ${seconds.toFixed(1)}초`);
}
module.exports = { open, uiFile, lowContrast, blocked, bench, report };
