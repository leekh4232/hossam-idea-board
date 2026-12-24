'use strict';
/* 주제에 등록한 폴더. 목록과 읽기는 src-tauri/src/folder.rs가 하고, 여기에서는 번호로만 가리킨다.
   폴더의 글도 자료와 같은 길로만 보낸다. 사람이 발췌를 골라 보관하고 「보낼 내용 확인」에서 확인해야 한다. */
const FILE_STATE = { new: '더해짐', changed: '바뀜' };
let folders = [];

const isMarkdown = file => /\.(md|markdown)$/i.test(file.path);
const isEntry = file => /(^|\/)slides\.md$/i.test(file.path);
// 이어 쓸 수 있는 슬라이드 파일. Slidev가 기본으로 여는 slides.md를 앞에 둔다.
const decksOf = folder => { const files = folder.files.filter(isMarkdown); return [...files.filter(isEntry), ...files.filter(f => !isEntry(f))]; };
// 파일로 골랐거나 다른 등록 폴더에서 보관한 사본도 같은 파일이면 찾는다.
function keptFrom({ root }, { path }) {
  const slash = root.startsWith('/') ? '/' : '\\', at = [root.endsWith(slash) ? root.slice(0, -1) : root, ...path.split('/')].join(slash);
  return sources.find(s => !s.chat && s.origin.at === at);
}
function putFolder(folder) {
  const at = folders.findIndex(f => f.id === folder.id);
  if (at < 0) folders.push(folder); else folders[at] = folder;
}

/* ---------- 등록, 다시 살피기, 해제 ---------- */
const openFolder = folder => go({ name: 'folder', heading: folder.name, id: folder.id, find: '', about: talk.topic || state.title, limit: PIECES_SHOWN });
async function pickFolder() {
  const topic = cur;
  const result = await work('폴더를 살피는 중', false, async () => {
    if (!await stored()) throw '주제를 저장하지 못해 폴더를 등록하지 않았습니다.';
    const got = await invoke('pick_folder', { topic });
    // 기다리다 그만뒀어도 등록은 끝나 있으므로 목록에는 넣는다.
    if (got && cur === topic) got.added.forEach(putFolder);
    if (got && !got.added.length && got.missed.length === 1) throw got.missed[0].why;
    return got;
  });
  if (!result) return;
  const { added, known, missed } = result, count = added.length - known.length;
  if (added.length === 1 && !missed.length) openFolder(added[0]); else { toList(); showMissed(missed); }
  say([count && `폴더 ${count}개를 등록했습니다`, known.length && `이미 등록한 폴더는 다시 살폈습니다(${known.join(', ')})`, missed.length && `${missed.length}개는 등록하지 못했습니다`, added.length && `읽을 수 있는 파일은 모두 ${added.reduce((sum, f) => sum + f.files.length, 0)}개이고, 아무것도 보내지 않았습니다`].filter(Boolean).join('. '), 8000);
}
async function rescanFolder(folder) {
  const topic = cur, now = await work('폴더를 다시 살피는 중', false, () => invoke('scan_folder', { topic, id: folder.id }));
  if (!now) return;
  putFolder(now); renderSheet();
  const count = state => now.files.filter(f => f.state === state).length;
  const found = [['더해진', count('new')], ['바뀐', count('changed')], ['없어진', now.gone.length]].filter(([, n]) => n).map(([name, n]) => `${name} 파일 ${n}개`);
  say(found.length ? `${found.join(', ')}를 찾았습니다. 보관한 사본은 그대로입니다` : '앞에 살폈을 때와 달라진 파일이 없습니다', 6000);
}
async function forgetFolder(folder) {
  const topic = cur, done = await work('등록을 푸는 중', false, async () => { await invoke('forget_folder', { topic, id: folder.id }); return true; });
  if (!done) return;
  folders = folders.filter(f => f.id !== folder.id); toList();
  say('등록을 풀었습니다. 폴더의 원본과 보관한 사본은 그대로입니다', 6000);
}

