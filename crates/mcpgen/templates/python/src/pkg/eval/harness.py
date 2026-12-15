"""Lane 2's harness: one eval case, end to end. The server's own tools are connected over an
in-process client, offered to the model, and the tool loop runs for at most MCP_EVAL_MAX_STEPS model
turns. Read-only calls are executed; the rest follow the destructive-as-intent rule in policy.py.
The answer is the transcript LightTrack scores:
    {"tool_calls":[{"name","arguments","result"?,"is_error"?,"intent"?}],"answer":"..."}
No exporter is started here: eval traffic never becomes production tool-call telemetry."""

from __future__ import annotations

import json
import os
from collections.abc import Mapping
from typing import Any

from mcp import Client

from ..server import create_server
from .model import RequestedCall, complete, model_config
from .policy import INTENT_NOTE, Effect, effect_of, executes, sandboxed

DEFAULT_SYSTEM_PROMPT = (
    "You operate this server's tools for a user. Call a tool when one fits the request, then answer "
    "the user from what the tools returned. When no tool fits, answer without calling one."
)
DEFAULT_MAX_STEPS = 8


async def run_case(
    input: str, *, system_prompt: str | None = None, env: Mapping[str, str] | None = None
) -> dict[str, Any]:
    """Run one case; returns `{"transcript": {...}, "usage": {...}}`."""
    env = os.environ if env is None else env
    cfg = model_config(env)
    sandbox = sandboxed(env)
    try:
        steps = max(1, int(env.get("MCP_EVAL_MAX_STEPS", "") or DEFAULT_MAX_STEPS))
    except ValueError:
        steps = DEFAULT_MAX_STEPS
    usage = {"input_tokens": 0, "output_tokens": 0}
    calls: list[dict[str, Any]] = []
    async with Client(create_server()) as client:
        tools = (await client.list_tools()).tools
        effects: dict[str, Effect] = {t.name: effect_of(t.annotations) for t in tools}
        offered = [
            {
                "type": "function",
                "function": {"name": t.name, "description": t.description or "", "parameters": t.input_schema},
            }
            for t in tools
        ]
        messages: list[Any] = [
            {"role": "system", "content": system_prompt or DEFAULT_SYSTEM_PROMPT},
            {"role": "user", "content": input},
        ]
        for _ in range(steps):
            turn = await complete(cfg, messages, offered)
            usage["input_tokens"] += turn.input_tokens
            usage["output_tokens"] += turn.output_tokens
            if not turn.calls:
                return {"transcript": {"tool_calls": calls, "answer": turn.content}, "usage": usage}
            messages.append(
                {
                    "role": "assistant",
                    "content": turn.content or None,
                    "tool_calls": [
                        {"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.arguments}}
                        for c in turn.calls
                    ],
                }
            )
            for c in turn.calls:
                recorded, reply = await _invoke(client, c, effects, sandbox)
                calls.append(recorded)
                messages.append({"role": "tool", "tool_call_id": c.id, "content": reply})
    return {"transcript": {"tool_calls": calls, "answer": "", "stopped": "max_steps"}, "usage": usage}


async def _invoke(
    client: Client, c: RequestedCall, effects: dict[str, Effect], sandbox: bool
) -> tuple[dict[str, Any], str]:
    """Execute one requested call, or record it as an intent; the string is what the model is told."""
    try:
        args = json.loads(c.arguments) if c.arguments.strip() else {}
    except ValueError:
        why = "The arguments were not valid JSON; send a JSON object."
        return {"name": c.name, "arguments": c.arguments, "result": why, "is_error": True}, why
    effect = effects.get(c.name)
    if effect is None:
        why = f"There is no tool named '{c.name}'."
        return {"name": c.name, "arguments": args, "result": why, "is_error": True}, why
    if not executes(effect, sandbox):
        return {"name": c.name, "arguments": args, "intent": True}, INTENT_NOTE
    try:
        r = await client.call_tool(c.name, args)
    except Exception as e:
        return {"name": c.name, "arguments": args, "result": str(e), "is_error": True}, str(e)
    text = "".join(getattr(part, "text", "") for part in r.content)
    result = r.structured_content if r.structured_content is not None else _parsed(text)
    recorded: dict[str, Any] = {"name": c.name, "arguments": args, "result": result}
    if r.is_error:
        recorded["is_error"] = True
    return recorded, text or json.dumps(result)


def _parsed(text: str) -> Any:
    try:
        return json.loads(text)
    except ValueError:
        return text
