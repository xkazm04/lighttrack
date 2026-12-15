// Access tokens, verified as an OAuth 2.1 resource server (D64): JWTs signed by the authorization
// server and checked here against its published keys (JWKS). A token passes only with an
// asymmetric signature, `iss` equal to the issuer, `aud` naming this server's resource URL (RFC
// 8707) and an `exp`. The token stops here: the upstream API is called with this server's own
// credential, never the client's (no token passthrough).
//
// Opaque tokens (RFC 7662 introspection) are not supported; replace `verifier()` for an
// authorization server that only issues those.

import { type AuthInfo, OAuthError, OAuthErrorCode, type OAuthTokenVerifier } from "@modelcontextprotocol/server";
import { createRemoteJWKSet, type JWTPayload, jwtVerify, type JWTVerifyGetKey } from "jose";

/** Asymmetric only: `none` and HMAC (a secret this server would have to share) are refused. */
export const ALGORITHMS = [
  "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "ES512", "EdDSA", "Ed25519",
];

/** jose's codes for a token that is bad, as opposed to keys that could not be read. */
const TOKEN_FAULTS = new Set([
  "ERR_JWT_CLAIM_VALIDATION_FAILED",
  "ERR_JWT_EXPIRED",
  "ERR_JWT_INVALID",
  "ERR_JWS_INVALID",
  "ERR_JWS_SIGNATURE_VERIFICATION_FAILED",
  "ERR_JOSE_ALG_NOT_ALLOWED",
  "ERR_JOSE_NOT_SUPPORTED",
  "ERR_JWKS_NO_MATCHING_KEY",
  "ERR_JWKS_MULTIPLE_MATCHING_KEYS",
]);

export function remoteKeys(jwksUrl: URL): JWTVerifyGetKey {
  return createRemoteJWKSet(jwksUrl);
}

export function verifier(issuer: string, resource: URL, keys: JWTVerifyGetKey): OAuthTokenVerifier {
  const bare = resource.href.replace(/\/$/, "");
  const audience = [bare, `${bare}/`];
  return {
    async verifyAccessToken(token: string): Promise<AuthInfo> {
      let payload: JWTPayload;
      try {
        ({ payload } = await jwtVerify(token, keys, {
          issuer,
          audience,
          algorithms: ALGORITHMS,
          requiredClaims: ["exp"],
        }));
      } catch (e) {
        const code = (e as { code?: unknown }).code;
        if (typeof code === "string" && TOKEN_FAULTS.has(code)) {
          throw new OAuthError(
            OAuthErrorCode.InvalidToken,
            "the access token is invalid, expired, or not issued for this server",
          );
        }
        console.error(`token verification could not run: ${e instanceof Error ? e.message : String(e)}`);
        throw new OAuthError(OAuthErrorCode.ServerError, "the authorization server's keys could not be read");
      }
      return {
        token,
        clientId: String(payload.client_id ?? payload.azp ?? payload.sub ?? ""),
        scopes: scopes(payload),
        expiresAt: payload.exp,
        resource,
        extra: payload.sub === undefined ? {} : { sub: payload.sub },
      };
    },
  };
}

/** RFC 9068 `scope` (space-separated), or the `scp` claim some providers send instead. */
export function scopes(payload: JWTPayload): string[] {
  const raw = payload.scope ?? payload.scp;
  if (typeof raw === "string") return raw.split(" ").filter(Boolean);
  if (Array.isArray(raw)) return raw.filter((s): s is string => typeof s === "string");
  return [];
}
