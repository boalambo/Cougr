//! Integration tests for `cougr_core::circuits` with real pipeline VKs and proofs.

use cougr_core::circuits::{
    fair_dice, fog_of_war, hidden_cards, sealed_bid, test_fixtures, CircuitId, CircuitParams,
};
use cougr_core::simple_world::SimpleWorld;
use cougr_core::zk::experimental::{
    cleanup_verified_system, decode_verified_at, field_u32_to_scalar, verify_groth16,
    verify_proofs_system, verify_proofs_with, FogOfWarSnapshot, FogOfWarTransition,
    Groth16ProofVerifier, VERIFIED_MARKER_TYPE,
};
use cougr_core::zk::{G1Point, G2Point, ZKError};
use soroban_sdk::crypto::bn254::{Bn254Fp, Bn254G1Affine};
use soroban_sdk::testutils::Ledger as _;
use soroban_sdk::{contract, contractimpl, symbol_short, BytesN, Env, Symbol};

#[contract]
struct ZkReplayTestContract;

#[contractimpl]
impl ZkReplayTestContract {}

fn negate_g2_point(env: &Env, point: &G2Point) -> G2Point {
    let mut bytes = point.bytes.to_array();
    // A G2 point's serialized Y coordinate is two consecutive Fp components.
    for offset in [64usize, 96] {
        let component: [u8; 32] = bytes[offset..offset + 32].try_into().unwrap();
        let fp = Bn254Fp::from_bytes(BytesN::from_array(env, &component));
        let negated = core::ops::Neg::neg(&fp);
        bytes[offset..offset + 32].copy_from_slice(&negated.to_array());
    }

    G2Point {
        bytes: BytesN::from_array(env, &bytes),
    }
}

#[test]
fn hidden_cards_builder_uses_pipeline_vk() {
    let env = Env::default();
    let spec = hidden_cards(&env, 52, 5).unwrap();
    assert_eq!(spec.circuit_id, CircuitId::HiddenCards);
    assert_eq!(spec.layout.public_input_count(), 5);
    assert_eq!(spec.verification_key.ic.len(), 6);
}

#[test]
fn fair_dice_pipeline_proof_verifies_on_chain() {
    let env = Env::default();
    let seed = test_fixtures::pipeline_public_bytes32(&env, CircuitId::FairDice);
    let spec = fair_dice(&env, 6, &seed).unwrap();
    let proof = test_fixtures::pipeline_proof(&env, CircuitId::FairDice);

    let result = spec.verify_dice_roll(&env, &proof, 6, 5);
    assert_eq!(result, Ok(true));
}

#[test]
fn hidden_cards_pipeline_proof_verifies_on_chain() {
    let env = Env::default();
    let spec = hidden_cards(&env, 52, 5).unwrap();
    let proof = test_fixtures::pipeline_proof(&env, CircuitId::HiddenCards);
    let public = test_fixtures::pipeline_public_inputs(&env, CircuitId::HiddenCards);

    let deck = BytesN::from_array(&env, &public[0].bytes.to_array());
    let hand = BytesN::from_array(&env, &public[1].bytes.to_array());
    let player_id = 2;

    let result = spec.verify_hidden_hand(&env, &proof, &deck, &hand, player_id);
    assert_eq!(result, Ok(true));
}

#[test]
fn fog_of_war_pipeline_proof_verifies_on_chain() {
    let env = Env::default();
    let spec = fog_of_war(&env, 32, 32, 3).unwrap();
    let proof = test_fixtures::pipeline_proof(&env, CircuitId::FogOfWar);
    let public = test_fixtures::pipeline_public_inputs(&env, CircuitId::FogOfWar);

    let snapshot = FogOfWarSnapshot {
        map_root: BytesN::from_array(&env, &public[0].bytes.to_array()),
        explored_root: BytesN::from_array(&env, &public[1].bytes.to_array()),
        origin_x: 0,
        origin_y: 0,
        visibility_radius: 3,
    };
    let transition = FogOfWarTransition {
        prior_explored_root: BytesN::from_array(&env, &public[1].bytes.to_array()),
        next_explored_root: BytesN::from_array(&env, &public[2].bytes.to_array()),
        tile_x: 1,
        tile_y: 2,
    };

    let result = spec.verify_fog_exploration(&env, &proof, &snapshot, &transition);
    assert_eq!(result, Ok(true));
}

#[test]
fn sealed_bid_pipeline_proof_verifies_on_chain() {
    let env = Env::default();
    let spec = sealed_bid(&env, 1000).unwrap();
    let proof = test_fixtures::pipeline_proof(&env, CircuitId::SealedBid);
    let public = test_fixtures::pipeline_public_inputs(&env, CircuitId::SealedBid);

    let auction = BytesN::from_array(&env, &public[0].bytes.to_array());
    let commit = BytesN::from_array(&env, &public[1].bytes.to_array());
    let revealed = 50u32;

    let result = spec.verify_bid_reveal(&env, &proof, &auction, &commit, revealed);
    assert_eq!(result, Ok(true));
}

/// BN254 scalar field modulus r, big-endian.
const FR_MODULUS_BE: [u8; 32] = [
    0x30, 0x64, 0x4e, 0x72, 0xe1, 0x31, 0xa0, 0x29, 0xb8, 0x50, 0x45, 0xb6, 0x81, 0x81, 0x58, 0x5d,
    0x28, 0x33, 0xe8, 0x48, 0x79, 0xb9, 0x70, 0x91, 0x43, 0xe1, 0xf5, 0x93, 0xf0, 0x00, 0x00, 0x01,
];

