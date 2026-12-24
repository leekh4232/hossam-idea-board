'use strict';
/* Claude Code와 Codex의 설치와 로그인. 확인, 설치, 로그인은 src-tauri/src/setup.rs가 한다.
   설치는 받을 곳과 설치할 곳을 보이고 「받아서 설치」를 누를 때만 한다. 저절로 하는 것은 있는지 보는 것뿐이다. */
const AIS = { 'Claude Code': 'claude', Codex: 'codex' };
const STEPS = { fetch: '공식 설치 파일을 받는 중', install: '공식 설치기가 받아서 설치하는 중', check: '설치된 것을 확인하는 중' };
let ais = null;         // 앱이 확인한 { claude, codex }. 형식은 setup.rs의 State다
let installing = null;  // 설치하는 중이면 { ai, call, step, since, stopping }
let planned = '';       // 받을 곳과 설치할 곳을 펴 둔 AI
const setupWhy = {};    // AI -> 설치나 로그인이 안 된 까닭
const setupNow = $('setupNow'), setupPop = $('pop-setup');

async function showInstalled() {
  try { ais = await invoke('installed_ais'); } catch (e) { return say(String(e), 8000); }
  drawSetup();
}
// 쓸 수 없으면 무엇이 모자란지, 쓸 수 있으면 빈 글이다. 로그인을 확인하지 못한 것은 모자란 것으로 보지 않는다.
const lackOf = ({ place, version, login }) => !place ? '설치 필요' : !version ? '실행되지 않음' : login === false ? '로그인 필요' : '';
const stateOf = has => lackOf(has) || `${has.version} 버전${has.login ? ', 로그인됨' : ', 로그인은 확인하지 못함'}`;
function openSetup() { if (setupPop.hidden) openPop('setup'); }

async function installAi(ai) {
  const progress = new window.__TAURI__.core.Channel(), mine = installing = { ai, call: nextCall(), step: 'fetch', since: Date.now() };
  progress.onmessage = step => { mine.step = step; drawSetup(); };
  planned = setupWhy[ai] = ''; drawSetup();
  const tick = setInterval(drawElapsed, 1000);
  try { await invoke('install_ai', { ai, call: mine.call, progress }); } catch (e) { setupWhy[ai] = String(e); }
  clearInterval(tick); installing = null;
  await showInstalled(); usageMayChange();
  $('live').textContent = setupWhy[ai] || `${ai}를 설치했습니다`;
}
function stopInstall() { installing.stopping = true; stopCall(installing.call); drawSetup(); }
async function loginTo(ai) {
  setupWhy[ai] = '';
  if (ai === 'Codex') return codexLogin();
  try { await invoke('claude_login'); say('열린 터미널 창의 안내에 따라 로그인한 뒤 이 앱으로 돌아오세요', 10000); } catch (e) { setupWhy[ai] = String(e); }
  drawSetup();
}

/* ---------- 그리기 ---------- */
function elapsed() { const s = Math.floor((Date.now() - installing.since) / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; }
function drawElapsed() { const el = $('setupTime'); if (el) el.textContent = elapsed(); }
function planEls(ai, { script, files, into, changes }) {
  const list = make('ul'), row = make('div', 'row');
  list.append(...[`설치 파일: ${script}`, `실행 파일: ${files}에서 200~350MB를 받음`, `설치할 위치: ${into}`, ...changes].map(text => make('li', '', text)));
  row.append(button('small', '받아서 설치', () => installAi(ai)), button('small', '취소', () => { planned = ''; drawSetup(); }));
  return [make('p', '', `${ai}를 만든 회사의 공식 설치 파일을 그대로 실행합니다. 관리자 권한은 필요 없습니다. 누르면 그 회사의 약관에 따라 쓰게 됩니다.`), list, row];
}
function setupEls(ai) {
  const has = ais[AIS[ai]], { place, version, older_than: wanted, plan } = has, els = [make('h3', '', ai)], row = make('div', 'row'), why = setupWhy[ai];
  if (why) els.push(make('p', 'why', why));
  if (installing && installing.ai === ai) {
    const line = make('p', '', installing.stopping ? '그만두는 중입니다. ' : `${STEPS[installing.step]}입니다. 인터넷에 따라 몇 분 걸리고, 그동안 앱을 계속 쓸 수 있습니다. `), time = make('b', '', elapsed());
    time.id = 'setupTime'; line.append(time);
    row.append(Object.assign(button('small', '그만두기', stopInstall), { disabled: !!installing.stopping }));
    return [...els, line, row];
  }
  if (ai === 'Codex' && signingIn) {
    row.append(button('small', '그만두기', () => stopCall(signingIn)));
    return [...els, make('p', '', SIGNING_IN), row];
  }
  els.push(make('p', '', `${place ? '' : '이 컴퓨터에서 찾지 못함. '}${stateOf(has)}`));
  if (place && !version) els.push(make('p', '', `${place}에 있지만 실행되지 않습니다.${plan ? '' : ' 설치했던 방법으로 다시 설치해 주세요.'}`));
  if (wanted) els.push(make('p', '', `이 앱에서 확인한 ${wanted}보다 낮은 버전이라 안 되는 것이 있을 수 있습니다. 설치했던 방법으로 새 버전으로 올려 주세요.`));
  if (plan && planned === ai) return [...els, ...planEls(ai, plan)];
  if (plan) row.append(Object.assign(button('small', why ? '다시 시도' : '설치', () => { planned = ai; drawSetup(); }), { disabled: !!installing }));
  if (version && has.login === false) {
    els.push(make('p', '', ai === 'Codex' ? '이 앱에서만 쓸 로그인입니다. 누르면 브라우저가 열립니다.' : '누르면 터미널 창이 열리고, Claude Code가 브라우저에서 로그인하게 합니다. 무료 계정으로는 쓸 수 없습니다. 터미널에서 claude auth login을 직접 실행해도 됩니다.'));
    row.append(button('small', `${ai} 로그인`, () => loginTo(ai)));
  }
  if (lackOf(has) || wanted) row.append(button('small', '공식 설치 페이지', () => invoke('open_ai_page', { ai }).catch(e => say(String(e), 15000))));
  if (row.childElementCount) els.push(row);
  return els;
}
// 설치하는 중이거나, 지금 고른 AI를 쓸 수 없을 때만 상태표시줄에 단추를 보인다.
function drawSetup() {
  if (!ais) return;
  for (const name of Object.values(AIS)) document.querySelectorAll('.has-' + name).forEach(el => { el.textContent = stateOf(ais[name]); });
  showCodex();
  const lack = lackOf(ais[AIS[conf.ai]]);
  setupNow.hidden = !installing && !lack;
  setupNow.textContent = installing ? `${installing.ai} 설치하는 중` : `${conf.ai} ${lack}`;
  setupPop.replaceChildren(make('h2', '', 'AI 설치와 로그인'), ...Object.keys(AIS).flatMap(setupEls));
}
$('setupOpen').onclick = () => openPop('setup');
addEventListener('DOMContentLoaded', showInstalled);
// 터미널에서 설치하거나 로그인하고 돌아왔을 수 있다.
addEventListener('focus', () => { if (ais && !installing && !signingIn && lackOf(ais[AIS[conf.ai]])) showInstalled(); });
