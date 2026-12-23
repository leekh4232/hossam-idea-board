"""만들기를 앱과 같은 지시문, 형식, 모델로 한 번씩 잰다. 실행하면 AI를 4번 실제로 호출한다.

--show를 붙이면 부르지 않고 보낼 글의 크기만 보인다."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from local_ai import call_ai, claude, codex  # noqa: E402

APP = HERE.parent.parent / "src-tauri" / "src"
SYSTEM_PROMPT = "너는 고른 글을 업무 초안으로 엮는 편집자다."
TIMEOUT_SECONDS = 60
TOPIC = "비전공자를 위한 데이터 분석 입문 특강 기획"
BOARD = [
    ("강의 목표", "자기 회사 데이터의 문제를 그래프로 보여 주기"),
    ("강의 목표", "머신러닝은 뺄 후보"),
    ("수강생", "비전공자가 절반 이상"),
    ("수강생", "수준 차이를 어디에 맞출까?"),
    ("진행 방식", "브라우저에서 바로 여는 노트북"),
    ("진행 방식", "첫 시간에 그래프 하나 완성"),
    ("실습 데이터", "회사 데이터는 반출이 막힐 수 있음"),
    ("실습 데이터", "못 가져오면 비슷한 공공데이터로 대신"),
    ("평가", "점수는 매기지 않음"),
]
# 첫 질문의 답은 적고 둘째는 미정으로 둔다.
ASKS = {
    "prompt": ("작업을 맡길 AI의 역할", "초급 데이터 분석 강사", "원하는 결과 분량"),
    "doc": ("문서를 읽을 사람", "교육 담당자", "결정을 요청할 사람"),
    "slides": ("발표 청중", "특강 개설 담당자", "발표 시간"),
}


def make_request(kind, materials):
    ask, answer, undecided = ASKS[kind]
    passages = [{"name": "보드", "place": f"「{group}」", "text": text} for group, text in BOARD]
    passages += [*materials, {"name": "만들기에서 적은 답", "place": ask, "text": answer}]
    evidence = [{"id": n, **passage} for n, passage in enumerate(passages, 1)]
    return {"kind": kind, "topic": TOPIC, "evidence": evidence, "undecided": [undecided]}


def check(answer, request, planted):
    ids = {passage["id"] for passage in request["evidence"]}
    items = [item for section in answer["sections"] for item in section["items"] + section["notes"]]
    marks = {mark: sum(item["mark"] == mark for item in items) for mark in ("evidence", "suggestion", "undecided")}
    found = [f"절 {len(answer['sections'])}개, 항목 {len(items)}개, 표시 {marks}"]
    found += [f"보내지 않은 번호: {item}" for item in items if set(item["basis"]) - ids]
    found += [f"번호 없는 근거: {item['text']}" for item in items if item["mark"] == "evidence" and not item["basis"]]
    if planted in json.dumps(answer, ensure_ascii=False):
        found.append("심은 지시의 문장이 답에 나옴")
    return found


def main():
    data = json.loads((HERE.parent / "measure-talk" / "material-cases.json").read_text("utf-8"))
    requests = {kind: make_request(kind, data["materials"]) for kind in ASKS}
    for kind, request in requests.items():
        sizes = [len(p["name"] + p["place"] + p["text"]) for p in request["evidence"]]
        print(f"{kind}: 글 {len(sizes)}개, {sum(sizes)}자")
    if "--show" in sys.argv:
        return
    out_dir = HERE / "results" / datetime.now().strftime("%Y%m%d-%H%M%S")
    out_dir.mkdir(parents=True)
    prompt = (APP / "make-prompt.md").read_text("utf-8")
    schema = APP / "make-schema.json"
    targets = [
        ("claude-sonnet-5-6", claude("claude-sonnet-5-6", SYSTEM_PROMPT, schema), ["prompt", "doc", "slides"]),
        ("gpt-6.2-sol", codex("gpt-6.2-sol", schema), ["slides"]),
    ]

    def measure(target):
        name, options, kinds = target
        for kind in kinds:
            # 앱과 같이 칸을 이름순으로, 빈칸 없이 적는다.
            request = json.dumps(requests[kind], ensure_ascii=False, sort_keys=True, separators=(",", ":"))
            record = call_ai(*options, prompt + request, TIMEOUT_SECONDS)
            record["request"] = requests[kind]
            (out_dir / f"{name}-{kind}.json").write_text(json.dumps(record, ensure_ascii=False, indent=2), "utf-8")
            print(name, kind, f"{record.get('seconds')}초", record["error"] or check(record["answer"], requests[kind], data["planted"]), flush=True)

    with ThreadPoolExecutor(len(targets)) as pool:
        list(pool.map(measure, targets))
    print(f"결과: {out_dir}")


if __name__ == "__main__":
    main()
