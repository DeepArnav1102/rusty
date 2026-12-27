"""Paid/live OpenCode comparison. Only run when explicitly benchmarking agents."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from phase5_benchmark import HERE, ROOT, SUITE, digest, prepare, require, shift, snapshot


TOOLS = ["get_symbol", "get_overview", "find_callers", "callchain", "query_neighborhood",
         "blast_radius", "diff_impact"]
SMOKE = {"prompt": "Call benchkg_kg_get_symbol once with symbol=create_commit. Return only path:line or the exact error.",
         "expected": ["src/commit.rs:191"]}


def configuration(binary, trace, enabled):
    actions = ["read", "glob", "grep"] + ["benchkg_kg_" + name for name in TOOLS]
    permissions = [{"action": "*", "resource": "*", "effect": "deny"}]
    permissions += [{"action": action, "resource": "*", "effect": "allow"} for action in actions]
    permissions += [{"action": "read", "resource": ".rusty/**", "effect": "deny"}]
    agent = {"mode": "primary", "steps": SUITE["steps"], "permissions": permissions,
             "system": SUITE["system"]}
    server = {"type": "local", "command": [sys.executable, str(HERE / "mcp_capture.py"),
                                            str(binary), str(trace)],
              "protocol": "legacy", "codemode": False, "disabled": not enabled}
    return {"agents": {"benchmark": agent}, "mcp": {"servers": {
        "rusty": {"type": "local", "command": ["rusty", "graph", "mcp"], "disabled": True},
        "benchkg": server}}}


def correct_answer(task, final, calls):
    actual = [line.strip() for line in final.splitlines() if line.strip()]
    matches = (actual == task["expected"] if task.get("id") == "engine_chain" else
               sorted(actual) == sorted(task["expected"]))
    return matches and any(c["status"] == "completed" for c in calls)


def usage_from_steps(steps):
    usage = {key: sum(step["tokens"][key] for step in steps) for key in ("input", "output", "reasoning")}
    for key in ("read", "write"):
        usage["cache_" + key] = sum(step["tokens"]["cache"][key] for step in steps)
    return usage


def trial(binary, model, template, task, enabled):
    root = template.parent.parent / "trial" / "rusty"
    if root.exists():
        shutil.rmtree(root)
    shutil.copytree(template, root)
    trace = root.parent / "requests.jsonl"
    trace.unlink(missing_ok=True)
    tree = snapshot(root)
    env = dict(os.environ, OPENCODE_CONFIG_CONTENT=json.dumps(configuration(binary, trace, enabled)))
    cmd = ["opencode", "run", "--standalone", "--archived", "--format", "json",
           "--agent", "benchmark", "--model", model, task["prompt"]]
    proc = subprocess.run(cmd, cwd=root, env=env, text=True, capture_output=True,
                          stdin=subprocess.DEVNULL, timeout=180)
    require(snapshot(root) == tree, "Trial mutated the starting tree")
    events = [json.loads(line) for line in proc.stdout.splitlines()]
    steps, calls, answer = [], [], []
    for event in events:
        part = event.get("part", {})
        if event["type"] == "step_finish":
            steps.append({key: part[key] for key in ("tokens", "cost", "reason")})
        elif event["type"] == "tool_use":
            state = part["state"]
            calls.append({"tool": part["tool"], **{key: state[key] for key in
                          ("status", "input", "output", "error") if key in state}})
        elif event["type"] == "text":
            answer.append(part["text"])
    require(proc.returncode == 0 and steps and not any(e["type"] == "error" for e in events),
            f"Client/provider failure, no score: {proc.stderr[:300]}")
    wire = [json.loads(line) for line in trace.read_text().splitlines()] if trace.exists() else []
    require(enabled or not wire, "Graph was available in source-only trial")
    final = "\n".join(answer).strip()
    return dict(arm="on" if enabled else "off", tree_sha256=hashlib.sha256(
        json.dumps(tree, sort_keys=True).encode()).hexdigest(), correct=correct_answer(task, final, calls),
        answer=final, steps=steps, calls=calls, usage=usage_from_steps(steps),
        client_cost=sum(s["cost"] for s in steps),
        tool_errors=sum(c["status"] == "error" for c in calls),
        retry_events=sum(e["type"] == "retry" for e in events), wire=wire)


def summarize(rows):
    result = {}
    for arm in ("off", "on"):
        trials = [r for r in rows if r["arm"] == arm]
        successes = sum(r["correct"] for r in trials)
        client_cost = sum(r["client_cost"] for r in trials)
        result[arm] = dict(trials=len(trials), successes=successes,
                           tool_calls=sum(len(r["calls"]) for r in trials),
                           graph_calls=sum(c["tool"].startswith("benchkg_") for r in trials for c in r["calls"]),
                           tool_errors=sum(r["tool_errors"] for r in trials),
                           retry_events=sum(r["retry_events"] for r in trials),
                           client_cost=client_cost,
                           cost_per_success=client_cost / successes if client_cost and successes else None,
                           **{k: sum(r["usage"][k] for r in trials) for k in trials[0]["usage"]})
    return result


def score(data):
    """Reject partial pairs, wrong tool exposure and inconsistent client summaries."""
    require(data["suite"] == SUITE and data["pairs"] > 0, "Unexpected benchmark manifest")
    rows = data["trials"]
    require(len(rows) == len(SUITE["tasks"]) * data["pairs"] * 2, "Missing trials")
    passing = []
    for index, task in enumerate(SUITE["tasks"]):
        for pair in range(data["pairs"]):
            start = (index * data["pairs"] + pair) * 2
            runs = rows[start:start + 2]
            order = ("on", "off") if (index + pair) % 2 else ("off", "on")
            require(runs[0]["tree_sha256"] == runs[1]["tree_sha256"], "Unpaired inputs")
            for row, arm in zip(runs, order):
                require((row["task"], row["pair"], row["arm"]) == (task["id"], pair, arm),
                        "Trial order differs from plan")
                require(row["correct"] == correct_answer(task, row["answer"], row["calls"]),
                        "Answer score does not match evidence")
                require(row["steps"] and row["usage"] == usage_from_steps(row["steps"])
                        and row["client_cost"] == sum(s["cost"] for s in row["steps"]),
                        "Client totals do not match individual steps")
                wire = row["wire"]
                if arm == "on":
                    require(any(r.get("ok") and set(r["tools"]) == {"kg_" + t for t in TOOLS}
                                for r in wire), "Missing graph catalog")
                else:
                    require(not wire and all(c["tool"] in {"read", "glob", "grep"} for c in row["calls"]),
                            "Unexpected tool in source-only arm")
            if all(r["correct"] for r in runs):
                passing.extend(runs)
    return {"summary": summarize(rows), "matched_successes": summarize(passing) if passing else None}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", type=Path, help="Audit an existing trial log offline")
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/rusty")
    parser.add_argument("--before", type=Path, help="Phase 4 binary for interoperability probe")
    parser.add_argument("--model")
    parser.add_argument("--pairs", type=int, default=2)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.verify:
        data = json.loads(args.verify.read_text())
        audited = score(data)
        require(all(data[k] == v for k, v in audited.items()), "Published totals differ from trial log")
        print(json.dumps(audited, indent=2))
        return
    if not (args.before and args.model and args.output):
        parser.error("live trials require --before, --model and --output")
    require(args.pairs > 0, "Need at least one pair")
    binary, before = args.binary.resolve(), args.before.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        _, indexed, data = prepare(Path(tmp), binary)
        data.update(suite=SUITE, model=args.model, pairs=args.pairs, before_sha256=digest(before),
                    client=subprocess.check_output(["opencode","--version"], text=True).strip(),
                    config=configuration("BINARY", "TRACE", True), smoke={}, trials=[])

        def save():
            args.output.write_text(json.dumps(data, indent=2) + "\n")

        for label, exe in (("before", before), ("after", binary)):
            result = trial(exe, args.model, indexed, SMOKE, True)
            data["smoke"][label] = result
            save()
            print(label, result["answer"][:140], flush=True)
            requests = {row["method"]: row["id"] for row in result["wire"] if "method" in row}
            replies = {row["id"]: row for row in result["wire"] if "ok" in row}
            require({"tools/list","tools/call"} <= requests.keys()
                    and "kg_get_symbol" in replies[requests["tools/list"]]["tools"], "Missing client discovery/call")
            if label == "after":
                require(result["correct"] and replies[requests["tools/call"]]["ok"], "Client smoke failed")

        for index, task in enumerate(SUITE["tasks"]):
            if "prepend" in task:
                shift(indexed, task)
                subprocess.run([binary, "graph", "update", task["prepend"]["path"]],
                               cwd=indexed, capture_output=True, check=True)
            for pair in range(args.pairs):
                first = bool((index + pair) % 2)
                runs = [trial(binary, args.model, indexed, task, flag) for flag in (first, not first)]
                require(runs[0]["tree_sha256"] == runs[1]["tree_sha256"], "Unpaired inputs")
                for row in runs:
                    data["trials"].append(dict(task=task["id"], pair=pair, **row))
                print(task["id"], pair, [(r["arm"], r["correct"], r["usage"]) for r in runs], flush=True)
                save()
        data.update(score(data))
        save()
        print(json.dumps(data["summary"], indent=2))


if __name__ == "__main__":
    main()
