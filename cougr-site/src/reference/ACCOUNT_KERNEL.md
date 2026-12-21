# Account Kernel

## Purpose

The goal is to make authorization explicit, modular, and replay-safe while keeping the `accounts` namespace outside Cougr's frozen `1.0` stable contract.

## Core Model

The account subsystem is now organized around:

- `AccountKernel`
  - the orchestrator that runs signer verification, policy checks, and replay protection
- signer interfaces
  - `AccountSigner`
  - base implementations: direct owner auth, session auth, secp256r1 passkey auth
- policy interfaces
  - generic `Policy<C>`
  - base implementations for intent expiry, session enforcement, active device checks, and guardian checks
- signed intent schema
  - `SignedIntent`, `SignerRef`, `IntentProof`
- structured auth results
  - `AuthResult`, `AuthMethod`

## Signed Intent Schema

`SignedIntent` binds:

- target account
- signer reference
- action payload
- nonce
- expiry
- deterministic `action_hash`
- proof material

`action_hash` is SHA-256 over the following byte sequences concatenated in order.

| Field | Encoding |
| --- | --- |
| Domain tag | The 15 ASCII bytes `cougr.intent.v1`, with no terminator. |
| Account | `SignedIntent.account` as `SCVal` XDR (`SCV_ADDRESS`). |
| Contract | `env.current_contract_address()` as `SCVal` XDR (`SCV_ADDRESS`). |
| `nonce` | 8-byte unsigned integer, big-endian. |
| `expires_at` | 8-byte unsigned Unix timestamp in seconds, big-endian. |
| `signer.kind` | 4-byte unsigned integer, big-endian (`0` direct, `1` session, `2` passkey). |
| `signer.session_key_id` | 32 raw bytes. Direct and passkey constructors supply 32 zero bytes. |
| `signer.label` | `SCVal` XDR (`SCV_SYMBOL`). Direct and session constructors supply the empty symbol. |
| `action.system_name` | `SCVal` XDR (`SCV_SYMBOL`). |
| `action.data` | Raw bytes through the end of the input, with no length prefix or padding. |

Use binary XDR, including the `SCVal` discriminant for each address and symbol.
Symbol XDR includes a 4-byte big-endian length, the symbol's ASCII bytes, and
zero padding to a 4-byte boundary. The proof and network ID are outside the hash input.
The Beta Rust `SignedIntent` constructors and `recompute_hash` use the active
contract context to resolve the contract address.

## Replay Protection

Cougr uses two replay domains:

- per-account nonce tracking for direct owner auth and passkey auth
- per-session nonce tracking for session intents

The replay implementation lives in:

- [src/accounts/replay.rs](../src/accounts/replay.rs)
- [src/accounts/storage.rs](../src/accounts/storage.rs)

## Session Model

Session state now includes:

- unique `key_id`
- scoped allowed actions
- operation budget
- expiration timestamp
- `next_nonce`

Session enforcement requires all of:

- session exists
- action is in scope
- session is not expired
- operation budget remains
- intent nonce matches `next_nonce`

On success the session consumes one operation and advances `next_nonce`.

## Signers

Current base signer implementations:

- direct owner signer
  - uses `require_auth`
- session signer
  - explicit non-fallback session path evaluated by the kernel
- secp256r1 passkey signer
  - verifies signatures against registered passkeys

### Passkey proof formats

`IntentProof` carries `kind`, `signature: BytesN<64>`, `authenticator_data: Bytes`,
and `client_data_json: Bytes`. The signature is always raw P-256 `r || s`:
bytes `0..32` are big-endian `r`, bytes `32..64` are big-endian `s`, and Soroban
requires the low-S form. Non-WebAuthn proofs leave both byte fields empty.

`IntentProofKind::Secp256r1` retains the legacy raw intent-hash proof. Its
message is the 32-byte `action_hash`. `verify_secp256r1` hashes that message once
with SHA-256 and verifies the signature over the digest.

`IntentProofKind::WebAuthn` carries the fields a browser or phone authenticator
returns. Verification runs these checks in order:

1. `authenticator_data.len() <= 1024` and `client_data_json.len() <= 2048`;
   otherwise `AccountError::WebAuthnInputTooLarge` (49).
2. `authenticator_data.len() >= 37`; otherwise
   `AccountError::InvalidWebAuthnData` (50). The layout is
   `rpIdHash (32) | flags (1) | signCount (4, big-endian) | ...`.
3. Bit 0 of byte 32 (the flags byte) is the user-presence flag and must be 1;
   otherwise `AccountError::UserPresenceRequired` (53).
4. `client_data_json` must be valid UTF-8 and a JSON object. A small parser reads
   only the top-level string members `type` and `challenge`; nested values are
   skipped. A missing, non-string, escaped, or duplicate `type`/`challenge`
   returns `AccountError::InvalidWebAuthnData` (50).
5. `type` must equal `webauthn.get`; otherwise
   `AccountError::WebAuthnTypeMismatch` (52).
6. `challenge` must equal the unpadded base64url encoding of the 32-byte
   `action_hash` (43 characters, alphabet `A-Z a-z 0-9 - _`); otherwise
   `AccountError::WebAuthnChallengeMismatch` (51).
7. The signed message is the exact byte concatenation
   `authenticator_data || SHA-256(client_data_json)` (at least 69 bytes).
   `verify_secp256r1` hashes that message once with SHA-256 and verifies the
   P-256 signature over the digest. A failed signature returns
   `AccountError::InvalidSignature` (22) in test builds; on chain the host traps
   and the transaction fails.

Origin allowlists, `rpIdHash` comparison, and registration attestation
verification are not part of this on-chain check. The client-side mapper in
`packages/sdk-passkey` builds the same message and raw signature, and
tests/passkey_vectors.rs verifies a committed real assertion end to end through
`AccountKernel::authorize`.

## Policies

The policy layer is intentionally reusable across account features.

Current base policies:

- `IntentExpiryPolicy`
- `SessionPolicy`
- `ActiveDevicePolicy`
- `GuardianPolicy`

This is how device and recovery support now live under the same policy model instead of ad hoc checks.

## Recovery Approvals

A guardian's approval counts toward the recovery threshold only while that address is still a guardian. `RecoverableAccount::execute_recovery` checks every recorded approval against the guardian list at execution time, so removing a guardian during the timelock, for example a compromised one, also withdraws their approval.

The approval itself stays on the `RecoveryRequest`. If the same address is added back as a guardian before execution, its earlier approval counts again.

## Auth Results

`AuthResult` returns structured information instead of only `Result<(), AccountError>`.

Current fields:

- method used
- nonce consumed
- session key id, when applicable
- remaining operations, when applicable

## Integration Note

The account kernel is now consumed through the curated `accounts` / `auth`
surface directly.

The previous `GameWorld` wrapper was removed so `1.0.0` does not freeze an
extra orchestration layer. Authorization should be composed explicitly at the
application layer around `GameApp`, `SimpleWorld`, and the account primitives.
