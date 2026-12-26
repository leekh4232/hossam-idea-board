'use strict';
/* 불편한 점 보내기. 로그인과 전송은 모두 src-tauri/src/feedback.rs가 하고, 화면에는 브라우저에 입력할 코드만 온다.
   주제, 보드, 대화, 자료의 글은 여기로 가져오지 않는다. 적은 글은 닫거나 앱을 꺼도 남고, 등록하면 지운다. */
const fbBox = $('feedback'), fbTitle = $('fbTitle'), fbBody = $('fbBody');
let fbRun = null;       // 진행 중인 보내기. 취소한 뒤에 늦게 온 알림을 가리는 데도 쓴다
let fbPosting = false;  // 등록 요청을 보내기 시작해 취소할 수 없다
let fbUncertain = false, fbRead = false, fbTimer = 0, fbSaved = Promise.resolve();
const fbDraft = () => ({ title: fbTitle.value, body: fbBody.value, uncertain: fbUncertain });
const fbSay = (...parts) => $('fbStatus').replaceChildren(...parts);
const fbLink = (page, text) => button('text', text, () => fbOpen(page));
const fbMaybe = () => ['이미 등록됐을 수 있습니다. 다시 보내면 같은 이슈가 두 개 생길 수 있으니 먼저 ', fbLink('issues', '이슈 목록'), '을 확인하세요.'];
const fbOpen = page => invoke('open_feedback_page', { page }).catch(e => fbSay(String(e)));

function fbKeep() {
  clearTimeout(fbTimer);
  fbSaved = fbSaved.then(() => invoke('save_feedback', { draft: fbDraft() })).then(() => true, () => false);  // 저장하지 못해도 글은 창에 남는다
  return fbSaved;
}
function fbSync() {
  const busy = !!fbRun;
  fbTitle.readOnly = fbBody.readOnly = busy;
  $('fbOut').disabled = busy; $('fbSend').disabled = busy || !fbTitle.value.trim();
  $('fbClose').textContent = busy ? '취소' : '닫기'; $('fbClose').disabled = fbPosting;
}
async function fbShowLogin() {
  const { signed_in: on, saved } = await invoke('feedback_login');
  $('fbOut').hidden = !on;
  $('fbWho').textContent = !on ? 'GitHub 로그인 안 됨 (전송할 때 로그인)' : saved ? 'GitHub 로그인됨' : 'GitHub 로그인됨 (앱을 끄면 로그아웃)';
  $('fbWho').title = on && !saved ? '이 컴퓨터의 자격 증명 저장소를 쓸 수 없어 로그인 정보를 저장하지 않았습니다.' : '';
}
async function fbShow() {
  closePops();
  if (!fbRead) {
    const { draft, problem, about } = await invoke('open_feedback');
    fbTitle.value = draft.title; fbBody.value = draft.body; fbUncertain = draft.uncertain; fbRead = true;
    $('fbAbout').textContent = `함께 보내는 정보(이것뿐입니다): ${about}`;
    if (problem) fbSay(`적던 글을 불러오지 못했습니다. ${problem}`);
    if (fbUncertain) fbSay('지난번에 보낸 글의 결과를 받지 못했습니다. ', ...fbMaybe());
  }
  fbSync(); if (!fbBox.open) fbBox.showModal();
  fbShowLogin();
}
function fbFinish() {
  fbRun = null; fbPosting = false; $('fbLogin').hidden = true;
  fbSync(); fbShowLogin();
}
function fbClear() {
  fbTitle.value = fbBody.value = ''; fbUncertain = false;
  fbSync(); return fbKeep();
}

