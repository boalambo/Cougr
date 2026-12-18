use crate::simple_world::SimpleWorld;
use soroban_sdk::{symbol_short, Bytes, BytesN, Env, Symbol};

use super::components::{COMMIT_REVEAL_TYPE, VERIFIED_MARKER_TYPE};
use super::error::ZKError;
use super::groth16::validate_groth16_contract;
use super::interfaces::{Groth16ProofVerifier, ProofVerifier};
use super::traits::field_u32_to_scalar;
use super::types::{Groth16Proof, Scalar, VerificationKey};

const VK_ID_DOMAIN: &[u8] = b"cougr.zk.vk-id.v1";
const STATEMENT_NULLIFIER_DOMAIN: &[u8] = b"cougr.zk.statement-nullifier.v1";

/// Read a big-endian `u64` from `data` at byte offset `offset`.
fn read_u64(data: &Bytes, offset: u32) -> u64 {
    let mut arr = [0u8; 8];
    for i in 0..8u32 {
        arr[i as usize] = data.get(offset + i).unwrap();
    }
    u64::from_be_bytes(arr)
}

/// Read a boolean from `data` at byte offset `offset`.
fn read_bool(data: &Bytes, offset: u32) -> bool {
    data.get(offset).unwrap() != 0
}

/// Encode a verified-marker component as `Bytes`.
///
/// Layout: `[verified_at: u64 (8 bytes, big-endian)]`.
pub fn encode_verified_marker(env: &Env, verified_at: u64) -> Bytes {
    Bytes::from_slice(env, &verified_at.to_be_bytes())
}

/// Decode a verified-marker component's `verified_at` timestamp.
pub fn decode_verified_at(data: &Bytes) -> u64 {
    read_u64(data, 0)
}

/// Encode a commit-reveal component as `Bytes`.
///
/// Layout: `[commitment: 32 bytes | reveal_deadline: u64 (8 bytes) | revealed: u8 (1 byte)]`.
/// Total: 41 bytes.
pub fn encode_commit_reveal(
    env: &Env,
    commitment: &BytesN<32>,
    reveal_deadline: u64,
    revealed: bool,
) -> Bytes {
    let mut b: Bytes = commitment.clone().into();
    b.append(&Bytes::from_slice(env, &reveal_deadline.to_be_bytes()));
    b.push_back(if revealed { 1 } else { 0 });
    b
}

/// Verify an entity-bound proof, consume its statement, and mark the entity verified.
///
/// Unlike a world-scanning system, this takes the proof as a parameter
/// (proofs are large and should not be stored in the ECS). On successful
/// verification, a `VerifiedMarker` component is added to the entity.
///
/// `binding_index` must identify a public input whose canonical, big-endian
/// BN254 scalar is exactly `entity_id`. Circuits used here must expose their
/// entity ID as a public input. This binding prevents an observer who copies a
/// pending proof from front-running it for a different entity.
/// Public inputs are checked for canonical scalar encodings before invoking
/// the verifier, including when a caller supplies a custom verifier.
///
/// The replay nullifier is
/// `SHA256("cougr.zk.statement-nullifier.v1" || vk_id || input_count:u64be || inputs)`.
/// Each input is its full 32-byte encoding. `vk_id` is
/// `SHA256("cougr.zk.vk-id.v1" || alpha || beta || gamma || delta ||
/// ic_count:u32be || IC points in order)`, using the fixed-width serialized
/// point bytes. Neither `binding_index` nor a separate entity ID is added:
/// the bound entity is already part of the public inputs.
///
/// Nullifiers are stored as persistent contract storage keys under
/// `("zk_null", nullifier)`, outside `SimpleWorld`. This helper must execute
/// inside the contract that owns the world. Each contract has its own nullifier
/// set, so two contracts verifying the same statement do not share replay
/// protection. Entries are never removed or expired by this helper; storage
/// grows by one persistent entry for every accepted statement. A verification
/// key rotation changes `vk_id` and therefore starts a new nullifier scope.
///
/// This experimental helper's signature is breaking: callers must now provide
/// `binding_index`, and there is no unbound verification path.
///
/// Returns `true` only when verification succeeds and the statement is newly
/// accepted. A replay returns `Err(ZKError::StatementAlreadyVerified)` without
/// modifying the entity marker.
#[allow(clippy::too_many_arguments)]
pub fn verify_proofs_with<
    V: ProofVerifier<VerificationKey = VerificationKey, Proof = Groth16Proof, PublicInput = Scalar>,
