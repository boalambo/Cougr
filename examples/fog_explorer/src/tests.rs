use super::*;
use cougr_core::circuits::{fog_of_war, test_fixtures, CircuitId};
use cougr_core::test::GameHarness;
use soroban_sdk::{testutils::Address as _, Address, BytesN, Env};

/// Public inputs of the committed fog-of-war fixture proof, in circuit order:
/// map root, prior explored root, next explored root, origin (0, 0),
/// tile (1, 2), visibility radius 3.
struct Fixture {
    map_root: BytesN<32>,
    prior: BytesN<32>,
    next: BytesN<32>,
    proof: Groth16Proof,
}

fn fixture(env: &Env) -> Fixture {
    let public = test_fixtures::pipeline_public_inputs(env, CircuitId::FogOfWar);
    Fixture {
        map_root: BytesN::from_array(env, &public[0].bytes.to_array()),
        prior: BytesN::from_array(env, &public[1].bytes.to_array()),
        next: BytesN::from_array(env, &public[2].bytes.to_array()),
        proof: test_fixtures::pipeline_proof(env, CircuitId::FogOfWar),
    }
}

fn setup() -> (GameHarness, Fixture) {
    let env = Env::default();
    env.mock_all_auths();
    let harness = GameHarness::new(env, FogExplorer);
    let fixture = fixture(harness.env());
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    client.init_map(&32, &32, &3, &fixture.map_root);
    (harness, fixture)
}

#[test]
fn init_map_configures_fog_circuit() {
    let (harness, fixture) = setup();
    let config: MapConfig = harness.env().as_contract(harness.contract_id(), || {
        harness
            .env()
            .storage()
            .instance()
            .get(&map_key(harness.env()))
            .unwrap()
    });
    assert_eq!(config.width, 32);
    assert_eq!(config.visibility_radius, 3);
    assert_eq!(config.map_root, fixture.map_root);

    let spec = fog_of_war(harness.env(), 32, 32, 3).unwrap();
    assert_eq!(spec.circuit_id, CircuitId::FogOfWar);
    assert_eq!(spec.layout.public_input_count(), 8);
}

#[test]
fn init_map_rejects_reinitialization() {
    let (harness, _) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let other_root = BytesN::from_array(harness.env(), &[9u8; 32]);

    assert_eq!(
        client.try_init_map(&8, &8, &1, &other_root),
        Err(Ok(FogExplorerError::AlreadyInitialized))
    );
}

#[test]
fn explore_accepts_fixture_proof() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let player = Address::generate(harness.env());
    client.register_explorer(&player, &f.prior);

    let state = client.explore(
        &player,
        &f.map_root,
        &f.prior,
        &f.next,
        &0,
        &0,
        &1,
        &2,
        &f.proof,
    );
    assert_eq!(state.explored_root, f.next);
    assert_eq!(state.reveals, 1);
    assert_eq!(client.explorer_state(&player).explored_root, f.next);
}

#[test]
fn explore_rejects_mismatched_map_root() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let player = Address::generate(harness.env());
    client.register_explorer(&player, &f.prior);

    let invented_map = BytesN::from_array(harness.env(), &[0u8; 32]);
    assert_eq!(
        client.try_explore(
            &player,
            &invented_map,
            &f.prior,
            &f.next,
            &0,
            &0,
            &1,
            &2,
            &f.proof
        ),
        Err(Ok(FogExplorerError::MapRootMismatch))
    );
}

#[test]
fn explore_rejects_valid_proof_from_another_starting_point() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let player = Address::generate(harness.env());
    let own_start = BytesN::from_array(harness.env(), &[5u8; 32]);
    client.register_explorer(&player, &own_start);

    // The fixture proof is valid, but for a prior root the player does not hold.
    assert_eq!(
        client.try_explore(
            &player,
            &f.map_root,
            &f.prior,
            &f.next,
            &0,
            &0,
            &1,
            &2,
            &f.proof
        ),
        Err(Ok(FogExplorerError::StaleExploredRoot))
    );
    assert_eq!(client.explorer_state(&player).explored_root, own_start);
}

