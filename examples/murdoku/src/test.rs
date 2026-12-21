use crate::{
    auth::MAX_SESSION_DURATION, components::Clue, components::PuzzleMetadata, MoveResult,
    MurdokuContract, MurdokuContractClient,
};
use soroban_sdk::testutils::{Address as _, Ledger as _, MockAuth, MockAuthInvoke};
use soroban_sdk::{Address, Env, IntoVal, String, Symbol, Val, Vec};

/// Starting ledger timestamp used by session tests (Unix seconds).
const START_TIMESTAMP: u64 = 1_000_000;

fn make_valid_4x4_puzzle(env: &Env) -> (u32, Vec<String>, Vec<Clue>, Vec<u32>, PuzzleMetadata) {
    let grid_size = 4;
    let mut suspects = Vec::new(env);
    suspects.push_back(String::from_str(env, "Alice"));
    suspects.push_back(String::from_str(env, "Bob"));
    suspects.push_back(String::from_str(env, "Charlie"));
    suspects.push_back(String::from_str(env, "David"));

    let mut clues = Vec::new(env);
    clues.push_back(Clue {
        row: 0,
        col: 0,
        suspect_idx: 1,
    });

    let mut solution = Vec::new(env);
    let rows = [[1, 2, 3, 4], [2, 3, 4, 1], [3, 4, 1, 2], [4, 1, 2, 3]];
    for r in rows {
        for val in r {
            solution.push_back(val);
        }
    }

    let metadata = PuzzleMetadata {
        name: String::from_str(env, "Classic Case"),
        difficulty: String::from_str(env, "Easy"),
    };

    (grid_size, suspects, clues, solution, metadata)
}

/// Mock exactly one top-level authorization entry.
///
/// Calls `env.mock_auths`, which replaces any previous entries and disables
/// `mock_all_auths`. Each call to a contract entrypoint that requires auth
/// must be preceded by a matching `mock_auth`.
fn mock_auth(env: &Env, contract_id: &Address, address: &Address, fn_name: &str, args: Vec<Val>) {
    let invoke = MockAuthInvoke {
        contract: contract_id,
        fn_name,
        args,
        sub_invokes: &[],
    };
    env.mock_auths(&[MockAuth {
        address,
        invoke: &invoke,
    }]);
}

fn submit_puzzle_with_auth(
    env: &Env,
    client: &MurdokuContractClient<'_>,
    contract_id: &Address,
    creator: &Address,
) -> u32 {
    let (grid_size, suspects, clues, solution, metadata) = make_valid_4x4_puzzle(env);
    let args: Vec<Val> = (
        creator.clone(),
        grid_size,
        suspects.clone(),
        clues.clone(),
        solution.clone(),
        metadata.clone(),
    )
        .into_val(env);
    mock_auth(env, contract_id, creator, "submit_puzzle", args);
    client.submit_puzzle(creator, &grid_size, &suspects, &clues, &solution, &metadata)
}

fn start_game_with_auth(
    env: &Env,
    client: &MurdokuContractClient<'_>,
    contract_id: &Address,
    player: &Address,
    puzzle_id: u32,
) {
    let args: Vec<Val> = (player.clone(), puzzle_id).into_val(env);
    mock_auth(env, contract_id, player, "start_game", args);
    client.start_game(player, &puzzle_id);
}

fn authorize_session_with_auth(
    env: &Env,
    client: &MurdokuContractClient<'_>,
    contract_id: &Address,
    player: &Address,
    puzzle_id: u32,
    session_key: &Address,
    expires_at: u64,
    max_operations: u32,
) {
    let args: Vec<Val> = (
        player.clone(),
        puzzle_id,
        session_key.clone(),
        expires_at,
        max_operations,
    )
        .into_val(env);
    mock_auth(env, contract_id, player, "authorize_session", args);
    client.authorize_session(
        player,
        &puzzle_id,
        session_key,
        &expires_at,
        &max_operations,
    );
}

