// 앱이 새 버전을 알아보는 latest.json을 만든다. 배포 워크플로가 두 운영체제의 빌드를 모두 받은 뒤에 부른다.
// 쓰는 법: node tools/release/latest.mjs <설치 파일과 서명이 든 폴더> <버전>
import fs from 'node:fs';
import path from 'node:path';

const [dir, version] = process.argv.slice(2);
const FILES = {
  'darwin-aarch64': 'hossam-idea-board-macos-arm64.app.tar.gz',
  'windows-x86_64': 'hossam-idea-board-windows-x64-setup.exe',
};
const read = file => fs.readFileSync(file, 'utf8');
const fail = why => { console.error(`::error::${why}`); process.exit(1); };

// 키와 서명은 minisign의 글을 base64로 한 번 더 감싼 것이다. 둘째 줄의 3~10번째 바이트가 키의 번호다.
const keyOf = wrapped => Buffer.from(Buffer.from(wrapped, 'base64').toString().split('\n')[1], 'base64').subarray(2, 10).toString('hex');
const { pubkey } = JSON.parse(read('src-tauri/tauri.conf.json')).plugins.updater;

const platforms = {};
for (const [target, file] of Object.entries(FILES)) {
  const signature = read(path.join(dir, `${file}.sig`)).trim();
  // 다르면 Tauri는 경고만 하고 넘어가지만, 이 버전을 받은 앱은 모두 설치에 실패한다.
  if (keyOf(signature) !== keyOf(pubkey)) fail(`${file}을 서명한 키가 앱에 든 공개 키와 다름`);
  platforms[target] = { signature, url: `https://github.com/leekh4232/hossam-idea-board/releases/download/v${version}/${file}` };
}

// 릴리스 글에서 이 버전의 절(「## 0.0.4에서 바뀐 점」)만 골라, 앱이 글자 그대로 보이도록 마크다운의 표시를 뺀다.
const notes = read('.github/release-notes.md').split(/^## /m).filter(part => part.startsWith(`${version}에서`))
  .join('\n').replace(/\*\*/g, '').replace(/\[([^\]]+)\]\([^)]+\)/g, '$1').replace(/\n{2,}/g, '\n').trim();
if (!notes) fail(`.github/release-notes.md에 「## ${version}에서 바뀐 점」이 없음`);

fs.writeFileSync(path.join(dir, 'latest.json'), JSON.stringify({ version, notes, pub_date: new Date().toISOString(), platforms }, null, 2));
