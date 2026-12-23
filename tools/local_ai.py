"""측정 도구가 함께 쓰는 Claude Code와 Codex의 호출. 옵션의 근거는 measure-ai/README.md에 있다."""

import json
import os
import signal
import subprocess
import tempfile
import time

# API 키와 상위 세션의 설정이 섞이지 않도록 이 변수만 넘긴다. 로그인은 CLI가 HOME에서 스스로 찾는다.
PASSED_ENV = ("HOME", "PATH", "USER", "LOGNAME", "SHELL", "LANG", "TMPDIR")

# CLI 안에서 일어나는 재시도도 막아야 한 번의 호출 시간을 잴 수 있다.
CLAUDE_ENV = {"CLAUDE_CODE_MAX_RETRIES": "0", "MAX_STRUCTURED_OUTPUT_RETRIES": "1"}
# 읽기 전용 샌드박스는 파일 읽기를 막지 않는다. none이면 파일과 명령을 다룰 실행 환경 자체가 없다.
CODEX_ENV = {"CODEX_EXEC_SERVER_URL": "none"}


def claude(model, system_prompt, schema_path):
    """call_ai에 넘길 명령, 환경 변수, 답 읽는 함수를 돌려준다."""
    command = [
        "claude", "-p",
        "--model", model,
        "--effort", "low",
        "--safe-mode",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--tools", "",
        "--system-prompt", system_prompt,
        "--no-session-persistence",
        "--output-format", "json",
        "--json-schema", json.dumps(json.loads(schema_path.read_text("utf-8"))),
    ]
    return command, CLAUDE_ENV, parse_claude


def codex(model, schema_path):
    """call_ai에 넘길 명령, 환경 변수, 답 읽는 함수를 돌려준다."""
    command = [
        "codex", "exec",
        "--model", model,
        "-c", 'model_reasoning_effort="low"',
        "-c", 'approval_policy="never"',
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
        "--output-schema", str(schema_path),
        "-",
    ]
    return command, CODEX_ENV, parse_codex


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


def call_ai(command, extra_env, parse, prompt, timeout):
    env = {name: os.environ[name] for name in PASSED_ENV if name in os.environ} | extra_env
    record = {"command": command, "prompt": prompt, "answer": None, "error": None}
    with tempfile.TemporaryDirectory() as empty_dir:
        started = time.perf_counter()
        try:
            process = subprocess.Popen(
                command, cwd=empty_dir, env=env, text=True, encoding="utf-8", start_new_session=True,
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            )
        except OSError as error:
            record["error"] = f"실행하지 못함: {error}"
            return record
        try:
            stdout, stderr = process.communicate(prompt, timeout=timeout)
        except subprocess.TimeoutExpired:
            # CLI가 띄운 하위 프로세스까지 끝내야 출력 통로가 닫힌다.
            os.killpg(process.pid, signal.SIGKILL)
            stdout, stderr = process.communicate()
            record["error"] = f"제한 시간 {timeout}초 초과"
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
