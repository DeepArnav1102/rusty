#!/usr/bin/env python3
"""Automated token-usage benchmark comparing standard file exploration vs. `kg`.

Modes:
  - offline: Measures exact context size (bytes & ~tokens) of raw baseline files
             vs. `rusty graph query ... --format compact` output (no API key needed).
  - gemini:  Runs an end-to-end tool-calling agent loop via Gemini API
             (requires GEMINI_API_KEY).
  - openai:  Runs an end-to-end tool-calling agent loop via OpenAI API
             (requires OPENAI_API_KEY).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parents[2]
BENCH_DIR = Path(__file__).resolve().parent
TASKS_PATH = BENCH_DIR / "tasks.json"
RESULTS_DIR = BENCH_DIR / "results"


def find_kg_bin() -> str:
    candidates = [
        REPO_ROOT / "target" / "release" / "kg.exe",
        REPO_ROOT / "target" / "release" / "kg",
        REPO_ROOT / "target" / "debug" / "kg.exe",
        REPO_ROOT / "target" / "debug" / "kg",
        REPO_ROOT / "kg" / "target" / "release" / "kg.exe",
        REPO_ROOT / "kg" / "target" / "debug" / "kg.exe",
    ]
    for c in candidates:
        if c.is_file():
            return str(c)
    in_path = shutil.which("kg")
    if in_path:
        return in_path
    raise FileNotFoundError(
        "Could not find `kg` binary. Build it first with `cargo build --manifest-path kg/Cargo.toml --bin kg`."
    )


def estimate_tokens(text: str) -> int:
    """Approximate BPE token count (~4 chars/token)."""
    return max(1, (len(text) + 3) // 4) if text else 0


def run_rusty(rusty_bin: str, args: list[str], cwd: Path = REPO_ROOT) -> str:
    proc = subprocess.run(
        [rusty_bin, *args],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"`{rusty_bin} {' '.join(args)}` failed ({proc.returncode}): {proc.stderr.strip()}"
        )
    return proc.stdout


def check_accuracy(text: str, expected_terms: list[str]) -> float:
    if not expected_terms:
        return 100.0
    lower = text.lower()
    hits = sum(1 for term in expected_terms if term.lower() in lower)
    return round(100.0 * hits / len(expected_terms), 1)


# ---------------------------------------------------------------------------
# Offline context-size benchmark
# ---------------------------------------------------------------------------


def run_offline(rusty_bin: str, tasks: list[dict[str, Any]]) -> list[dict[str, Any]]:
    results = []
    for task in tasks:
        baseline_text_parts = []
        for rel in task["baseline_files"]:
            p = REPO_ROOT / rel
            if p.is_file():
                baseline_text_parts.append(p.read_text(encoding="utf-8", errors="replace"))
        baseline_text = "\n".join(baseline_text_parts)
        no_kg_tokens = estimate_tokens(baseline_text)

        t0 = time.perf_counter()
        kg_out = run_rusty(rusty_bin, task["kg_command"])
        elapsed = time.perf_counter() - t0

        # Include targeted line-range reads that an agent still needs to edit code.
        targeted_parts = [kg_out]
        targeted_ranges = task.get("targeted_ranges", [])
        for spec in targeted_ranges:
            p = REPO_ROOT / spec["path"]
            if p.is_file():
                lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
                s = max(1, int(spec["start_line"]))
                e = min(len(lines), int(spec["end_line"]))
                targeted_parts.append("\n".join(lines[s - 1 : e]))

        with_kg_tokens = estimate_tokens("\n".join(targeted_parts))

        savings = (
            round(100.0 * (no_kg_tokens - with_kg_tokens) / no_kg_tokens, 1)
            if no_kg_tokens > 0
            else 0.0
        )
        accuracy = check_accuracy(kg_out, task.get("expected_terms", []))

        results.append(
            {
                "id": task["id"],
                "mode": "offline",
                "no_kg_tokens": no_kg_tokens,
                "with_kg_tokens": with_kg_tokens,
                "savings_pct": savings,
                "no_kg_turns": len(task["baseline_files"]),
                "with_kg_turns": 1 + len(targeted_ranges),
                "kg_elapsed_s": round(elapsed, 3),
                "accuracy_pct": accuracy,
            }
        )
    return results


# ---------------------------------------------------------------------------
# Tool implementations for live LLM agent loop
# ---------------------------------------------------------------------------


def exec_tool(rusty_bin: str, name: str, args: dict[str, Any]) -> str:
    if name == "list_files":
        rel = args.get("dir", "src")
        target = (REPO_ROOT / rel).resolve()
        if not str(target).startswith(str(REPO_ROOT.resolve())) or not target.exists():
            return "error: invalid directory"
        files = [
            str(p.relative_to(REPO_ROOT)).replace("\\", "/")
            for p in sorted(target.rglob("*"))
            if p.is_file()
        ]
        return "\n".join(files[:200])

    if name == "grep":
        pattern = args.get("pattern", "")
        rel = args.get("dir", "src")
        target = (REPO_ROOT / rel).resolve()
        if not pattern or not target.exists():
            return "error: invalid pattern or directory"
        rx = re.compile(pattern)
        matches = []
        for p in sorted(target.rglob("*.rs")):
            try:
                for i, line in enumerate(
                    p.read_text(encoding="utf-8", errors="replace").splitlines(), 1
                ):
                    if rx.search(line):
                        matches.append(
                            f"{p.relative_to(REPO_ROOT).as_posix()}:{i}: {line.strip()}"
                        )
                        if len(matches) >= 80:
                            return "\n".join(matches)
            except OSError:
                continue
        return "\n".join(matches) if matches else "no matches"

    if name == "read_file":
        rel = args.get("path", "")
        target = (REPO_ROOT / rel).resolve()
        if not str(target).startswith(str(REPO_ROOT.resolve())) or not target.is_file():
            return f"error: file not found: {rel}"
        lines = target.read_text(encoding="utf-8", errors="replace").splitlines()
        start = max(1, int(args.get("start_line", 1)))
        end = min(len(lines), int(args.get("end_line", start + 199)))
        return "\n".join(f"{i}: {lines[i - 1]}" for i in range(start, end + 1))

    if name == "kg_overview":
        return run_rusty(
            rusty_bin,
            ["query", "overview", "--max-modules", "20", "--format", "compact"],
        )

    if name == "kg_neighborhood":
        sym = args["symbol"]
        depth = str(args.get("depth", 2))
        return run_rusty(
            rusty_bin,
            ["query", "neighborhood", sym, "--depth", depth, "--format", "compact"],
        )

    if name == "kg_impact":
        sym = args["symbol"]
        return run_rusty(
            rusty_bin,
            ["query", "impact", sym, "--format", "compact"],
        )

    if name == "kg_callchain":
        return run_rusty(
            rusty_bin,
            [
                "query",
                "callchain",
                "--from",
                args["from_symbol"],
                "--to",
                args["to_symbol"],
                "--format",
                "compact",
            ],
        )

    return f"error: unknown tool {name}"


BASELINE_TOOLS_SCHEMA = [
    {
        "name": "list_files",
        "description": "List files under a repository directory (e.g. 'src').",
        "parameters": {
            "type": "object",
            "properties": {"dir": {"type": "string"}},
            "required": ["dir"],
        },
    },
    {
        "name": "grep",
        "description": "Search Rust files under a directory using a regex pattern.",
        "parameters": {
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "dir": {"type": "string"},
            },
            "required": ["pattern"],
        },
    },
    {
        "name": "read_file",
        "description": "Read a range of lines from a file.",
        "parameters": {
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "start_line": {"type": "integer"},
                "end_line": {"type": "integer"},
            },
            "required": ["path"],
        },
    },
]

KG_TOOLS_SCHEMA = [
    {
        "name": "kg_overview",
        "description": "Get compact codebase topology, modules, and core types.",
        "parameters": {"type": "object", "properties": {}},
    },
    {
        "name": "kg_neighborhood",
        "description": "Get k-hop callers, callees, and types around a symbol.",
        "parameters": {
            "type": "object",
            "properties": {
                "symbol": {"type": "string"},
                "depth": {"type": "integer"},
            },
            "required": ["symbol"],
        },
    },
    {
        "name": "kg_impact",
        "description": "Get blast-radius / all dependents of a symbol.",
        "parameters": {
            "type": "object",
            "properties": {"symbol": {"type": "string"}},
            "required": ["symbol"],
        },
    },
    {
        "name": "kg_callchain",
        "description": "Find shortest call paths between two symbols.",
        "parameters": {
            "type": "object",
            "properties": {
                "from_symbol": {"type": "string"},
                "to_symbol": {"type": "string"},
            },
            "required": ["from_symbol", "to_symbol"],
        },
    },
    BASELINE_TOOLS_SCHEMA[2],  # read_file
]


def http_post_json(url: str, payload: dict[str, Any], headers: dict[str, str]) -> dict[str, Any]:
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", **headers},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as err:
        body = err.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"HTTP {err.code} from {url}: {body}") from err


def run_gemini_agent(
    rusty_bin: str, prompt: str, tools: list[dict[str, Any]], model: str
) -> tuple[str, int, int]:
    api_key = os.environ["GEMINI_API_KEY"]
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={api_key}"
    contents: list[dict[str, Any]] = [{"role": "user", "parts": [{"text": prompt}]}]
    total_tokens = 0
    turns = 0

    for _ in range(12):
        turns += 1
        resp = http_post_json(
            url,
            {
                "contents": contents,
                "tools": [{"functionDeclarations": tools}],
                "generationConfig": {"temperature": 0.0},
            },
            {},
        )
        usage = resp.get("usageMetadata", {})
        total_tokens += usage.get("totalTokenCount", 0)
        cand = resp["candidates"][0]["content"]
        contents.append(cand)

        fn_calls = [p["functionCall"] for p in cand.get("parts", []) if "functionCall" in p]
        if not fn_calls:
            text = "\n".join(p.get("text", "") for p in cand.get("parts", []))
            return text, total_tokens, turns

        fn_responses = []
        for fc in fn_calls:
            out = exec_tool(rusty_bin, fc["name"], fc.get("args", {}))
            fn_responses.append(
                {
                    "functionResponse": {
                        "name": fc["name"],
                        "response": {"result": out},
                    }
                }
            )
        contents.append({"role": "user", "parts": fn_responses})

    return "", total_tokens, turns


def run_openai_agent(
    rusty_bin: str, prompt: str, tools: list[dict[str, Any]], model: str
) -> tuple[str, int, int]:
    api_key = os.environ["OPENAI_API_KEY"]
    url = "https://api.openai.com/v1/chat/completions"
    oai_tools = [{"type": "function", "function": t} for t in tools]
    messages: list[dict[str, Any]] = [{"role": "user", "content": prompt}]
    total_tokens = 0
    turns = 0

    for _ in range(12):
        turns += 1
        resp = http_post_json(
            url,
            {
                "model": model,
                "temperature": 0.0,
                "messages": messages,
                "tools": oai_tools,
            },
            {"Authorization": f"Bearer {api_key}"},
        )
        total_tokens += resp.get("usage", {}).get("total_tokens", 0)
        msg = resp["choices"][0]["message"]
        messages.append(msg)

        tool_calls = msg.get("tool_calls") or []
        if not tool_calls:
            return msg.get("content") or "", total_tokens, turns

        for tc in tool_calls:
            fn = tc["function"]
            args = json.loads(fn.get("arguments") or "{}")
            out = exec_tool(rusty_bin, fn["name"], args)
            messages.append(
                {"role": "tool", "tool_call_id": tc["id"], "content": out}
            )

    return "", total_tokens, turns


def run_live(
    rusty_bin: str, tasks: list[dict[str, Any]], mode: str, model: str
) -> list[dict[str, Any]]:
    runner = run_gemini_agent if mode == "gemini" else run_openai_agent
    results = []
    for task in tasks:
        t0 = time.perf_counter()
        ans_no_kg, tok_no_kg, turns_no_kg = runner(
            rusty_bin, task["prompt"], BASELINE_TOOLS_SCHEMA, model
        )
        t_no_kg = time.perf_counter() - t0

        t1 = time.perf_counter()
        ans_kg, tok_kg, turns_kg = runner(
            rusty_bin, task["prompt"], KG_TOOLS_SCHEMA, model
        )
        t_kg = time.perf_counter() - t1

        savings = (
            round(100.0 * (tok_no_kg - tok_kg) / tok_no_kg, 1)
            if tok_no_kg > 0
            else 0.0
        )
        results.append(
            {
                "id": task["id"],
                "mode": mode,
                "model": model,
                "no_kg_tokens": tok_no_kg,
                "with_kg_tokens": tok_kg,
                "savings_pct": savings,
                "no_kg_turns": turns_no_kg,
                "with_kg_turns": turns_kg,
                "no_kg_elapsed_s": round(t_no_kg, 2),
                "kg_elapsed_s": round(t_kg, 2),
                "no_kg_accuracy_pct": check_accuracy(
                    ans_no_kg, task.get("expected_terms", [])
                ),
                "accuracy_pct": check_accuracy(
                    ans_kg, task.get("expected_terms", [])
                ),
            }
        )
    return results


def format_markdown(results: list[dict[str, Any]]) -> str:
    lines = [
        "# `kg` Token Usage Benchmark Results",
        "",
        "| Task | No-KG Tokens | With-KG Tokens | Savings | Turns (No-KG -> KG) | Accuracy |",
        "|---|---:|---:|---:|---:|---:|",
    ]
    for r in results:
        lines.append(
            f"| `{r['id']}` | {r['no_kg_tokens']:,} | {r['with_kg_tokens']:,} | "
            f"{r['savings_pct']}% | {r['no_kg_turns']} -> {r['with_kg_turns']} | {r['accuracy_pct']}% |"
        )
    if results:
        tot_no = sum(r["no_kg_tokens"] for r in results)
        tot_kg = sum(r["with_kg_tokens"] for r in results)
        tot_sav = round(100.0 * (tot_no - tot_kg) / tot_no, 1) if tot_no else 0.0
        lines.append(
            f"| **Total** | **{tot_no:,}** | **{tot_kg:,}** | **{tot_sav}%** | - | - |"
        )
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Benchmark AI token usage with vs. without kg.")
    parser.add_argument(
        "--mode",
        choices=["offline", "gemini", "openai"],
        default="offline",
        help="Benchmark mode (default: offline).",
    )
    parser.add_argument(
        "--model",
        default=None,
        help="LLM model name for gemini/openai modes.",
    )
    args = parser.parse_args()

    rusty_bin = find_kg_bin()
    tasks = json.loads(TASKS_PATH.read_text(encoding="utf-8"))

    if args.mode == "offline":
        results = run_offline(rusty_bin, tasks)
    elif args.mode == "gemini":
        if "GEMINI_API_KEY" not in os.environ:
            print("error: GEMINI_API_KEY is not set", file=sys.stderr)
            return 2
        results = run_live(rusty_bin, tasks, "gemini", args.model or "gemini-2.5-flash")
    else:
        if "OPENAI_API_KEY" not in os.environ:
            print("error: OPENAI_API_KEY is not set", file=sys.stderr)
            return 2
        results = run_live(rusty_bin, tasks, "openai", args.model or "gpt-4o-mini")

    RESULTS_DIR.mkdir(parents=True, exist_ok=True)
    md = format_markdown(results)
    (RESULTS_DIR / f"latest_{args.mode}.json").write_text(
        json.dumps(results, indent=2), encoding="utf-8"
    )
    (RESULTS_DIR / f"latest_{args.mode}.md").write_text(md, encoding="utf-8")
    print(md)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
