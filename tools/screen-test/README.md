# 화면 시험 도구

앱의 화면(`ui/`)을 고치지 않고 보이지 않는 WebKit에서 열어 자료, 대화, 만들기의 흐름을 보는 도구임. AI를 부르지 않고, 모니터 화면과 클립보드와 앱의 데이터 폴더를 쓰지 않음

## 실행

`playwright-core`와 그 버전에 맞는 WebKit이 있어야 함. 1.59.1과 `webkit-2272`로 돌림

```sh
export PLAYWRIGHT_CORE=<playwright-core 폴더>
node tools/screen-test/run.js --check
node tools/screen-test/run.js
```

- `--check`: 앱의 화면을 열지 않고 대역의 명령과 칸 이름이 Rust 코드와 같은지, 입력과 재는 함수가 듣는지 확인. 약 3초
- 옵션 없음: 흐름 전체 실행. 약 20초
- 결과 위치: `notes/screen-test/`(Git 제외). 단계별 그림, 대역이 받은 요청(`requests.json`), 맞고 틀린 목록(`result.json`)
- 필요한 자료: `tools/measure-talk`, `tools/measure-make`의 측정 결과와 `notes/read-test`의 지어낸 파일. 모두 Git 제외라 측정한 컴퓨터에만 있음

## 한계

- 앱의 명령은 `standin.js`의 대역이 답함. 규칙은 Rust 코드에서 옮긴 것이라 Rust 코드가 바뀌면 함께 고쳐야 함
- 복사는 고른 글을 받아 두기만 함. 실제 클립보드에 들어가는지는 보지 못함
- 파일 고르는 창, 저장 창, 실제 파일 쓰기, 한글 조합 입력은 보지 못함
- 대역의 답은 다른 주제로 잰 것이 섞여 있어 질문과 자료의 내용이 서로 맞지 않음
