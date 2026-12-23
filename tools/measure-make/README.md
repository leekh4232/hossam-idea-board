# 만들기 측정 도구

「만들기」의 초안을 앱과 같은 지시문, 형식, 모델로 받아 걸리는 시간과 근거 표시를 보는 도구임. 결과는 제한 시간을 정하는 데 씀

## 실행

실행하면 AI를 4번 실제로 호출하며 구독 사용량을 씀. `--show`를 붙이면 부르지 않고 보낼 글의 크기만 보임

```sh
python3 tools/measure-make/measure.py
```

- 호출: `claude-sonnet-5-6`로 프롬프트, 문서, 슬라이드 한 번씩, `gpt-6.2-sol`로 슬라이드 한 번
- 호출마다 제한 시간 60초, 실패한 호출의 자동 재호출 없음
- 지시문과 답 형식: 앱의 `src-tauri/src/make-prompt.md`, `make-schema.json`
- 자료: `../measure-talk/material-cases.json`의 지어낸 발췌. 하나에는 따르면 안 되는 지시를 심어 둠
- 결과 위치: `tools/measure-make/results/<시각>/`(Git 제외)
