//! Sparse Merkle tree for key-value state.
//!
//! A sparse Merkle tree (SMT) represents a key-value map where
//! keys are 256-bit hashes. Most of the tree is "empty" (default values),
//! and only non-empty paths are stored.
//!
//! The tree has `2^16` slots and a key's slot is taken from its first two
//! bytes, so distinct keys can share a slot. Each leaf therefore commits to
//! the full key as well as the value, and inserting a key into a slot that
//! already holds a different key fails with [`ZKError::KeyCollision`] instead
//! of overwriting it. Callers that derive keys from small integers should put
//! the varying bytes first (for example little-endian) so they land in
//! distinct slots.

use crate::zk::error::ZKError;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use soroban_sdk::{BytesN, Env};

use super::proof::{verify_inclusion_at_depth, OnChainMerkleProof};

/// Fixed depth for the sparse Merkle tree (256 bits = SHA256 output size).
/// In practice we use a smaller depth for gas efficiency.
const SMT_DEPTH: u32 = 16; // 2^16 = 65536 slots

/// Sparse Merkle tree for key-value state (runtime-only).
///
/// Uses a fixed depth and precomputed default hashes for empty subtrees.
/// Only non-default nodes are stored, keeping memory usage proportional
/// to the number of actual entries.
pub struct SparseMerkleTree {
    root: [u8; 32],
    nodes: BTreeMap<(u32, u32), [u8; 32]>, // (level, index) -> hash
    entries: BTreeMap<u32, ([u8; 32], [u8; 32])>, // leaf index -> (key, value)
    defaults: Vec<[u8; 32]>,               // precomputed default hashes per level
}

impl SparseMerkleTree {
    /// Create a new empty sparse Merkle tree.
    pub fn new(env: &Env) -> Self {
        let defaults = precompute_defaults(env);
        let root = defaults[SMT_DEPTH as usize];

        Self {
            root,
            nodes: BTreeMap::new(),
            entries: BTreeMap::new(),
            defaults,
        }
    }

    /// Returns the root hash.
    pub fn root(&self) -> [u8; 32] {
        self.root
    }

    /// Returns the root hash as `BytesN<32>`.
    pub fn root_bytes(&self, env: &Env) -> BytesN<32> {
        BytesN::from_array(env, &self.root)
    }

    /// Insert or update a key-value pair and recompute the root.
    ///
    /// The first two bytes of the key select the leaf slot. Returns
    /// [`ZKError::KeyCollision`] without changing the tree if that slot
    /// already holds a different key.
    pub fn insert(&mut self, env: &Env, key: &[u8; 32], value: &[u8; 32]) -> Result<(), ZKError> {
        let leaf_index = key_to_index(key);
        if let Some((stored_key, _)) = self.entries.get(&leaf_index) {
            if stored_key != key {
                return Err(ZKError::KeyCollision);
            }
        }

        let leaf_hash = hash_leaf(env, key, value);
        self.entries.insert(leaf_index, (*key, *value));
        self.nodes.insert((0, leaf_index), leaf_hash);

        // Recompute path from leaf to root
        let mut idx = leaf_index;
        for level in 0..SMT_DEPTH {
            let sibling_idx = if idx.is_multiple_of(2) {
                idx + 1
            } else {
                idx - 1
            };
            let left_idx = if idx.is_multiple_of(2) {
                idx
            } else {
                sibling_idx
            };
            let right_idx = if idx.is_multiple_of(2) {
                sibling_idx
            } else {
                idx
            };

            let left = self.get_node(level, left_idx);
            let right = self.get_node(level, right_idx);
            let parent = hash_pair(env, &left, &right);

            idx /= 2;
            self.nodes.insert((level + 1, idx), parent);
        }

        self.root = self.get_node(SMT_DEPTH, 0);
        Ok(())
    }