/* ---------- 보내기 ---------- */
async function fbGo() {
  const run = fbRun = {}, { Channel } = window.__TAURI__.core, progress = new Channel();
  $('fbAgain').hidden = true; fbSync(); fbSay('GitHub 로그인을 확인하는 중…');
  await fbKeep();
  progress.onmessage = ({ code }) => {
    if (fbRun !== run) return;
    fbPosting = !code; $('fbLogin').hidden = !code; fbSync();
    if (!code) return fbSay('GitHub에 보내는 중…');
    $('fbCode').value = code; $('fbLogin').scrollIntoView({ block: 'nearest' });
    fbSay('브라우저에서 로그인을 마치기를 기다리는 중…'); fbOpen('login');
  };
  let result;
  try { result = await invoke('send_feedback', { draft: fbDraft(), progress }); }
  catch { result = { kind: fbPosting ? 'unknown' : 'failed', text: '예상하지 못한 오류가 났습니다.' }; }
  if (fbRun !== run) return;
  fbFinish();
  if (result.kind === 'sent') { fbClear(); fbSay('보냈습니다. ', fbLink('issue', `이슈 #${result.number} 보기`)); }
  else if (result.kind === 'unknown') { fbUncertain = true; fbSay(`${result.text} `, ...fbMaybe()); }
  else fbSay(`${result.text || '취소했습니다.'}\n쓴 글은 그대로 있습니다.`);
}
// 취소했거나 보내는 중이 아니면 참이다.
async function fbCancel() {
  if (!fbRun) return true;
  if (!await invoke('cancel_feedback')) { fbSay('이미 GitHub에 보내는 중입니다. 결과를 받은 뒤에 닫을 수 있습니다.'); return false; }
  fbFinish(); fbSay('취소했습니다. 쓴 글은 그대로 있습니다.');
  return true;
}
async function fbLeave() {
  if (!await fbCancel()) return;
  fbKeep(); $('fbAgain').hidden = true;
  if (!fbUncertain) fbSay();  // 이미 등록됐을 수 있다는 안내는 다시 열 때도 보인다
  fbBox.close();
}

fbTitle.oninput = fbBody.oninput = () => { fbSync(); clearTimeout(fbTimer); fbTimer = setTimeout(fbKeep, 400); };
$('feedbackOpen').onclick = fbShow;
$('manualOpen').onclick = () => invoke('open_manual').catch(e => say(String(e), 15000));
$('fbSend').onclick = () => { if (!fbUncertain) return fbGo(); $('fbAgain').hidden = false; $('fbAgain').scrollIntoView({ block: 'nearest' }); };
$('fbClose').onclick = () => fbRun ? fbCancel() : fbLeave();
$('fbList').onclick = () => fbOpen('issues');
$('fbResend').onclick = fbGo;
$('fbDone').onclick = () => { $('fbAgain').hidden = true; fbClear(); fbSay(); };
$('fbStay').onclick = () => { $('fbAgain').hidden = true; };
$('fbBrowser').onclick = () => fbOpen('login');
$('fbCopy').onclick = () => {
  $('fbCode').select();
  fbSay(document.execCommand('copy') ? '코드를 복사했습니다. 브라우저에서 로그인을 마치기를 기다리는 중…' : '복사하지 못했습니다. 코드를 직접 입력해 주세요.');
};
$('fbOut').onclick = async () => {
  const done = await invoke('sign_out_feedback'); fbShowLogin();
  fbSay(`${done ? '이 컴퓨터의 로그인 정보를 지웠습니다.' : '이 컴퓨터의 자격 증명 저장소에서 로그인 정보를 지우지 못했습니다.'} 앱에 준 허용까지 거두려면 `, fbLink('revoke', 'GitHub 설정'), '에서 해제하세요.');
};
// 창 바깥을 누르면 쓴 글을 남기고 닫는다. 보내는 중이거나, 창 안에서 글을 고르다 바깥에서 놓았을 때는 닫지 않는다.
let fbOutside = false;
fbBox.onpointerdown = e => { const r = fbBox.getBoundingClientRect(); fbOutside = e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom; };
fbBox.onclick = e => { if (e.target === fbBox && fbOutside && !fbRun) fbLeave(); };
fbBox.oncancel = e => { e.preventDefault(); fbLeave(); };
// Esc를 거듭 누르면 막지 못하고 닫히는 화면 엔진이 있어, 보내는 중이면 다시 연다.
fbBox.onclose = () => { if (fbRun) fbBox.showModal(); };