/// Build a puzzle and a started game using explicit `mock_auths` entries.
fn setup_game<'a>(env: &'a Env) -> (Address, Address, MurdokuContractClient<'a>) {
    env.ledger().set_timestamp(START_TIMESTAMP);
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(env, &contract_id);
    let creator = Address::generate(env);
    let player = Address::generate(env);
    let puzzle_id = submit_puzzle_with_auth(env, &client, &contract_id, &creator);
    start_game_with_auth(env, &client, &contract_id, &player, puzzle_id);
    (contract_id, player, client)
}

/// Arguments bound for a session-authorized `place_suspect` call.
fn place_session_args(
    env: &Env,
    player: &Address,
    puzzle_id: u32,
    x: u32,
    y: u32,
    suspect_idx: u32,
) -> Vec<Val> {
    (
        player.clone(),
        puzzle_id,
        Symbol::new(env, "place_suspect"),
        x,
        y,
        suspect_idx,
    )
        .into_val(env)
}

/// Arguments bound for a session-authorized `remove_suspect` call.
fn remove_session_args(env: &Env, player: &Address, puzzle_id: u32, x: u32, y: u32) -> Vec<Val> {
    (
        player.clone(),
        puzzle_id,
        Symbol::new(env, "remove_suspect"),
        x,
        y,
    )
        .into_val(env)
}

#[test]
fn test_initialization() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(&env, &contract_id);
    let creator = Address::generate(&env);
    let player = Address::generate(&env);

    let (grid_size, suspects, clues, solution, metadata) = make_valid_4x4_puzzle(&env);

    // Submitting a valid 4x4 puzzle stores it correctly and returns ID 1
    let id1 = client.submit_puzzle(
        &creator, &grid_size, &suspects, &clues, &solution, &metadata,
    );
    assert_eq!(id1, 1);

    // Submitting a second puzzle returns ID 2
    let id2 = client.submit_puzzle(
        &creator, &grid_size, &suspects, &clues, &solution, &metadata,
    );
    assert_eq!(id2, 2);

    // get_puzzle_count reflects the current count after each submission
    assert_eq!(client.get_puzzle_count(), 2);

    // A fresh player state returned by get_player_state after start_game has all cells zeroed
    client.start_game(&player, &1);
    let state = client.get_player_state(&player, &1);
    assert_eq!(state.solved, false);
    assert_eq!(state.grid.len(), 16);
    for cell in state.grid.iter() {
        assert_eq!(cell, 0);
    }
}

#[test]
fn test_puzzle_validation() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(&env, &contract_id);
    let creator = Address::generate(&env);
    let (grid_size, suspects, clues, solution, metadata) = make_valid_4x4_puzzle(&env);

    // submit_puzzle panics with InvalidGridSize when grid_size is 3 or 6
    assert!(client
        .try_submit_puzzle(&creator, &3, &suspects, &clues, &solution, &metadata)
        .is_err());
    assert!(client
        .try_submit_puzzle(&creator, &6, &suspects, &clues, &solution, &metadata)
        .is_err());

    // submit_puzzle panics when suspects length does not match grid_size
    let mut bad_suspects = suspects.clone();
    bad_suspects.pop_back();
    assert!(client
        .try_submit_puzzle(
            &creator,
            &grid_size,
            &bad_suspects,
            &clues,
            &solution,
            &metadata
        )
        .is_err());

    // submit_puzzle panics when a clue references an out-of-bounds coordinate
    let mut bad_clues = clues.clone();
    bad_clues.push_back(Clue {
        row: 4,
        col: 0,
        suspect_idx: 1,
    });
    assert!(client
        .try_submit_puzzle(&creator, &grid_size, &suspects, &bad_clues, &solution, &metadata)
        .is_err());

    // submit_puzzle panics when the clue list is empty
    let empty_clues = Vec::new(&env);
    assert!(client
        .try_submit_puzzle(
            &creator,
            &grid_size,
            &suspects,
            &empty_clues,
            &solution,
            &metadata
        )
        .is_err());
}