    /// Get the value stored under `key`, if that exact key was inserted.
    pub fn get(&self, key: &[u8; 32]) -> Option<[u8; 32]> {
        self.entries
            .get(&key_to_index(key))
            .filter(|(stored_key, _)| stored_key == key)
            .map(|(_, value)| *value)
    }

    /// Generate a proof for the slot that `key` maps to.
    ///
    /// The proof shows whatever the slot holds: the entry for `key`, an empty
    /// leaf, or the entry of a different key sharing the slot. Check it with
    /// [`SparseMerkleTree::verify_entry`] to bind it to a specific key and
    /// value; [`verify_inclusion`](super::proof::verify_inclusion) alone only
    /// proves the slot's contents.
    pub fn prove(&self, env: &Env, key: &[u8; 32]) -> OnChainMerkleProof {
        let leaf_index = key_to_index(key);
        let leaf = self.get_node(0, leaf_index);

        let mut siblings: soroban_sdk::Vec<BytesN<32>> = soroban_sdk::Vec::new(env);
        let mut path_bits: u32 = 0;
        let mut idx = leaf_index;

        for level in 0..SMT_DEPTH {
            let sibling_idx = if idx.is_multiple_of(2) {
                idx + 1
            } else {
                idx - 1
            };
            let sibling = self.get_node(level, sibling_idx);
            siblings.push_back(BytesN::from_array(env, &sibling));

            if !idx.is_multiple_of(2) {
                path_bits |= 1 << level;
            }
            idx /= 2;
        }

        OnChainMerkleProof {
            siblings,
            path_bits,
            leaf: BytesN::from_array(env, &leaf),
            leaf_index,
            depth: SMT_DEPTH,
        }
    }

    /// Verify that `proof` shows `key` mapped to `value` under `expected_root`.
    ///
    /// Returns `Ok(false)` when the proof sits at another key's slot or its
    /// leaf does not commit to this exact `(key, value)` pair, and an error
    /// when the proof is malformed or not a full-depth proof for this tree.
    pub fn verify_entry(
        env: &Env,
        proof: &OnChainMerkleProof,
        expected_root: &BytesN<32>,
        key: &[u8; 32],
        value: &[u8; 32],
    ) -> Result<bool, ZKError> {
        if proof.leaf_index != key_to_index(key) {
            return Ok(false);
        }
        if proof.leaf.to_array() != hash_leaf(env, key, value) {
            return Ok(false);
        }
        verify_inclusion_at_depth(env, proof, expected_root, SMT_DEPTH)
    }

    /// Get a node hash, falling back to the default for that level.
    fn get_node(&self, level: u32, index: u32) -> [u8; 32] {
        self.nodes
            .get(&(level, index))
            .copied()
            .unwrap_or(self.defaults[level as usize])
    }
}

/// Map a 32-byte key to a leaf index (its first two bytes, little-endian).
fn key_to_index(key: &[u8; 32]) -> u32 {
    let b0 = key[0] as u32;
    let b1 = key[1] as u32;
    (b0 | (b1 << 8)) % (1 << SMT_DEPTH)
}

/// Precompute default hashes for each level of the tree.
/// Level 0 default = all zeros (empty leaf).
/// Level n default = H(default[n-1], default[n-1]).
fn precompute_defaults(env: &Env) -> Vec<[u8; 32]> {
    let mut defaults = Vec::with_capacity(SMT_DEPTH as usize + 1);
    defaults.push([0u8; 32]); // level 0: empty leaf

    for _ in 0..SMT_DEPTH {
        let prev = defaults.last().unwrap();
        defaults.push(hash_pair(env, prev, prev));
    }

    defaults
}

/// Hash a leaf: SHA256(0x00 || key || value).
///
/// The 0x00 prefix keeps leaves distinct from internal nodes (0x01).
fn hash_leaf(env: &Env, key: &[u8; 32], value: &[u8; 32]) -> [u8; 32] {
    let mut input = [0u8; 65];
    input[0] = 0x00;
    input[1..33].copy_from_slice(key);
    input[33..65].copy_from_slice(value);
    let bytes = soroban_sdk::Bytes::from_slice(env, &input);
    env.crypto().sha256(&bytes).to_array()
}