>(
    world: &mut SimpleWorld,
    env: &Env,
    entity_id: u32,
    binding_index: usize,
    verifier: &V,
    vk: &VerificationKey,
    proof: &Groth16Proof,
    public_inputs: &[Scalar],
) -> Result<bool, super::error::ZKError> {
    let binding_input = public_inputs
        .get(binding_index)
        .ok_or(ZKError::InvalidPublicInput)?;
    let expected_binding = field_u32_to_scalar(env, entity_id);
    if binding_input.bytes.to_array() != expected_binding.bytes.to_array() {
        return Err(ZKError::EntityBindingMismatch);
    }

    validate_groth16_contract(vk, public_inputs)?;

    let verified_sym = Symbol::new(env, VERIFIED_MARKER_TYPE);
    let is_valid = verifier.verify(env, vk, proof, public_inputs)?;

    if is_valid {
        let nullifier = statement_nullifier(env, vk, public_inputs);
        let nullifier_key = (symbol_short!("zk_null"), nullifier);
        let persistent = env.storage().persistent();
        if persistent.has(&nullifier_key) {
            return Err(ZKError::StatementAlreadyVerified);
        }
        persistent.set(&nullifier_key, &true);

        let now = env.ledger().timestamp();
        let marker_data = encode_verified_marker(env, now);
        world.add_component(entity_id, verified_sym, marker_data);
    }

    Ok(is_valid)
}

fn statement_nullifier(env: &Env, vk: &VerificationKey, public_inputs: &[Scalar]) -> BytesN<32> {
    let mut vk_encoding = Bytes::from_slice(env, VK_ID_DOMAIN);
    vk_encoding.append(&Bytes::from_slice(env, &vk.alpha.bytes.to_array()));
    vk_encoding.append(&Bytes::from_slice(env, &vk.beta.bytes.to_array()));
    vk_encoding.append(&Bytes::from_slice(env, &vk.gamma.bytes.to_array()));
    vk_encoding.append(&Bytes::from_slice(env, &vk.delta.bytes.to_array()));
    vk_encoding.append(&Bytes::from_slice(env, &vk.ic.len().to_be_bytes()));
    for point in vk.ic.iter() {
        vk_encoding.append(&Bytes::from_slice(env, &point.bytes.to_array()));
    }
    let vk_id: BytesN<32> = env.crypto().sha256(&vk_encoding).into();

    let mut statement_encoding = Bytes::from_slice(env, STATEMENT_NULLIFIER_DOMAIN);
    statement_encoding.append(&Bytes::from_slice(env, &vk_id.to_array()));
    statement_encoding.append(&Bytes::from_slice(
        env,
        &(public_inputs.len() as u64).to_be_bytes(),
    ));
    for input in public_inputs {
        statement_encoding.append(&Bytes::from_slice(env, &input.bytes.to_array()));
    }
    env.crypto().sha256(&statement_encoding).into()
}

/// Verify an entity-bound Groth16 proof and return `false` for any error.
///
/// See [`verify_proofs_with`] for the binding-input, persistent nullifier,
/// storage-growth, key-rotation, and contract-scope requirements. This wrapper
/// intentionally turns replay errors and invalid proofs into the same `false`
/// result, so callers cannot distinguish them through this boolean API.
pub fn verify_proofs_system(
    world: &mut SimpleWorld,
    env: &Env,
    entity_id: u32,
    binding_index: usize,
    vk: &VerificationKey,
    proof: &Groth16Proof,
    public_inputs: &[Scalar],
) -> bool {
    verify_proofs_with(
        world,
        env,
        entity_id,
        binding_index,
        &Groth16ProofVerifier,
        vk,
        proof,
        public_inputs,
    )
    .unwrap_or(false)
}

