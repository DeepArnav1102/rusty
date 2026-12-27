"""Phase 5: source-checked MCP exchanges and a separate held-out CLI suite."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from time import perf_counter_ns

import tiktoken

from cli_benchmark import (EXPAND, QUERIES, REVISION, ROOT, Trace, digest, graph,
                           location_graph, named_graph, parse_callers, snapshot)
from cli_source import require, source, test_callers

HERE = Path(__file__).resolve().parent
SUITE = json.loads((HERE / "navigation_v1.json").read_text())


def count(text):
    return len(tiktoken.get_encoding("o200k_base").encode_ordinary(text))


def prepare(base, binary):
    require(SUITE["revision"] == REVISION, "Mismatched suite revision")
    archive = subprocess.check_output(["git", "archive", REVISION], cwd=ROOT)
    raw, indexed = (base / name / "rusty" for name in ("raw", "indexed"))
    for directory in (raw, indexed):
        directory.mkdir(parents=True)
        subprocess.run(["tar", "-xC", directory], input=archive, check=True)
    files = snapshot(raw)
    require(files == snapshot(indexed) and len(files) == 196, "Input mismatch")
    setup = []
    run = Trace(indexed, setup, binary)
    run("init")
    run("graph", "index")
    status = json.loads(run("graph", "status", "--json"))
    require(status["active"] and not any(status[k] for k in ("pending_paths", "failures", "excluded_blobs")),
            "Incomplete index")
    require(all(digest(indexed / f) == h for f, h in files.items()), "Index changed inputs")
    return raw, indexed, {"revision": REVISION, "binary_sha256": digest(binary),
                          "tree_sha256": hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest(),
                          "setup": setup}


def rpc(process, log, method, params, error=False):
    request = json.dumps(dict(jsonrpc="2.0", id=len(log) + 1, method=method, params=params),
                         separators=(",", ":")) + "\n"
    start = perf_counter_ns()
    process.stdin.write(request)
    process.stdin.flush()
    response = process.stdout.readline()
    elapsed = (perf_counter_ns() - start) / 1e6
    packet = json.loads(response)
    require(packet.get("id") == len(log) + 1 and "result" in packet, response)
    result = packet["result"]
    text = "".join(block["text"] for block in result.get("content", []))
    log.append(dict(request=request, response=response, request_tokens=count(request),
                    response_tokens=count(response), text_tokens=count(text), ms=elapsed))
    require(bool(result.get("isError")) == error, response)
    return result, text


@contextlib.contextmanager
def server(binary, cwd, log, *, arguments=("graph", "mcp")):
    with subprocess.Popen([binary, *arguments], cwd=cwd, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as process:
        try:
            rpc(process, log, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                             "clientInfo": {"name": "rusty-bench", "version": "1"}})
            process.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
            process.stdin.flush()
            result, _ = rpc(process, log, "tools/list", {})
            require(len(result["tools"]) == 7, "Unexpected catalog")
            yield process
        finally:
            process.stdin.close()
            process.wait(timeout=15)


def totals(log):
    return {"calls": len(log), **{key: sum(cmd[key] for cmd in log)
                                  for key in ("request_tokens", "response_tokens", "text_tokens", "ms")}}


def mcp(binary, indexed, references, tests, focused):
    discovery, cold, repeat = [], [], []
    cache = []
    with server(binary, indexed, discovery) as process:
        def tool(name, **args):
            params = {"name": "kg_" + name, "arguments": args}
            result, text = rpc(process, cold, "tools/call", params)
            require("structuredContent" not in result, "Unexpected duplicate payload")
            header, body = text.split("\n", 1)
            token = re.fullmatch(r"state: (\S+) \(stale=true\)", header)[1]
            cache.append((params, token, body))
            return body

        for task in QUERIES:
            expected = references[task]
            if task == "inventory":
                text = tool("get_overview", **({"view": "inventory"} if focused else {}))
                # Old overview may truncate unrelated modules. All four
                # target roots and both language counts still have to match.
                actual = graph(task, "after" if focused else "before", lambda *_: text)
            elif task == "symbol":
                text = tool("get_symbol", symbol="create_commit", **({"view": "brief"} if focused else {}))
                if focused:
                    actual = graph(task, "after", lambda *_: text)
                else:
                    file, line = re.search(r"^file: (\S+):(\d+)-", text, re.M).groups()
                    actual = file, int(line), re.search(r'^signature .*?: "(.*)"$', text, re.M)[1]
            elif task == "callers":
                if focused:
                    def callers(*argv):
                        if "--tests" in argv:
                            return tool("find_callers", symbol="create_commit", tests="locations")
                        return tool("find_callers", symbol="create_commit", snapshot=argv[argv.index("--snapshot")+1],
                                    expand=[f"{f}:{n}" for f, n in sorted(EXPAND)])
                    actual = location_graph(callers)
                    names = {(f, n): name for f, n, name in expected[0]}
                    expected = ({k: v for k, v in names.items() if k not in tests}, tests,
                                {k: names[k] for k in EXPAND})
                else:
                    text = tool("find_callers", symbol="create_commit")
                    require("[truncated" not in text, "Incomplete callers")
                    actual = ({(f, int(n), name) for name, f, n in
                               re.findall(r"^  - (\S+) \((\S+):(\d+)\)", text, re.M)}, set())
            else:
                view = {"view": "named"} if focused else {}
                if task == "neighborhood":
                    replies = [tool("query_neighborhood", symbol="validate_worktree_path", depth=2,
                                    direction="callees", **({"edges": "calls"} if focused else {}), **view)]
                elif task == "chain":
                    replies = [tool("callchain", **{"from": "run_diff", "to": "similarity_ratio"}, **view)]
                else:
                    roots = ["load_text_lines"] + (["normalize_ws"] if task == "combined" else [])
                    if focused:
                        replies = [tool("blast_radius", symbol=roots[0], depth=2, **view,
                                        **({"additional": roots[1:]} if len(roots) > 1 else {}))]
                    else:
                        replies = [tool("blast_radius", symbol=s, depth=2, format="compact") for s in roots]
                actual = named_graph(task, "after" if focused else "before", lambda *_: replies.pop(0))
            require(actual == expected, f"{task} mismatch: {actual} != {expected}")

        # Only after all cold answers have passed the independent source checks.
        for params, token, body in cache:
            require(body, "Cannot reuse an absent answer")
            _, hit = rpc(process, repeat, "tools/call", {**params, "arguments": {
                **params["arguments"], "if_state": token}})
            require(hit == "unchanged", "Cache miss")
    return {key: {"summary": totals(log), "log": log} for key, log in
            (("discovery", discovery), ("cold", cold), ("repeat", repeat))}


def shift(root, task):
    change = task["prepend"]
    file = root / change["path"]
    file.write_text(change["text"] + file.read_text())


def refresh(binary, indexed, task, records):
    """Hold one server open while the writer moves the declaration."""
    with server(binary, indexed, records) as process:
        args = {"name": "kg_get_symbol", "arguments": {"view": "brief", "symbol": "summarize"}}
        _, old = rpc(process, records, "tools/call", args)
        shift(indexed, task)
        subprocess.run([binary, "graph", "update", task["prepend"]["path"]], cwd=indexed,
                       capture_output=True, check=True)
        args["arguments"]["if_state"] = old.split()[1]
        _, new = rpc(process, records, "tools/call", args)
        require("binary.rs:15:" in old and "binary.rs:16:" in new and new.split()[1] != old.split()[1],
                "Stale validator after update")


def held_out(raw, indexed, binary, evidence):
    results = {}
    for task in SUITE["tasks"]:
        if "prepend" in task:
            shift(raw, task)
            refresh(binary, indexed, task, evidence.setdefault("snapshot_check", []))
        records = {"source": [], "graph": []}

        def run(mode, *args, fail=False):
            argv = list(args) if args[0] == "rg" else [str(binary), "graph", "query", *args]
            result = subprocess.run(argv, cwd=raw if mode == "source" else indexed,
                                    text=True, capture_output=True)
            require((result.returncode != 0) == fail, f"{argv}: {result.stderr}")
            records[mode].append(dict(argv=argv, exit=result.returncode, stdout=result.stdout,
                                      stderr=result.stderr, tokens=count(result.stdout) + count(result.stderr)))
            return result.stderr if fail else result.stdout

        text = run("source", "rg", "-nH", "--sort", "path", "-g", "*.rs", *task["source"])
        expected = task["expected"]
        require(all(re.search("^" + re.escape(loc) + r":.*\bfn ", text, re.M) for loc in expected),
                f"Source drift: {task['id']}")
        query = list(task["query"])
        if task["id"] == "engine_chain":
            # A graph edge alone doesn't identify the is_file() branch. Charge
            # the source lookup used to bind the destination on this arm too.
            branch = run("graph", "rg", "-nH", "-g", "*.rs",
                         r"metadata.is_file\(\).*self\.", "kg/src/engine")
            method, = re.findall(r"metadata\.is_file\(\).*?self\.(\w+)\(", branch)
            query[query.index("--to") + 1] = "Engine::" + method
        if "pick_path" in task:
            error = run("graph", *query, fail=True)
            uri, = [uri for uri in re.findall(r"sym://\S+", error) if task["pick_path"] in uri]
            answer = run("graph", *query, "--pick", uri)
        else:
            answer = run("graph", *query)
        if query[0] == "callers":
            found = [f"{f}:{n}" for f, n in parse_callers(answer) if f.startswith(task.get("scope", ""))]
        elif query[0] == "callchain":
            file, chain = answer.split(": ", 1)
            found = [f"{file}:{n}" for n in re.findall(r":(\d+)", chain)]
        else:
            found = [re.match(r"(.+?\.rs:\d+):", answer)[1]]
        ok = found == expected and "[truncated" not in answer
        costs = {arm: sum(r["tokens"] for r in log) for arm, log in records.items()}
        results[task["id"]] = dict(expected=expected, actual=found, correct=ok, tokens=costs,
            saved_tokens=costs["source"] - costs["graph"] if ok else None, commands=records)
        if not ok:
            # Report misses separately, including the cost to recover by
            # inspecting the same independent evidence in the graph checkout.
            records["repair"] = []
            repair = run("repair", "rg", "-nH", "--sort", "path", "-g", "*.rs", *task["source"])
            require(repair == text, "Repair saw different source evidence")
            results[task["id"]]["with_source_repair_tokens"] = costs["graph"] + count(repair)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/rusty")
    parser.add_argument("--before", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    os.environ.pop("RIPGREP_CONFIG_PATH", None)
    os.environ.pop("RUSTY_GRAPH_TIMINGS", None)
    require(tiktoken.__version__ == "0.14.0", "Install tiktoken==0.14.0")
    before, binary = args.before.resolve(), args.binary.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        raw, indexed, data = prepare(Path(tmp), binary)
        data.update(suite=SUITE["version"], before_sha256=digest(before),
                    tiktoken=tiktoken.__version__, encoding="o200k_base", reference=[])
        trace = Trace(raw, data["reference"])
        references = {task: source(task, trace, True) for task in QUERIES}
        tests = test_callers(trace, references["callers"][0])
        for mode, exe in (("before", before), ("after", binary)):
            data[mode] = mcp(exe, indexed, references, tests, mode == "after")
            print(mode, {key: value["summary"] for key, value in data[mode].items()})
        data["held_out"] = held_out(raw, indexed, binary, data)
        for key, result in data["held_out"].items():
            print(key, result["correct"], result["tokens"], result["saved_tokens"])
        args.output.write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    main()