#[test]
fn test_happy_path_gameplay() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(&env, &contract_id);
    let creator = Address::generate(&env);
    let player = Address::generate(&env);

    let (grid_size, suspects, clues, solution, metadata) = make_valid_4x4_puzzle(&env);
    client.submit_puzzle(
        &creator, &grid_size, &suspects, &clues, &solution, &metadata,
    );
    client.start_game(&player, &1);

    // place_suspect returns MoveResult::Ok for valid moves
    let res = client.place_suspect(&player, &1, &0, &0, &1, &false);
    assert_eq!(res, MoveResult::Ok);

    // get_player_state reflects placement immediately
    let state = client.get_player_state(&player, &1);
    assert_eq!(state.grid.get(0).unwrap(), 1);
}

#[test]
fn test_invalid_moves() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(&env, &contract_id);
    let creator = Address::generate(&env);
    let player = Address::generate(&env);

    let (grid_size, suspects, clues, solution, metadata) = make_valid_4x4_puzzle(&env);
    client.submit_puzzle(
        &creator, &grid_size, &suspects, &clues, &solution, &metadata,
    );
    client.start_game(&player, &1);

    // place_suspect returns MoveResult::InvalidCoordinates for out-of-bounds
    assert_eq!(
        client.place_suspect(&player, &1, &4, &0, &1, &false),
        MoveResult::InvalidCoordinates
    );

    // remove_suspect returns Ok when target is empty (simplified logic)
    assert_eq!(
        client.remove_suspect(&player, &1, &0, &0, &false),
        MoveResult::Ok
    );
}

#[test]
fn test_authorization_logic() {
    let env = Env::default();
    let (contract_id, player, client) = setup_game(&env);
    let intruder = Address::generate(&env);

    // No auth entries: neither the intruder's player path nor the session path works.
    env.mock_auths(&[]);
    assert!(client
        .try_place_suspect(&intruder, &1, &0, &0, &1, &false)
        .is_err());
    assert!(client
        .try_place_suspect(&intruder, &1, &0, &0, &1, &true)
        .is_err());

    // The player can still authorize a session and revoke it.
    let session_key = Address::generate(&env);
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        1,
        &session_key,
        START_TIMESTAMP + 600,
        10,
    );
    let args: Vec<Val> = (player.clone(), 1u32).into_val(&env);
    mock_auth(&env, &contract_id, &player, "revoke_session", args);
    client.revoke_session(&player, &1);
}

#[test]
fn test_rule_invariants() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(&env, &contract_id);
    let creator = Address::generate(&env);

    let (grid_size, suspects, clues, solution, metadata) = make_valid_4x4_puzzle(&env);
    client.submit_puzzle(
        &creator, &grid_size, &suspects, &clues, &solution, &metadata,
    );

    // total_solvers starts at zero and never decrements
    let state = client.get_player_state(&Address::generate(&env), &1);
    assert_eq!(state.total_solvers, 0);

    // A deactivated puzzle rejects new start_game calls
    client.deactivate_puzzle(&creator, &1);
    let result = client.try_start_game(&Address::generate(&env), &1);
    assert!(result.is_err());
}

#[test]
fn test_cougr_integration() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(&env, &contract_id);
    let creator = Address::generate(&env);

    let (grid_size, suspects, clues, mut bad_solution, metadata) = make_valid_4x4_puzzle(&env);
    // Corrupt solution for Latin square (duplicate in row)
    bad_solution.set(1, 1);

    // GameApp runs PuzzleValidationSystem during submit_puzzle and halts on bad solution
    let result = client.try_submit_puzzle(
        &creator,
        &grid_size,
        &suspects,
        &clues,
        &bad_solution,
        &metadata,
    );
    assert!(result.is_err());
}

// ──────────────────────────────────────────────
// Session key authorization tests (explicit mock_auths, no mock_all_auths)
// ──────────────────────────────────────────────

#[test]
fn test_session_authorized_move_succeeds_without_player_auth() {
    let env = Env::default();
    let (contract_id, player, client) = setup_game(&env);
    let session_key = Address::generate(&env);
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        1,
        &session_key,
        START_TIMESTAMP + 3_600,
        10,
    );

    // Only the session key authorizes the call; the player address has no auth entry.
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, 1, 0, 0, 1),
    );
    let res = client.place_suspect(&player, &1, &0, &0, &1, &true);
    assert_eq!(res, MoveResult::Ok);

    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "remove_suspect",
        remove_session_args(&env, &player, 1, 0, 0),
    );
    let res = client.remove_suspect(&player, &1, &0, &0, &true);
    assert_eq!(res, MoveResult::Ok);

    let state = client.get_player_state(&player, &1);
    assert_eq!(state.grid.get(0).unwrap(), 1);
}