#[test]
fn explore_rejects_replayed_proof() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let player = Address::generate(harness.env());
    client.register_explorer(&player, &f.prior);
    client.explore(
        &player,
        &f.map_root,
        &f.prior,
        &f.next,
        &0,
        &0,
        &1,
        &2,
        &f.proof,
    );

    assert_eq!(
        client.try_explore(
            &player,
            &f.map_root,
            &f.prior,
            &f.next,
            &0,
            &0,
            &1,
            &2,
            &f.proof
        ),
        Err(Ok(FogExplorerError::StaleExploredRoot))
    );
    assert_eq!(client.explorer_state(&player).reveals, 1);
}

#[test]
fn explore_rejects_unchanged_explored_root() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let player = Address::generate(harness.env());
    client.register_explorer(&player, &f.prior);

    assert_eq!(
        client.try_explore(
            &player,
            &f.map_root,
            &f.prior,
            &f.prior,
            &0,
            &0,
            &1,
            &2,
            &f.proof
        ),
        Err(Ok(FogExplorerError::UnchangedExploredRoot))
    );
}

#[test]
fn explore_rejects_invalid_proof() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let player = Address::generate(harness.env());
    client.register_explorer(&player, &f.prior);

    // Tile (2, 2) is not the tile the fixture proof was generated for.
    assert_eq!(
        client.try_explore(
            &player,
            &f.map_root,
            &f.prior,
            &f.next,
            &0,
            &0,
            &2,
            &2,
            &f.proof
        ),
        Err(Ok(FogExplorerError::InvalidProof))
    );
}

#[test]
fn explore_requires_registration() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let stranger = Address::generate(harness.env());

    assert_eq!(
        client.try_explore(
            &stranger,
            &f.map_root,
            &f.prior,
            &f.next,
            &0,
            &0,
            &1,
            &2,
            &f.proof
        ),
        Err(Ok(FogExplorerError::ExplorerNotFound))
    );
}

#[test]
fn register_explorer_rejects_existing_explorer() {
    let (harness, f) = setup();
    let client = FogExplorerClient::new(harness.env(), harness.contract_id());
    let player = Address::generate(harness.env());
    client.register_explorer(&player, &f.prior);
    client.explore(
        &player,
        &f.map_root,
        &f.prior,
        &f.next,
        &0,
        &0,
        &1,
        &2,
        &f.proof,
    );

    assert_eq!(
        client.try_register_explorer(&player, &f.prior),
        Err(Ok(FogExplorerError::AlreadyRegistered))
    );
    assert_eq!(client.explorer_state(&player).explored_root, f.next);
}

#[test]
fn explorer_entrypoints_authorize_the_player() {
    let (harness, f) = setup();
    let env = harness.env();
    let client = FogExplorerClient::new(env, harness.contract_id());
    let player = Address::generate(env);

    client.register_explorer(&player, &f.prior);
    assert_eq!(env.auths()[0].0, player);

    client.explore(
        &player,
        &f.map_root,
        &f.prior,
        &f.next,
        &0,
        &0,
        &1,
        &2,
        &f.proof,
    );
    assert_eq!(env.auths()[0].0, player);
}

#[test]
fn explorer_entrypoints_fail_without_the_player_auth() {
    let (harness, f) = setup();
    let env = harness.env();
    let client = FogExplorerClient::new(env, harness.contract_id());
    let player = Address::generate(env);
    client.register_explorer(&player, &f.prior);

    // Stop mocking auths: from here only real signatures would authorize.
    env.set_auths(&[]);

    // A host auth error (Err(Err(_))), not a contract error, so the check runs
    // before any state is read.
    let stranger = Address::generate(env);
    assert!(matches!(
        client.try_register_explorer(&stranger, &f.prior),
        Err(Err(_))
    ));
    assert!(matches!(
        client.try_explore(
            &player,
            &f.map_root,
            &f.prior,
            &f.next,
            &0,
            &0,
            &1,
            &2,
            &f.proof
        ),
        Err(Err(_))
    ));
    assert_eq!(client.explorer_state(&player).explored_root, f.prior);
}
