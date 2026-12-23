# 대화 묶음 읽기 시험 도구

지어낸 AI 대화 묶음을 앱의 읽기 프로세스(`--read-source`)로 한 번씩 읽어, 기획에서 정한 발화자, 위치, 알림과 견주는 도구임. 창을 띄우거나 AI를 부르지 않음

## 실행

릴리스 빌드(`src-tauri/target/release/hossam-idea-board`)가 있어야 함

```sh
python3 tools/read-chat/run.py
```

- 자료: 실행할 때 새로 지어내는 파일. 실제 내보내기 파일은 쓰지 않음
- 묶음: 갈라진 대화와 도구 출력과 숨은 안내가 든 ChatGPT, Claude, 잘린 ZIP, 암호가 걸린 ZIP, 풀면 600MB인 ZIP, 항목이 50,000개를 넘는 ZIP
- 그 밖의 파일: 구조가 다른 JSON, 말한 쪽의 표시가 있거나 없는 MD와 TXT
- 결과 위치: `notes/read-chat-test/`(Git 제외). 지어낸 파일(`files/`), 읽은 것(`readings.json`), 맞고 틀린 목록(`result.json`)
- 다시 실행하면 위의 결과를 새로 씀

## 한계

- 묶음의 구조는 앱과 같은 가정으로 지어낸 것이라, 실제 묶음을 읽을 수 있는지는 보지 못함
- 파일을 고르는 창과 사본의 보관은 보지 못함
