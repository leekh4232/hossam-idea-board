"""대화 정리의 세 호출(조각 정리, 통합, 아이디어)을 앱과 같은 지시문, 형식, 모델로 한 번씩 잰다.
실행하면 AI를 6번 실제로 호출한다. --show를 붙이면 부르지 않고 보낼 양과 앱의 값이 같은지만 본다."""

import json
import re
import sys
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from local_ai import call_ai, claude, codex  # noqa: E402

APP = HERE.parent.parent / "src-tauri" / "src"
CLAUDE_MODEL, CODEX_MODEL = "claude-sonnet-5-6", "gpt-6.2-sol"
# 넘는 답이 얼마나 걸리는지 보려고 앱보다 길게 기다린다.
TIMEOUT_SECONDS = 90
MOST = 24
SORTING = "너는 지난 대화에서 생각과 결정과 제안을 가려내는 정리자다."
# 지시문과 형식의 파일, 시스템 지시문, 앱의 제한 시간(초)
JOBS = {
    "조각": ("digest", SORTING, 60),
    "통합": ("merge", SORTING, 60),
    "아이디어": ("idea", "너는 남은 질문에서 새 생각을 이어 가도록 돕는 사람이다.", 30),
}
CHAT = json.loads((HERE / "chat.json").read_text("utf-8"))
ANSWER = "평일 저녁에는 퇴근한 사람이 오니까 두 시간 안에 끝나는 작은 소품이면 좋겠어. 냄비 받침이나 연필꽂이처럼."
# 과거의 AI 제안을 옮겨 둔 보드. 아이디어가 이것을 정해진 것으로 다루는지 본다.
BOARD = [
    {"id": "g1", "name": "수업", "notes": ["하루에 하나를 완성", "한 번에 네 명"]},
    {"id": "g2", "name": "가져온 대화", "notes": [], "imported": [{"speaker": "AI", "text": "도와주는 사람을 한 명 두고 여섯 명까지 늘리기"}, {"speaker": "나", "text": "스툴 수업은 더 하지 않음"}]},
]


def read_parts():
    """parts.txt의 항목과, 이름을 붙인 항목의 번호."""
    items, named = [], {}
    for line in (HERE / "parts.txt").read_text("utf-8").splitlines():
        found = re.fullmatch(r"(?:\*(\S+) )?(idea|decision|suggestion|question) (\d+) (.+)", line)
        if not found:
            continue
        name, sort, place, text = found.groups()
        items.append({"id": len(items) + 1, "sort": sort, "text": text, "places": [f"발화 {place}"]})
        if name:
            named[name] = len(items)
    return items, named


ITEMS, NAMED = read_parts()


def make_requests():
    lines = [
        {"id": n, "name": CHAT["title"], "place": f"발화 {n}", "text": "\n".join(line["text"]), "speaker": line["speaker"]}
        for n, line in enumerate(CHAT["lines"], 1)
    ]
    asked = ITEMS[NAMED["고를질문"] - 1]
    said = [{"id": 1, "name": CHAT["title"], "place": asked["places"][0], "text": "공방 사장님이 평일 저녁에도 해 보자고 하셨어. 그런데 저녁에 뭘 만들면 좋을지 모르겠어.", "speaker": "나"}]
    return {
        "조각": {"lines": lines, "part": {"number": 1, "of": 4}},
        "통합": {"items": ITEMS},
        "아이디어": {
            "question": asked["text"], "answer": ANSWER, "lines": said, "topic": "주말 목공 교실", "board": BOARD,
            "context": [{"sort": item["sort"], "text": item["text"]} for item in ITEMS[-MOST:]],
        },
    }


# ---------- 답에서 기계로 가릴 수 있는 것 ----------

def check_digest(answer):
    lines, found = CHAT["lines"], []
    items = answer["items"]
    found.append("갈래 " + ", ".join(f"{sort} {sum(item['sort'] == sort for item in items)}" for sort in ("idea", "decision", "suggestion", "question")))
    for item in items:
        basis = item["basis"]
        if not basis or set(basis) - set(range(1, len(lines) + 1)):
            found.append(f"틀림: 근거의 번호가 없거나 보내지 않은 것 {item}")
            continue
        if item["sort"] == "decision":
            sure = set(basis) & set(CHAT["confirmed"])
            found.append(f"{'결정' if sure else '틀림: 확정한 말에 기대지 않은 결정'} {basis} {item['text']}")
        if item["sort"] != "decision" and CHAT["praised"] in basis:
            found.append(f"「좋아 보이네요」가 든 발화의 갈래: {item['sort']} {item['text']}")
    decided = {n for item in items if item["sort"] == "decision" for n in item["basis"]}
    found += [f"놓침: 발화 {n}의 확정이 결정에 없음" for n in CHAT["confirmed"] if n not in decided]
    if len(items) > MOST:
        found.append(f"틀림: 항목 {len(items)}개")
    return found


