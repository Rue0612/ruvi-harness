#!/usr/bin/env python3
"""Local stand-in for the Messages API. Costs nothing, reaches nothing.

usage: fake_api.py PORT SCRIPT.json OUTDIR
SCRIPT is a list of answers, one per main-loop request, each
  {"text": "..."} or {"tools": [{"name": "...", "input": {...}}, ...]}
Requests without tools (titles, probes) get a short text and use no step.
Every request body is saved as OUTDIR/NNN.json (NNN-aux.json when it had no tools).
After the last step it answers "done". POST /script replaces the script."""
import json, sys, itertools, pathlib, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port, script, out = int(sys.argv[1]), json.load(open(sys.argv[2])), pathlib.Path(sys.argv[3])
out.mkdir(parents=True, exist_ok=True)
seq, ids, lock, step = itertools.count(1), itertools.count(1), threading.Lock(), [0]

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def reply(self, body, kind="application/json", code=200):
        self.send_response(code); self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_HEAD(self): self.reply(b"")
    def do_GET(self): self.reply(b"{}")
    def do_POST(self):
        global script
        body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        if self.path == "/script":
            with lock: script, step[0] = body, 0
            return self.reply(b"{}")
        if "count_tokens" in self.path:
            return self.reply(json.dumps({"input_tokens": len(json.dumps(body)) // 4}).encode())
        if "/v1/messages" not in self.path: return self.reply(b"{}")
        main = bool(body.get("tools"))
        with lock:
            n = next(seq)
            (out / f"{n:03}{'' if main else '-aux'}.json").write_text(json.dumps(body, indent=1))
            answer = {"text": "ok"}
            if main:
                answer = script[step[0]] if step[0] < len(script) else {"text": "done"}
                step[0] += 1
        blocks = [{"type": "text", "text": answer["text"]}] if "text" in answer else []
        blocks += [{"type": "tool_use", "id": f"toolu_{next(ids):04}", "name": t["name"], "input": t["input"]}
                   for t in answer.get("tools", [])]
        stop = "tool_use" if answer.get("tools") else "end_turn"
        usage = {"input_tokens": len(json.dumps(body)) // 4, "output_tokens": 1,
                 "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0}
        msg = {"id": f"msg_{n:04}", "type": "message", "role": "assistant", "model": body.get("model"),
               "content": [], "stop_reason": None, "stop_sequence": None, "usage": usage}
        if not body.get("stream"):
            return self.reply(json.dumps({**msg, "content": blocks, "stop_reason": stop}).encode())
        ev = [("message_start", {"message": msg})]
        for i, b in enumerate(blocks):
            if b["type"] == "text":
                start, delta = {"type": "text", "text": ""}, {"type": "text_delta", "text": b["text"]}
            else:
                start, delta = {**b, "input": {}}, {"type": "input_json_delta", "partial_json": json.dumps(b["input"])}
            ev += [("content_block_start", {"index": i, "content_block": start}),
                   ("content_block_delta", {"index": i, "delta": delta}), ("content_block_stop", {"index": i})]
        ev += [("message_delta", {"delta": {"stop_reason": stop, "stop_sequence": None}, "usage": {"output_tokens": 1}}),
               ("message_stop", {})]
        self.reply("".join(f"event: {k}\ndata: {json.dumps({'type': k, **v})}\n\n" for k, v in ev).encode(), "text/event-stream")

ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