/* ---------- 파일 열기와 찾기 ---------- */
async function openFile(folder, file) {
  const kept = keptFrom(folder, file);
  if (kept) openDetail(kept); else await addSource('자료를 읽는 중', 'read_folder_file', { topic: cur, id: folder.id, file: file.id });
}
async function searchFolder(folder) {
  const { about } = panel, result = await work('폴더의 파일을 읽으며 찾는 중', false, () => invoke('search_folder', { topic: cur, id: folder.id, about }));
  if (!result) return;
  if (!result.hits.length) return say(['관련된 글을 찾지 못했습니다. 다른 낱말로 찾거나 파일을 직접 골라 주세요.', ...result.notes].join(' '), 10000);
  go({ name: 'found', id: folder.id, about, ...result, chosen: new Set() });
}
// 고른 조각이 있는 파일만 사본으로 보관한다. 보내도 되는지는 다음 면에서 따로 확인받는다.
async function keepFound() {
  const { hits, chosen } = panel, topic = cur, missed = [];
  for (const hit of hits) {
    const { source, found } = hit, picked = found.filter(id => chosen.has(`${source.id}:${id}`));
    if (!picked.length) continue;
    const pieces = source.pieces.map(p => picked.includes(p.id) ? { ...p, picked: true } : p);
    const kept = await keep({ ...source, pieces });
    if (cur !== topic) return;
    if (kept) { hit.source = { ...source, pieces }; picked.forEach(id => chosen.delete(`${source.id}:${id}`)); } else missed.push({ name: source.alias, why: sourceError.text });
  }
  // 보관하지 못한 것은 고른 채로 이 면에 남긴다.
  if (missed.length) return showMissed(missed);
  toSend();
}
function continueDeck(folder) {
  form.kind = 'deck'; form.deck = { folder: folder.id, file: decksOf(folder)[0].id, plan: null };
  openMaking();
}