fn add_modulus(bytes: [u8; 32]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut carry = 0u16;
    for i in (0..32).rev() {
        let sum = bytes[i] as u16 + FR_MODULUS_BE[i] as u16 + carry;
        out[i] = sum as u8;
        carry = sum >> 8;
    }
    assert_eq!(carry, 0, "fixture input plus r must fit in 32 bytes");
    out
}

#[test]
fn sealed_bid_rejects_public_input_plus_modulus() {
    let env = Env::default();
    let spec = sealed_bid(&env, 1000).unwrap();
    let proof = test_fixtures::pipeline_proof(&env, CircuitId::SealedBid);
    let public = test_fixtures::pipeline_public_inputs(&env, CircuitId::SealedBid);

    // The canonical fixture inputs verify against the real proof.
    assert_eq!(spec.verify(&env, &proof, &public), Ok(true));

    // Adding r to the first public input gives a second byte encoding of
    // the same field element. It must be rejected as non-canonical
    // instead of verifying under a different key.
    let mut shifted = public.clone();
    shifted[0] = cougr_core::zk::Scalar {
        bytes: BytesN::from_array(&env, &add_modulus(public[0].bytes.to_array())),
    };
    assert_eq!(
        spec.verify(&env, &proof, &shifted),
        Err(ZKError::InvalidScalar)
    );
}

#[test]
fn fair_dice_rejects_out_of_range_roll_before_verification() {
    let env = Env::default();
    let seed = test_fixtures::pipeline_public_bytes32(&env, CircuitId::FairDice);
    let spec = fair_dice(&env, 6, &seed).unwrap();
    let proof = test_fixtures::pipeline_proof(&env, CircuitId::FairDice);

    assert_eq!(
        spec.verify_dice_roll(&env, &proof, 7, 5),
        Err(ZKError::InvalidInput)
    );
}

#[test]
fn fair_dice_builder_binds_seed_commitment() {
    let env = Env::default();
    let seed = test_fixtures::pipeline_public_bytes32(&env, CircuitId::FairDice);
    let spec = fair_dice(&env, 6, &seed).unwrap();
    assert_eq!(spec.params, CircuitParams::FairDice(6, seed));
}

#[test]
fn hidden_cards_replay_protection_survives_world_reload_and_cleanup() {
    let env = Env::default();
    let spec = hidden_cards(&env, 52, 5).unwrap();
    let vk = spec.verification_key.clone();
    let proof = test_fixtures::pipeline_proof(&env, CircuitId::HiddenCards);
    let public_inputs = test_fixtures::pipeline_public_inputs(&env, CircuitId::HiddenCards);
    let entity_id = 2;
    assert_eq!(
        public_inputs[2].bytes,
        field_u32_to_scalar(&env, entity_id).bytes
    );

    let negated_proof = cougr_core::zk::Groth16Proof {
        a: G1Point {
            bytes: core::ops::Neg::neg(&Bn254G1Affine::from_bytes(proof.a.bytes.clone()))
                .to_bytes(),
        },
        b: negate_g2_point(&env, &proof.b),
        c: proof.c.clone(),
    };
    assert_eq!(
        verify_groth16(&env, &vk, &negated_proof, &public_inputs),
        Ok(true)
    );

    let contract_id = env.register(ZkReplayTestContract, ());
    env.ledger().set_timestamp(10);
    env.as_contract(&contract_id, || {
        let mut world = SimpleWorld::new(&env);
        assert_eq!(world.spawn_entity(), 1);
        assert_eq!(world.spawn_entity(), entity_id);
        assert_eq!(
            verify_proofs_with(
                &mut world,
                &env,
                entity_id,
                2,
                &Groth16ProofVerifier,
                &vk,
                &proof,
                &public_inputs
            ),
            Ok(true)
        );

        let world_key = symbol_short!("WORLD");
        world.save_to_instance(&env, &world_key);
        let mut reloaded = SimpleWorld::load_from_instance(&env, &world_key);
        let marker = Symbol::new(&env, VERIFIED_MARKER_TYPE);
        assert_eq!(
            decode_verified_at(&reloaded.get_component(entity_id, &marker).unwrap()),
            10
        );

        env.ledger().set_timestamp(20);
        assert!(!verify_proofs_system(
            &mut reloaded,
            &env,
            entity_id,
            2,
            &vk,
            &proof,
            &public_inputs
        ));
        assert_eq!(
            verify_proofs_with(
                &mut reloaded,
                &env,
                entity_id,
                2,
                &Groth16ProofVerifier,
                &vk,
                &negated_proof,
                &public_inputs
            ),
            Err(ZKError::StatementAlreadyVerified)
        );
        assert_eq!(
            decode_verified_at(&reloaded.get_component(entity_id, &marker).unwrap()),
            10
        );

        cleanup_verified_system(&mut reloaded, &env, 0);
        assert!(!reloaded.has_component(entity_id, &marker));
        assert_eq!(
            verify_proofs_with(
                &mut reloaded,
                &env,
                entity_id,
                2,
                &Groth16ProofVerifier,
                &vk,
                &proof,
                &public_inputs
            ),
            Err(ZKError::StatementAlreadyVerified)
        );
        assert!(!reloaded.has_component(entity_id, &marker));
    });
}