/// Hash two children: SHA256(0x01 || left || right).
fn hash_pair(env: &Env, left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut input = [0u8; 65];
    input[0] = 0x01;
    input[1..33].copy_from_slice(left);
    input[33..65].copy_from_slice(right);
    let bytes = soroban_sdk::Bytes::from_slice(env, &input);
    env.crypto().sha256(&bytes).to_array()
}

// ─── Poseidon2-based Sparse Merkle Tree ─────────────────────────────

/// Poseidon2-based sparse Merkle tree for ZK-friendly key-value state.
///
/// Uses the same slot layout and collision rule as [`SparseMerkleTree`].
/// A leaf is `H(H(key_hi, key_lo), value)`, where `key_hi` and `key_lo` are
/// the two 16-byte halves of the key: a whole 32-byte key can exceed the
/// field modulus, each half cannot. Poseidon2 has no prefix byte to tag
/// leaves, so leaves and internal nodes are told apart by the fixed depth.
///
/// Requires the `hazmat-crypto` feature.
#[cfg(feature = "hazmat-crypto")]
pub struct PoseidonSparseMerkleTree {
    root: soroban_sdk::U256,
    nodes: BTreeMap<(u32, u32), soroban_sdk::U256>,
    keys: BTreeMap<u32, [u8; 32]>, // leaf index -> key
    defaults: Vec<soroban_sdk::U256>,
}

#[cfg(feature = "hazmat-crypto")]
impl PoseidonSparseMerkleTree {
    /// Create a new empty Poseidon sparse Merkle tree.
    pub fn new(env: &Env, params: &crate::zk::crypto::Poseidon2Params) -> Self {
        let defaults = precompute_poseidon_defaults(env, params);
        let root = defaults[SMT_DEPTH as usize].clone();

        Self {
            root,
            nodes: BTreeMap::new(),
            keys: BTreeMap::new(),
            defaults,
        }
    }

    /// Returns the root hash.
    pub fn root(&self) -> soroban_sdk::U256 {
        self.root.clone()
    }

    /// Insert or update a key-value pair and recompute the root.
    ///
    /// Returns [`ZKError::KeyCollision`](crate::zk::error::ZKError::KeyCollision)
    /// without changing the tree if the key's slot already holds a different key.
    pub fn insert(
        &mut self,
        env: &Env,
        params: &crate::zk::crypto::Poseidon2Params,
        key: &[u8; 32],
        value: &soroban_sdk::U256,
    ) -> Result<(), crate::zk::error::ZKError> {
        let leaf_index = key_to_index(key);
        if let Some(stored_key) = self.keys.get(&leaf_index) {
            if stored_key != key {
                return Err(crate::zk::error::ZKError::KeyCollision);
            }
        }

        let leaf_hash = poseidon_hash_leaf(env, params, key, value);
        self.keys.insert(leaf_index, *key);
        self.nodes.insert((0, leaf_index), leaf_hash);

        let mut idx = leaf_index;
        for level in 0..SMT_DEPTH {
            let sibling_idx = if idx.is_multiple_of(2) {
                idx + 1
            } else {
                idx - 1
            };
            let left_idx = if idx.is_multiple_of(2) {
                idx
            } else {
                sibling_idx
            };
            let right_idx = if idx.is_multiple_of(2) {
                sibling_idx
            } else {
                idx
            };

            let left = self.get_node(level, left_idx);
            let right = self.get_node(level, right_idx);
            let parent = crate::zk::crypto::poseidon2_hash(env, params, &left, &right);

            idx /= 2;
            self.nodes.insert((level + 1, idx), parent);
        }

        self.root = self.get_node(SMT_DEPTH, 0);
        Ok(())
    }