/* ---------- 그리기 ---------- */
function folderButtons(folder) {
  const row = make('div', 'row');
  if (decksOf(folder).length) row.append(button('btn', 'Slidev 이어 쓰기', () => continueDeck(folder)));
  row.append(button('btn', '다시 살피기', () => rescanFolder(folder)));
  if (panel.removing === folder.id) row.append(make('span', 'bad', '등록만 풀고 원본과 보관한 사본은 남깁니다.'), button('btn', '등록 해제', () => { panel.removing = null; forgetFolder(folder); }), button('btn', '취소', () => { panel.removing = null; renderSheet(); }));
  else row.append(button('btn', '등록 해제', () => { panel.removing = folder.id; renderSheet(); }));
  return row;
}
function folderEl(folder) {
  const el = make('article', 'source'), row = folderButtons(folder);
  row.prepend(button('btn', '파일 보기', () => openFolder(folder)));
  el.append(make('h3', '', folder.name), make('small', '', `등록한 폴더, 읽을 수 있는 파일 ${folder.files.length}개, ${dayTime(folder.scanned_at)}에 살핌`), make('small', '', folder.root), row);
  return el;
}
function fileEl(folder, file) {
  const el = make('article', 'source'), row = make('div', 'row'), kept = keptFrom(folder, file), parts = [];
  if (FILE_STATE[file.state]) parts.push(FILE_STATE[file.state]);
  if (kept) parts.push(`보관함, 고른 발췌 ${pickedOf(kept).length}개`);
  if (kept && file.modified > kept.read_at) { parts.push('보관한 뒤 원본이 바뀜'); row.append(button('btn', '직접 갱신', () => refresh(kept))); }
  row.prepend(button('btn', '발췌 고르기', () => openFile(folder, file)));
  el.append(make('h3', '', file.path), ...(parts.length ? [make('small', '', parts.join(', '))] : []), row);
  return el;
}
function folderPanel() {
  const folder = folders.find(f => f.id === panel.id);
  const search = make('form', 'row url'), about = make('input', 'find'), find = make('input', 'find'), list = make('div', 'sources'), foot = make('footer', 'sheet-f'), back = make('div', 'row');
  Object.assign(about, { value: panel.about, placeholder: '찾을 낱말', autocomplete: 'off', maxLength: 200 }); about.setAttribute('aria-label', '찾을 낱말');
  about.oninput = () => { panel.about = about.value; };
  search.append(about, make('button', 'btn', '관련된 글 찾기'));
  search.onsubmit = e => { e.preventDefault(); searchFolder(folder); };
  Object.assign(find, { value: panel.find, placeholder: '파일 이름에서 찾기', autocomplete: 'off', spellcheck: false }); find.setAttribute('aria-label', find.placeholder);
  const fill = () => {
    const files = folder.files.filter(f => f.path.toLowerCase().includes(panel.find.trim().toLowerCase()));
    list.replaceChildren(...files.slice(0, panel.limit).map(f => fileEl(folder, f)));
    if (!files.length) list.append(make('p', '', '보일 파일이 없습니다.'));
    if (files.length > panel.limit) list.append(button('btn', `${files.length - panel.limit}개 더 있습니다. 더 보기`, () => { panel.limit += PIECES_SHOWN; fill(); }));
  };
  find.oninput = () => { panel.find = find.value; panel.limit = PIECES_SHOWN; fill(); };
  fill();
  back.append(button('btn', '목록으로', toList)); foot.append(back);
  return [
    make('p', '', folder.root), ...folder.notes.map(n => make('p', 'warn', n)),
    ...(folder.gone.length ? [make('p', 'warn', `앞에 살핀 뒤 없어진 파일: ${folder.gone.slice(0, 10).join(', ')}${folder.gone.length > 10 ? ` 밖에 ${folder.gone.length - 10}개` : ''}`)] : []),
    folderButtons(folder),
    make('h3', 'part', '관련된 글 찾기'), make('p', '', '적은 낱말이 든 글을 이 컴퓨터 안에서 찾아 보입니다. 보내거나 보관하지 않습니다.'), search,
    make('h3', 'part', '파일'), make('p', '', `모든 하위 폴더의 ${FORMATS} 파일입니다. 내용은 고를 때 읽습니다.`), find, list, foot,
  ];
}
function foundPanel() {
  const { hits, notes, chosen } = panel, list = make('div', 'pieces'), foot = make('footer', 'sheet-f');
  const all = hits.flatMap(({ source, found }) => found.map(id => `${source.id}:${id}`));
  const fill = () => {
    const row = make('div', 'row'), done = button('btn main', '고른 글 보관하고 보낼 내용 확인', keepFound); done.disabled = !chosen.size;
    row.append(done, button('btn', '모두 고르기', () => { all.forEach(key => chosen.add(key)); renderSheet(); }), button('btn', chosen.size ? '버리고 폴더로' : '폴더로', () => openFolder(folders.find(f => f.id === panel.id))));
    foot.replaceChildren(make('p', '', `고른 글 ${chosen.size}개 / 찾은 글 ${all.length}개. 아직 보내지 않습니다`), row);
  };
  for (const { source, found } of hits) {
    list.append(make('h3', '', source.alias), ...source.notes.map(n => make('p', 'warn', n)));
    for (const piece of source.pieces.filter(p => found.includes(p.id))) {
      const el = make('article', 'piece'), label = make('label'), box = make('input'), key = `${source.id}:${piece.id}`, { place, text } = shownPiece(piece);
      box.type = 'checkbox'; box.checked = chosen.has(key); box.onchange = () => { if (box.checked) chosen.add(key); else chosen.delete(key); fill(); };
      label.append(box, make('b', '', place)); el.append(label, make('p', 'body', text)); list.append(el);
    }
  }
  fill();
  return [make('p', '', `「${panel.about}」와 낱말이 겹치는 글입니다. 쓸 것만 골라 주세요.`), ...notes.map(n => make('p', 'warn', n)), make('p', 'warn', MASK_NOTE), list, foot];
}
Object.assign(PANELS, { folder: ['폴더', folderPanel], found: ['관련된 글', foundPanel] });
