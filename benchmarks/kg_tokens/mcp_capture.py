"""Transparent stdio relay for OpenCode. Record method names, never session IDs."""
import json
import subprocess
import sys
import threading


def main():
    binary, log = sys.argv[1:]
    child = subprocess.Popen([binary, "graph", "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def record(row):
        with open(log, "a", encoding="utf-8") as stream:
            stream.write(json.dumps(row) + "\n")

    def receive():
        for line in child.stdout:
            response = json.loads(line)
            result = response.get("result", {})
            record({"id": response.get("id"), "tools": [t["name"] for t in result.get("tools", [])],
                    "ok": "error" not in response and not result.get("isError", False)})
            sys.stdout.buffer.write(line)
            sys.stdout.buffer.flush()

    thread = threading.Thread(target=receive)
    thread.start()
    for line in sys.stdin.buffer:
        req = json.loads(line)
        params = req.get("params", {})
        record({"method": req.get("method"), "id": req.get("id"), "name": params.get("name"),
                "meta_keys": sorted(params.get("_meta", {}))})
        child.stdin.write(line)
        child.stdin.flush()
    child.stdin.close()
    thread.join()
    sys.exit(child.wait())


if __name__ == "__main__":
    main()
