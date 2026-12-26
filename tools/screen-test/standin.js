'use strict';
// 앱의 Rust 명령을 대신하는 대역. 규칙은 src-tauri/src의 source.rs, digest.rs, ai.rs, evidence.rs, make.rs, store.rs, export.rs에서 옮겼다.
// AI를 부르지 않고 파일도 쓰지 않는다. 「디스크」는 이 객체 안의 표다.
const fs = require('fs'), path = require('path');
const ROOT = path.join(__dirname, '../..');
const read = file => fs.readFileSync(path.join(ROOT, file), 'utf8');

/* ---------- serde가 받는 모양 ---------- */
// 빠지거나 형식이 다르면 던지고, 모르는 칸은 버린다.
const bad = (at, want, v) => { throw new Error(`${at}: ${want}이어야 하는데 ${JSON.stringify(v)}`); };
const text = (v, at) => typeof v === 'string' ? v : bad(at, '글', v);
const yes = (v, at) => typeof v === 'boolean' ? v : bad(at, '참거짓', v);
const real = (v, at) => typeof v === 'number' ? v : bad(at, '수', v);
const int = (min, max) => (v, at) => Number.isInteger(v) && v >= min && v <= max ? v : bad(at, `${min}~${max}의 정수`, v);
const u64 = int(0, Number.MAX_SAFE_INTEGER);
const one = (...names) => (v, at) => names.includes(v) ? v : bad(at, names.join('/'), v);
const list = shape => (v, at) => Array.isArray(v) ? v.map((x, n) => shape(x, `${at}[${n}]`)) : bad(at, '목록', v);
const option = shape => Object.assign((v, at) => v === null || v === undefined ? null : shape(v, at), { missing: null });
const omitted = shape => Object.assign((v, at) => v === null ? undefined : shape(v, at), { missing: undefined });
const or = (shape, value) => Object.assign((v, at) => shape(v, at), { missing: value });
function struct(fields) {
  const shape = (v, at) => {
    if (!v || typeof v !== 'object' || Array.isArray(v)) bad(at, '묶음', v);
    return Object.fromEntries(Object.entries(fields).map(([key, field]) => {
      if (v[key] !== undefined) return [key, field(v[key], `${at}.${key}`)];
      if (!('missing' in field)) throw new Error(`${at}.${key}: 빠짐`);
      return [key, structuredClone(field.missing)];
    }));
  };
  return Object.assign(shape, { fields: Object.keys(fields) });
}
const AI = one('Claude Code', 'Codex');
const SentPiece = struct({ source: or(text, ''), name: text, place: text, text: omitted(text) });
const Material = struct({ kept: u64, sent: list(SentPiece) });
const Choice = struct({ question: text, hints: list(text), material: omitted(Material) });
const Ask = struct({ reflect: text, question: text, hints: list(text), others: list(Choice), material: omitted(Material), queued: omitted(text) });
const PastWork = struct({ id: text, title: text, from: text, lines: list(text), fresh: yes });
const TurnNote = struct({ id: text, text, group: text });
const Turn = struct({ id: text, ask: Ask, answer: text, done: yes, notes: list(TurnNote) });
const Talk = struct({ topic: text, skipped: list(text), skipped_sourced: or(list(Choice), []), turns: list(Turn), now: option(Ask), past: or(list(PastWork), []), queue: or(list(Ask), []) });
const Imported = struct({ who: one('me', 'ai', 'unknown'), chat: text, name: text, places: list(text), allowed: list(AI) });
const Item = struct({ id: text, text, pinned: yes, ai: or(yes, false), imported: omitted(Imported), depth: or(int(0, 2 ** 32 - 1), 0), folded: or(yes, false), named_by: omitted(one('ai', 'human')) });
const PendingItem = struct({ id: text, text, ai: or(yes, false), imported: omitted(Imported) });
const Group = struct({ id: text, name: text, named_by: one('ai', 'human'), color: int(0, 255), note: struct({ x: real, y: real }), map: struct({ side: int(-128, 127) }), folded: or(yes, false), items: list(Item) });
const Topic = struct({ title: text, skin: text, groups: list(Group), pending: list(PendingItem), calls: or(int(0, 2 ** 32 - 1), 0), draft: or(text, ''), talk: option(Talk) });
const Settings = struct({ when: one('auto', 'button', 'each'), ai: AI, skin: or(text, ''), view: or(one('note', 'map'), 'note'), api_key: or(yes, false) });
const WHO = omitted(one('me', 'ai', 'unknown'));
const Edit = struct({ place: text, text });
const Excerpt = struct({ id: text, kind: one('text', 'note', 'code', 'output'), place: text, text, picked: yes, edit: option(Edit), allowed: or(list(AI), []), who: WHO });
const Chat = struct({ service: option(one('ChatGPT', 'Claude', 'Claude Code', 'Codex')), time: option(u64) });
const InFolder = struct({ root: text, path: text });
const Origin = struct({ from: one('file', 'url', 'paste'), format: text, at: text, folder: omitted(InFolder) });
const Source = struct({ id: text, origin: or(Origin, { from: 'paste', format: '', at: '' }), alias: text, using: yes, read_at: u64, notes: or(list(text), []), pieces: list(Excerpt), chat: omitted(Chat), blocked: omitted(text), seen: or(text, '') });
const Seen = struct({ source: text, piece: text, name: text, place: text, text, who: WHO });
const Passage = struct({ source: text, name: text, place: text, text, who: WHO });
const KIND = one('prompt', 'doc', 'slides', 'deck');
const Draft = struct({ id: text, kind: KIND, title: text, made_at: u64, ai: AI, text, sent: list(Passage), groups: list(text), board: text, seen: or(text, '') });
const Head = struct({ file: text, at: u64, service: one('ChatGPT', 'Claude'), title: text, time: option(u64) });
const Found = struct({ sort: one('idea', 'decision', 'suggestion', 'question'), text, basis: list(u64), outdated: or(yes, false) });
const Dropped = struct({ step: u64, item: u64, outdated: yes });
const Step = struct({ first: u64, last: u64, parts: list(u64), found: option(list(Found)), lost: or(u64, 0), dropped: option(list(Dropped)), ai: option(AI) });
const Digest = struct({ id: text, made_at: u64, sent: list(Passage), steps: list(Step), seen: or(text, '') });
const any = v => v;
// 견줄 Rust 구조체. --check에서 칸 이름이 같은지 본다.
const SHAPES = {
  'store.rs': { SentPiece, Material, Choice, Ask, PastWork, TurnNote, Turn, Talk, Imported, Item, PendingItem, Group, Topic, Settings },
  'source.rs': { Edit, Excerpt, Chat, InFolder, Origin, Source, Seen }, 'evidence.rs': { Passage }, 'make.rs': { Draft },
  'chat.rs': { Head }, 'digest.rs': { Found, Dropped, Step, Digest },
};

