//! Proof batching state helpers for `TurnSequenceCircuit` patterns.
//!
//! [`BatchProofContext`] carries the inputs needed to generate a
//! `TurnSequenceCircuit` proof off-chain. The on-chain contract creates a
//! context at the start of a turn batch, calls [`BatchProofContext::record_action`]
//! for each validated action, then calls [`BatchProofContext::finalize`] to
//! obtain the `(initial_root, final_root, action_count)` tuple expected by the
//! circuit's public inputs.
//!
//! [`hash_state_root`] commits to an ordered sequence of component byte blobs
//! with a single SHA-256 digest. The encoding is length-prefixed, so the root
//! binds the number of blobs, their order, and the boundary between each one;
//! an off-chain prover can reproduce it from the layout documented on the
//! function. No `hazmat-crypto` feature is required.
//!
//! ## Example
//! ```no_run
//! use cougr_core::zk::experimental::{BatchProofContext, hash_state_root};
//! use soroban_sdk::{Bytes, Env};
//!
//! let env = Env::default();
//! let components: &[Bytes] = &[];
//! let initial_root = hash_state_root(&env, components);
//! let ctx = BatchProofContext::new(initial_root)
//!     .record_action()
//!     .record_action();
//! let final_root = hash_state_root(&env, components);
//! let (init, fin, count) = ctx.finalize(final_root);
//! assert_eq!(count, 2);
//! ```

use soroban_sdk::{Bytes, BytesN, Env};

/// Domain byte for state roots. Merkle helpers use `0x00` for leaves and
/// `0x01` for internal nodes, so a state root can never be mistaken for one.
const STATE_ROOT_DOMAIN: u8 = 0x02;

/// Hash an ordered sequence of component byte blobs into a 32-byte state root.
///
/// The root is `SHA-256` of this byte string:
///
/// ```text
/// 0x02                       domain byte, 1 byte
/// count                      number of blobs, u32 big-endian, 4 bytes
/// for each blob, in order:
///     len                    blob length in bytes, u32 big-endian, 4 bytes
///     blob                   the blob's bytes
/// ```
///
/// Every blob carries its own length and the count comes first, so distinct
/// sequences always produce distinct encodings: `[ab, c]` and `[a, bc]` differ,
/// as do `[a]` and `[a, ""]`, `[]` and `[""]`, and `[a, b]` and `[b, a]`.
/// The empty sequence hashes `0x02 00 00 00 00`.
///
/// Roots computed by releases before this encoding (plain concatenation) do
/// not match roots computed here.
pub fn hash_state_root(env: &Env, components: &[Bytes]) -> BytesN<32> {
    // usize is 32 bits on the wasm32 contract target, so this can only fail
    // on a native host holding more than u32::MAX blobs, which is unreachable.
    let count = u32::try_from(components.len()).expect("component count exceeds u32");

    let mut encoded = Bytes::new(env);
    encoded.push_back(STATE_ROOT_DOMAIN);
    encoded.extend_from_array(&count.to_be_bytes());
    for blob in components {
        encoded.extend_from_array(&blob.len().to_be_bytes());
        encoded.append(blob);
    }
    env.crypto().sha256(&encoded).into()
}

/// Tracks the inputs needed to generate a `TurnSequenceCircuit` proof off-chain.
///
/// Create at the start of a batch, record each action, then finalize to get
/// the public inputs tuple for the circuit.
pub struct BatchProofContext {
    pub initial_state_root: BytesN<32>,
    pub action_count: u32,
}

impl BatchProofContext {
    /// Create a new context from the state root computed before any actions.
    pub fn new(initial_state_root: BytesN<32>) -> Self {
        Self {
            initial_state_root,
            action_count: 0,
        }
    }

    /// Record that one action was validated. Consumes and returns self for
    /// chaining.
    pub fn record_action(mut self) -> Self {
        self.action_count += 1;
        self
    }

    /// Finalize the batch. Returns `(initial_root, current_root, action_count)`
    /// for submission as circuit public inputs.
    pub fn finalize(self, current_state_root: BytesN<32>) -> (BytesN<32>, BytesN<32>, u32) {
        (
            self.initial_state_root,
            current_state_root,
            self.action_count,
        )
    }
}
