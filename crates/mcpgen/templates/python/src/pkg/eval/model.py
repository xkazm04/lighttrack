"""The model the eval harness drives: any OpenAI-compatible chat-completions endpoint
(MCP_EVAL_BASE_URL, MCP_EVAL_API_KEY, MCP_EVAL_MODEL). The key is sent as a bearer token and is never
logged or echoed in an error."""

from __future__ import annotations

import json
import os
from collections.abc import Mapping
from dataclasses import dataclass, field
from typing import Any

import anyio.to_thread

from ..upstream import Request, Response, Transport, _urllib

TIMEOUT_S = 120.0

_transport: Transport = _urllib


def set_transport(transport: Transport | None) -> None:
    """Swap the transport (tests); None restores urllib."""
    global _transport
    _transport = transport or _urllib


@dataclass
class ModelConfig:
    base_url: str
    model: str
    api_key: str | None = None


@dataclass
class RequestedCall:
    id: str
    name: str
    #: The arguments as the model sent them: JSON text.
    arguments: str


@dataclass
class Turn:
    content: str
    calls: list[RequestedCall] = field(default_factory=list)
    input_tokens: int = 0
    output_tokens: int = 0


def model_config(env: Mapping[str, str] | None = None) -> ModelConfig:
    env = os.environ if env is None else env
    model = env.get("MCP_EVAL_MODEL", "").strip()
    if not model:
        raise RuntimeError(
            "MCP_EVAL_MODEL is not set: name the model the eval harness drives (e.g. gpt-5.4-mini)."
        )
    base = (env.get("MCP_EVAL_BASE_URL", "").strip() or "https://api.openai.com/v1").rstrip("/")
    key = env.get("MCP_EVAL_API_KEY", "").strip() or env.get("OPENAI_API_KEY", "").strip() or None
    return ModelConfig(base, model, key)


async def complete(cfg: ModelConfig, messages: list[Any], tools: list[Any]) -> Turn:
    """One chat-completions turn with the server's tools offered."""
    headers = {"content-type": "application/json"}
    if cfg.api_key:
        headers["authorization"] = f"Bearer {cfg.api_key}"
    payload: dict[str, Any] = {"model": cfg.model, "messages": messages}
    if tools:
        payload["tools"] = tools
        payload["tool_choice"] = "auto"
    req = Request("POST", f"{cfg.base_url}/chat/completions", headers, json.dumps(payload).encode(), TIMEOUT_S)
    try:
        res: Response = await anyio.to_thread.run_sync(_transport, req)
    except Exception as e:
        raise RuntimeError(f"could not reach the model endpoint {cfg.base_url} ({e})") from None
    if not 200 <= res.status < 300:
        raise RuntimeError(f"the model endpoint answered {res.status}: {res.text.strip()[:300]}")
    try:
        body = json.loads(res.text)
    except ValueError:
        raise RuntimeError("the model endpoint's answer is not JSON") from None
    msg = ((body.get("choices") or [{}])[0] or {}).get("message") or {}
    calls = [
        RequestedCall(
            id=c.get("id") or f"call_{i}",
            name=(c.get("function") or {}).get("name") or "",
            arguments=(c.get("function") or {}).get("arguments") or "{}",
        )
        for i, c in enumerate(msg.get("tool_calls") or [])
    ]
    usage = body.get("usage") or {}
    content = msg.get("content")
    return Turn(
        content=content if isinstance(content, str) else "",
        calls=calls,
        input_tokens=int(usage.get("prompt_tokens") or 0),
        output_tokens=int(usage.get("completion_tokens") or 0),
    )
