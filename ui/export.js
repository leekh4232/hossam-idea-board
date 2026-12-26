'use strict';
/* 내보내기. app.js의 상태와 배치를 읽기만 한다. */

/* ---------- MD ---------- */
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
  for (const { name, items } of sections()) blocks.push(`## ${mdText(name)}`, items.map(i => `${'  '.repeat(i.depth)}- ${mdText(i.text)}${i.imported ? ` (${mdText(originOf(i))})` : ''}`).join('\n'));
  return blocks.join('\n\n') + '\n';
}
// 대화는 언제나 보드와 다른 파일에 적는다.
function toTalkMd() {
  const turns = talk.turns.flatMap(t => [`## ${mdText(t.ask.question)}`, t.answer.split(/\r?\n/).map(mdText).join('  \n')]);
  return [`# ${mdText(state.title)}: 대화`, ...turns].join('\n\n') + '\n';
}

/* ---------- 보드의 사본 ----------
   화면을 찍는 기능은 맥과 윈도우가 다르고 창 밖은 찍지 못한다. 그래서 화면을 그리는 함수로 사본을 만들어, HTML에는 그대로 담고 그림은 거기에서 자리와 색을 읽어 그린다.
   색, 글꼴, 모서리는 스킨을 그대로 따른다. 그림에는 벽의 무늬를 %로 적은 타원 그러데이션과 위아래 그러데이션만,
   그림자를 상자보다 커지지 않는 것만 그릴 수 있다. */
const EDGE = 48;
// 확대와 움직임, 마우스가 올라간 표시가 섞이지 않는 보이지 않는 사본. 다 쓰면 el을 지운다.
// level은 포스트잇에서 들어간 자리다. 화면은 그대로 두고 배치만 잠시 바꿨다가 되돌린다.
function openStage(level = entered) {
  const back = entered;
  entered = level; layout();
  try { return copyBoard(); } finally { entered = back; layout(); }
}
function copyBoard() {
  const b = bounds(), el = make('div', 'world'), boxes = [];
  Object.assign(el.style, { visibility: 'hidden', transform: `translate(${EDGE - b.x}px,${EDGE - b.y}px)` });
  const put = (c, p, box) => { place(c, p); c.style.height = p.h + 'px'; el.append(c); boxes.push({ el: c, p, ...box }); };
  if (isMap()) {
    const lines = linksEl.cloneNode(true); lines.removeAttribute('id'); el.append(lines);
    const root = $('root').cloneNode(true); root.removeAttribute('id'); put(root, pos.get('root'), { root: true });
  }
  for (const box of shown) {
    const c = box.i ? makeItem(box.i) : makeGroup(box.g);
    dress(c, box); if (!box.more) c.querySelector('.more').remove();
    put(c, pos.get(box.id), box);
  }
  board.append(el);
  return { el, boxes, w: b.w + EDGE * 2, h: b.h + EDGE * 2, left: EDGE - b.x, top: EDGE - b.y };
}

/* ---------- HTML ----------
   사본과 앱의 스타일을 그대로 담은 파일 하나. 스크립트를 넣지 않고 실행도 막아, 보드의 글이 코드로 읽히는 실수가 생겨도 실행되지 않는다.
   상세 보기는 popover로 연다. Safari 17, Chrome 114, Firefox 125보다 앞선 브라우저에서는 마우스를 올릴 때만 보인다. */