/// Check for expired commit-reveal deadlines.
///
/// Removes `CommitReveal` components that have passed their deadline
/// without being revealed.
pub fn commit_reveal_deadline_system(world: &mut SimpleWorld, env: &Env) {
    let cr_sym = Symbol::new(env, COMMIT_REVEAL_TYPE);
    let entities = world.get_entities_with_component(&cr_sym, env);
    let now = env.ledger().timestamp();

    for i in 0..entities.len() {
        let entity_id = entities.get(i).unwrap();

        if let Some(data) = world.get_component(entity_id, &cr_sym) {
            let deadline = read_u64(&data, 32);
            let revealed = read_bool(&data, 40);

            if !revealed && now > deadline {
                world.remove_component(entity_id, &cr_sym);
            }
        }
    }
}

/// Remove `VerifiedMarker` components older than `max_age` ledgers.
///
/// This prevents verified markers from accumulating indefinitely.
pub fn cleanup_verified_system(world: &mut SimpleWorld, env: &Env, max_age: u64) {
    let verified_sym = Symbol::new(env, VERIFIED_MARKER_TYPE);
    let entities = world.get_entities_with_component(&verified_sym, env);
    let now = env.ledger().timestamp();

    for i in 0..entities.len() {
        let entity_id = entities.get(i).unwrap();

        if let Some(data) = world.get_component(entity_id, &verified_sym) {
            let verified_at = read_u64(&data, 0);

            if now.saturating_sub(verified_at) > max_age {
                world.remove_component(entity_id, &verified_sym);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zk::error::ZKError;
    use soroban_sdk::{contract, contractimpl, testutils::Ledger as _, Env, Vec};

    #[contract]
    struct ZkTestContract;

    #[contractimpl]
    impl ZkTestContract {}

    struct RejectingVerifier;

    impl ProofVerifier for RejectingVerifier {
        type VerificationKey = VerificationKey;
        type Proof = Groth16Proof;
        type PublicInput = Scalar;

        fn verify(
            &self,
            _env: &Env,
            _verification_key: &Self::VerificationKey,
            _proof: &Self::Proof,
            _public_inputs: &[Self::PublicInput],
        ) -> Result<bool, ZKError> {
            Ok(false)
        }
    }

    struct AcceptingVerifier;

    impl ProofVerifier for AcceptingVerifier {
        type VerificationKey = VerificationKey;
        type Proof = Groth16Proof;
        type PublicInput = Scalar;

        fn verify(
            &self,
            _env: &Env,
            _verification_key: &Self::VerificationKey,
            _proof: &Self::Proof,
            _public_inputs: &[Self::PublicInput],
        ) -> Result<bool, ZKError> {
            Ok(true)
        }
    }

    struct ErrorVerifier;

    impl ProofVerifier for ErrorVerifier {
        type VerificationKey = VerificationKey;
        type Proof = Groth16Proof;
        type PublicInput = Scalar;

        fn verify(
            &self,
            _env: &Env,
            _verification_key: &Self::VerificationKey,
            _proof: &Self::Proof,
            _public_inputs: &[Self::PublicInput],
        ) -> Result<bool, ZKError> {
            Err(ZKError::VerificationFailed)
        }
    }

    fn test_vk(env: &Env, ic_len: u32) -> VerificationKey {
        let g1 = super::super::types::G1Point {
            bytes: BytesN::from_array(env, &[0u8; 64]),
        };
        let g2 = super::super::types::G2Point {
            bytes: BytesN::from_array(env, &[0u8; 128]),
        };
        let mut ic = Vec::new(env);
        for _ in 0..ic_len {
            ic.push_back(g1.clone());
        }
        VerificationKey {
            alpha: g1.clone(),
            beta: g2.clone(),
            gamma: g2.clone(),
            delta: g2,
            ic,
        }
    }

    fn test_proof(env: &Env) -> Groth16Proof {
        let g1 = super::super::types::G1Point {
            bytes: BytesN::from_array(env, &[0u8; 64]),
        };
        let g2 = super::super::types::G2Point {
            bytes: BytesN::from_array(env, &[0u8; 128]),
        };
        Groth16Proof {
            a: g1.clone(),
            b: g2,
            c: g1,
        }
    }

    #[test]
    fn test_commit_reveal_deadline_keeps_non_expired() {
        let env = Env::default();
        let mut world = SimpleWorld::new(&env);
        let e1 = world.spawn_entity();

        let commitment = BytesN::from_array(&env, &[0xABu8; 32]);
        let cr_data = encode_commit_reveal(&env, &commitment, 1000, false);
        let cr_sym = Symbol::new(&env, COMMIT_REVEAL_TYPE);
        world.add_component(e1, cr_sym.clone(), cr_data);

        // now = 0, deadline = 1000, not expired
        commit_reveal_deadline_system(&mut world, &env);
        assert!(world.has_component(e1, &cr_sym));
    }

    #[test]
    fn test_commit_reveal_keeps_revealed() {
        let env = Env::default();
        let mut world = SimpleWorld::new(&env);
        let e1 = world.spawn_entity();

        let commitment = BytesN::from_array(&env, &[0xABu8; 32]);
        let cr_data = encode_commit_reveal(&env, &commitment, 0, true);
        let cr_sym = Symbol::new(&env, COMMIT_REVEAL_TYPE);
        world.add_component(e1, cr_sym.clone(), cr_data);

        commit_reveal_deadline_system(&mut world, &env);
        // Revealed commitments are not removed even if past deadline
        assert!(world.has_component(e1, &cr_sym));
    }

    #[test]
    fn test_cleanup_verified_no_markers() {
        let env = Env::default();
        let mut world = SimpleWorld::new(&env);
        // Should not panic with empty world
        cleanup_verified_system(&mut world, &env, 100);
    }

    #[test]
    fn test_cleanup_verified_keeps_recent() {
        let env = Env::default();
        let mut world = SimpleWorld::new(&env);
        let e1 = world.spawn_entity();

        let marker_data = encode_verified_marker(&env, 0);
        let verified_sym = Symbol::new(&env, VERIFIED_MARKER_TYPE);
        world.add_component(e1, verified_sym.clone(), marker_data);

        // max_age is 1000, marker is at time 0, now is 0, age = 0 <= 1000
        cleanup_verified_system(&mut world, &env, 1000);
        assert!(world.has_component(e1, &verified_sym));
    }

    #[test]
    fn test_verify_proofs_with_invalid_result_does_not_mark_entity() {
        let env = Env::default();
        let contract_id = env.register(ZkTestContract, ());

        env.as_contract(&contract_id, || {
            let mut world = SimpleWorld::new(&env);
            let entity_id = world.spawn_entity();
            let verifier = RejectingVerifier;
            let vk = test_vk(&env, 3);
            let proof = test_proof(&env);
            let inputs = [
                field_u32_to_scalar(&env, entity_id),
                field_u32_to_scalar(&env, 7),
            ];

            let result = verify_proofs_with(
                &mut world, &env, entity_id, 0, &verifier, &vk, &proof, &inputs,
            )
            .unwrap();
            assert!(!result);
            assert!(!world.has_component(entity_id, &Symbol::new(&env, VERIFIED_MARKER_TYPE)));
        });
    }

    #[test]
    fn test_entity_binding_fails_before_verifier() {
        let env = Env::default();
        let contract_id = env.register(ZkTestContract, ());

        env.as_contract(&contract_id, || {
            let mut world = SimpleWorld::new(&env);
            let first_entity = world.spawn_entity();
            let second_entity = world.spawn_entity();
            let inputs = [field_u32_to_scalar(&env, first_entity)];
            let vk = test_vk(&env, 2);
            let proof = test_proof(&env);

            assert_eq!(
                verify_proofs_with(
                    &mut world,
                    &env,
                    first_entity,
                    0,
                    &AcceptingVerifier,
                    &vk,
                    &proof,
                    &inputs
                ),
                Ok(true)
            );
            let result = verify_proofs_with(
                &mut world,
                &env,
                second_entity,
                0,
                &ErrorVerifier,
                &vk,
                &proof,
                &inputs,
            );
            assert_eq!(result, Err(ZKError::EntityBindingMismatch));
            assert!(!world.has_component(second_entity, &Symbol::new(&env, VERIFIED_MARKER_TYPE)));
        });
    }

    #[test]
    fn test_empty_or_out_of_range_binding_input_returns_error() {
        let env = Env::default();
        let contract_id = env.register(ZkTestContract, ());

        env.as_contract(&contract_id, || {
            let mut world = SimpleWorld::new(&env);
            let entity_id = world.spawn_entity();
            let verifier = ErrorVerifier;
            let vk = test_vk(&env, 2);
            let proof = test_proof(&env);

            assert_eq!(
                verify_proofs_with(&mut world, &env, entity_id, 0, &verifier, &vk, &proof, &[]),
                Err(ZKError::InvalidPublicInput)
            );
            let inputs = [field_u32_to_scalar(&env, entity_id)];
            assert_eq!(
                verify_proofs_with(&mut world, &env, entity_id, 1, &verifier, &vk, &proof, &inputs),
                Err(ZKError::InvalidPublicInput)
            );
        });
    }

    #[test]
    fn test_statement_replay_does_not_refresh_marker_and_other_statement_passes() {
        let env = Env::default();
        let contract_id = env.register(ZkTestContract, ());

        env.as_contract(&contract_id, || {
            let mut world = SimpleWorld::new(&env);
            let first_entity = world.spawn_entity();
            let second_entity = world.spawn_entity();
            let vk = test_vk(&env, 3);
            let proof = test_proof(&env);
            let verifier = AcceptingVerifier;
            let first_inputs = [
                field_u32_to_scalar(&env, first_entity),
                field_u32_to_scalar(&env, 42),
            ];
            let second_inputs = [
                field_u32_to_scalar(&env, second_entity),
                field_u32_to_scalar(&env, 43),
            ];

            env.ledger().set_timestamp(10);
            assert_eq!(
                verify_proofs_with(
                    &mut world,
                    &env,
                    first_entity,
                    0,
                    &verifier,
                    &vk,
                    &proof,
                    &first_inputs
                ),
                Ok(true)
            );
            env.ledger().set_timestamp(20);
            assert_eq!(
                verify_proofs_with(
                    &mut world,
                    &env,
                    first_entity,
                    0,
                    &verifier,
                    &vk,
                    &proof,
                    &first_inputs
                ),
                Err(ZKError::StatementAlreadyVerified)
            );
            assert_eq!(
                decode_verified_at(
                    &world
                        .get_component(first_entity, &Symbol::new(&env, VERIFIED_MARKER_TYPE))
                        .unwrap()
                ),
                10
            );

            assert_eq!(
                verify_proofs_with(
                    &mut world,
                    &env,
                    second_entity,
                    0,
                    &verifier,
                    &vk,
                    &proof,
                    &second_inputs
                ),
                Ok(true)
            );
        });
    }

    #[test]
    fn test_noncanonical_statement_input_is_rejected_before_custom_verifier() {
        let env = Env::default();
        let contract_id = env.register(ZkTestContract, ());

        env.as_contract(&contract_id, || {
            let mut world = SimpleWorld::new(&env);
            let entity_id = world.spawn_entity();
            let mut noncanonical = super::super::traits::FR_MODULUS_BE;
            noncanonical[31] += 1;
            let inputs = [
                field_u32_to_scalar(&env, entity_id),
                Scalar {
                    bytes: BytesN::from_array(&env, &noncanonical),
                },
            ];

            assert_eq!(
                verify_proofs_with(
                    &mut world,
                    &env,
                    entity_id,
                    0,
                    &AcceptingVerifier,
                    &test_vk(&env, 3),
                    &test_proof(&env),
                    &inputs
                ),
                Err(ZKError::InvalidScalar)
            );
        });
    }
}