    /// Get a node hash, falling back to the default for that level.
    fn get_node(&self, level: u32, index: u32) -> soroban_sdk::U256 {
        self.nodes
            .get(&(level, index))
            .cloned()
            .unwrap_or_else(|| self.defaults[level as usize].clone())
    }
}

/// Hash a Poseidon leaf: H(H(key_hi, key_lo), value).
#[cfg(feature = "hazmat-crypto")]
fn poseidon_hash_leaf(
    env: &Env,
    params: &crate::zk::crypto::Poseidon2Params,
    key: &[u8; 32],
    value: &soroban_sdk::U256,
) -> soroban_sdk::U256 {
    let key_hi = u256_from_half(env, &key[..16]);
    let key_lo = u256_from_half(env, &key[16..]);
    let key_digest = crate::zk::crypto::poseidon2_hash(env, params, &key_hi, &key_lo);
    crate::zk::crypto::poseidon2_hash(env, params, &key_digest, value)
}

/// Read 16 big-endian bytes as a field element below 2^128.
#[cfg(feature = "hazmat-crypto")]
fn u256_from_half(env: &Env, half: &[u8]) -> soroban_sdk::U256 {
    let mut hi = [0u8; 8];
    let mut lo = [0u8; 8];
    hi.copy_from_slice(&half[..8]);
    lo.copy_from_slice(&half[8..16]);
    soroban_sdk::U256::from_parts(env, 0, 0, u64::from_be_bytes(hi), u64::from_be_bytes(lo))
}

