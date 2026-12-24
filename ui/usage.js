'use strict';
/* 하단 상태표시줄: 지금 고른 AI와 그 계정의 사용량. AI를 바꾸는 길은 설정과 같은 setAi다. */
// Codex는 조회할 때마다 프로세스를 띄우고 서버에 묻는다. AI를 부른 뒤나 창으로 돌아온 때에도 1분에 한 번을 넘기지 않는다.
const LOOK_EVERY = 5 * 60000, LOOK_GAP = 60000;
// AI를 바꾸면 통째로 새로 만든다. 늦게 온 답은 버려진 옛 묶음에만 적혀 화면에 나타나지 않는다.
let usage = null;  // { ai, asked, loading, due, data, why }

// 설정을 읽었을 때와 AI를 바꿀 때마다 showSettings가 부른다.
function showAi() {
  if (usage && usage.ai === conf.ai) return;
  usage = { ai: conf.ai, asked: 0, loading: false, due: false, data: null, why: '' };
  $('aiName').textContent = conf.ai;
  document.querySelectorAll('#pop-ai [data-ai]').forEach(b => b.setAttribute('aria-checked', b.dataset.ai === conf.ai));
  loadUsage(); drawSetup();
}
async function loadUsage() {
  const mine = usage;
  Object.assign(mine, { asked: Date.now(), loading: true, due: false }); drawUsage();
  let data = null, why = '';
  try { data = await invoke('read_usage', { ai: mine.ai }); } catch (e) { why = String(e); }
  Object.assign(mine, { loading: false, data, why });
  if (usage === mine) drawUsage();
}
function checkUsage() {
  if (!usage) return;
  // Claude Code의 값은 앱이 받아 둔 것을 읽기만 하므로 기다리지 않는다.
  const wait = !usage.due ? LOOK_EVERY : usage.ai === 'Codex' ? LOOK_GAP : 0;
  if (!document.hidden && !usage.loading && Date.now() - usage.asked >= wait) loadUsage(); else drawUsage();
}
function usageMayChange() { if (usage) usage.due = true; checkUsage(); }

function clockOf(millis) {
  const d = new Date(millis), time = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  return dayOf(millis) === '오늘' ? time : `${dateOf(millis)} ${time}`;
}
function windowText({ name, used_percent: used, resets_at: resets, state }) {
  // 다시 찬 뒤에는 앞 기간의 사용률이 맞지 않는다.
  if (resets && resets * 1000 <= Date.now()) return `${name}: ${clockOf(resets * 1000)}에 다시 참, 새 사용률은 아직 받지 못함`;
  return `${name}: ${[used === null ? '사용률은 받지 못함' : `${used}% 사용`, state, resets && `${clockOf(resets * 1000)}에 다시 참`].filter(Boolean).join(', ')}`;
}
function drawUsage() {
  const { data, why } = usage;
  const parts = data ? ['계정 사용량', ...data.windows.map(windowText), `${clockOf(data.at)}에 받음`]
    : [why ? `계정 사용량 조회 불가: ${why}` : '계정 사용량 확인 중'];
  if (usage.ai === 'Claude Code' && ais && byKey(ais.claude)) parts.unshift(METHODS[ais.claude.method]);
  $('usage').replaceChildren(...parts.map(text => make('span', '', text)));
}

/* ---------- AI 고르기 ---------- */
const aiNow = $('aiNow'), aiMenu = $('pop-ai');
function closeAiMenu() { closePops(); aiNow.focus(); }
// app.js의 onclick이 먼저 펼치거나 닫는다.
aiNow.addEventListener('click', () => { if (!aiMenu.hidden) aiMenu.querySelector('[aria-checked=true]').focus(); });
aiMenu.addEventListener('click', e => {
  const picked = e.target.closest('[data-ai]');
  if (!picked) return;
  if (picked.dataset.ai !== conf.ai) chooseAi(picked.dataset.ai);
  closeAiMenu();
});
aiMenu.addEventListener('keydown', e => {
  if (e.key === 'Escape') { e.stopPropagation(); closeAiMenu(); }
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
  e.preventDefault();
  const all = [...aiMenu.querySelectorAll('[data-ai]')], step = e.key === 'ArrowDown' ? 1 : -1;
  all[(all.indexOf(document.activeElement) + step + all.length) % all.length].focus();
});
aiMenu.addEventListener('focusout', e => { if (e.relatedTarget && !$('status').contains(e.relatedTarget)) closePops(); });

setInterval(checkUsage, 30000);
// 다른 창에서 로그인을 바꾸고 돌아왔을 수 있다.
addEventListener('focus', usageMayChange);
