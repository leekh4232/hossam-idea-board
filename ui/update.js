'use strict';
/* 새 버전의 알림과 설치. 확인, 내려받기, 설치는 src-tauri/src/update.rs가 한다.
   켤 때 저절로 하는 것은 확인뿐이고, 찾았을 때만 상태표시줄에 단추를 보인다. 실패는 사람이 확인을 눌렀을 때만 창에 보인다. */
// step: checking(확인 중), failed(확인하지 못함), none(최신), found(새 버전 있음), loading(내려받는 중), ready(설치할 수 있음), installing(저장하고 설치하는 중)
let fresh = { step: 'checking' };  // { step, current, version, notes, why(까닭), got, total(받은 양과 전체 양, 바이트) }
const updateNow = $('updateNow'), updatePop = $('pop-update');

async function checkUpdate() {
  fresh = { step: 'checking' }; drawUpdate();
  try {
    const { current, update } = await invoke('check_update');
    fresh = { step: update ? 'found' : 'none', current, ...update };
    if (update) $('live').textContent = `${update.version} 버전이 나왔습니다. 상태표시줄에서 볼 수 있습니다`;
  } catch (e) { fresh = { step: 'failed', why: String(e) }; }
  drawUpdate();
}
async function downloadUpdate() {
  const progress = new window.__TAURI__.core.Channel();
  progress.onmessage = now => { if (fresh.step === 'loading') { Object.assign(fresh, now); drawUpdate(); } };
  Object.assign(fresh, { step: 'loading', why: '', got: 0, total: null }); drawUpdate();
  try { await invoke('download_update', { progress }); fresh.step = 'ready'; } catch (e) { Object.assign(fresh, { step: 'found', why: String(e) }); }
  drawUpdate();
}
async function installUpdate() {
  Object.assign(fresh, { step: 'installing', why: '' }); drawUpdate();
  if (document.activeElement) document.activeElement.blur();  // 고치던 이름과 글을 확정한다
  clearTimeout(timer); app.inert = true;  // 저장한 뒤에 더 적거나 AI를 부르지 못하게 한다
  let why = await whyNotRestart();
  if (!why) try { return await invoke('install_update'); } catch (e) { why = String(e); }
  app.inert = false; schedule();
  Object.assign(fresh, { step: 'ready', why }); drawUpdate();
}
// 저절로 저장되는 것을 기다리지 않고 모두 저장한다. talk는 대화와 보드, rest는 나머지를 저장했으면 true다.
async function saveAll() {
  const talk = !cur || await stored() && lastTyped === ans.value;
  const others = await Promise.all([keepDrafts(), keepPastes(), !fbRead || fbKeep(), settingsSaving]);
  return { talk, rest: !others.includes(false) };
}
// 저장하지 않아 앱이 끝나면 사라지는 것의 이름.
const unsaved = () => [
  [isDirty(), '자료에서 확인하지 않은 변경'], [inp.value.trim(), '「바로 적기」의 입력 칸에 적던 글'], [talk.memoryDraft, '저장하지 않은 오래된 문답의 기억'],
  [[...follows.values()].some(f => f.answer.trim()), '가져온 대화에서 이어 가려고 적던 답'],
].filter(([has]) => has).map(([, name]) => name);
// 쓰던 것을 모두 저장한다. 다시 시작하면 잃을 것이 남았으면 그 까닭을 준다.
async function whyNotRestart() {
  const kept = await saveAll();
  if (!kept.talk || !kept.rest) return '저장하지 못한 글이 있어 다시 시작하지 않았습니다. 작업 폴더가 그대로 있는지 확인하고 다시 눌러 주세요.';
  if (aiCalls || busy || talk.status === 'wait' || signingIn || installing) return 'AI의 답이나 설치, 로그인을 기다리는 중이라 다시 시작하지 않았습니다. 끝난 뒤에 다시 눌러 주세요.';
  if (working) return '자료에서 하던 일이 끝나지 않아 다시 시작하지 않았습니다. 끝난 뒤에 다시 눌러 주세요.';
  const left = unsaved();
  return left.length ? `다시 시작하면 사라지는 것이 있습니다. 먼저 보관하거나 지워 주세요: ${left.join(', ')}` : '';
}

