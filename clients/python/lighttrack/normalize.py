"""What an event says about itself: provider spelling, which counts were measured, what failed.

Pure functions shared (by contract fixture `normalization.json`) with the TypeScript SDK. An SDK
that rewrites a provider string, defaults a missing token count to 0 or flattens an error to prose is
*inventing* data: the server cannot tell a measured zero from a count nobody saw. Each function here
keeps the original beside the normalized value instead of replacing it.
"""

from __future__ import annotations

from typing import Any, List, Optional, Tuple

# Spelling aliases for the three first-party providers. Anything else passes through VERBATIM: the
# provider is an open id the server keys prices, limit scopes and rollups on, not a closed enum.
# IDENTICAL in the TypeScript SDK (asserted by clients/contract/fixtures/normalization.json).
PROVIDER_ALIASES = {
    "openai": "openai", "azure": "openai", "azure_openai": "openai", "oai": "openai",
    "anthropic": "anthropic", "claude": "anthropic",
    "google": "google", "gemini": "google", "vertex": "google", "vertexai": "google",
    "google-genai": "google", "genai": "google",
}

#: Metadata keys the SDK adds. `lt_`-prefixed so they never collide with an app's own metadata.
META_PROVIDER = "lt_provider"
META_USAGE_UNREPORTED = "lt_usage_unreported"
META_ERROR_TYPE = "lt_error_type"
META_ERROR_STATUS = "lt_error_status"


def norm_provider(p: Any) -> str:
    s = str(p).strip().lower()
    return PROVIDER_ALIASES.get(s, s)


def original_provider(p: Any, normalized: str) -> Optional[str]:
    """The caller's own provider string when normalizing changed it, else None."""
    raw = str(p).strip()
    return raw if raw and raw.lower() != normalized else None


def usage_block(input_tokens: Optional[int], output_tokens: Optional[int],
                cached_input: Optional[int], *, unknown: bool = False) -> Tuple[Optional[dict], List[str]]:
    """The wire `usage` object holding only what was MEASURED, and the names of what was not.

    `None` means "the SDK did not observe this", which is not 0: a count nobody saw is omitted and
    named in the second return value (the caller writes it to `metadata.lt_usage_unreported`) so the
    server can tell it from a real zero once it stores the difference. No measured field at all
    gives `(None, [...])` and the event carries no usage object."""
    usage: dict = {}
    missing: List[str] = []
    if input_tokens is not None and not unknown:
        usage["input"] = int(input_tokens)
    else:
        missing.append("input")
    if output_tokens is not None and not unknown:
        usage["output"] = int(output_tokens)
    else:
        missing.append("output")
    if cached_input is not None and not unknown:
        usage["cached_input"] = int(cached_input)
    return (usage or None), missing


def _status_of(v: Any) -> Optional[int]:
    return v if isinstance(v, int) and not isinstance(v, bool) and 100 <= v <= 599 else None


def error_facts(err: BaseException) -> dict:
    """`{type, status?}`: the exception's class name and its HTTP status where one is exposed.

    Probed in the same order as the TypeScript SDK: `status_code`, `status`, `statusCode`, then the
    same three on `.response` (the openai / anthropic / httpx shape)."""
    facts: dict = {"type": type(err).__name__}
    for holder in (err, getattr(err, "response", None)):
        if holder is None:
            continue
        for attr in ("status_code", "status", "statusCode"):
            st = _status_of(getattr(holder, attr, None))
            if st is not None:
                facts["status"] = st
                return facts
    return facts
