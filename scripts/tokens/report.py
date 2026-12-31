#!/usr/bin/env python3
"""Splits the saved requests of `measure.py` by kind.

A token is counted as 4 bytes of compact JSON, as in the flight recorder.
The cache is estimated, not measured: the start of a request that is equal
to the request before it in the same chat is counted as read from the cache.
"""

import json
import pathlib
import sys

BYTES_PER_TOKEN = 4
# Price of a token relative to plain input, for the 5 minute cache.
WRITE_PRICE, READ_PRICE = 1.25, 0.1
KINDS = {
    "prompt": "fixed prompt",
    "tools": "tool descriptions",
    "rules": "project rules",
    "files": "file contents",
    "finding": "searches and maps",
    "commands": "command output",
    "talk": "conversation",
}
FILE_TOOLS = ("Read", "read_symbol", "read_slice")
FINDING_TOOLS = ("Grep", "Glob", "search_text", "list_files", "repo_map", "find_uses")
COMMAND_TOOLS = ("shell_cargo", "shell_git", "verify", "output_read", "lsp_diagnostics")
RULES_END = "The rules end here."


def size(value):
    return len(json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode())


def kind_of(tool):
    short = tool.rsplit("__", 1)[-1]
    if short in FILE_TOOLS:
        return "files"
    if short in FINDING_TOOLS:
        return "finding"
    if short in COMMAND_TOOLS:
        return "commands"
    return "talk"


def units(body):
    """The parts of a request in the order the cache reads them."""
    found = [("tools", strip(tool)) for tool in body.get("tools", [])]
    system = body.get("system", [])
    system = [{"type": "text", "text": system}] if isinstance(system, str) else system
    found += [("prompt", strip(block)) for block in system]
    tools = {}
    for message in body["messages"]:
        content = message["content"]
        content = [{"type": "text", "text": content}] if isinstance(content, str) else content
        for block in content:
            block = strip(block)
            if message["role"] == "system":
                found.append(("prompt", block))
            elif block["type"] == "tool_use":
                tools[block["id"]] = block["name"]
                found.append(("talk", block))
            elif block["type"] == "tool_result":
                found.append((kind_of(tools.get(block["tool_use_id"], "")), block))
            elif RULES_END in block.get("text", ""):
                rules, rest = block["text"].split(RULES_END, 1)
                found.append(("rules", {"type": "text", "text": rules + RULES_END}))
                if rest.strip():
                    found.append(("talk", {"type": "text", "text": rest}))
            elif block.get("text", "").startswith("<system-reminder>"):
                found.append(("prompt", block))
            else:
                found.append(("talk", block))
    return found


def strip(block):
    """Without the cache marks, which move from one request to the next."""
    return {key: value for key, value in block.items() if key != "cache_control"}


def count(folder):
    """The bytes of one scenario, over all its requests."""
    total = dict.fromkeys(KINDS, 0)
    extra = dict.fromkeys(("requests", "cached", "resent", "read_again", "first"), 0)
    for chat in json.loads((folder / "sessions.txt").read_text()):
        before, results = [], set()
        for name in chat:
            now = units(json.loads((folder / name).read_text()))
            sent = {json.dumps(unit, sort_keys=True) for _, unit in before}
            same_start = True
            for index, (kind, unit) in enumerate(now):
                bytes_ = size(unit)
                total[kind] += bytes_
                same_start = same_start and index < len(before) and before[index][1] == unit
                if same_start:
                    extra["cached"] += bytes_
                if json.dumps(unit, sort_keys=True) in sent:
                    extra["resent"] += bytes_
                elif unit.get("type") == "tool_result" and kind == "files":
                    text = json.dumps(unit["content"], sort_keys=True)
                    if text in results:
                        extra["read_again"] += bytes_
                    results.add(text)
            if not before:
                extra["first"] += sum(size(u) for k, u in now if k in ("tools", "prompt", "rules"))
            extra["requests"] += 1
            before = now
    return total, extra


def table(out, names):
    counted = {name: count(out / name) for name in names}
    print("| Tokens | " + " | ".join(names) + " |")
    print("|---|" + "---:|" * len(names))

    def row(label, value):
        print(f"| {label} | " + " | ".join(value(*counted[n]) for n in names) + " |")

    def tokens(bytes_):
        return f"{bytes_ / BYTES_PER_TOKEN / 1000:.1f}k"

    def share(part, total):
        return f"{100 * part / sum(total.values()):.0f}%"

    row("requests", lambda _, e: str(e["requests"]))
    row("sent in all", lambda t, _: tokens(sum(t.values())))
    for kind, label in KINDS.items():
        row(label, lambda t, _, k=kind: share(t[k], t))
    row("sent before", lambda t, e: share(e["resent"], t))
    row("from the cache (est.)", lambda t, e: share(e["cached"], t))
    row(
        "price in plain tokens",
        lambda t, e: tokens(
            e["cached"] * READ_PRICE + (sum(t.values()) - e["cached"]) * WRITE_PRICE
        ),
    )
    row("chat starts, added up", lambda _, e: tokens(e["first"]))
    row("same file text read twice", lambda _, e: tokens(e["read_again"]))


if __name__ == "__main__":
    table(pathlib.Path(sys.argv[1]), sys.argv[2:])