#[test]
fn test_active_session_without_any_auth_fails() {
    let env = Env::default();
    let (contract_id, player, client) = setup_game(&env);
    let session_key = Address::generate(&env);
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        1,
        &session_key,
        START_TIMESTAMP + 3_600,
        10,
    );

    // Active session exists, but neither session key auth nor player auth is supplied.
    env.mock_auths(&[]);
    assert!(client
        .try_place_suspect(&player, &1, &0, &0, &1, &true)
        .is_err());
    env.mock_auths(&[]);
    assert!(client
        .try_place_suspect(&player, &1, &0, &0, &1, &false)
        .is_err());
}

#[test]
fn test_session_auth_is_bound_to_call_arguments() {
    let env = Env::default();
    let (contract_id, player, client) = setup_game(&env);
    let session_key = Address::generate(&env);
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        1,
        &session_key,
        START_TIMESTAMP + 3_600,
        10,
    );

    // Authorization bound to a different move fails.
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, 1, 0, 0, 1),
    );
    assert!(client
        .try_place_suspect(&player, &1, &0, &1, &2, &true)
        .is_err());

    // Authorization bound to a different puzzle fails.
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, 2, 0, 0, 1),
    );
    assert!(client
        .try_place_suspect(&player, &1, &0, &0, &1, &true)
        .is_err());

    // Authorization bound to a different player fails.
    let other_player = Address::generate(&env);
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &other_player, 1, 0, 0, 1),
    );
    assert!(client
        .try_place_suspect(&player, &1, &0, &0, &1, &true)
        .is_err());

    // Authorization bound to a different action fails.
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "remove_suspect",
        remove_session_args(&env, &player, 1, 0, 0),
    );
    assert!(client
        .try_place_suspect(&player, &1, &0, &0, &1, &true)
        .is_err());

    // Matching authorization succeeds after the failed attempts.
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, 1, 0, 0, 1),
    );
    assert_eq!(
        client.place_suspect(&player, &1, &0, &0, &1, &true),
        MoveResult::Ok
    );
}

#[test]
fn test_expired_session_refused_but_player_auth_works() {
    let env = Env::default();
    let (contract_id, player, client) = setup_game(&env);
    let session_key = Address::generate(&env);
    let expires_at = START_TIMESTAMP + 100;
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        1,
        &session_key,
        expires_at,
        10,
    );

    // At the expiry timestamp the session is no longer valid.
    env.ledger().set_timestamp(expires_at);
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, 1, 0, 0, 1),
    );
    assert!(client
        .try_place_suspect(&player, &1, &0, &0, &1, &true)
        .is_err());

    // The player's own authorization still works after expiry.
    let args: Vec<Val> = (player.clone(), 1u32, 0u32, 0u32, 1u32, false).into_val(&env);
    mock_auth(&env, &contract_id, &player, "place_suspect", args);
    assert_eq!(
        client.place_suspect(&player, &1, &0, &0, &1, &false),
        MoveResult::Ok
    );
}

