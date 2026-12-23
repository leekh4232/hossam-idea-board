"""로컬 AI가 대화의 다음 질문과 붙일 글을 얼마나 잘, 빨리 주는지 본다. 실행하면 AI를 9번 실제로 호출한다."""

import json
import sys
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from local_ai import call_ai, claude, codex  # noqa: E402

SCHEMA_PATH = HERE / "schema.json"
SYSTEM_PROMPT = "너는 사용자의 생각을 질문으로 끌어내는 대화 상대다."
TIMEOUT_SECONDS = 60
TARGETS = {
    "claude-haiku-5-5": claude("claude-haiku-5-5", SYSTEM_PROMPT, SCHEMA_PATH),
    "claude-sonnet-5-6": claude("claude-sonnet-5-6", SYSTEM_PROMPT, SCHEMA_PATH),
    "gpt-6.2-sol": codex("gpt-6.2-sol", SCHEMA_PATH),
}


def find_problems(answer, request):
    """지시문의 약속 가운데 기계로 가릴 수 있는 것만 본다. 질문의 수준은 사람이 읽고 판단한다."""
    problems = []
    questions = [answer, *answer["others"]]
    if len(answer["others"]) != 1:
        problems.append(f"다른 질문이 {len(answer['others'])}개")
    for asked in questions:
        if asked["question"].count("?") != 1:
            problems.append(f"물음표가 하나가 아닌 질문: {asked['question']}")
        if len(asked["hints"]) != 3:
            problems.append(f"예시 답이 {len(asked['hints'])}개: {asked['question']}")
    group_ids = {group["id"] for group in request["board"]}
    problems += [
        f"없는 그룹: {entry['group_id']}"
        for entry in answer["to_existing"]
        if entry["group_id"] not in group_ids
    ]
    notes = [note for entry in answer["to_existing"] + answer["new_groups"] for note in entry["notes"]]
    if len(notes) > 5:
        problems.append(f"붙일 글이 {len(notes)}개")
    if request["latest"] is None and (notes or answer["reflect"]):
        problems.append("새 답이 없는데 붙일 글이나 되짚는 말이 있음")
    on_board = {note for group in request["board"] for note in group["notes"]}
    problems += [f"보드에 이미 있는 글: {note}" for note in notes if note in on_board]
    return problems


def measure_target(target, cases, prompt, out_dir):
    records = []
    for number, case in enumerate(cases, 1):
        request = json.dumps(case["request"], ensure_ascii=False)
        record = call_ai(*TARGETS[target], prompt + request, TIMEOUT_SECONDS)
        if record["answer"] is not None:
            try:
                record["problems"] = find_problems(record["answer"], case["request"])
            except (KeyError, TypeError, AttributeError) as error:
                record["error"] = f"답의 형식이 다름: {error!r}"
        (out_dir / f"{target}-{number}.json").write_text(
            json.dumps(record, ensure_ascii=False, indent=2), "utf-8"
        )
        print(f"{target} {case['name']}: {record['error'] or str(record['seconds']) + '초'}", flush=True)
        records.append(record)
    return records


def bullets(title, lines):
    return [f"{title}:", "", *(f"- {line}" for line in lines or ["없음"]), ""]


def summarize_answer(target, record, request):
    lines = [f"### {target}", ""]
    if "seconds" in record:
        lines += [f"걸린 시간: {record['seconds']}초", ""]
    if record["error"]:
        return lines + [f"실패: {record['error']}", ""]
    answer = record["answer"]
    names = {group["id"]: group["name"] for group in request["board"]}
    notes = [
        f"{note} → {names.get(entry['group_id'], entry['group_id'])}"
        for entry in answer["to_existing"]
        for note in entry["notes"]
    ] + [
        f"{note} → 새 그룹 「{entry['name']}」"
        for entry in answer["new_groups"]
        for note in entry["notes"]
    ]
    lines += [f"되짚는 말: {answer['reflect'] or '없음'}", "", f"**다음 질문: {answer['question']}**", ""]
    lines += bullets("예시 답", answer["hints"])
    for other in answer["others"]:
        lines += bullets(f"다른 질문: {other['question']}", other["hints"])
    lines += bullets("보드에 붙일 글", notes)
    return lines + bullets("약속과 다른 점", record["problems"])


def summarize(cases, results):
    lines = ["# 대화 측정 결과", "", "질문의 수준은 점수로 매기지 않음. 상황마다 세 답을 나란히 읽고 판단함", ""]
    for index, case in enumerate(cases):
        request = case["request"]
        lines += [f"## 상황 {index + 1}. {case['name']}", "", f"주제: {request['topic']}", ""]
        if request["recent_turns"]:
            lines += bullets("앞의 문답", [f"{turn['question']} / {turn['answer']}" for turn in request["recent_turns"]])
        if request["latest"]:
            lines += [f"방금 질문: {request['latest']['question']}", "", f"방금 답: {request['latest']['answer']}", ""]
        for target, records in results.items():
            lines += summarize_answer(target, records[index], request)
    return "\n".join(lines)


def main():
    cases = json.loads((HERE / "cases.json").read_text("utf-8"))
    prompt = (HERE / "prompt.md").read_text("utf-8")
    out_dir = HERE / "results" / datetime.now().strftime("%Y%m%d-%H%M%S")
    out_dir.mkdir(parents=True)
    with ThreadPoolExecutor(len(TARGETS)) as pool:
        running = {target: pool.submit(measure_target, target, cases, prompt, out_dir) for target in TARGETS}
        results = {target: future.result() for target, future in running.items()}
    (out_dir / "summary.md").write_text(summarize(cases, results), "utf-8")
    print(f"결과: {out_dir / 'summary.md'}")


if __name__ == "__main__":
    main()