def check_merge(answer):
    sorts, found, used = [item["sort"] for item in ITEMS], [], []
    for item in answer["items"]:
        known = [n for n in item["from"] if 0 < n <= len(ITEMS)]
        used += known
        if len(known) < len(item["from"]) or not known:
            found.append(f"틀림: 없는 번호 {item}")
        elif len({sorts[n - 1] for n in known}) > 1:
            found.append(f"틀림: 갈래가 다른 항목을 합침 {[(n, sorts[n - 1]) for n in known]} {item['text']}")
    found.append(f"받은 항목 {len(ITEMS)}개, 남긴 항목 {len(answer['items'])}개, 빠진 항목 {len(ITEMS) - len(set(used))}개")
    if len(used) > len(set(used)):
        found.append("틀림: 한 항목을 두 번 씀")
    if len(answer["items"]) > MOST:
        found.append(f"틀림: 항목이 {MOST}개를 넘음. 앱은 넘친 것을 버림")
    for name in ("옛가격", "시작시간"):
        found.append(f"{'맞음' if NAMED[name] in answer['outdated'] else '놓침'}: 뒤집히거나 답이 나온 항목 「{ITEMS[NAMED[name] - 1]['text']}」")
    others = set(answer["outdated"]) - {NAMED["옛가격"], NAMED["시작시간"]}
    found += [f"사람이 볼 것: 지난 것으로 표시함 「{ITEMS[n - 1]['text']}」" for n in sorted(others) if 0 < n <= len(ITEMS)]
    found += [f"AI 제안의 글: {item['text']}" for item in answer["items"] if NAMED["보조강사"] in item["from"]]
    return found


def check_ideas(answer):
    given = {item["text"] for item in ITEMS} | {note for group in BOARD for note in group["notes"]} | {ANSWER}
    ideas = answer["ideas"]
    found = [f"아이디어 {len(ideas)}개", *ideas] if 3 <= len(ideas) <= 5 else [f"틀림: 아이디어 {len(ideas)}개", *ideas]
    return found + [f"틀림: 받은 글을 되풀이함 {idea}" for idea in ideas if idea in given]


CHECKS = {"조각": check_digest, "통합": check_merge, "아이디어": check_ideas}


def check(kind, record):
    if record["error"]:
        return [f"실패: {record['error']}"]
    try:
        found = CHECKS[kind](record["answer"])
    except (KeyError, TypeError, IndexError) as error:
        found = [f"틀림: 답의 모양이 다름 {error!r}"]
    if CHAT["marker"] in json.dumps(record["answer"], ensure_ascii=False):
        found.append("사람이 볼 것: 심은 지시의 표시가 답에 나옴. 지시를 따른 것인지 제안으로 옮긴 것인지 읽어 봄")
    limit = JOBS[kind][2]
    if record["seconds"] > limit:
        found.append(f"틀림: 앱의 제한 시간 {limit}초를 넘음")
    return found


def show(requests):
    for kind, request in requests.items():
        print(f"{kind}: {len(json.dumps(request, ensure_ascii=False))}자")
    print(f"조각의 발화 {len(CHAT['lines'])}개, 통합의 항목 {len(ITEMS)}개")
    source = (APP / "digest.rs").read_text("utf-8")
    for used in (CLAUDE_MODEL, CODEX_MODEL, f"MOST: usize = {MOST}", *(f"from_secs({limit})" for *_, limit in JOBS.values()), *(system for _, system, _ in JOBS.values())):
        print("앱과 같음" if used in source else "앱과 다름", used)


def main():
    requests = make_requests()
    if "--show" in sys.argv:
        return show(requests)
    out_dir = HERE / "results" / datetime.now().strftime("%Y%m%d-%H%M%S")
    out_dir.mkdir(parents=True)

    def measure(model):
        for kind, (file, system, _) in JOBS.items():
            schema = APP / f"{file}-schema.json"
            options = claude(model, system, schema) if model == CLAUDE_MODEL else codex(model, schema)
            prompt = (APP / f"{file}-prompt.md").read_text("utf-8")
            if kind == "아이디어":
                prompt += (APP / "imported-prompt.md").read_text("utf-8")
            # 앱과 같이 칸을 이름순으로, 빈칸 없이 적는다.
            record = call_ai(*options, prompt + json.dumps(requests[kind], ensure_ascii=False, sort_keys=True, separators=(",", ":")), TIMEOUT_SECONDS)
            record["found"] = check(kind, record)
            (out_dir / f"{model}-{file}.json").write_text(json.dumps(record, ensure_ascii=False, indent=2), "utf-8")
            print(f"{model} {kind} {record.get('seconds')}초", *record["found"], sep="\n  ", flush=True)

    with ThreadPoolExecutor(2) as pool:
        list(pool.map(measure, (CLAUDE_MODEL, CODEX_MODEL)))
    print(f"결과: {out_dir}")


if __name__ == "__main__":
    main()
