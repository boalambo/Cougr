# Changelog

## Unreleased

### Changed

- **Breaking for Beta accounts users.** The `SignedIntent` action hash now uses
  the `cougr.intent.v2` domain separator and binds
  `env.ledger().network_id()` directly after it, so an intent signed on one
  network cannot be replayed on another network that derives the same contract
  address, including between Stellar Mainnet, Testnet and Futurenet. Use
  `hash_intent_for_network` to hash against an explicit network id from tests or
  off-chain harnesses. This is a breaking change in the hash format:
  `cougr.intent.v2` is incompatible with `cougr.intent.v1`, so outstanding
  intents must be recomputed and re-signed. The preimage layout is documented on
  [`hash_intent_for_network`](../reference/ACCOUNT_KERNEL.md#signed-intent-schema).
  `AccountKernel` returns the new `AccountError::InvalidActionHash` (54) instead
  of `InvalidIntent` (41) when a recomputed hash does not match the stored one.
  (#571)
- **Breaking for `zk::experimental` scalar-encoding users.** `u32_to_scalar`,
  `i32_to_scalar`, `u64_to_scalar` and the new `field_u64_to_scalar` now encode
  canonical big-endian BN254 Fr bytes, matching Circom, snarkjs and the host's
  `Scalar` decoding, instead of little-endian bytes in the first four or eight
  positions. The legacy helpers delegate to the canonical `field_*`
  implementations, so every integer public input a circuit emits is canonical.
  Negative integers use the Circom-compatible signed field encoding (`r - |v|`),
  and `field_i32_to_scalar` encodes `i32::MIN` as `r - 2^31` instead of
  overflowing. `try_bytes32_to_scalar` rejects values greater than or equal to
  the modulus with `ZKError::InvalidScalar`, while `bytes32_to_scalar_reduced`
  performs an explicit modulo-`r` reduction for SHA-256 digests, so roots above
  the modulus no longer fail `validate_groth16_contract`. The circuit adapters
  in `zk::circuits` and `zk::advanced` use the canonical helpers. (#570)
- **Breaking for `StorageWorld` users.** `add_component` now returns
  `Result<(), CougrError>` and rejects unknown or despawned entities with
  `EntityNotFound`; adding to an unloaded live entity reads its component-type
  list without loading component data. `despawn_entity` now returns `false`
  when the entity is unknown or already despawned. Removed components are
  deleted from persistent storage on `flush()`. This also fixes adds to an
  unloaded entity truncating its stored component list.
- **Breaking for `examples/blind_auction` users.** `AuctionConfig` adds the
  `admin`, `commit_deadline`, and `reveal_deadline` fields, which changes its
  stored layout. `init_auction` now takes those values, requires admin auth,
  validates the deadlines, and refuses re-initialization. A new `commit_bid`
  entrypoint stores a bidder-bound binding in persistent storage before the
  commit deadline, and `reveal_bid` now requires bidder auth, checks the
  binding and phase window, and allows only one reveal per bidder.
- **Breaking for `StorageWorld` users.** Persistent storage is now isolated by
  contract-chosen namespace symbols. The default `cougr` namespace preserves
  the existing metadata, entity, and component keys. `WorldMetadata` no longer
  stores the full entity ID list; entity IDs are stored in fixed-size buckets
  and read with `entity_ids_page`. Existing metadata using the previous layout
  returns `CougrError::StorageLayoutMismatch`; migrate or clear it before
  upgrading. `load_metadata` now returns `Result`, and `despawn_entity` takes
  `&Env` so it can update the bounded index.
- `DelayedExecutionPolicy` now limits pending operations to 32 by default.
  Use `with_max_pending` to configure the limit and `prune_expired` to reclaim
  expired entries in batches. Scheduling extends storage TTLs. Both execution
  paths clear the stored payload. Use `execute_ready_payload` to verify the
  action and retrieve the original bytes. `StandardsError` adds `QueueFull`
  (81) and `OperationActionMismatch` (82).
- **Breaking for `zk::experimental::hash_state_root` users.** The state root
  now hashes `0x02 || count_be32 || for each blob: len_be32 || blob` instead of
  the plain concatenation of blobs, so it commits to blob boundaries, count, and
  order (`[ab, c]` and `[a, bc]` no longer collide, nor do `[a]` and `[a, ""]`).
  The signature is unchanged, but every root differs from one computed with the
  old encoding: recompute stored roots and update any off-chain prover to the
  layout documented on the function.
- **Breaking for Beta accounts users.** `IntentProof` now carries `authenticator_data` and `client_data_json`, and `IntentProof::secp256r1` now takes `env: &Env`. Update struct literals and call sites accordingly.
- **Breaking for `zk::experimental` BLS12-381 users.**
  `bls12_381_verify_aggregated_same_msg` now takes `&[PopVerifiedKey]` instead
  of raw G2 public keys, so same-message aggregation can no longer be forged
  with a rogue key through the default API. Verify each signer's proof of
  possession with `PopVerifiedKey::verify`. The previous behaviour is kept as
  `bls12_381_verify_aggregated_same_msg_unchecked`, for keys whose proofs were
  already checked.
- **Breaking for the experimental ZK verification helpers.**
  `verify_proofs_with` and `verify_proofs_system` now require a `binding_index`
  identifying the public input equal to the entity ID. Successful statements
  are consumed once per verification key and public-input vector using a
  persistent contract-storage nullifier; circuits must expose the entity ID as
  a public input. Update callers and circuits before upgrading.
- **Breaking for Beta accounts users.** The `SignedIntent` action hash now binds
  the account and target contract and encodes symbols by content. Recompute and
  re-sign outstanding intents using the new [byte layout](../reference/ACCOUNT_KERNEL.md#signed-intent-schema).
- Upgrade the workspace and path-dependent examples to Soroban SDK 29.0.1 and Rust 1.91.0.
- **`cougr_core::accounts::RecoverableAccount::new`** now returns
  `Result<Self, AccountError>` and rejects recovery thresholds outside
  `1..=max_guardians` before persisting account configuration.

### Added

- **Explicit BN254 Fr conversion helpers in `zk::experimental`.**
  `field_u64_to_scalar` encodes a `u64` canonically, `try_bytes32_to_scalar`
  rejects values at or above the modulus with `ZKError::InvalidScalar` for
  security-sensitive identifiers, and `bytes32_to_scalar_reduced` documents the
  modulo-`r` reduction (and its `x`/`x + r` aliasing) for SHA-256 digests.
  (#570)

- **Account storage lifetime management in `cougr_core::accounts`** -
  persistent replay nonces and session-key lists now have their TTL refreshed
  on successful reads and writes. The account-specific policy extends an entry
  once fewer than 30 days remain, back to 120 days, so active accounts keep
  their replay and session state without a TTL write on every access. TTL is
  not an authorization or session-expiry boundary; session expiry still uses
  `SessionScope.expires_at`. See
  [Account Kernel](../reference/ACCOUNT_KERNEL.md#storage-lifetime).

- **Namespaced `StorageWorld` with a bounded entity index in `cougr_core`** -
  new public API so a contract can hold several worlds and large worlds stay
  within per-entry size and write limits: `StorageWorld::load_metadata_with_namespace`,
  `StorageWorld::from_simple_world_with_namespace`, and the paged accessor
  `StorageWorld::entity_ids_page`, plus the new error variant
  `CougrError::StorageLayoutMismatch` (code 10) returned when metadata written
  by the previous layout is found. Namespaces must be constants chosen by the
  contract author, never caller input.

- **`SimpleWorld` size guard for instance storage** -
  `SimpleWorld::encoded_size` returns the world's XDR-encoded size, and
  `SimpleWorld::try_save_to_instance` and `SorobanGame::try_save_world` save
  only when that size is within a caller-supplied byte limit, returning the
  new `CougrError::WorldTooLarge` variant (code 8) otherwise. The unchecked
  `save_to_instance` and `save_world` are unchanged. `docs/PERFORMANCE.md`
  documents how to choose the limit from network settings, measured growth
  for one, three, and five components per entity, and when to move to
  `StorageWorld`. `CougrError` gaining a variant breaks exhaustive `match`
  statements downstream; add a `WorldTooLarge` arm (or a wildcard) when
  upgrading.

- **WebAuthn passkey assertion verification in `cougr_core::accounts`** - `IntentProofKind::WebAuthn`, `IntentProof::webauthn`, on-chain WebAuthn assertion checks in `Secp256r1PasskeySigner`, and new `AccountError` variants (`WebAuthnInputTooLarge`, `InvalidWebAuthnData`, `WebAuthnChallengeMismatch`, `WebAuthnTypeMismatch`, `UserPresenceRequired`).
- **BLS12-381 proof of possession in `cougr_core::zk::experimental`** -
  `bls12_381_verify_pop`, the `PopVerifiedKey` newtype (built only by
  verifying a proof), `bls12_381_hash_message`, and the distinct
  `BLS12_381_SIG_DST` and `BLS12_381_POP_DST` domain separation tags.

- **Opt-in change tracking for scheduled systems in `cougr_core`** - new public
  API so systems can ask which components were added, modified or removed
  during the current run: `GameApp::enable_change_tracking`,
  `GameApp::change_tracker`, `SimpleScheduler::enable_change_tracking`,
  `SimpleScheduler::change_tracker`, and `SystemContext::change_tracker`,
  plus the tracked mutation methods `SystemContext::spawn_entity`,
  `SystemContext::add_component`, `SystemContext::add_component_with_storage`,
  `SystemContext::remove_component`, and `SystemContext::despawn_entity`.
  Tracking is disabled by default and adds no tracker state or work when off.
  Changes from `CommandQueue` and the context mutation methods are recorded, and
  one tracker spans all stages of a full run. Raw `SimpleWorld` access outside
  the context cannot be tracked. See the tick boundary in
  [ECS Core](../reference/ECS_CORE.md#change-tracking).

- **Fallible systems in `cougr_core`** - new public API so a system can
  return a typed error instead of panicking: `SystemError`,
  `FallibleSystem`, `FallibleContextSystem`, `FallibleWorldSystem`,
  `fallible_context_system`, and `fallible_world_system`, plus
  `add_fallible_system`, `add_fallible_system_with_config`,
  `add_fallible_system_in_stage`, `add_fallible_context_system`, and
  `add_fallible_world_system` on both `SimpleScheduler` and `GameApp`.
  When a fallible system fails, its queued commands are discarded, later
  systems in the stage do not run, and the caller gets the new
  `ScheduleError::SystemFailed { system, code }` variant. Note that
  `ScheduleError` gaining a variant breaks exhaustive `match` statements
  downstream; add a `SystemFailed` arm (or a wildcard) when upgrading.

- **cougr_core::standards::StandardsError::ScheduleOverflow** - new error variant (code 80) returned by DelayedExecutionPolicy when timestamp arithmetic or operation id counters overflow
- **`cougr_core::accounts::AccountError::DuplicateDeviceKey`** - new error variant (code 45) returned when attempting to register a device key that is already active, distinguishing "device already registered" from "device limit reached"
- **`cougr_core::accounts::AccountError::SessionKeyIdCollision`** - new error variant (code 46) returned when attempting to create a session key whose derived identifier matches an existing session
- **`cougr_core::accounts::derive_session_key_id`** - deterministic session-key identifier derivation, so the Rust core and the TypeScript session client agree on session identity instead of re-deriving it off-chain
- **`cougr_core::cors`** - CORS configuration validation and dynamic origin
  allowlist for HTTP gateways in front of a game contract: `CorsConfig`
  validates origins, methods, header names, and credential/wildcard
  combinations; `OriginAllowlist` supports runtime add/remove of exact,
  single-label wildcard subdomain (`https://*.example.com`), and global `*`
  entries with case/default-port-normalized matching; preflight evaluation
  returns ready-to-emit response headers
- **`cougr-cli`** - new workspace member publishing the `cougr` binary
- **`cougr new <name> [--template <name>]`** - scaffolds a Soroban game contract crate
  following the canonical `lib.rs` / `components.rs` / `systems.rs` layout, with a
  passing `test::GameHarness` suite and a dependency on the published `cougr-core`
  release rather than a path dependency
- **Four embedded templates**, each derived from a canonical example and compiled into
  the binary so `cougr new` works offline: `starter` (`spawn_and_move`), `turn-based`
  (`tic_tac_toe`), `hidden-info` (`hidden_hand`), `session-auth` (`session_arena`)
- **CLI CI workflow** - validates `cougr-cli` once, caches the root workspace target,
  and compiles generated projects when template sources change

### Fixed

- **`StorageWorld` views answer index-backed queries and can be written
  back** - `StorageWorld::to_simple_world` now builds the view through
  `add_component_with_storage`, so `get_entities_with_component` and the
  other index-backed queries find loaded entities; views are table-only.
  The new `StorageWorld::apply_simple_world` writes a view's component
  adds, updates, removals, despawns, and spawns back through the existing
  `StorageWorld` methods, and returns the new `CougrError::StaleWorldView`
  (code 9) for a view that is stale or was not built from this world. An
  entity missing from the view is despawned, including one whose last
  component was removed in the view. `to_simple_world` now takes
  `&mut self` to record the view's baseline, and `CougrError` gaining a
  variant breaks exhaustive `match` statements downstream; add a
  `StaleWorldView` arm (or a wildcard) when upgrading.
- **`zk::merkle::SparseMerkleTree`** - leaves only committed to the value and the
  slot came from the key's first two bytes, so two keys sharing those bytes
  silently overwrote each other and a proof for one verified for the other. A leaf
  is now `SHA256(0x00 || key || value)`, `insert` returns the new
  `ZKError::KeyCollision` (code 30) when the slot holds a different key, `get`
  returns the stored value (it used to return the leaf hash) only for the exact
  key, and the new `SparseMerkleTree::verify_entry` checks a proof against a
  specific key and value. **Roots change for every non-empty tree**, so
  recompute any stored root. `PoseidonSparseMerkleTree` gets the same collision
  check and binds the key with `H(H(key_hi, key_lo), value)`, which also changes
  its roots
- **`examples/treasure_hunt`** - the fog-of-war key held the cell index
  big-endian, so every cell landed in sparse-tree slot 0 and the fog root only
  told "nothing explored" from "something explored". Keys are now little-endian,
  one slot per cell, which also avoids `KeyCollision` once the example moves to a
  `cougr-core` release with the fix above

- **Hidden-info CLI template** - authenticate the dealer and player, freeze the
  deck root at initialization, and accept only one verified deal per seat.
  `init_table` now takes the dealer and root and returns `Result<TableConfig, TableError>`;
  `verify_deal` uses the stored root instead of taking one from the caller.

- **DelayedExecutionPolicy::cancel** - refuses to cancel executed operations, returning StandardsError::OperationAlreadyExecuted (code 78) without modifying storage or emitting cancellation events
- **`cougr_core::accounts::AccountKernel::authorize_session`** - evaluate `IntentExpiryPolicy` on session authorizations so expired session intents are rejected with `AccountError::IntentExpired` before session budget is consumed
- **`cougr_core::accounts::ContractAccount::create_session`** - reject session key id collisions with `AccountError::SessionKeyIdCollision` to prevent replacing existing sessions and resetting operation counts
- **`cougr_core::accounts::RecoverableAccount`** - remove completed requests under
  the original account address and prevent guardian removal from reducing the
  guardian count below the configured recovery threshold
- **`cougr_core::accounts::RecoverableAccount::execute_recovery`** - count only
  approvals from addresses that are still guardians, so an approval from a guardian
  removed after approving no longer satisfies the recovery threshold
- **`zk::merkle::proof::verify_inclusion`** - a proof's `leaf_index` was never checked
  against the position its `path_bits` actually walk, so a proof for one leaf could be
  relabelled to claim another leaf's position and still verify. `verify_inclusion` now
  rejects a `path_bits`/`leaf_index` mismatch (`ZKError::LeafIndexMismatch`), an
  out-of-range `leaf_index` (`ZKError::LeafOutOfBounds`), and `depth > MAX_DEPTH`
  (`ZKError::MaxDepthExceeded`, previously an overflow panic on `path_bits >> i` for
  `depth > 32`) before hashing. `zk::merkle::tree::verify_proof`, the in-memory
  equivalent, gets the same `path_indices`/`leaf_index` check
- **`zk::merkle::proof::verify_inclusion_at_depth`** - new function that additionally
  pins the proof to an exact expected depth, so a shorter-than-expected proof (including
  a degenerate `depth = 0` proof with `leaf == root`) is rejected even though it would
  otherwise be internally consistent
- **`examples/battleship`**, **`examples/treasure_hunt`** - both pin the expected proof
  depth and recheck `path_bits` against the claimed cell locally, since they still
  depend on the published `cougr-core = "1.1.0"` and won't pick up the core fix until a
  release

## 1.1.0

### Added

- **`game::SorobanGame` trait** - standard `load_world` / `save_world` contract pattern;
  implement once with `impl_soroban_game!(Contract, "key")`, use in every entrypoint
- **`impl_soroban_game!` macro** - wires `SorobanGame` to any `#[contract]` struct
- **`SimpleWorld::load_from_instance`** - load world from Soroban instance storage,
  returning a fresh empty world on first call
- **`SimpleWorld::save_to_instance`** - persist world to Soroban instance storage
- **`SimpleWorld::set_rich_observed`** - store a rich component and emit a
  `RichComponentChangedEvent` for off-chain indexers
- **`SimpleWorld::remove_rich_observed`** - remove a rich component and emit a `del` event
- **`RichComponentChangedEvent`** - new Soroban event type with topics
  `("COUGR", "rich", component_type)` for rich component change notifications
- **`spawn_and_move` example** - canonical Cougr starter game demonstrating the complete
  idiomatic pattern: `impl_component_observed!` + `SorobanGame` + typed ECS access
- **`SorobanGame` re-exported from `prelude`** - import from `cougr_core::prelude::*`
- **`cougr_core::circuits`** - four pre-built ZK game builders (hidden cards, fog of war,
  fair dice, sealed bid) with pipeline-embedded verification keys
- **`cougr_core::session`** - `SessionManager`, `SessionStatus`, and `ActiveSession` (Beta)
- **`cougr_core::test`** - `GameHarness`, `Scenario`, and `ReplayLog` sandbox behind the
  `testutils` feature
- **Circom pipeline** - `internal/cougr-core-circuits` with CI workflow and on-chain Groth16
  proof verification using real VKs
- **ZK examples** - `hidden_hand`, `fog_explorer`, `dice_duel`, and `blind_auction`
- **Workspace subcrates** - `internal/cougr-core-{circuits,session,test}` per ADR 0007

### Changed

- `tic_tac_toe` example modernised: replaced ~200 lines of manual serialization with
  `impl_rich_component!` for `Board` and `Players`, and `impl_soroban_game!` for
  load/save. Public API is unchanged; all existing tests pass
- README rewritten with clean 30-line quick start and full feature documentation
- canonical example set expanded from three (`snake`, `battleship`, `guild_arena`) to ten:
  `spawn_and_move` (Starter), `tic_tac_toe` (Rich components), `session_arena` (Session UX),
  `hidden_hand`, `fog_explorer`, `dice_duel`, `blind_auction` (ZK circuits),
  `snake` (Arcade/GameApp), `battleship` (Hidden information), `guild_arena` (Auth & recovery)
- `session_arena` example added as canonical reference for `session::SessionManager`

### Stability Notes

- `game::SorobanGame` is **Stable**
- `SimpleWorld::load_from_instance` / `save_to_instance` are **Stable**
- `set_rich_observed` / `remove_rich_observed` are **Stable**
- `RichComponentChangedEvent` is **Stable**
- `cougr_core::session` is **Beta**
- `cougr_core::circuits` and embedded test VKs are **Experimental**
- `cougr_core::test` is **Experimental** (`testutils` only)

---

## 1.0.0

### Added

- `app` as the default gameplay runtime surface
- `auth`, `privacy`, and `ops` as product-level domain namespaces
- `RuntimeWorld` and `RuntimeWorldMut` as shared Soroban-first backend contracts
- stronger stage scheduling with ordering, sets, and validation
- `SimpleQueryBuilder`, query state/cache improvements, and richer `ArchetypeWorld` query helpers
- expanded benchmark coverage for backend comparisons and cache invalidation behavior

### Changed

- the recommended onboarding path is now `app::GameApp` + `SimpleWorld` + `SimpleQueryBuilder`
- canonical examples now emphasize the curated runtime story and explicit maturity boundaries
- `battleship` now uses stable privacy primitives from `zk::stable`
- documentation now treats `SimpleWorld` and `ArchetypeWorld` as the defended Soroban-first backends

### Stability Notes

- Stable: ECS onboarding/runtime contract, `app`, `ops`, `standards`, `privacy::stable`, `zk::stable`
- Beta: `auth`, `accounts`, `game_world`
- Experimental: `privacy::experimental`, `zk::experimental`, hazmat cryptographic helpers

### Upgrade Notes

- Prefer `app` over wiring scheduler/world primitives directly for new gameplay code
- If you still have pre-1.0 code built around removed runtime abstractions, port directly to `GameApp`, `SimpleWorld`, and `SimpleQuery`
- Prefer `ops`, `privacy`, and `auth` in application code when you want domain-oriented imports
- Treat root-level advanced re-exports as compatibility/advanced surfaces rather than the default learning path
- See [docs/MIGRATION_GUIDE.md](../reference/MIGRATION_GUIDE.md) for concrete migration mappings