const esc = s => s.replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const HTML_STYLE = `
html{-webkit-text-size-adjust:100%;text-size-adjust:100%}
html,body{height:auto}
body{display:block;overflow:auto}
*{transition:none!important}
.app{display:block;width:max-content;min-width:100%}
.board{min-width:100%;min-height:100vh;overflow:visible;cursor:default;touch-action:auto}
.world *{cursor:default}
.item .ai{overflow:visible}
.level{display:none}
.level:target,.level.first{display:block}
.level:target~.first{display:none}
.crumbs a{flex:0 1 auto;min-width:0;max-width:200px;padding:0 8px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;line-height:28px;color:inherit}
.peek{position:absolute;padding:0;border:0;background:transparent}
.detail{display:none;position:fixed;inset:16px 16px auto auto;z-index:1;width:min(380px,calc(100vw - 32px));height:auto;max-height:calc(100vh - 32px);margin:0;padding:18px 20px;overflow:auto;border:1px solid var(--chrome-line);border-radius:10px;background:var(--chrome);color:var(--chrome-ink);user-select:text;-webkit-user-select:text}
.detail.flip{inset:16px auto auto 16px}
.detail h2{margin:0 0 10px;font-size:17px;line-height:26px}
.detail p,.detail ul{margin:0 0 8px;color:var(--chrome-sub)}
.detail ul{padding-left:20px}
.detail button{padding:5px 12px;border:1px solid var(--chrome-line);border-radius:7px;background:var(--chrome-2)}
.detail:popover-open{display:block}
@media (hover:hover){.peek:hover+.detail{display:block}.peek:hover+.detail:not(:popover-open){pointer-events:none}}
@media (max-width:640px){.detail,.detail.flip{inset:auto 8px 8px 8px;width:auto;max-height:60vh}}`;
// 글꼴이 다른 컴퓨터에서도 글이 상자 밑으로 넘치지 않게, 화면에서 줄이 바뀐 곳을 그대로 굳힌다.
function freezeLines(el) {
  const lines = linesOf(el.firstChild);
  el.replaceChildren(...lines.flatMap(({ text }, n) => n ? [make('br'), text] : [text])); el.style.whiteSpace = 'nowrap';
}
// 글꼴의 너비가 조금 달라도 표시가 다음 줄로 넘어가 아래 글을 덮지 않게, 글과 표시와 개수가 놓인 줄도 굳힌다.
function freezeItem(el) {
  const parts = [...el.querySelectorAll('.txt, .ai, .more')].filter(part => !part.hidden && getComputedStyle(part).position === 'static').map(part => ({ part, rect: [...part.getClientRects()].pop() }));
  parts.forEach(({ part, rect }, n) => { if (n && rect.top + rect.height / 2 > parts[n - 1].rect.bottom) part.before(make('br')); });
  el.style.whiteSpace = 'nowrap';
}
// 넘침을 감춘 span은 단추와 달리 아래 끝이 글줄에 맞춰져 표시가 위로 올라간다. 파일에서는 넘침을 감추지 않으므로 넘치는 글을 미리 줄인다.
function freezeBadge(el) {
  const text = [...el.textContent];
  while (text.length && el.scrollWidth > el.clientWidth) { text.pop(); el.textContent = text.join('') + '…'; }
}
// 상세 보기에 담는 것은 여기에 적은 것뿐이다. 대화, 자료의 원문, 앱 안의 번호를 넣지 않는다.
// above: 담아도 되는 상위의 이름들. 접힌 가지이면 화면에 보이지 않는 하위까지 모두 적는다.
function detailEl({ g, i, more }, id, above) {
  const el = make('div', 'detail'), list = make('ul'), close = make('button', '', '닫기'), n = i ? atOf(g.items, i.id) : -1;
  const under = isMap() && more ? g.items.slice(n + 1, i ? endOf(g.items, n) : g.items.length) : kidsOf(g, i).map(kid => kid.i);
  el.id = id; el.setAttribute('popover', '');
  close.type = 'button'; close.setAttribute('popovertarget', id); close.setAttribute('popovertargetaction', 'hide');
  el.append(make('h2', '', i ? i.text : g.name));
  if (above.length) el.append(make('p', '', above.join(' › ')));
  if (i) el.append(make('p', '', i.imported ? originOf(i) : i.ai ? 'AI가 정리한 글' : '직접 적은 글'));
  list.append(...under.map(o => { const li = make('li', '', o.text); li.style.marginLeft = `${(o.depth - under[0].depth) * 16}px`; return li; }));
  if (under.length) el.append(list);
  el.append(close);
  return el;
}
// HTML에 담을 단계. 지금 단계와 그 아래의 하위가 있는 글이다. 마인드맵은 한 장이다.
function levelsBelow() {
  const at = levelAt();
  if (isMap()) return [null];
  const inside = g => !at || at.g === g, first = at && at.i ? atOf(at.g.items, at.i.id) : -1, last = at && at.i ? endOf(at.g.items, first) : Infinity;
  const below = state.groups.filter(inside).flatMap(({ id, items }) => [
    ...(!at && items.some(i => i.depth) ? [id] : []),
    ...items.filter((i, n) => n > first && n < last && endOf(items, n) > n + 1).map(i => i.id),
  ]);
  return [at ? entered : null, ...below];
}
// 상세 보기는 오른쪽 위에 뜬다. 오른쪽 절반의 글이면 왼쪽에 띄우되, 왼쪽에 뜬 것(16 + 380px)이 그 글을 덮으면 그대로 둔다.
const flips = (x, w, boardW) => x + w / 2 > boardW / 2 && x > 396;
// 단계 하나. 글을 덮는 투명한 단추가 상세 보기를 열고, 개수를 덮는 링크가 그 글의 단계로 간다.
function levelHtml(level, links, floor) {
  const s = openStage(level), over = make('div'), page = links.get(level);
  try {
    s.el.querySelectorAll('.txt').forEach(freezeLines); s.el.querySelectorAll('.ai').forEach(freezeBadge); s.el.querySelectorAll('.item').forEach(freezeItem);
    s.el.querySelectorAll('.del, .g-act').forEach(el => el.remove());
    s.el.querySelectorAll('button').forEach(el => el.replaceWith(Object.assign(make('span', el.className, el.textContent), { hidden: el.hidden })));
    // 앱 안의 번호와 편집할 때 쓰는 속성을 뺀다.
    for (const el of s.el.querySelectorAll('*')) for (const name of el.getAttributeNames()) if (/^(data-.*|aria-label|role|tabindex|title|contenteditable)$/.test(name)) el.removeAttribute(name);
    const cover = (el, { x, y, w, h }) => { Object.assign(el.style, { left: `${x}px`, top: `${y}px`, width: `${w}px`, height: `${h}px` }); return el; };
    const o = s.el.getBoundingClientRect();
    s.boxes.forEach((box, n) => {
      if (box.root) return;
      const peek = make('button', 'peek'), id = `${page}-${n}`, name = box.i ? box.i.text : box.g.name, { w, h } = box.p, x = box.p.x + s.left, y = box.p.y + s.top;
      const detail = detailEl(box, id, trailTo(box).slice(Math.max(floor, 1), -1).map(step => step.name));
      detail.classList.toggle('flip', flips(x, w, s.w));
      peek.type = 'button'; peek.setAttribute('popovertarget', id); peek.setAttribute('aria-label', `${name}, 상세 보기`);
      over.append(cover(peek, { x, y, w, h }), detail);
      if (isMap() || !box.more) return;
      const link = make('a', 'peek'), r = box.el.querySelector('.more').getBoundingClientRect();
      link.href = `#${links.get(box.id)}`; link.setAttribute('aria-label', `${name}, 하위 글 보기`);
      over.append(cover(link, { x: r.left - o.left + s.left, y: r.top - o.top + s.top, w: r.width, h: r.height }));
    });
    const trail = level ? trailTo({ g: s.boxes[0].g, i: allItems().find(i => i.id === level) }).slice(floor) : [];
    if (trail.length > 1) {
      const way = make('nav', 'crumbs');
      way.append(...trail.flatMap((step, n) => {
        const a = make('a', '', step.name); a.href = `#${links.get(step.id)}`; a.title = step.name;
        return n ? [make('span', '', '›'), a] : [a];
      }));
      over.append(way);
    }
    s.el.style.visibility = '';
    return `<section class="board level${page === 'l0' ? ' first' : ''}" id="${page}" style="width:${s.w}px;height:${s.h}px">\n${s.el.outerHTML}\n${over.innerHTML}\n</section>`;
  } finally { s.el.remove(); }
}
function toHtml() {
  const levels = levelsBelow(), at = levelAt(), links = new Map(levels.map((level, n) => [level, `l${n}`]));
  // 들어간 자리에서 내보내면 그보다 위의 글은 길에도 적지 않는다.
  const floor = at ? trailTo(at).length - 1 : 0;
  // 처음 보일 단계를 맨 뒤에 두어, 다른 단계로 가면 스타일만으로 감춘다.
  const pages = [...levels].reverse().map(level => levelHtml(level, links, floor));
  const css = [...document.styleSheets].flatMap(sheet => [...sheet.cssRules]).map(rule => rule.cssText).join('\n');
  return `<!doctype html>
<html lang="ko">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(state.title)}</title>
<style>${css}${HTML_STYLE}</style>
</head>
<body>
<main class="app" data-skin="${esc(conf.skin)}" data-mode="${conf.view}">
${pages.join('\n')}
</main>
</body>
</html>
`;
}

