# Standards Layer

## Purpose

The standards layer introduces reusable, storage-aware contract primitives in the style of OpenZeppelin building blocks, but shaped for Cougr's Soroban-oriented single-crate model.

These modules are meant to be composed into application contracts and account flows without depending on any example project.

## Included Standards

### `Ownable`

- single-owner access primitive
- explicit initialization
- direct transfer and renounce flows
- typed ownership transition events

### `Ownable2Step`

- staged ownership handoff
- pending-owner tracking in storage
- explicit acceptance requirement before ownership changes
- cancellation support for abandoned handoffs

### `AccessControl`

- role-based authorization keyed by `Symbol`
- per-role admin delegation
- explicit grant, revoke, and renounce semantics
- default admin role for bootstrapping new modules

### `Pausable`

- storage-backed emergency stop flag
- explicit paused and unpaused transitions
- guard methods for mutating entrypoints

### `ExecutionGuard`

- storage-backed execution lock
- suited for reentrancy-like protection and mutation serialization
- can be used as explicit enter/exit calls or as a scoped closure wrapper

### `RecoveryGuard`

- blocks sensitive flows while a recovery window is active
- generic enough to compose with account recovery or application-defined incident response

### `BatchExecutor`

- reusable batch length validation
- single-path execution semantics for collections of operations
- explicit empty and oversize rejection

### `DelayedExecutionPolicy`

`DelayedExecutionPolicy::new(id)` allows 32 pending operations. Use
`with_max_pending(id, limit)` consistently for the same ID. A limit of zero
disables scheduling. Authenticate the caller before scheduling, cancelling or
executing an operation.

An operation is ready from `not_before` through `expires_at`, inclusive.
`pending_operations` hides expired entries. When the queue is full, scheduling
reclaims only the slots needed. Choose a cap that allows a full scan within
the contract's transaction budget. If the operation cannot fit or would require
more than 64 removals, `QueueFull` leaves storage unchanged.

For larger queues or after lowering the cap, call `prune_expired(env, limit)`
in batches. Each call checks at most `limit` entries, capped at 64, and returns
the number removed. A pass moves from newer IDs toward older ones, so a call
can return zero even when an older entry has expired.

Use `execute_ready_payload(env, operation_id, Some(&action))` to check the
action and apply the returned payload in the same invocation. An
`OperationActionMismatch` leaves the operation pending. Pass `None` to accept
any action, or use `execute_ready` for just the event. Both paths clear the
stored payload and retain the executed flag. Repeating execution or cancelling
then returns `OperationAlreadyExecuted`.

Delay and expiry use seconds. Storage TTL uses ledgers. Scheduling budgets
one ledger per second of delay and execution time plus 1,024 ledgers, up to
the network maximum. Shared queue metadata is extended to that maximum on
write. For windows beyond the available ledger lifetime, arrange additional
TTL extensions before archival.

## Storage and Namespacing

Each standards module is instantiated with a `Symbol` identifier.

That identifier becomes part of the storage key, which allows a single contract to host multiple independent instances of the same standard without collisions.

## Authorization Model

These modules do not assume hidden caller semantics.

Where authorization matters:

- `Ownable` and `Ownable2Step` require an explicit caller address
- `AccessControl` checks the caller against the relevant admin role
- `Pausable`, `RecoveryGuard`, and similar state machines leave the surrounding authorization decision to the integrating contract

This is intentional. Cougr keeps authorization visible at the integration boundary instead of burying it in generic helpers. Accordingly, none of the standards helpers call `caller.require_auth()` internally; the integrating contract is responsible for authenticating `caller` before invoking them.

## Error Semantics

The standards layer uses `StandardsError` for consistent negative-path behavior across integrations.

Important failure modes include:

- unauthorized caller
- duplicate initialization
- missing or mismatched pending owner
- duplicate role grant or missing role during revoke
- paused versus not-paused guard failures
- execution lock contention
- recovery-active guard failure
- empty or oversized batches
- delayed operation not ready, expired, already executed, or missing

## Maturity

Status: Stable

The standards layer is part of Cougr's frozen `1.0` stable contract. Integrators should still supply their own caller-auth composition where required, but the module interfaces and documented failure semantics are now part of the defended public surface.