/* ---------- 앱 닫기 ---------- */
// 창을 닫거나 앱을 종료하려 할 때 src-tauri/src/closing.rs가 알린다. 사라질 것이 있을 때만 묻고, 저장이 되지 않거나 오래 걸려도 닫을 수 있게 한다.
const SAVE_WAIT = 5000;
let closing = false;
async function closeApp() {
  const answer = step => invoke('answer_close', { step });
  answer('heard');
  if (closing) return;
  closing = true;
  if (document.activeElement) document.activeElement.blur();
  app.inert = true;
  const saved = await Promise.race([saveAll().catch(() => ({})), new Promise(done => setTimeout(done, SAVE_WAIT, {}))]);
  app.inert = false;
  const left = unsaved();
  // 이미 물은 것이 떠 있으면 화면의 글은 따로 저장되어 있고, 폴더에 쓰지 못해 이 컴퓨터에 따로 둔 글도 다시 열 때 되살릴 수 있다.
  if (!saved.rest || !(saved.talk || rescued || asking)) left.unshift('작업 폴더에 저장하지 못한 글');
  if (!left.length) return answer('close');
  answer('ask');
  const picked = await choose('앱을 닫으면 사라지는 것이 있습니다', left, [['stay', '계속 쓰기'], ['close', '그래도 닫기']]);
  closing = false;
  answer(picked === 'close' ? 'close' : 'stay');
}
addEventListener('DOMContentLoaded', () => {
  const screen = new window.__TAURI__.core.Channel(); screen.onmessage = closeApp;
  invoke('watch_close', { screen });
});

/* ---------- 그리기 ---------- */
function drawUpdate() {
  const { step, current, version, notes, why, got, total } = fresh, row = make('div', 'row');
  const done = !total ? `${(got / 1e6).toFixed(1)}MB` : `${Math.floor(got / total * 100)}%`;
  const [short, long] = {
    checking: ['', '새 버전이 있는지 확인하는 중입니다.'],
    failed: ['', ''],
    none: ['', `지금 쓰는 ${current} 버전이 최신입니다.`],
    found: [why ? '새 버전을 내려받지 못함' : `새 버전 ${version}`, `${version} 버전이 나왔습니다. 지금 쓰는 것은 ${current} 버전입니다.`],
    loading: [`새 버전 내려받는 중 ${done}`, `${version} 버전을 내려받는 중입니다. ${done} 받았습니다. 그동안 앱을 계속 쓸 수 있습니다.`],
    ready: [why ? '새 버전을 설치하지 못함' : `새 버전 ${version} 설치하기`, `${version} 버전을 내려받았습니다. 누르면 쓰던 글을 저장한 뒤 설치하고 앱을 다시 시작합니다. 자료와 만들기에서 골라 둔 표시와 「빠진 정보」에 적은 것은 남지 않습니다.`],
    installing: ['설치하는 중', '쓰던 글을 저장하고 설치하는 중입니다. 끝나면 앱이 다시 시작됩니다.'],
  }[step];
  updateNow.hidden = !short; updateNow.textContent = short;
  if (step === 'failed' || step === 'none') row.append(button('small', '다시 확인', checkUpdate));
  if (step === 'found') row.append(button('small', why ? '다시 내려받기' : '내려받기', downloadUpdate));
  if (step === 'ready') row.append(button('small', why ? '다시 시도' : '설치하고 다시 시작', installUpdate));
  if (why) row.append(button('small', '내려받기 페이지', () => invoke('open_update_page').catch(e => say(String(e), 15000))));
  updatePop.replaceChildren(make('h2', '', '업데이트'), ...[why, long].filter(Boolean).map(text => make('p', '', text)), row, ...(notes ? [make('h3', '', '바뀐 점'), make('p', 'notes', notes)] : []));
}
$('updateCheck').onclick = () => { openPop('update'); if (['failed', 'none', 'found'].includes(fresh.step)) checkUpdate(); };
addEventListener('DOMContentLoaded', checkUpdate);
