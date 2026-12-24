'use strict';
/* 내보내기. app.js의 상태와 배치를 읽기만 한다. */

/* ---------- MD와 HTML ---------- */
// 아직 묶지 않은 글도 빠뜨리지 않는다.
const sections = () => state.pending.length ? [...state.groups, { name: '미분류', items: state.pending }] : state.groups;

// 글자가 MD의 문법이나 HTML 태그로 읽히지 않게 한다. 낱말 안의 _는 문법이 아니므로 주소가 깨지지 않게 둔다.
function mdText(s) {
  const inWord = (text, at) => /[\p{L}\p{N}]/u.test(text[at - 1] || '') && /[\p{L}\p{N}]/u.test(text[at + 1] || '');
  return s.replace(/\s+/g, ' ').trim().replace(/&(?=#?\w+;)/g, '&amp;')
    .replace(/[\\`*[\]~]/g, '\\$&').replace(/</g, '&lt;')
    .replace(/_/g, (c, at, text) => inWord(text, at) ? c : '\\_')
    .replace(/^[#+\-=>]|#+$/g, '\\$&').replace(/^(\d+)([.)])/, '$1\\$2');
}
// 가져온 대화의 글은 누가 한 말인지와 원문의 위치를 함께 적는다.
const originOf = ({ imported }) => imported ? `가져온 대화의 ${SPOKEN[imported.who]}, ${imported.name}, ${imported.places.join(', ')}` : '';
function toMd() {
  const blocks = [`# ${mdText(state.title)}`];
  for (const { name, items } of sections()) blocks.push(`## ${mdText(name)}`, items.map(i => `- ${mdText(i.text)}${i.imported ? ` (${mdText(originOf(i))})` : ''}`).join('\n'));
  return blocks.join('\n\n') + '\n';
}
// 대화는 언제나 보드와 다른 파일에 적는다.
function toTalkMd() {
  const turns = talk.turns.flatMap(t => [`## ${mdText(t.ask.question)}`, t.answer.split(/\r?\n/).map(mdText).join('  \n')]);
  return [`# ${mdText(state.title)}: 대화`, ...turns].join('\n\n') + '\n';
}

const esc = s => s.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const HTML_STYLE = 'body{max-width:960px;margin:48px auto;padding:0 24px;font:16px/1.6 "Apple SD Gothic Neo","Malgun Gothic",sans-serif;color:#1e272b;word-break:keep-all;overflow-wrap:anywhere}main{columns:260px;column-gap:24px;margin-bottom:40px}section{break-inside:avoid;margin:0 0 24px;padding:16px 18px;background:#f3f1ea}h2{margin:0 0 8px;font-size:18px}ul{margin:0;padding-left:20px}';
function toHtml() {
  const board = sections().map(({ name, items }) => `<section><h2>${esc(name)}</h2><ul>${items.map(i => `<li>${esc(i.text)}${i.imported ? ` <small>(${esc(originOf(i))})</small>` : ''}</li>`).join('')}</ul></section>`).join('\n');
  return `<!doctype html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(state.title)}</title>
<style>${HTML_STYLE}</style>
</head>
<body>
<h1>${esc(state.title)}</h1>
<main>
${board}
</main>
</body>
</html>
`;
}

/* ---------- 보드를 그림으로 ----------
   화면을 찍는 기능은 맥과 윈도우가 다르고 창 밖은 찍지 못한다. 그래서 화면 엔진이 계산한 자리와 색을 읽어 캔버스에 그린다.
   색, 글꼴, 모서리는 스킨을 그대로 따른다. 벽의 무늬는 %로 적은 타원 그러데이션과 위아래 그러데이션만,
   그림자는 상자보다 커지지 않는 것만 그릴 수 있다. */
const EDGE = 48;
const MAX_SIDE = 16000, MAX_PIXELS = 6e7;  // 화면 엔진의 캔버스 한도보다 작게 잡은 값
const byComma = s => s.split(/,(?![^(]*\))/).map(part => part.trim());
const numbers = s => (s.match(/-?[\d.]+/g) || []).map(Number);

function paintBoard() {
  const b = bounds(), w = b.w + EDGE * 2, h = b.h + EDGE * 2;
  const k = Math.min(2, MAX_SIDE / w, MAX_SIDE / h, Math.sqrt(MAX_PIXELS / (w * h)));
  const canvas = make('canvas'), ctx = canvas.getContext('2d');
  canvas.width = Math.round(w * k); canvas.height = Math.round(h * k);
  ctx.scale(k, k);
  paintWall(ctx, w, h);
  ctx.translate(EDGE - b.x, EDGE - b.y);

  // 화면의 확대와 움직임, 마우스가 올라간 표시가 섞이지 않도록 보이지 않는 사본을 만들어 잰다.
  const stage = make('div', 'world'); stage.style.visibility = 'hidden';
  const copy = (el, id) => { const c = el.cloneNode(true), p = pos.get(id); place(c, p); c.style.height = p.h + 'px'; stage.append(c); return c; };
  const root = isMap() && copy($('root'), 'root');
  const groups = state.groups.map(g => ({ el: copy(els.get(g.id), g.id), items: g.items.map(i => copy(els.get(i.id), i.id)) }));
  board.append(stage);
  try {
    const o = stage.getBoundingClientRect(), pen = { ctx, k, at: r => ({ x: r.left - o.left, y: r.top - o.top, w: r.width, h: r.height }) };
    if (root) { paths.forEach(p => paintShape(ctx, p)); paintBox(pen, root); paintText(pen, root); }
    for (const { el, items } of groups) {
      paintBox(pen, el); paintText(pen, el.querySelector('.g-title'));
      for (const item of items) {
        const badge = item.querySelector('.ai');
        paintBox(pen, item); paintIcon(pen, item.querySelector('.kind')); paintText(pen, item.querySelector('.txt'));
        if (!badge.hidden) { paintBox(pen, badge); paintText(pen, badge); }
      }
    }
  } finally { stage.remove(); }
  return { canvas, w, h };
}
function paintWall(ctx, w, h) {
  const cs = getComputedStyle(board);
  ctx.fillStyle = cs.backgroundColor; ctx.fillRect(0, 0, w, h);
  // 먼저 적은 무늬가 위에 온다.
  for (const [, shape, inner] of [...cs.backgroundImage.matchAll(/(radial|linear)-gradient\(((?:[^()]|\([^()]*\))*)\)/g)].reverse()) {
    const stops = byComma(inner);
    let paint;
    ctx.save();
    if (shape === 'radial') {
      const [rx, ry, cx, cy] = numbers(stops.shift()).map(n => n / 100);
      ctx.translate(cx * w, cy * h); ctx.scale(rx * w, ry * h);
      paint = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    } else paint = ctx.createLinearGradient(0, 0, 0, h);
    stops.forEach((stop, n) => {
      const [, color, at] = stop.match(/^(.*?)(?:\s+([\d.]+)(?:%|px))?$/);
      paint.addColorStop(at === undefined ? n / (stops.length - 1) : at / 100, color);
    });
    ctx.fillStyle = paint;
    // 늘인 좌표에서 벽 전체를 덮도록 칠할 자리를 되돌려 구한다.
    const m = ctx.getTransform().inverse(), all = ctx.canvas, a = m.transformPoint({ x: 0, y: 0 }), z = m.transformPoint({ x: all.width, y: all.height });
    ctx.fillRect(a.x, a.y, z.x - a.x, z.y - a.y);
    ctx.restore();
  }
}
function paintBox({ ctx, k, at }, el) {
  const cs = getComputedStyle(el), { x, y, w, h } = at(el.getBoundingClientRect());
  const radius = Math.min(parseFloat(cs.borderTopLeftRadius), w / 2, h / 2), line = parseFloat(cs.borderTopWidth);
  const outline = inset => { ctx.beginPath(); ctx.roundRect(x + inset, y + inset, w - inset * 2, h - inset * 2, Math.max(0, radius - inset)); };
  ctx.fillStyle = cs.backgroundColor;
  if (cs.boxShadow !== 'none') {
    for (const shadow of byComma(cs.boxShadow).reverse()) {
      const color = shadow.match(/[a-z]+\([^)]*\)/)[0], [dx, dy, blur, spread] = numbers(shadow.replace(color, ''));
      ctx.save();
      // 캔버스의 그림자는 확대를 따르지 않는다.
      Object.assign(ctx, { shadowColor: color, shadowOffsetX: dx * k, shadowOffsetY: dy * k, shadowBlur: blur * k });
      outline(-spread); ctx.fill(); ctx.restore();
    }
  }
  outline(0); ctx.fill();
  if (line) { outline(line / 2); ctx.strokeStyle = cs.borderTopColor; ctx.lineWidth = line; ctx.stroke(); }
}
function paintText({ ctx, at }, el) {
  const cs = getComputedStyle(el), lines = linesOf(el.firstChild);
  ctx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`; ctx.fillStyle = cs.color;
  // 화면에서 …로 줄인 이름은 그림에서도 줄인다.
  if (cs.textOverflow === 'ellipsis' && el.scrollWidth > el.clientWidth) {
    const text = [...lines[0].text];
    while (text.length && ctx.measureText(text.join('') + '…').width > el.clientWidth) text.pop();
    lines[0].text = text.join('') + '…';
  }
  const { fontBoundingBoxAscent: up, fontBoundingBoxDescent: down } = ctx.measureText('가');
  for (const { text, rect } of lines) { const { x, y, h } = at(rect); ctx.fillText(text, x, y + (h - up - down) / 2 + up); }
}
// 화면 엔진이 줄을 바꾼 곳을 글자의 자리로 알아낸다.
function linesOf(node) {
  const lines = [], range = document.createRange();
  let n = 0;
  for (const c of node.data) {
    range.setStart(node, n); range.setEnd(node, n += c.length);
    const rect = [...range.getClientRects()].pop(), last = lines[lines.length - 1];
    if (last && (!rect || !rect.width || rect.top < last.rect.top + last.rect.height / 2)) last.text += c;
    else if (rect) lines.push({ text: c, rect });
  }
  return lines;
}
function paintIcon({ ctx, at }, svg) {
  const { x, y, w } = at(svg.getBoundingClientRect());
  ctx.save(); ctx.translate(x, y); ctx.scale(w / 16, w / 16); ctx.lineCap = ctx.lineJoin = 'round';
  for (const shape of svg.children) paintShape(ctx, shape);
  ctx.restore();
}
function paintShape(ctx, shape) {
  const cs = getComputedStyle(shape), path = new Path2D(shape.getAttribute('d') || ''), number = name => Number(shape.getAttribute(name));
  const color = c => /^currentcolor$/i.test(c) ? cs.color : c;
  if (shape.tagName === 'circle') path.arc(number('cx'), number('cy'), number('r'), 0, Math.PI * 2);
  if (cs.fill !== 'none') { ctx.fillStyle = color(cs.fill); ctx.fill(path); }
  if (cs.stroke !== 'none') { ctx.strokeStyle = color(cs.stroke); ctx.lineWidth = parseFloat(cs.strokeWidth); ctx.stroke(path); }
}

/* ---------- PNG와 PDF ---------- */
async function encode(canvas, type) {
  const blob = await new Promise(done => canvas.toBlob(done, type, .95));
  if (!blob) throw new Error('보드가 너무 커서 그림으로 만들지 못했습니다.');
  return new Uint8Array(await blob.arrayBuffer());
}
const toPng = () => encode(paintBoard().canvas, 'image/png');
// 보드 크기의 한 쪽짜리 PDF에 그림을 담는다.
async function toPdf() {
  const { canvas, w, h } = paintBoard(), image = await encode(canvas, 'image/jpeg');
  // PDF의 한 쪽은 14400을 넘을 수 없다.
  const unit = Math.min(.75, 14400 / w, 14400 / h), size = [w, h].map(n => (n * unit).toFixed(2)).join(' ');
  const draw = `q ${size.replace(' ', ' 0 0 ')} 0 0 cm /Board Do Q`;
  const objects = [
    ['<< /Type /Catalog /Pages 2 0 R >>'],
    ['<< /Type /Pages /Kids [3 0 R] /Count 1 >>'],
    [`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${size}] /Resources << /XObject << /Board 5 0 R >> >> /Contents 4 0 R >>`],
    [`<< /Length ${draw.length} >>\nstream\n${draw}\nendstream`],
    [`<< /Type /XObject /Subtype /Image /Width ${canvas.width} /Height ${canvas.height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${image.length} >>\nstream\n`, image, '\nendstream'],
  ];
  const parts = [], starts = [], text = new TextEncoder();
  let length = 0;
  const add = part => { const bytes = typeof part === 'string' ? text.encode(part) : part; parts.push(bytes); length += bytes.length; };
  add('%PDF-1.4\n%한글\n');  // 둘째 줄의 한글은 글이 아닌 바이트가 든 파일임을 알린다.
  objects.forEach((body, n) => { starts.push(length); add(`${n + 1} 0 obj\n`); body.forEach(add); add('\nendobj\n'); });
  const table = length, row = start => `${String(start).padStart(10, '0')} 00000 n \n`;
  add(`xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${starts.map(row).join('')}trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${table}\n%%EOF\n`);
  return new Uint8Array(await new Blob(parts).arrayBuffer());
}

/* ---------- 저장 ---------- */
// 윈도우에서 쓸 수 없는 글자와 이름을 바꾼다. 60자면 한글이나 그림 문자여도 파일 이름의 한도를 넘지 않는다.
function fileName(title) {
  const plain = title.replace(/[\\/:*?"<>|\u0000-\u001f]/g, ' ').replace(/\s+/g, ' ');
  const name = [...plain].slice(0, 60).join('').replace(/^[. ]+|[. ]+$/g, '') || '이름 없는 보드';
  return /^(con|prn|aux|nul|com\d|lpt\d)(\.|$)/i.test(name) ? `_${name}` : name;
}
const bytesOf = text => new TextEncoder().encode(text);
const MAKERS = { md: () => bytesOf(toMd()), html: () => bytesOf(toHtml()), png: toPng, pdf: toPdf };
// 보드를 저장한 뒤에 부른다. 실패해도 보드의 파일은 그대로 두고, 알릴 말을 준다.
async function saveTalk() {
  if (!talk.turns.length) return '나눈 대화가 없어 대화 파일은 만들지 않았습니다.';
  try { return `대화는 따로 저장했습니다. ${await invoke('write_talk', bytesOf(toTalkMd()))}`; } catch (e) { return `보드만 저장했고, 대화는 저장하지 못했습니다. ${e.message || e}`; }
}
async function exportAs(kind) {
  closePops();
  const withTalk = $('withTalk').checked, picture = kind === 'png' || kind === 'pdf';
  if (picture && !state.groups.length) return say('보드에 묶은 글이 없어 그림으로 만들 것이 없습니다');
  try {
    if (withTalk) await loadEarlier(true);
    if (withTalk && talk.earlier) return;  // 앞의 문답을 읽지 못했고, 까닭은 loadEarlier가 알렸다
    if (!await invoke('pick_export', { name: fileName(state.title), kind })) return;
    const left = picture ? state.pending.length : 0, path = await invoke('write_export', await MAKERS[kind]());
    say([`저장했습니다. ${path}`, left && `아직 묶지 않은 글 ${left}개는 넣지 않았습니다.`, withTalk && await saveTalk()].filter(Boolean).join(' '), withTalk ? 12000 : 8000);
  } catch (e) { say(`내보내지 못했습니다. ${e.message || e}`, 15000); }
}
document.querySelectorAll('[data-x]').forEach(b => { b.onclick = () => exportAs(b.dataset.x); });