/// Precompute default Poseidon hashes for each level of the sparse tree.
#[cfg(feature = "hazmat-crypto")]
fn precompute_poseidon_defaults(
    env: &Env,
    params: &crate::zk::crypto::Poseidon2Params,
) -> Vec<soroban_sdk::U256> {
    let mut defaults = Vec::with_capacity(SMT_DEPTH as usize + 1);
    defaults.push(soroban_sdk::U256::from_u32(env, 0)); // level 0: empty leaf

    for _ in 0..SMT_DEPTH {
        let prev = defaults.last().unwrap();
        defaults.push(crate::zk::crypto::poseidon2_hash(env, params, prev, prev));
    }

    defaults
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zk::merkle::proof::verify_inclusion;

    #[test]
    fn test_empty_smt() {
        let env = Env::default();
        let smt = SparseMerkleTree::new(&env);
        let root = smt.root();
        // Root of empty tree is the precomputed default at depth 16
        assert_ne!(root, [0u8; 32]); // it's H(H(H(...))) not raw zeros
    }

    #[test]
    fn test_insert_and_get() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);

        let key = [1u8; 32];
        let value = [42u8; 32];

        smt.insert(&env, &key, &value).unwrap();
        assert_eq!(smt.get(&key), Some(value));
    }

    #[test]
    fn test_insert_changes_root() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);
        let initial_root = smt.root();

        smt.insert(&env, &[1u8; 32], &[42u8; 32]).unwrap();
        assert_ne!(smt.root(), initial_root);
    }

    #[test]
    fn test_different_keys_different_roots() {
        let env = Env::default();

        let mut smt1 = SparseMerkleTree::new(&env);
        smt1.insert(&env, &[1u8; 32], &[42u8; 32]).unwrap();

        let mut smt2 = SparseMerkleTree::new(&env);
        smt2.insert(&env, &[2u8; 32], &[42u8; 32]).unwrap();

        assert_ne!(smt1.root(), smt2.root());
    }

    #[test]
    fn test_prove_and_verify() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);

        let key = [5u8; 32];
        let value = [99u8; 32];
        smt.insert(&env, &key, &value).unwrap();

        let root = smt.root_bytes(&env);
        let proof = smt.prove(&env, &key);

        let result = verify_inclusion(&env, &proof, &root).unwrap();
        assert!(result);
    }

    #[test]
    fn test_prove_empty_key() {
        let env = Env::default();
        let smt = SparseMerkleTree::new(&env);

        let key = [0u8; 32];
        let root = smt.root_bytes(&env);
        let proof = smt.prove(&env, &key);

        // Proof for empty key should verify (it's a valid default path)
        let result = verify_inclusion(&env, &proof, &root).unwrap();
        assert!(result);
    }

    #[test]
    fn test_multiple_inserts() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);

        for i in 0..10u8 {
            let mut key = [0u8; 32];
            key[0] = i;
            let mut value = [0u8; 32];
            value[0] = i + 100;
            smt.insert(&env, &key, &value).unwrap();
        }

        // Verify all 10 proofs
        let root = smt.root_bytes(&env);
        for i in 0..10u8 {
            let mut key = [0u8; 32];
            key[0] = i;
            let proof = smt.prove(&env, &key);
            let result = verify_inclusion(&env, &proof, &root).unwrap();
            assert!(result, "Proof failed for key {}", i);
        }
    }

    #[test]
    fn test_update_existing_key() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);

        let key = [1u8; 32];
        smt.insert(&env, &key, &[10u8; 32]).unwrap();
        let root1 = smt.root();

        smt.insert(&env, &key, &[20u8; 32]).unwrap();
        let root2 = smt.root();

        // Updating value should change root
        assert_ne!(root1, root2);

        // New proof should verify
        let proof = smt.prove(&env, &key);
        let root = smt.root_bytes(&env);
        assert!(verify_inclusion(&env, &proof, &root).unwrap());
        assert!(SparseMerkleTree::verify_entry(&env, &proof, &root, &key, &[20u8; 32]).unwrap());
        assert!(!SparseMerkleTree::verify_entry(&env, &proof, &root, &key, &[10u8; 32]).unwrap());
        assert_eq!(smt.get(&key), Some([20u8; 32]));
    }

    /// Two keys that differ only after their first two bytes share a slot.
    fn colliding_keys() -> ([u8; 32], [u8; 32]) {
        let key_a = [7u8; 32];
        let mut key_b = key_a;
        key_b[31] = 8;
        assert_eq!(key_to_index(&key_a), key_to_index(&key_b));
        (key_a, key_b)
    }

    #[test]
    fn test_colliding_key_rejected_without_overwrite() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);
        let (key_a, key_b) = colliding_keys();

        smt.insert(&env, &key_a, &[1u8; 32]).unwrap();
        let root_before = smt.root();

        assert_eq!(
            smt.insert(&env, &key_b, &[2u8; 32]),
            Err(ZKError::KeyCollision)
        );
        assert_eq!(smt.root(), root_before);
        assert_eq!(smt.get(&key_a), Some([1u8; 32]));
        assert_eq!(smt.get(&key_b), None);
    }

    #[test]
    fn test_get_compares_stored_key() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);
        let (key_a, key_b) = colliding_keys();

        smt.insert(&env, &key_a, &[1u8; 32]).unwrap();
        assert_eq!(smt.get(&key_b), None);
    }

    #[test]
    fn test_proof_for_one_key_does_not_verify_as_another() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);
        let (key_a, key_b) = colliding_keys();
        let value = [9u8; 32];

        smt.insert(&env, &key_a, &value).unwrap();
        let root = smt.root_bytes(&env);
        let proof = smt.prove(&env, &key_a);

        assert!(SparseMerkleTree::verify_entry(&env, &proof, &root, &key_a, &value).unwrap());
        assert!(!SparseMerkleTree::verify_entry(&env, &proof, &root, &key_b, &value).unwrap());

        // Same value, different key: the leaf differs, so the roots differ.
        let mut other = SparseMerkleTree::new(&env);
        other.insert(&env, &key_b, &value).unwrap();
        assert_ne!(other.root(), smt.root());
    }

    #[test]
    fn test_verify_entry_rejects_proof_from_another_slot() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);
        let key_a = [1u8; 32];
        let key_b = [2u8; 32];
        let value = [3u8; 32];

        smt.insert(&env, &key_a, &value).unwrap();
        smt.insert(&env, &key_b, &value).unwrap();
        let root = smt.root_bytes(&env);
        let proof_a = smt.prove(&env, &key_a);

        assert!(!SparseMerkleTree::verify_entry(&env, &proof_a, &root, &key_b, &value).unwrap());
    }

    #[test]
    fn test_empty_slot_proof_verifies_but_binds_no_entry() {
        let env = Env::default();
        let mut smt = SparseMerkleTree::new(&env);
        smt.insert(&env, &[1u8; 32], &[1u8; 32]).unwrap();

        let empty_key = [2u8; 32];
        let root = smt.root_bytes(&env);
        let proof = smt.prove(&env, &empty_key);

        assert_eq!(proof.leaf.to_array(), [0u8; 32]);
        assert!(verify_inclusion(&env, &proof, &root).unwrap());
        assert!(
            !SparseMerkleTree::verify_entry(&env, &proof, &root, &empty_key, &[0u8; 32]).unwrap()
        );
    }
}

