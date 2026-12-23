"""로컬 AI가 한국어 글을 묶는 품질과 시간을 잰다. 실행하면 AI를 최대 4번 실제로 호출한다."""

import json
import os
import signal
import subprocess
import tempfile
import time
from collections import Counter
from datetime import datetime
from itertools import combinations
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCHEMA_PATH = HERE / "schema.json"
TIMEOUT_SECONDS = 120

# API 키와 상위 세션의 설정이 섞이지 않도록 이 변수만 넘긴다. 로그인은 CLI가 HOME에서 스스로 찾는다.
PASSED_ENV = ("HOME", "PATH", "USER", "LOGNAME", "SHELL", "LANG", "TMPDIR")

CLAUDE_COMMAND = [
    "claude", "-p",
    "--model", "claude-haiku-5-5",
    "--effort", "low",
    "--safe-mode",
    "--strict-mcp-config",
    "--disable-slash-commands",
    "--tools", "",
    "--system-prompt", "너는 짧은 글을 주제별로 묶는 분류기다.",
    "--no-session-persistence",
    "--output-format", "json",
    "--json-schema", json.dumps(json.loads(SCHEMA_PATH.read_text("utf-8"))),
]
# CLI 안에서 일어나는 재시도도 막아야 한 번의 호출 시간을 잴 수 있다.
CLAUDE_ENV = {"CLAUDE_CODE_MAX_RETRIES": "0", "MAX_STRUCTURED_OUTPUT_RETRIES": "1"}

CODEX_COMMAND = [
    "codex", "exec",
    "--model", "gpt-6-luna",
    "-c", 'model_reasoning_effort="low"',
    "--ignore-user-config",
    "--ignore-rules",
    "--ephemeral",
    "--skip-git-repo-check",
    "--sandbox", "read-only",
    "--no-subagents",
    "--disable", "shell_tool",
    "--disable", "view_image",
    "--disable", "image_generation",
    "--disable", "hooks",
    "--disable", "plugins",
    "--disable", "apps",
    "--disable", "unbounded_connection_retries",
    "-c", 'web_search="disabled"',
    "-c", "skills.include_instructions=false",
    "-c", "include_environment_context=false",
    "--json",
    "--output-schema", str(SCHEMA_PATH),
    "-",
]
# 읽기 전용 샌드박스는 파일 읽기를 막지 않는다. none이면 파일과 명령을 다룰 실행 환경 자체가 없다.
CODEX_ENV = {"CODEX_EXEC_SERVER_URL": "none"}


def parse_claude(stdout):
    result = json.loads(stdout)
    if result["is_error"] or "structured_output" not in result:
        raise ValueError(f"정해진 형식의 답이 없음: {result.get('subtype')}")
    return result["structured_output"]


def parse_codex(stdout):
    events = [json.loads(line) for line in stdout.splitlines() if line.strip()]
    messages = [
        event["item"]["text"]
        for event in events
        if event["type"] == "item.completed" and event["item"]["type"] == "agent_message"
    ]
    if not messages:
        raise ValueError("답 메시지가 없음")
    return json.loads(messages[-1])


AIS = {
    "claude": (CLAUDE_COMMAND, CLAUDE_ENV, parse_claude),
    "codex": (CODEX_COMMAND, CODEX_ENV, parse_codex),
}


