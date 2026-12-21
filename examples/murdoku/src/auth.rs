//! Session key authorization wrapper for Murdoku.
//!
//! Provides `authorize_session`, `revoke_session`, and `require_session_auth`
//! helpers used by game entrypoints. Sessions are stored in instance storage
//! under the key `(Symbol("SESSION"), puzzle_id, player)`.
//!
//! Authorization is explicit:
//! - The player path calls `player.require_auth()`.
//! - The session path loads the stored session, checks that it is active,
//!   unexpired, and within scope and operation budget, then calls
//!   `session_key.require_auth_for_args(...)` on the session `Address`.
//!   The arguments bind the authorization to the player, puzzle, action, and
//!   move arguments so it cannot be reused for another move.
//!
//! Soroban aborts the invocation when `require_auth*` fails, so the contract
//! never tries one path and falls back to the other.

use cougr_core::auth::{SessionBuilder, SessionScope};
use soroban_sdk::{contracttype, Address, Env, Symbol};
#[cfg(not(feature = "zk"))]
use soroban_sdk::{IntoVal, Val, Vec};

/// Maximum session duration in seconds (24 hours).
pub const MAX_SESSION_DURATION: u64 = 86_400;

/// Session record stored per `(puzzle_id, player)` in instance storage.
#[contracttype]
#[derive(Clone, Debug)]
pub struct MurdokuSession {
    /// Address controlled by the session holder. It must authorize each move.
    pub session_key: Address,
    /// Scope allowed by this session (actions, operation limit, expiry).
    pub scope: SessionScope,
    /// Number of moves already authorized by this session.
    pub operations_used: u32,
}

fn session_storage_key(env: &Env, puzzle_id: u32, player: &Address) -> (Symbol, u32, Address) {
    (Symbol::new(env, "SESSION"), puzzle_id, player.clone())
}

/// Authorize a session key scoped to `(player, puzzle_id)` for place/remove actions.
///
/// `session_key` must be an `Address` the session holder controls, and
/// `expires_at` is a ledger timestamp in seconds.
pub fn authorize_session(
    env: Env,
    player: Address,
    puzzle_id: u32,
    session_key: Address,
    expires_at: u64,
    max_operations: u32,
) {
    // One-time root key authorization
    player.require_auth();

    let now = env.ledger().timestamp();
    assert!(expires_at > now, "expiry must be in the future");
    assert!(
        expires_at <= now.saturating_add(MAX_SESSION_DURATION),
        "expiry exceeds 24 hour window"
    );

    // Build a scoped session allowing only place_suspect and remove_suspect
    let scope = SessionBuilder::new(&env)
        .allow_action(Symbol::new(&env, "place_suspect"))
        .allow_action(Symbol::new(&env, "remove_suspect"))
        .max_operations(max_operations)
        .expires_at(expires_at)
        .build_scope();

    let session = MurdokuSession {
        session_key,
        scope,
        operations_used: 0,
    };

    // Instance-scoped storage key: ("SESSION", puzzle_id, player)
    env.storage()
        .instance()
        .set(&session_storage_key(&env, puzzle_id, &player), &session);
}

/// Revoke a session previously created with `authorize_session`.
pub fn revoke_session(env: Env, player: Address, puzzle_id: u32) {
    player.require_auth();
    let storage_key = session_storage_key(&env, puzzle_id, &player);
    // Idempotent: if nothing exists this is a no-op
    if env.storage().instance().has(&storage_key) {
        env.storage().instance().remove(&storage_key);
    }
}

/// Check whether the session scope allows `action`.
///
/// An empty allowed-actions list permits no actions.
#[cfg(not(feature = "zk"))]
fn is_action_allowed(scope: &SessionScope, action: &Symbol) -> bool {
    if scope.allowed_actions.is_empty() {
        return false;
    }
    for allowed in scope.allowed_actions.iter() {
        if allowed == *action {
            return true;
        }
    }
    false
}

/// Authorize a move through the stored session for `(puzzle_id, player)`.
///
/// Requires the session key `Address` to authorize `(player, puzzle_id,
/// action, move_args)` with `require_auth_for_args`. Refuses missing, revoked,
/// expired, out-of-scope, or over-budget sessions. Increments and persists
/// `operations_used` after successful authorization.
#[cfg(not(feature = "zk"))]
pub fn require_session_auth(
    env: &Env,
    player: &Address,
    puzzle_id: u32,
    action: Symbol,
    move_args: &[u32],
) {
    let storage_key = session_storage_key(env, puzzle_id, player);
    let mut session: MurdokuSession = env
        .storage()
        .instance()
        .get(&storage_key)
        .expect("session not found or revoked");

    let now = env.ledger().timestamp();
    assert!(now < session.scope.expires_at, "session expired");
    assert!(
        is_action_allowed(&session.scope, &action),
        "action not allowed by session"
    );
    assert!(
        session.operations_used < session.scope.max_operations,
        "session operation limit reached"
    );

    let mut auth_args: Vec<Val> = Vec::new(env);
    auth_args.push_back(player.into_val(env));
    auth_args.push_back(puzzle_id.into_val(env));
    auth_args.push_back(action.into_val(env));
    for arg in move_args {
        auth_args.push_back((*arg).into_val(env));
    }
    session.session_key.require_auth_for_args(auth_args);

    session.operations_used = session.operations_used.saturating_add(1);
    env.storage().instance().set(&storage_key, &session);
}

/// Authorize using the player's own address.
#[cfg(not(feature = "zk"))]
pub fn require_player_auth(_env: &Env, player: &Address) {
    player.require_auth();
}
