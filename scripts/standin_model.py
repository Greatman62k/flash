"""A local stand-in for the model APIs of Codex (Responses), Gemini CLI
(generateContent) and Qwen Code (chat completions). It asks for the tool calls
in STEPS, one per turn, and never contacts anything else."""

import json
from http.server import BaseHTTPRequestHandler

SHELL_TOOLS = {"exec_command", "shell_command", "shell", "run_shell_command"}

STEPS = []  # (tool name, arguments) still to ask for, in order
RESULTS = []  # tool results the agent sent back
TOOLS = {}  # tool name -> declaration, as the agent offered it


def declarations(tools):
    """Every tool an agent offers, by name, whichever API shape it uses."""
    for tool in tools or []:
        for one in tool.get("functionDeclarations", []):
            yield one["name"], one
        inner = tool.get("function", tool)
        name = inner.get("name") or tool.get("type")
        if name and "functionDeclarations" not in tool:
            yield name, inner


def results(body):
    """The tool results in the conversation so far."""
    codex = [item.get("output") for item in body.get("input", [])
             if isinstance(item, dict) and item.get("type", "").endswith("_call_output")]
    qwen = [m.get("content") for m in body.get("messages", []) if m.get("role") == "tool"]
    gemini = [part["functionResponse"].get("response")
              for content in body.get("contents", [])
              for part in content.get("parts", []) if "functionResponse" in part]
    return codex + qwen + gemini


def next_call(body):
    offered = dict(declarations(body.get("tools")))
    if not SHELL_TOOLS & offered.keys():
        return None, 0  # a side request (title, summary, routing)
    TOOLS.update(offered)
    done = results(body)
    RESULTS[:] = done
    return (STEPS[len(done)] if len(done) < len(STEPS) else None), len(done)


def codex_events(call, number):
    if call is None:
        item = {"type": "message", "role": "assistant", "id": "msg_1",
                "content": [{"type": "output_text", "text": "done"}]}
    elif isinstance(call[1], str):  # a freeform tool such as apply_patch
        item = {"type": "custom_tool_call", "call_id": f"call_{number}",
                "name": call[0], "input": call[1]}
    else:
        item = {"type": "function_call", "call_id": f"call_{number}",
                "name": call[0], "arguments": json.dumps(call[1])}
    usage = {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}
    events = [
        {"type": "response.created", "response": {"id": "resp_1"}},
        {"type": "response.output_item.done", "output_index": 0, "item": item},
        {"type": "response.completed", "response": {"id": "resp_1", "usage": usage}},
    ]
    return "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events)


def qwen_events(call, number):
    if call is None:
        delta, stop = {"role": "assistant", "content": "done"}, "stop"
    else:
        function = {"name": call[0], "arguments": json.dumps(call[1])}
        delta = {"role": "assistant", "tool_calls": [
            {"index": 0, "id": f"call_{number}", "type": "function", "function": function}]}
        stop = "tool_calls"
    base = {"id": "chat_1", "object": "chat.completion.chunk", "created": 0, "model": "stand-in"}
    chunks = [
        {**base, "choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
        {**base, "choices": [{"index": 0, "delta": {}, "finish_reason": stop}],
         "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}},
    ]
    return "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"


def gemini_reply(call):
    part = {"text": "done"} if call is None else {"functionCall": {"name": call[0], "args": call[1]}}
    return {"candidates": [{"content": {"role": "model", "parts": [part]},
                            "finishReason": "STOP", "index": 0}],
            "usageMetadata": {"promptTokenCount": 1, "candidatesTokenCount": 1, "totalTokenCount": 2}}


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, kind, text, status=200):
        data = text.encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.send("application/json", "{}", 404)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        if "countTokens" in self.path:
            return self.send("application/json", '{"totalTokens": 1}')
        call, number = next_call(body)
        if self.path.endswith("/responses"):
            return self.send("text/event-stream", codex_events(call, number))
        if self.path.endswith("/chat/completions"):
            if body.get("stream"):
                return self.send("text/event-stream", qwen_events(call, number))
            message = {"role": "assistant", "content": "done"}
            return self.send("application/json", json.dumps(
                {"choices": [{"index": 0, "message": message, "finish_reason": "stop"}]}))
        if "streamGenerateContent" in self.path:
            return self.send("text/event-stream", f"data: {json.dumps(gemini_reply(call))}\n\n")
        if "generateContent" in self.path:
            return self.send("application/json", json.dumps(gemini_reply(call)))
        self.send("application/json", "{}", 404)
