"""Compare the eight screenshot rows on one archive, using two actual MCP servers."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

import tiktoken

from phase5_benchmark import HERE, ROOT, count, digest, require, rpc, server, snapshot
from run_benchmark import estimate_tokens


FORMATS = ("compact", "llm")
SUITE = json.loads((HERE / "slide_v1.json").read_text())


def archive(directory):
    data = subprocess.check_output(["git", "archive", SUITE["revision"]], cwd=ROOT)
    paths = {}
    for name in ("source", "historical", "phase5"):
        path = directory / name / "rusty"
        path.mkdir(parents=True)
        subprocess.run(["tar", "-xC", path], input=data, check=True)
        paths[name] = path
    files = snapshot(paths["source"])
    for name in ("historical", "phase5"):
        require(snapshot(paths[name]) == files, "Mismatched archive")
    return paths, files


def tasks(source):
    previous = json.loads((source / "benchmarks/kg_tokens/tasks.json").read_text())
    saved = {t["id"]: t for t in previous}
    for row in SUITE["rows"]:
        task = row.copy()
        if row.get("from_tasks_json"):
            original = saved[row["id"]]
            task.update(prompt=original["prompt"], baseline_files=original["baseline_files"],
                        original_command=original["kg_command"],
                        ranges=[[s["path"], s["start_line"], s["end_line"]]
                                for s in original.get("targeted_ranges", [])])
        yield task


def snippets(root, spans):
    parts = []
    for path, start, end in spans:
        lines = (root / path).read_text().splitlines()
        require(1 <= start <= end <= len(lines), f"Range drift: {path}:{start}-{end}")
        parts.append("\n".join(lines[start-1:end]))
    return parts


def source_cost(root, task):
    parts, skipped = [], []
    for name in task["baseline_files"]:
        path = root / name
        if not path.exists():
            # The archived runner ignores absent files. This version predates
            # src/lib.rs; fail if a different path is missing.
            require(task["id"] == "overview_repo" and name == "src/lib.rs", name)
            skipped.append(name)
        else:
            parts.append(path.read_text())
    initial = "\n".join(parts)
    followups = snippets(root, task.get("source_followups", []))
    followup_text = "\n".join(followups)
    full = "\n".join([initial, *followups])
    require(all(f in full for f in task["facts"]), f"Source evidence absent: {task['id']}")
    for check in task["graph_checks"]:
        if match := re.fullmatch(r"(.+\.rs):(\d+)", check):
            line = (root / match[1]).read_text().splitlines()[int(match[2])-1]
            require(re.search(r"\bfn \w+", line) and line in full, f"Unverified declaration: {check}")
    return dict(skipped=skipped, baseline_estimate=estimate_tokens(initial),
                baseline_o200k=count(initial),
                source_followup_estimate=estimate_tokens(followup_text),
                source_followup_o200k=count(followup_text),
                source_followups=task.get("source_followups", []),
                first_estimate=estimate_tokens(initial), first_o200k=count(initial),
                checked_estimate=estimate_tokens(full), checked_o200k=count(full))


def missing_evidence(task, graph_text, combined, spans, charged_source):
    missing = [fact for fact in task["facts"] if fact not in combined]
    # Require concrete graph declaration locations. A missed location must be
    # recovered by an explicitly charged source excerpt.
    repaired = []
    for check in task["graph_checks"]:
        if re.search(re.escape(check) + r"(?!\d)", graph_text):
            continue
        path, sep, line = check.rpartition(":")
        if sep and line.isdigit() and any(
                p == path and start <= int(line) <= end for p, start, end in spans):
            repaired.append(check)
        elif check in charged_source:
            repaired.append(check)
        else:
            missing.append(check)
    return missing, repaired


def measure(process, root, task, fmt):
    args = dict(task["arguments"], format=fmt)
    log, replies = [], []
    offsets = [int(args.get("cursor", "offset:0").split(":")[1])]
    # There is no automatic retry. A failed RPC aborts the run rather than
    # silently replacing a failed exchange. Pagination uses fresh requests.
    while True:
        result, text = rpc(process, log, "tools/call", {"name": task["tool"], "arguments": args})
        require("structuredContent" not in result and len(result["content"]) == 1, "Unexpected payload")
        replies.append(text)
        cursor = re.search(r"^next_cursor: offset:(\d+)$", text, re.M)
        if not cursor:
            break
        require(len(replies) < 100, f"Too many pages: {task['id']} {fmt}")
        offset = int(cursor[1])
        require(offset > offsets[-1] and offset <= 10000, "Cursor did not advance")
        offsets.append(offset)
        args["cursor"] = f"offset:{offset}"

    ranges = snippets(root, task.get("ranges", []))
    followups = snippets(root, task.get("graph_followups", []))
    spans = [*task.get("ranges", []), *task.get("graph_followups", [])]

    first = [replies[0], *ranges]
    first_combined = "\n".join(first)
    first_missing, first_repaired = missing_evidence(
        task, replies[0], first_combined, task.get("ranges", []), "\n".join(ranges))
    full = [*replies, *ranges, *followups]
    combined = "\n".join(full)
    graph_text = "\n".join(replies)
    charged_source = "\n".join([*ranges, *followups])
    missing, repaired = missing_evidence(
        task, graph_text, combined, spans, charged_source)

    truncated_pages = [i for i, text in enumerate(replies) if "[truncated" in text]
    residual_truncation = "[truncated" in replies[-1]
    unexpected_truncation = residual_truncation and not task.get("explicit_cap")
    if missing:
        status = "missing_evidence"
    elif unexpected_truncation:
        status = "truncated_incomplete"
    elif residual_truncation:
        status = "verified_explicit_cap"
    else:
        status = "verified_complete"
    if first_missing:
        first_status = "missing_evidence"
    elif "[truncated" in replies[0] and not task.get("explicit_cap"):
        first_status = "truncated_incomplete"
    elif "[truncated" in replies[0]:
        first_status = "verified_explicit_cap"
    else:
        first_status = "verified_complete"

    # Component counts use the same text joins as the charged totals. The
    # standalone component counts describe each artifact, not a sum that
    # omits the newline separator inserted between artifacts.
    continuation = replies[1:]
    continuation_text = "\n".join(continuation)
    range_text = "\n".join(ranges)
    followup_text = "\n".join(followups)
    return dict(
        first_estimate=estimate_tokens(first_combined),
        first_o200k=count(first_combined),
        first_response_estimate=estimate_tokens(replies[0]),
        first_response_o200k=count(replies[0]),
        targeted_range_estimate=estimate_tokens(range_text),
        targeted_range_o200k=count(range_text),
        targeted_ranges=task.get("ranges", []),
        continuation_pages=len(continuation),
        continuation_estimate=estimate_tokens(continuation_text),
        continuation_o200k=count(continuation_text),
        graph_followup_estimate=estimate_tokens(followup_text),
        graph_followup_o200k=count(followup_text),
        graph_followups=task.get("graph_followups", []),
        retries=0,
        retry_estimate=0,
        retry_o200k=0,
        page_estimates=[estimate_tokens(text) for text in replies],
        page_o200k=[count(text) for text in replies],
        first_truncated="[truncated" in replies[0],
        first_cursor=bool(re.search(r"^next_cursor:", replies[0], re.M)),
        first_required_evidence_verified=not first_missing,
        first_complete_verified=not first_missing and (
            "[truncated" not in replies[0] or bool(task.get("explicit_cap"))),
        first_status=first_status,
        first_missing=first_missing,
        first_source_recovered_locations=first_repaired,
        checked_estimate=estimate_tokens(combined),
        checked_o200k=count(combined),
        pages=len(replies),
        cursor_ended=not re.search(r"^next_cursor:", replies[-1], re.M),
        truncated_pages=truncated_pages,
        residual_truncation=residual_truncation,
        traversal_truncated=any("truncated: graph traversal" in text for text in replies),
        byte_truncated=any("truncated: byte limit" in text for text in replies),
        explicit_cap=task.get("explicit_cap"),
        required_evidence_verified=not missing,
        complete_verified=not missing and not unexpected_truncation,
        status=status,
        missing=missing,
        source_recovered_locations=repaired,
        log=log,
    )


def summarize_first(rows, field):
    totals = {name: sum(row[name][field] for row in rows) for name in ("source", *FORMATS)}
    totals["rows"] = len(rows)
    for fmt in FORMATS:
        totals[fmt + "_saved_pct"] = round(100 * (1 - totals[fmt] / totals["source"]), 2)
    return totals


def summarize_checked(rows, field):
    valid = [row for row in rows if all(row[fmt]["complete_verified"] for fmt in FORMATS)]
    totals = {name: sum(row[name][field] for row in valid) for name in ("source", *FORMATS)}
    totals["rows"] = len(valid)
    totals["excluded"] = [row["id"] for row in rows if row not in valid]
    if valid:
        for fmt in FORMATS:
            totals[fmt + "_saved_pct"] = round(100 * (1 - totals[fmt] / totals["source"]), 2)
    return totals


def run(binary, root, manifest, sources, historical):
    setup = []
    commands = [["index", "--path", "."]] if historical else [["init"], ["graph", "index"]]
    for command in commands:
        proc = subprocess.run([binary, *command], cwd=root, capture_output=True, text=True, check=True)
        setup.append(dict(command=command, stdout=proc.stdout, stderr=proc.stderr))
    require("Indexed 123 file(s)" in setup[-1]["stdout"], "Archive index changed")
    arguments = ["mcp", "--log-level", "error"] if historical else ["graph", "mcp"]
    arguments.extend(["--max-nodes", "1000"])
    discovery, rows = [], []
    with server(binary, root, discovery, arguments=arguments) as process:
        for task in manifest:
            row = dict(id=task["id"], source=sources[task["id"]])
            for fmt in FORMATS:
                row[fmt] = measure(process, root, task, fmt)
            rows.append(row)
            print(task["id"], task["slide"],
                  [(row[fmt]["first_estimate"], row[fmt]["checked_estimate"], row[fmt]["status"])
                   for fmt in FORMATS])
    summaries = {}
    for name, group in [("saved_five", rows[:5]), ("all_eight", rows)]:
        summaries[name] = {}
        for field in ("first_estimate", "first_o200k"):
            summaries[name][field] = summarize_first(group, field)
        for field in ("checked_estimate", "checked_o200k"):
            summaries[name][field] = summarize_checked(group, field)
    print(json.dumps(summaries, indent=2))
    return dict(binary_sha256=digest(binary), setup=setup, arguments=arguments,
                discovery=discovery, rows=rows, totals=summaries)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--historical-kg", type=Path, required=True)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/rusty")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    require(tiktoken.__version__ == "0.14.0", "Use tiktoken==0.14.0")
    with tempfile.TemporaryDirectory() as tmp:
        roots, files = archive(Path(tmp))
        manifest = list(tasks(roots["source"]))
        sources = {t["id"]: source_cost(roots["source"], t) for t in manifest}
        require(all(sources[t["id"]]["first_estimate"] == t["slide"][0] for t in manifest[:5]),
                "Saved whole-file reference drifted")
        slide_totals = {}
        for name, group in [("saved_five", manifest[:5]), ("all_eight", manifest)]:
            total = {
                "source": sum(task["slide"][0] for task in group),
                "compact": sum(task["slide"][1] for task in group),
                "llm": sum(task["slide"][2] for task in group),
                "rows": len(group),
            }
            for fmt in FORMATS:
                total[fmt + "_saved_pct"] = round(100 * (1 - total[fmt] / total["source"]), 2)
            slide_totals[name] = total
        data = dict(version=SUITE["version"], revision=SUITE["revision"], encoding="o200k_base",
                    tiktoken=tiktoken.__version__, tasks=manifest, slide_totals=slide_totals,
                    tree_sha256=hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest())
        for name, exe in [("historical", args.historical_kg), ("phase5", args.binary)]:
            print(name)
            data[name] = run(exe.resolve(), roots[name], manifest, sources, name == "historical")
            require(all(digest(roots[name] / f) == h for f, h in files.items()), "Source mutation")
        require(snapshot(roots["source"]) == files, "Source control changed")
        args.output.write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    main()