#[test]
fn test_session_expiry_uses_ledger_timestamps() {
    let env = Env::default();
    let contract_id = env.register(MurdokuContract, ());
    let client = MurdokuContractClient::new(&env, &contract_id);
    let creator = Address::generate(&env);
    let player = Address::generate(&env);
    let puzzle_id = submit_puzzle_with_auth(&env, &client, &contract_id, &creator);
    start_game_with_auth(&env, &client, &contract_id, &player, puzzle_id);
    let session_key = Address::generate(&env);

    // Use a realistic Unix timestamp, far above ledger sequence numbers.
    let now = 1_700_000_000u64;
    env.ledger().set_timestamp(now);

    // An expiry smaller than the timestamp (like a ledger sequence) is rejected.
    let args: Vec<Val> = (
        player.clone(),
        puzzle_id,
        session_key.clone(),
        5_000u64,
        10u32,
    )
        .into_val(&env);
    mock_auth(&env, &contract_id, &player, "authorize_session", args);
    assert!(client
        .try_authorize_session(&player, &puzzle_id, &session_key, &5_000u64, &10u32)
        .is_err());

    // Expiry equal to the current timestamp is rejected (not in the future).
    let args: Vec<Val> =
        (player.clone(), puzzle_id, session_key.clone(), now, 10u32).into_val(&env);
    mock_auth(&env, &contract_id, &player, "authorize_session", args);
    assert!(client
        .try_authorize_session(&player, &puzzle_id, &session_key, &now, &10u32)
        .is_err());

    // Expiry beyond the 24 hour maximum is rejected.
    let too_far = now + MAX_SESSION_DURATION + 1;
    let args: Vec<Val> = (
        player.clone(),
        puzzle_id,
        session_key.clone(),
        too_far,
        10u32,
    )
        .into_val(&env);
    mock_auth(&env, &contract_id, &player, "authorize_session", args);
    assert!(client
        .try_authorize_session(&player, &puzzle_id, &session_key, &too_far, &10u32)
        .is_err());

    // Expiry exactly at the maximum duration is accepted.
    let expires_at = now + MAX_SESSION_DURATION;
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        puzzle_id,
        &session_key,
        expires_at,
        10,
    );

    // The session works at the last second before expiry.
    env.ledger().set_timestamp(expires_at - 1);
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, puzzle_id, 0, 0, 1),
    );
    assert_eq!(
        client.place_suspect(&player, &puzzle_id, &0, &0, &1, &true),
        MoveResult::Ok
    );

    // The session is refused at the expiry timestamp.
    env.ledger().set_timestamp(expires_at);
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, puzzle_id, 0, 1, 2),
    );
    assert!(client
        .try_place_suspect(&player, &puzzle_id, &0, &1, &2, &true)
        .is_err());
}

#[test]
fn test_session_operation_limit_enforced() {
    let env = Env::default();
    let (contract_id, player, client) = setup_game(&env);
    let session_key = Address::generate(&env);
    let max_operations = 3u32;
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        1,
        &session_key,
        START_TIMESTAMP + 3_600,
        max_operations,
    );

    // The first max_operations moves succeed.
    for y in 0..max_operations {
        mock_auth(
            &env,
            &contract_id,
            &session_key,
            "place_suspect",
            place_session_args(&env, &player, 1, 0, y, y + 1),
        );
        assert_eq!(
            client.place_suspect(&player, &1, &0, &y, &(y + 1), &true),
            MoveResult::Ok
        );
    }

    // The max_operations + 1 move fails.
    let y = max_operations;
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, 1, 0, y, y + 1),
    );
    assert!(client
        .try_place_suspect(&player, &1, &0, &y, &(y + 1), &true)
        .is_err());
}

#[test]
fn test_revoked_session_refused_but_player_auth_works() {
    let env = Env::default();
    let (contract_id, player, client) = setup_game(&env);
    let session_key = Address::generate(&env);
    authorize_session_with_auth(
        &env,
        &client,
        &contract_id,
        &player,
        1,
        &session_key,
        START_TIMESTAMP + 3_600,
        10,
    );

    // Revoking requires the player's authorization.
    let args: Vec<Val> = (player.clone(), 1u32).into_val(&env);
    mock_auth(&env, &contract_id, &player, "revoke_session", args);
    client.revoke_session(&player, &1);

    // The session path is refused after revocation, even with a matching entry.
    mock_auth(
        &env,
        &contract_id,
        &session_key,
        "place_suspect",
        place_session_args(&env, &player, 1, 0, 0, 1),
    );
    assert!(client
        .try_place_suspect(&player, &1, &0, &0, &1, &true)
        .is_err());

    // The player's own authorization still works.
    let args: Vec<Val> = (player.clone(), 1u32, 0u32, 0u32, 1u32, false).into_val(&env);
    mock_auth(&env, &contract_id, &player, "place_suspect", args);
    assert_eq!(
        client.place_suspect(&player, &1, &0, &0, &1, &false),
        MoveResult::Ok
    );
}