/* ---------- 규칙 ---------- */
const TALK_RECENT = 5, WITHHELD = '(보내지 않는 자료를 근거로 한 질문)';
const TALK_MATERIAL = { chars: 8000, pieces: 12 }, MAKE_LIMIT = { chars: 12000, pieces: 200 }, FAN_IN = 4;
const length = s => [...s].length;
const holds = (limit, passages) => passages.length <= limit.pieces && passages.reduce((n, p) => n + length(p.name) + length(p.place) + length(p.text), 0) <= limit.chars;
const same = (a, b) => Passage.fields.every(key => a[key] === b[key]);
const tidy = (s, max) => { const line = s.split(/\s+/).filter(Boolean).join(' '), c = [...line]; return c.length <= max ? line : c.slice(0, max - 1).join('') + '…'; };
const tidyList = (texts, count) => texts.map(s => tidy(s, 200)).filter(Boolean).slice(0, count);
// hide_secrets 가운데 시험에 쓰는 전자우편과 전화번호만 옮겼다.
const hide = s => s.replace(/[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+/g, '(가림)').replace(/\b01[016789][-. ]?\d{3,4}[-. ]?\d{4}\b/g, '(가림)');
const known = (numbers, sent) => Array.from({ length: sent }, (_, n) => n + 1).filter(n => numbers.includes(n));
const shown = p => p.edit || p;
const SPEAKER = { me: '나', ai: 'AI', unknown: '불명' };
const numbered = passages => passages.map((p, n) => ({ id: n + 1, name: p.name, place: p.place, text: p.text, ...(p.who ? { speaker: SPEAKER[p.who] } : {}) }));
const passageOf = (s, p) => ({ source: s.id, name: s.alias, place: shown(p).place, text: shown(p).text, who: p.who });
// 고른 발화를 한도 안의 조각으로 나누고, 조각이 하나가 될 때까지 네 개씩 합친다.
function planSteps(sent) {
  const steps = [], step = (first, last, parts) => steps.push({ first, last, parts, found: null, lost: 0, ai: null }) - 1;
  for (let start = 0, end; start < sent.length; start = end) {
    end = start + 1; while (end < sent.length && holds(TALK_MATERIAL, sent.slice(start, end + 1))) end++;
    step(start + 1, end, []);
  }
  for (let level = steps.map((_, n) => n); level.length > 1;) {
    const next = [];
    for (let n = 0; n < level.length; n += FAN_IN) {
      const parts = level.slice(n, n + FAN_IN);
      next.push(parts.length === 1 ? parts[0] : step(steps[parts[0]].first, steps[parts.at(-1)].last, parts));
    }
    level = next;
  }
  return steps;
}

class Standin {
  // answers: { talk: [...], make: [...] } 부른 차례대로 줄 AI의 답. { digest, merge, imagine }은 요청을 받아 답을 주는 함수다.
  // picks: 파일 고르기의 답, pastes: 붙여 넣은 글 -> 조각, bundle: AI 대화 고르기에서 늘 고르는 묶음 { name, skipped, chats: [{ head, notes, pieces }] }
  // mishaps: 정리와 아이디어의 호출에 차례로 일어날 일. 'hold'는 멈출 때까지(20초 안에) 답하지 않고, 그 밖의 글은 그 까닭으로 실패한다.
  constructor({ answers, picks = [], pastes = new Map(), bundle = null, wait = 400 }) {
    Object.assign(this, { answers, picks, pastes, bundle, mishaps: [], stopped: new Set(), wait, disk: new Map(), times: new Map(), fresh: new Map(), log: [], copies: [], problems: [], broken: null, lastId: 0, picked: null, saved: [] });
  }
  put(file, data) { this.disk.set(file, JSON.stringify(data)); this.times.set(file, Date.now()); }
  get(file) { return this.disk.has(file) ? JSON.parse(this.disk.get(file)) : null; }
  seenIn(file) { return this.disk.has(file) ? marked(this.get(file)).seen : ''; }
  kept(folder, topic) { return [...this.disk.keys()].filter(f => f.startsWith(`${folder}/${topic}/`)).sort().map(f => this.get(f)); }
  file(folder, ...ids) { for (const id of ids) if (!/^[A-Za-z0-9-]+$/.test(id)) throw new Error(`번호가 올바르지 않습니다. ${id}`); return `${folder}/${ids.join('/')}`; }
  allowed(topic, ai) {
    return this.kept('sources', topic).filter(s => s.using && !s.chat).flatMap(s => s.pieces.filter(p => p.picked && p.allowed.includes(ai)).map(p => passageOf(s, p)));
  }
  // ai가 있으면 그 AI로 보내도 된다고 확인한 것만
  chatPassages(topic, id, ai) {
    const s = this.get(this.file('sources', topic, id)) || refuse('보관한 사본이 없습니다.');
    return s.using ? s.pieces.filter(p => p.picked && (!ai || p.allowed.includes(ai))).map(p => passageOf(s, p)) : [];
  }
  checkAllowed(topic, id, ai, sent) {
    const allowed = this.chatPassages(topic, id, ai);
    if (!sent.every(p => allowed.some(a => same(a, p)))) failure(`${ai}로 보내도 된다고 확인한 내용과 달라 보내지 않았습니다. 보낼 내용을 다시 확인해 주세요.`);
  }
  // 시험이 일으킨 멈춤과 실패는 mishap에 적어, 대역이 거절한 것과 가른다.
  async answer(kind, call, request, entry) {
    entry.toAi = request; entry.mishap = this.mishaps.shift() || null;
    for (const end = Date.now() + (entry.mishap === 'hold' ? 20000 : this.wait); Date.now() < end;) {
      if (this.stopped.has(call)) failure('기다리기를 멈췄습니다.');
      await later(20);
    }
    if (entry.mishap) failure(entry.mishap);
    return this.answers[kind](request);
  }
  add(origin, name, pieces, { chat, notes = [] } = {}) {
    const read_at = this.lastId = Math.max(Date.now(), this.lastId + 1), id = `s${read_at}`;
    this.fresh.set(id, origin);
    return { id, origin, alias: tidy(hide(name), 120), using: true, read_at, notes, pieces: pieces.map((p, n) => ({ id: `p${n + 1}`, ...p, picked: p.kind === 'note' || !!p.who, edit: null, allowed: [] })), ...(chat ? { chat } : {}) };
  }
  // 바깥에서 바뀌었으면 화면의 것을, force이면 폴더에 있던 것을 사본으로 남긴다. 덮어쓰지 않았으면 그 사본의 이름을 준다.
  clash(file, mine, force = false) {
    const now = this.get(file), seen = mine.seen || '';
    if ((now ? marked(now).seen : '') === seen) return null;
    const copy = `${file.split('/')[0]}/${file.split('/').pop()}.conflict-${this.copies.length + 1}.json`;
    this.copies.push({ name: copy, data: force ? now : bare(mine) });
    return force ? null : copy;
  }
  // 화면이 부른 것. 받은 것과 돌려준 것을 기록한다. 실패는 앱처럼 까닭만 돌려준다.
  async invoke(command, raw) {
    const entry = { command, args: raw }; this.log.push(entry);
    try {
      const run = COMMANDS[command]; if (!run) throw new Error(`대역에 없는 명령 ${command}`);
      const args = run.shape ? run.shape(raw || {}, command) : raw;
      entry.reply = await run.call(this, args, entry) ?? null;
      return { ok: entry.reply };
    } catch (e) { entry.error = e.reason || String(e.message || e); return { err: entry.error }; }
  }
}
// 앱처럼 파일에는 적지 않고 읽어 줄 때만 붙이는 표시(store.rs의 mark)
const bare = ({ seen, ...data }) => data, marked = data => ({ ...bare(data), seen: JSON.stringify(bare(data)) });
const refuse = reason => { throw Object.assign(new Error(), { reason }); };
const failure = reason => refuse({ kind: 'other', text: reason });
const later = ms => new Promise(done => setTimeout(done, ms));

function withhold(request, passages) {
  const stopped = asked => {
    if (!asked || !('basis' in asked)) return false;
    const { basis } = asked; delete asked.basis;
    return !basis.every(c => passages.some(p => p.source === c.source && p.text === c.text));
  };
  request.skipped_questions = request.skipped_questions.filter(q => !stopped(q)).map(q => q.question);
  for (const turn of [...request.recent_turns, request.latest]) if (stopped(turn)) turn.question = WITHHELD;
}
const cite = (passages, basis) => {
  const numbers = known(basis, passages.length);
  const sent = passages.map((p, n) => ({ source: p.source, name: p.name, place: p.place, ...(numbers.includes(n + 1) ? { text: p.text } : {}) }));
  return { kept: passages.length, sent: [...sent.filter(p => 'text' in p), ...sent.filter(p => !('text' in p))] };
};
const command = (fields, run) => Object.assign(run, { shape: struct(fields) });
const COMMANDS = {
  move_old_board: command({}, () => null),
  load_settings: command({}, function () { return { data: this.get('settings'), kept: this.broken }; }),
  save_settings: command({ settings: Settings }, function ({ settings }) { this.put('settings', settings); }),
  installed_ais: command({}, () => { const ready = { place: '/ai', version: '9.9.9', older_than: null, login: true, method: null, plan: null }; return { claude: ready, codex: ready }; }),
  read_usage: command({ ai: AI }, () => ({ at: Date.now(), windows: [{ name: '5시간', used_percent: 25, resets_at: null, state: null }] })),
  list_topics: command({}, function () {
    const topics = [...this.disk.keys()].filter(f => f.startsWith('topics/')).map(f => {
      const t = this.get(f), texts = [...t.groups.flatMap(g => [g.name, ...g.items.map(i => i.text)]), ...t.pending.map(i => i.text), ...(t.talk ? t.talk.turns.flatMap(turn => [turn.ask.question, turn.answer]) : [])];
      return { id: f.slice(7), title: t.title, answers: t.talk ? t.talk.turns.length : 0, modified: this.times.get(f), text: texts.join('\n') };
    });
    topics.forEach(t => Object.assign(t, { path: `/시험/${t.title}`, missing: null }));
    return { topics: topics.sort((a, b) => b.modified - a.modified), last: topics.length ? topics[0].id : null, parent: '/시험', problems: this.problems.splice(0) };
  }),
  check_topic: command({ id: text }, async function ({ id }) { return (await COMMANDS.list_topics.call(this)).topics.find(t => t.id === id) || refuse('주제 파일이 없습니다.'); }),
  // 앱처럼 기본값인 칸은 적지 않은 채로 준다. 앞의 문답은 나누지 않고 모두 준다.
  load_topic: command({ id: text }, function ({ id }) {
    const file = this.file('topics', id), topic = this.get(file) || refuse('주제 파일이 없습니다.');
    for (const node of topic.groups.flatMap(g => [g, ...g.items])) for (const key of ['depth', 'folded']) if (!node[key]) delete node[key];
    return { topic, earlier: 0, modified: this.times.get(file), path: `/시험/${topic.title}`, rescue: null, notices: [] };
  }),
  save_topic: command({ id: text, topic: Topic, removed: list(text), force: yes }, function ({ id, topic }) { this.put(this.file('topics', id), topic); return 'ok'; }),
  load_turns: command({ id: text, before: text, all: yes }, () => ({ turns: [], earlier: 0 })),
  topic_changed: command({ id: text }, () => false),
  old_topics: command({}, () => ({ topics: [], problems: [] })),
  save_typing: command({ topic: text, id: text, data: any }, () => null),
  load_pastes: command({ topic: text }, () => ({ items: [], problems: [] })),
  load_memory: command({ topic: text }, function ({ topic }) { return { due: false, ...marked(this.get(this.file('memory', topic)) || { text: '', count: 0 }) }; }),
  save_memory: command({ topic: text, text, count: u64, seen: text, force: yes }, function ({ topic, text: said, count, seen, force }) {
    const file = this.file('memory', topic), copy = this.clash(file, { text: said, count, seen }, force);
    if (copy) return { conflict: copy };
    this.put(file, { text: said, count }); return { ok: { due: false, ...marked(this.get(file)) } };
  }),
  watch_close: command({ screen: any }, () => null),
  answer_close: command({ step: one('heard', 'ask', 'stay', 'close') }, () => null),
  check_update: command({}, () => ({ current: '0.0.0', update: null })),
  find_past: command({ search: u64, topic: text, words: text }, () => []),
  stop_past: command({ search: u64 }, () => null),
  stop_ai: command({ call: u64 }, function ({ call }) { this.stopped.add(call); }),
  ask_talk: command({ ai: AI, call: u64, topic: text, request: any }, async function ({ ai, topic, request: asked }, entry) {
    const request = structuredClone(asked);
    for (const key of ['recent_turns', 'skipped_questions']) request[key] = request[key].slice(-TALK_RECENT);
    const passages = this.allowed(topic, ai);
    withhold(request, passages);
    if (!holds(TALK_MATERIAL, passages)) throw new Error('대역은 관련된 발췌만 고르는 규칙을 옮기지 않았다');
    if (passages.length) Object.assign(request, { materials: numbered(passages), materials_omitted: 0 });
    else delete request.materials_first;
    entry.toAi = request;  // AI가 받았을 내용
    await later(this.wait);
    const raw = this.answers.talk.shift() || failure('대역에 남은 대화의 답이 없습니다.');
    const notes = [...raw.to_existing.map(g => [g.group_id, null, g.notes]), ...raw.new_groups.map(g => [null, tidy(g.name, 40), g.notes])]
      .flatMap(([group_id, name, texts]) => tidyList(texts, 5).map(s => ({ group_id, name, text: s }))).slice(0, request.latest ? 5 : 0);
    const choice = q => ({ question: tidy(q.question, 300), hints: tidyList(q.hints, 3), ...(passages.length ? { material: cite(passages, q.basis || []) } : {}) });
    return { notes, ask: { reflect: request.latest ? tidy(raw.reflect, 300) : '', ...choice(raw), others: raw.others.map(choice).filter(q => q.question).slice(0, 3) } };
  }),
  make_draft: command({ ai: AI, call: u64, topic: text, kind: KIND, title: text, passages: list(Passage), undecided: list(text) }, async function ({ ai, topic, kind, title, passages, undecided }, entry) {
    const allowed = this.allowed(topic, ai);
    if (passages.some(p => p.source && !allowed.some(a => same(a, p)))) failure('고른 자료의 발췌가 화면에 보인 것과 달라 보내지 않았습니다. 만들기를 다시 열어 확인해 주세요.');
    if (!holds(MAKE_LIMIT, passages)) failure('보낼 글을 줄여 주세요.');
    entry.toAi = { kind, topic: title, evidence: numbered(passages), undecided };
    await later(this.wait);
    const raw = structuredClone(this.answers.make.shift() || failure('대역에 남은 초안이 없습니다.'));
    const clean = (items, count) => items.map(i => {
      const basis = i.mark === 'evidence' ? known(i.basis, passages.length) : [];
      if (i.mark === 'evidence' && (!basis.length || basis.some(n => passages[n - 1].who === 'ai'))) return { text: tidy(i.text, 600), mark: 'suggestion', basis: [] };
      return { text: tidy(i.text, 600), mark: i.mark, basis };
    }).filter(i => i.text).slice(0, count);
    const sections = raw.sections.slice(0, 20).map(s => ({ heading: tidy(s.heading, 80), style: s.style, items: clean(s.items, 12), notes: clean(s.notes, 4) }));
    return { title: tidy(raw.title, 80), sections: sections.filter(s => s.items.length) };
  }),
  pick_chat: command({}, function () {
    const { name, skipped, chats } = this.bundle || refuse('대역에 묶음이 없습니다.');
    return { bundle: { name, listing: { chats: chats.map(c => c.head), skipped } } };
  }),
  read_chat: command({ head: Head }, function ({ head }) {
    const { name, chats } = this.bundle, { pieces, notes } = chats.find(c => c.head.file === head.file && c.head.at === head.at);
    return this.add({ from: 'file', format: 'chat', at: `/시험/${name}` }, head.title, pieces, { notes, chat: { service: head.service, time: head.time } });
  }),
  plan_digest: command({ topic: text, id: text }, function ({ topic, id }) {
    const sent = this.chatPassages(topic, id);
    return sent.length ? { id, made_at: Date.now(), sent, steps: planSteps(sent), seen: this.seenIn(this.file('digests', topic, id)) } : refuse('고른 발화가 없습니다.');
  }),
  // 대역의 답은 규칙에 맞는 것만 주므로, AI의 갈래와 번호를 바로잡는 규칙(digest.rs의 settle, merge)은 옮기지 않았다.
  run_digest: command({ ai: AI, call: u64, topic: text, digest: Digest }, async function ({ ai, call, topic, digest }, entry) {
    const n = digest.steps.findIndex(s => !s.found); if (n < 0) return { ok: digest };
    const file = this.file('digests', topic, digest.id), early = this.clash(file, digest); if (early) return { conflict: [early, bare(digest)] };
    const step = digest.steps[n], sent = digest.sent.slice(step.first - 1, step.last);
    this.checkAllowed(topic, digest.id, ai, sent);
    if (!step.parts.length) {
      const items = await this.answer('digest', call, { lines: numbered(sent), part: { number: n + 1, of: digest.steps.filter(s => !s.parts.length).length } }, entry);
      step.found = items.map(i => ({ ...i, basis: i.basis.map(b => b + step.first - 1), outdated: false }));
    } else {
      const from = step.parts.flatMap(p => digest.steps[p].found.map((_, item) => ({ step: p, item }))), items = from.map(at => digest.steps[at.step].found[at.item]);
      const { items: merged, outdated } = await this.answer('merge', call, { items: items.map((i, k) => ({ id: k + 1, sort: i.sort, text: i.text, places: i.basis.map(b => digest.sent[b - 1].place) })) }, entry);
      step.found = merged.map(({ text: joined, from: ids }) => ({ sort: items[ids[0] - 1].sort, text: joined, basis: [...new Set(ids.flatMap(k => items[k - 1].basis))].sort((a, b) => a - b), outdated: ids.every(k => outdated.includes(k)) }));
      const used = new Set(merged.flatMap(m => m.from));
      step.dropped = from.map((at, k) => ({ ...at, id: k + 1 })).filter(({ id }) => !used.has(id)).map(({ id, ...at }) => ({ ...at, outdated: outdated.includes(id) })); step.lost = step.dropped.length;
    }
    step.ai = ai;
    const copy = this.clash(file, digest); if (copy) return { conflict: [copy, bare(digest)] };
    this.put(file, bare(digest)); return { ok: marked(digest) };
  }),
  save_digest: command({ topic: text, digest: Digest }, function ({ topic, digest }) {
    const file = this.file('digests', topic, digest.id); this.clash(file, { ...digest, seen: '' }, true);
    this.put(file, bare(digest)); return { ok: marked(digest) };
  }),
  imagine: command({ ai: AI, call: u64, topic: text, id: text, step: u64, question: u64, answer: text, title: option(text), board: any }, async function ({ ai, call, topic, id, step, question, answer, title, board }, entry) {
    const digest = this.get(this.file('digests', topic, id)) || failure('정리한 것이 없습니다.');
    const found = digest.steps.at(-1).found || failure('정리가 아직 끝나지 않았습니다.'), asked = digest.steps[step]?.found?.[question] || failure('고른 질문을 찾지 못했습니다.');
    this.checkAllowed(topic, id, ai, digest.sent);
    return this.answer('imagine', call, { question: asked.text, answer, lines: numbered(asked.basis.map(n => digest.sent[n - 1])), context: found.map(({ sort, text: said }) => ({ sort, text: said })), topic: title, board }, entry);
  }),
  list_digests: command({ topic: text }, function ({ topic }) { return { items: this.kept('digests', topic).map(marked), problems: [] }; }),
  list_drafts: command({ topic: text }, function ({ topic }) { return { items: this.kept('drafts', topic).map(marked), problems: [] }; }),
  save_draft: command({ topic: text, draft: Draft }, function ({ topic, draft }) { this.put(this.file('drafts', topic, draft.id), bare(draft)); return { seen: marked(draft).seen, aside: null }; }),
  delete_draft: command({ topic: text, id: text, seen: text }, function ({ topic, id, seen }) { if (this.seenIn(this.file('drafts', topic, id)) !== seen) refuse('다른 곳에서 고친 편집본이라 지우지 않았습니다.'); this.disk.delete(this.file('drafts', topic, id)); }),
  pick_source: command({ topic: text }, function () { const p = this.picks.shift(); return p ? { added: [this.add(p.origin, p.name, p.pieces)], known: [], missed: [] } : null; }),
  paste_source: command({ name: text, text }, function ({ name, text: pasted }) {
    const pieces = this.pastes.get(pasted.trim()) || refuse('대역이 모르는 글입니다.');
    return this.add({ from: 'paste', format: /^#/m.test(pasted) ? 'md' : 'txt', at: '' }, name.trim() || '붙여 넣은 글', pieces);
  }),
  list_sources: command({ topic: text }, function ({ topic }) { return { items: this.kept('sources', topic).map(marked), problems: [] }; }),
  list_folders: command({ topic: text }, () => ({ items: [], problems: [] })),
  hide_in: command({ texts: list(text) }, ({ texts }) => texts.map(hide)),
  load_source: command({ topic: text, id: text }, function ({ topic, id }) { return marked(this.get(this.file('sources', topic, id)) || refuse('보관한 사본이 없습니다.')); }),
  delete_source: command({ topic: text, id: text, seen: text }, function ({ topic, id, seen }) {
    const file = this.file('sources', topic, id); if (this.seenIn(file) !== seen) refuse('다른 곳에서 바뀐 자료라 지우지 않았습니다. 바뀐 내용을 다시 읽었으니 확인한 뒤 다시 지워 주세요.');
    this.disk.delete(file); this.disk.delete(this.file('digests', topic, id));
  }),
  save_source: command({ topic: text, source: Source, copy: option(yes), force: yes }, function ({ topic, source, force }) {
    const file = this.file('sources', topic, source.id), origin = this.fresh.get(source.id), old = origin ? null : this.get(file) || refuse('보관한 사본이 없습니다.');
    source.alias = tidy(hide(source.alias), 120);
    for (const { edit } of source.pieces) if (edit) { edit.place = hide(edit.place); edit.text = hide(edit.text); }
    const keep = old && source.using && old.using && source.alias === old.alias ? old.pieces : [];
    for (const p of source.pieces) {
      const was = keep.find(o => o.id === p.id && o.picked && p.picked && o.who === p.who && shown(o).place === shown(p).place && shown(o).text === shown(p).text);
      p.allowed = was ? was.allowed : [];
    }
    source.origin = origin || old.origin;
    const copy = old && this.clash(file, source, force); if (copy) return { conflict: copy };
    this.put(file, bare(source)); this.fresh.delete(source.id);
    return { ok: marked(source) };
  }),
  allow_sources: command({ topic: text, ai: AI, seen: list(Seen) }, function ({ topic, ai, seen }) {
    const sources = this.kept('sources', topic); let matched = 0;
    for (const s of sources.filter(o => o.using)) for (const p of s.pieces.filter(o => o.picked)) {
      if (!seen.some(v => v.source === s.id && v.piece === p.id && v.name === s.alias && v.place === shown(p).place && v.text === shown(p).text && v.who === p.who)) continue;
      matched++; if (!p.allowed.includes(ai)) p.allowed.push(ai);
    }
    if (matched !== seen.length) refuse('보관한 발췌가 화면에 보인 것과 달라 확인을 저장하지 않았습니다. 다시 열어 확인해 주세요.');
    for (const s of sources) this.put(this.file('sources', topic, s.id), s);
    return sources.map(marked);
  }),
  pick_export: command({ name: text, kind: text }, function ({ name, kind }) { this.picked = `${name}.${kind}`; return true; }),
  write_export: function (raw) {
    if (!raw || !Array.isArray(raw.bytes)) refuse('파일의 내용을 받지 못했습니다.');
    const name = this.picked || refuse('저장할 곳을 고르지 않았습니다.'); this.picked = null;
    this.saved.push({ name, bytes: Buffer.from(raw.bytes), text: Buffer.from(raw.bytes).toString('utf8') }); this.written = name;
    return `/시험/${name}`;
  },
  write_talk: function (raw) {
    if (!raw || !Array.isArray(raw.bytes)) refuse('파일의 내용을 받지 못했습니다.');
    const beside = this.written || refuse('보드를 먼저 저장해야 합니다.'); this.written = null;
    const name = beside.replace(/\.[^.]*$/, ' 대화.md');
    this.saved.push({ name, text: Buffer.from(raw.bytes).toString('utf8') });
    return `/시험/${name}`;
  },
};
// 이 흐름에서 쓰지 않아 대역에 없는 명령
const LEFT_OUT = ['ask_ai', 'fetch_source', 'reread_source', 'paste_chat', 'open_feedback', 'save_feedback', 'feedback_login', 'send_feedback', 'cancel_feedback', 'sign_out_feedback', 'open_feedback_page', 'open_manual', 'pick_folder', 'scan_folder', 'forget_folder', 'read_folder_file', 'search_folder', 'plan_deck', 'continue_deck', 'split_deck'];
module.exports = { Standin, SHAPES, COMMANDS, LEFT_OUT, WITHHELD, ROOT, read };