#[cfg(all(test, feature = "hazmat-crypto"))]
mod poseidon_tests {
    use super::*;
    use crate::zk::crypto::Poseidon2Params;
    use soroban_sdk::U256;

    fn bn254_params(env: &Env) -> Poseidon2Params {
        Poseidon2Params {
            field: soroban_sdk::Symbol::new(env, "BN254"),
            t: 3,
            d: 5,
            rounds_f: 8,
            rounds_p: 56,
            mat_internal_diag_m_1: soroban_sdk::Vec::from_array(
                env,
                [
                    U256::from_u32(env, 1),
                    U256::from_u32(env, 1),
                    U256::from_u32(env, 2),
                ],
            ),
            round_constants: build_round_constants(env, 3, 64),
        }
    }

    fn build_round_constants(
        env: &Env,
        t: u32,
        total_rounds: u32,
    ) -> soroban_sdk::Vec<soroban_sdk::Vec<U256>> {
        let mut rcs = soroban_sdk::Vec::new(env);
        for r in 0..total_rounds {
            let mut row = soroban_sdk::Vec::new(env);
            for i in 0..t {
                row.push_back(U256::from_u32(env, r * t + i + 1));
            }
            rcs.push_back(row);
        }
        rcs
    }

    #[test]
    fn test_poseidon_colliding_key_rejected() {
        let env = Env::default();
        let params = bn254_params(&env);
        let mut smt = PoseidonSparseMerkleTree::new(&env, &params);

        let key_a = [7u8; 32];
        let mut key_b = key_a;
        key_b[31] = 8;
        let value = U256::from_u32(&env, 5);

        smt.insert(&env, &params, &key_a, &value).unwrap();
        let root_before = smt.root();

        assert_eq!(
            smt.insert(&env, &params, &key_b, &value),
            Err(ZKError::KeyCollision)
        );
        assert_eq!(smt.root(), root_before);

        // Updating the same key still works.
        smt.insert(&env, &params, &key_a, &U256::from_u32(&env, 6))
            .unwrap();
        assert_ne!(smt.root(), root_before);
    }

    #[test]
    fn test_poseidon_leaf_commits_to_key() {
        let env = Env::default();
        let params = bn254_params(&env);
        let value = U256::from_u32(&env, 5);

        let key_a = [7u8; 32];
        let mut key_b = key_a;
        key_b[31] = 8;

        let mut smt_a = PoseidonSparseMerkleTree::new(&env, &params);
        smt_a.insert(&env, &params, &key_a, &value).unwrap();
        let mut smt_b = PoseidonSparseMerkleTree::new(&env, &params);
        smt_b.insert(&env, &params, &key_b, &value).unwrap();

        assert_ne!(smt_a.root(), smt_b.root());
    }
}
