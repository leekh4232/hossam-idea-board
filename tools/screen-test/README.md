# 화면 시험 도구

앱의 화면(`ui/`)을 고치지 않고 보이지 않는 WebKit에서 열어 자료, 대화, 만들기의 흐름과 내려받은 AI 대화의 흐름을 보는 도구임. AI를 부르지 않고, 모니터 화면과 클립보드와 앱의 데이터 폴더를 쓰지 않음

## 실행

`playwright-core`와 그 버전에 맞는 WebKit이 있어야 함. 1.59.1과 `webkit-2272`로 돌림

```sh
export PLAYWRIGHT_CORE=<playwright-core 폴더>
node tools/screen-test/run.js --check
node tools/screen-test/run.js
node tools/screen-test/run-chat.js
node tools/screen-test/run-follow.js
node tools/screen-test/run-deep.js
node tools/screen-test/run-fixes.js
```

- `--check`: 앱의 화면을 열지 않고 대역의 명령과 칸 이름이 Rust 코드와 같은지, 입력과 재는 함수가 듣는지 확인. 약 3초
- `run.js`: 자료, 대화, 만들기의 흐름. 약 20초
- `run-chat.js`: 묶음에서 대화 고르기, 정리, 나누기와 재개, 보드에 추가, 이어 가기. 자료는 파일 안에 지어내 둠
- `run-follow.js`: 면을 아래로 내린 채 AI를 부를 때의 진행 안내, 통합에서 빠진 질문과 답이 나온 것으로 보이는 질문에서 이어 가기, 앞 버전의 정리 열기. 약 12초
- `run-deep.js`: 마인드맵에서 하위로 쌓기와 접기, 다시 열기, 포스트잇의 단계, 네 형식의 내보내기와 내보낸 HTML 열기. 보드는 파일 안에 지어내 둠
- `run-fixes.js`: 고친 결함이 되살아나지 않는지 봄. 깨진 설정과 목록의 안내, 닫을 때의 저장과 물음, 다른 곳에서도 바뀐 자료, 정리, 기억의 선택, 풀린 자모로 찾기. 뒤에 장면 이름의 일부를 적으면 그 장면만 돌림. 약 10초
- 앞 단계가 멈추면 준비해 둔 상태에서 다음 단계를 이어 봄
- 결과 위치: `notes/screen-test/`(Git 제외)의 `run/`, `run-chat/`, `run-follow/`, `run-deep/`, `run-fixes/`. 단계별 그림, 대역이 받은 요청(`requests.json`), 맞고 틀린 목록(`result.json`)
- `run.js`에 필요한 자료: `tools/measure-talk`, `tools/measure-make`의 측정 결과와 `notes/read-test`의 지어낸 파일. 모두 Git 제외라 측정한 컴퓨터에만 있음

## 한계

- **`run-deep.js`와 `run-fixes.js`를 뺀 나머지는 지금 그대로 돌릴 수 없음.** 켤 때 작업 폴더를 고르는 화면을 지나는 순서가 아직 없음. 대역(`standin.js`)에는 대화를 열고 저장하는 명령만 옮김
- 앱의 명령은 `standin.js`의 대역이 답함. 규칙은 Rust 코드에서 옮긴 것이라 Rust 코드가 바뀌면 함께 고쳐야 함
- 복사는 고른 글을 받아 두기만 함. 실제 클립보드에 들어가는지는 보지 못함
- AI가 갈래나 근거의 번호를 틀리게 답했을 때 앱이 바로잡는 것은 대역에 없어 보지 못함
- 파일 고르는 창, 저장 창, 실제 파일 쓰기, 한글 조합 입력은 보지 못함
- `run.js`에서 대역의 답은 다른 주제로 잰 것이 섞여 있어 질문과 자료의 내용이 서로 맞지 않음