def call_ai(command, extra_env, parse, prompt):
    env = {name: os.environ[name] for name in PASSED_ENV if name in os.environ} | extra_env
    record = {"command": command, "prompt": prompt, "answer": None, "error": None}
    with tempfile.TemporaryDirectory() as empty_dir:
        started = time.perf_counter()
        process = subprocess.Popen(
            command, cwd=empty_dir, env=env, text=True, encoding="utf-8", start_new_session=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        try:
            stdout, stderr = process.communicate(prompt, timeout=TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired:
            # CLI가 띄운 하위 프로세스까지 끝내야 출력 통로가 닫힌다.
            os.killpg(process.pid, signal.SIGKILL)
            stdout, stderr = process.communicate()
            record["error"] = f"제한 시간 {TIMEOUT_SECONDS}초 초과"
        record["seconds"] = round(time.perf_counter() - started, 2)
    record |= {"exit_code": process.returncode, "stdout": stdout, "stderr": stderr}
    if record["error"] is None and process.returncode != 0:
        record["error"] = f"종료 코드 {process.returncode}"
    if record["error"] is None:
        try:
            record["answer"] = parse(stdout)
        except (ValueError, KeyError, TypeError) as error:
            record["error"] = f"답을 읽지 못함: {error!r}"
    return record


def apply_answer(groups, new_items, answer):
    """앱의 규칙대로 답을 반영한다. 없는 번호는 버리고, 중복은 처음 것만 쓰고, 기존 글은 옮기지 않는다."""
    groups = [group | {"items": list(group["items"])} for group in groups]
    by_id = {group["id"]: group for group in groups}
    waiting = {item["id"]: item for item in new_items}
    requested = set(waiting)
    already_grouped = {item["id"] for group in groups for item in group["items"]}
    returned = []
    unknown_groups = []

    def place(group, item_ids):
        returned.extend(item_ids)
        for item_id in item_ids:
            if group and item_id in waiting:
                group["items"].append(waiting.pop(item_id))

    for entry in answer["to_existing"]:
        group = by_id.get(entry["group_id"])
        if group is None:
            unknown_groups.append(entry["group_id"])
        place(group, entry["item_ids"])
    for entry in answer["new_groups"]:
        group = {"id": f"g{len(groups) + 1}", "name": entry["name"], "items": []}
        place(group, entry["item_ids"])
        if group["items"]:
            groups.append(group)

    counts = Counter(returned)
    checks = {
        # 없는 그룹에 넣은 글도 앱에서는 미분류로 남으므로 함께 센다.
        "빠진 번호": sorted(waiting),
        "없는 번호": sorted(set(returned) - requested - already_grouped),
        "중복 번호": sorted(item_id for item_id, count in counts.items() if count > 1),
        "답에 적힌 기존 글": sorted(set(returned) & already_grouped),
        "없는 그룹": unknown_groups,
    }
    return groups, checks


def pair_agreement(groups, expected, new_ids):
    """새 글이 낀 글 쌍마다 '같은 그룹인가'를 사람의 기대와 비교한다. 기대가 둘 이상인 애매한 글은 뺀다."""
    group_of = {item["id"]: group["id"] for group in groups for item in group["items"]}
    known_ids = sorted({*group_of, *new_ids})
    clear_ids = [item_id for item_id in known_ids if len(expected[item_id]) == 1]
    both = ai_only = human_only = 0
    for a, b in combinations(clear_ids, 2):
        if a not in new_ids and b not in new_ids:
            continue
        ai_same = a in group_of and group_of[a] == group_of.get(b)
        human_same = expected[a] == expected[b]
        both += ai_same and human_same
        ai_only += ai_same and not human_same
        human_only += human_same and not ai_same
    total = 2 * both + ai_only + human_only
    return {
        "일치도": round(2 * both / total, 3) if total else None,
        "함께 묶은 쌍": both,
        "잘못 묶은 쌍": ai_only,
        "떼어 놓은 쌍": human_only,
    }


def measure_step(ai, groups, new_items, expected):
    prompt = (HERE / "prompt.md").read_text("utf-8") + json.dumps(
        {"groups": groups, "new_items": new_items}, ensure_ascii=False
    )
    record = call_ai(*AIS[ai], prompt)
    if record["answer"] is not None:
        new_ids = {item["id"] for item in new_items}
        record["groups"], record["checks"] = apply_answer(groups, new_items, record["answer"])
        record["agreement"] = pair_agreement(record["groups"], expected, new_ids)
    return record


def summarize(title, record, expected):
    lines = [f"## {title}", ""]
    if "seconds" in record:
        lines.append(f"- 걸린 시간: {record['seconds']}초")
    if record["error"]:
        return lines + [f"- 실패: {record['error']}", ""]
    lines += [f"- {name}: {value or '없음'}" for name, value in record["checks"].items()]
    lines += [f"- {name}: {value}" for name, value in record["agreement"].items()]
    for group in record["groups"]:
        lines += ["", f"### {group['name']}", ""]
        lines += [
            f"- {item['id']}. {item['text']} (기대: {', '.join(expected[item['id']])})"
            for item in group["items"]
        ]
    return lines + [""]


def main():
    samples = json.loads((HERE / "samples.json").read_text("utf-8"))
    expected = {int(key): value for key, value in json.loads((HERE / "expected.json").read_text("utf-8")).items()}
    out_dir = HERE / "results" / datetime.now().strftime("%Y%m%d-%H%M%S")
    out_dir.mkdir(parents=True)
    summary = ["# 로컬 AI 묶기 측정 결과", ""]

    for ai in AIS:
        groups = []
        for step, title in (("initial", "30개 처음 묶기"), ("added", "5개 추가하기")):
            if groups is None:
                record = {"error": "처음 묶기가 실패해 호출하지 않음"}
            else:
                record = measure_step(ai, groups, samples[step], expected)
                groups = record.get("groups")
            # 뒤의 호출이 실패해도 앞의 결과가 남도록 호출마다 저장한다.
            (out_dir / f"{ai}-{step}.json").write_text(
                json.dumps(record, ensure_ascii=False, indent=2), "utf-8"
            )
            summary += summarize(f"{ai}: {title}", record, expected)
            (out_dir / "summary.md").write_text("\n".join(summary), "utf-8")
            print(f"{ai} {title}: {record['error'] or str(record['seconds']) + '초'}", flush=True)
    print(f"결과: {out_dir}")


if __name__ == "__main__":
    main()