/* ---------- 그림 ---------- */
const MAX_SIDE = 16000, MAX_PIXELS = 6e7;  // 화면 엔진의 캔버스 한도보다 작게 잡은 값
const byComma = s => s.split(/,(?![^(]*\))/).map(part => part.trim());
const numbers = s => (s.match(/-?[\d.]+/g) || []).map(Number);

// 사본에서 part의 자리만 k배로 그린다.
function paint(s, k, part) {
  const canvas = make('canvas'), ctx = canvas.getContext('2d'), o = s.el.getBoundingClientRect();
  canvas.width = Math.round(part.w * k); canvas.height = Math.round(part.h * k);
  ctx.scale(k, k); ctx.translate(-part.x, -part.y);
  paintWall(ctx, s.w, s.h);
  ctx.translate(s.left, s.top);
  const pen = { ctx, k, at: r => ({ x: r.left - o.left, y: r.top - o.top, w: r.width, h: r.height }) };
  s.el.querySelectorAll('.links path').forEach(p => paintShape(ctx, p));
  for (const { el, root, i, more } of s.boxes) {
    paintBox(pen, el);
    if (root) { paintText(pen, el); continue; }
    if (more) { const count = el.querySelector('.more'); paintBox(pen, count); paintText(pen, count); }
    if (!i) { paintText(pen, el.querySelector('.g-title')); continue; }
    const badge = el.querySelector('.ai');
    paintIcon(pen, el.querySelector('.kind')); paintText(pen, el.querySelector('.txt'));
    if (!badge.hidden) { paintBox(pen, badge); paintText(pen, badge); }
  }
  return canvas;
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
const pngScale = (w, h) => Math.min(2, MAX_SIDE / w, MAX_SIDE / h, Math.sqrt(MAX_PIXELS / (w * h)));
async function toPng() {
  const s = openStage();
  try { return await encode(paint(s, pngScale(s.w, s.h), { x: 0, y: 0, w: s.w, h: s.h }), 'image/png'); } finally { s.el.remove(); }
}
// 큰 보드도 글자가 흐려지지 않게 조각으로 나눠 그린다. 조각 사이에 실금이 보이지 않게 조금 겹친다.
const TILE = 3000, LAP = 2;
async function paintTiles() {
  const s = openStage(), tiles = [];
  try {
    for (let y = 0; y < s.h; y += TILE) for (let x = 0; x < s.w; x += TILE) {
      const part = { x, y, w: Math.min(TILE + LAP, s.w - x), h: Math.min(TILE + LAP, s.h - y) }, canvas = paint(s, 2, part);
      tiles.push({ ...part, width: canvas.width, height: canvas.height, image: await encode(canvas, 'image/jpeg') });
    }
  } finally { s.el.remove(); }
  return { tiles, w: s.w, h: s.h };
}
// 보드 크기의 한 쪽짜리 PDF에 그림 조각을 이어 담는다.
async function toPdf() {
  const { tiles, w, h } = await paintTiles();
  // PDF의 한 쪽은 14400을 넘을 수 없다.
  const unit = Math.min(.75, 14400 / w, 14400 / h), pt = n => (n * unit).toFixed(3);
  const draw = tiles.map((t, n) => `q ${pt(t.w)} 0 0 ${pt(t.h)} ${pt(t.x)} ${pt(h - t.y - t.h)} cm /T${n} Do Q`).join('\n');
  const objects = [
    ['<< /Type /Catalog /Pages 2 0 R >>'],
    ['<< /Type /Pages /Kids [3 0 R] /Count 1 >>'],
    [`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${pt(w)} ${pt(h)}] /Resources << /XObject << ${tiles.map((t, n) => `/T${n} ${n + 5} 0 R`).join(' ')} >> >> /Contents 4 0 R >>`],
    [`<< /Length ${draw.length} >>\nstream\n${draw}\nendstream`],
    ...tiles.map(({ width, height, image }) => [`<< /Type /XObject /Subtype /Image /Width ${width} /Height ${height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${image.length} >>\nstream\n`, image, '\nendstream']),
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
// 화면의 모양을 담는 형식에서 빠졌거나 다른 자리에 담긴 글을 알리는 말.
function hiddenNote(kind) {
  const all = allItems().length, at = levelAt(), hidden = all - shown.filter(b => b.i).length;
  if (kind === 'html') {
    if (isMap()) return hidden && `접힌 글 ${hidden}개는 상세 보기에 담았습니다.`;
    const outside = at ? all - kidsOf(at.g, at.i).reduce((sum, kid) => sum + 1 + kid.count, 0) : 0;
    return outside && `지금 들어간 단계 밖의 글 ${outside}개는 넣지 않았습니다.`;
  }
  return hidden && `지금 화면에 보이지 않는 글 ${hidden}개는 그림에 없습니다. 마인드맵을 모두 펼쳐 내보내면 담깁니다.`;
}
// 보드를 저장한 뒤에 부른다. 실패해도 보드의 파일은 그대로 두고, 알릴 말을 준다.
async function saveTalk() {
  if (!talk.turns.length) return '나눈 대화가 없어 대화 파일은 만들지 않았습니다.';
  try { return `대화는 따로 저장했습니다. ${await invoke('write_talk', bytesOf(toTalkMd()))}`; } catch (e) { return `보드만 저장했고, 대화는 저장하지 못했습니다. ${e.message || e}`; }
}
async function exportAs(kind) {
  closePops();
  const withTalk = $('withTalk').checked, shape = kind !== 'md';  // shape: 화면의 모양을 담는 형식
  if (shape && !shown.length) return say(state.groups.length ? '지금 들어간 단계에 글이 없어 내보낼 모양이 없습니다' : '보드에 묶은 글이 없어 내보낼 모양이 없습니다');
  try {
    if (withTalk) await loadEarlier(true);
    if (withTalk && talk.earlier) return;  // 앞의 문답을 읽지 못했고, 까닭은 loadEarlier가 알렸다
    if (!await invoke('pick_export', { name: fileName(state.title), kind })) return;
    const left = shape ? state.pending.length : 0, note = shape && hiddenNote(kind), b = bounds(), small = kind === 'png' && pngScale(b.w + EDGE * 2, b.h + EDGE * 2) < .7;
    const path = await invoke('write_export', await MAKERS[kind]());
    say([
      `저장했습니다. ${path}`,
      left && `아직 묶지 않은 글 ${left}개는 넣지 않았습니다.`,
      note,
      small && '보드가 커서 글자가 작게 담겼습니다. HTML이나 PDF가 더 잘 읽힙니다.',
      withTalk && await saveTalk(),
    ].filter(Boolean).join(' '), withTalk ? 12000 : 8000);
  } catch (e) { say(`내보내지 못했습니다. ${e.message || e}`, 15000); }
}
document.querySelectorAll('[data-x]').forEach(b => { b.onclick = () => exportAs(b.dataset.x); });
