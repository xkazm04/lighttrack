"""Access tokens, verified as an OAuth 2.1 resource server (D64): JWTs signed by the authorization
server and checked here against its published keys (JWKS). A token passes only with an asymmetric
signature, `iss` equal to the issuer, `aud` naming this server's resource URL (RFC 8707) and an
`exp`. The token stops here: the upstream API is called with this server's own credential, never
the client's (no token passthrough).

Opaque tokens (RFC 7662 introspection) are not supported; replace `JwtVerifier` for an
authorization server that only issues those.
"""

from __future__ import annotations

import sys
from collections.abc import Callable
from typing import Any

import anyio
import jwt
from mcp.server.auth.provider import AccessToken

# Asymmetric only: `none` and HMAC (a secret this server would have to share) are refused.
ALGORITHMS = ["RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "ES512", "EdDSA"]

#: Given a token, the key that should have signed it.
KeyResolver = Callable[[str], Any]


def remote_keys(jwks_url: str) -> KeyResolver:
    client = jwt.PyJWKClient(jwks_url, cache_keys=True)
    return lambda token: client.get_signing_key_from_jwt(token).key


class JwtVerifier:
    """The SDK's `TokenVerifier`: an `AccessToken` for a good token, `None` (401) for a bad one."""

    def __init__(self, issuer: str, resource: str, keys: KeyResolver):
        bare = resource.rstrip("/")
        self.issuer = issuer
        self.resource = resource
        self.audience = [bare, bare + "/"]
        self.keys = keys

    async def verify_token(self, token: str) -> AccessToken | None:
        try:
            key = await anyio.to_thread.run_sync(self.keys, token)
        except jwt.PyJWKClientConnectionError as e:
            # The keys could not be read: a server fault (500), not the client's token.
            print(f"token verification could not run: {e}", file=sys.stderr)
            raise
        except jwt.PyJWTError:
            return None
        try:
            claims = jwt.decode(
                token,
                key,
                algorithms=ALGORITHMS,
                audience=self.audience,
                issuer=self.issuer,
                options={"require": ["exp", "iss", "aud"]},
            )
        except jwt.PyJWTError:
            return None
        return AccessToken(
            token=token,
            client_id=str(claims.get("client_id") or claims.get("azp") or claims.get("sub") or ""),
            scopes=scopes(claims),
            expires_at=int(claims["exp"]),
            resource=self.resource,
        )


def scopes(claims: dict[str, Any]) -> list[str]:
    """RFC 9068 `scope` (space-separated), or the `scp` claim some providers send instead."""
    raw = claims.get("scope", claims.get("scp"))
    if isinstance(raw, str):
        return [s for s in raw.split(" ") if s]
    if isinstance(raw, list):
        return [s for s in raw if isinstance(s, str)]
    return []
