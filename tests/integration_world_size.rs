//! Encoded size measurement and the checked instance-storage save for
//! `SimpleWorld`.
//!
//! Instance storage needs a contract context, so most tests run inside
//! `env.as_contract()` or through a registered contract. `Env::default()`
//! enforces a snapshot of the mainnet resource limits on contract invocations,
//! including the 65536-byte cap on a contract data entry, which lets these
//! tests check the guard against the real host behavior.

use cougr_core::game::SorobanGame;
use cougr_core::{impl_soroban_game, CougrError, SimpleWorld};
use soroban_sdk::xdr::ToXdr;
use soroban_sdk::{contract, contractimpl, symbol_short, Bytes, Env, Symbol};

/// `max_contract_data_entry_size_bytes` in the SDK's mainnet snapshot.
const ENTRY_LIMIT: u32 = 65_536;

/// Bytes the instance ledger entry adds around the world when the world is
/// the only instance key, stored under `"world"`.
const INSTANCE_OVERHEAD: u32 = 124;

const COMPONENT_NAMES: [&str; 5] = ["position", "velocity", "health", "attack", "defense"];

/// Spawn `count` entities, each with the first `components` table components,
/// every component holding an 8-byte payload (the size of a serialized
/// `Position`).
fn spawn_entities(env: &Env, world: &mut SimpleWorld, count: u32, components: usize) {
    for _ in 0..count {
        let entity = world.spawn_entity();
        for name in COMPONENT_NAMES.iter().take(components) {
            world.add_component(
                entity,
                Symbol::new(env, name),
                Bytes::from_array(env, &[7; 8]),
            );
        }
    }
}

#[contract]
pub struct SizedGame;

impl_soroban_game!(SizedGame, "world");

#[contractimpl]
impl SizedGame {
    pub fn save_unchecked(env: Env, count: u32) {
        let mut world = SimpleWorld::new(&env);
        spawn_entities(&env, &mut world, count, 1);
        SizedGame::save_world(&env, &world);
    }

    pub fn save_checked(env: Env, count: u32, max_bytes: u32) -> Result<u32, CougrError> {
        let mut world = SimpleWorld::new(&env);
        spawn_entities(&env, &mut world, count, 1);
        SizedGame::try_save_world(&env, &world, max_bytes)
    }
}

#[test]
fn test_encoded_size_matches_xdr_length() {
    let env = Env::default();
    let mut world = SimpleWorld::new(&env);
    spawn_entities(&env, &mut world, 3, 2);

    assert_eq!(world.encoded_size(), world.clone().to_xdr(&env).len());
}

#[test]
fn test_encoded_size_grows_with_entities() {
    let env = Env::default();
    let mut world = SimpleWorld::new(&env);
    let empty = world.encoded_size();

    spawn_entities(&env, &mut world, 1, 1);
    let one = world.encoded_size();
    spawn_entities(&env, &mut world, 1, 1);
    let two = world.encoded_size();

    assert!(empty < one);
    assert!(one < two);
}

#[test]
fn test_try_save_within_limit_persists_world() {
    let env = Env::default();
    let contract_id = env.register(SizedGame, ());
    let key = symbol_short!("WORLD");

    env.as_contract(&contract_id, || {
        let mut world = SimpleWorld::new(&env);
        spawn_entities(&env, &mut world, 4, 2);

        let written = world.try_save_to_instance(&env, &key, ENTRY_LIMIT);
        assert_eq!(written, Ok(world.encoded_size()));

        let loaded = SimpleWorld::load_from_instance(&env, &key);
        assert_eq!(loaded.next_entity_id(), world.next_entity_id());
        assert_eq!(loaded.encoded_size(), world.encoded_size());
    });
}

#[test]
fn test_try_save_accepts_limit_equal_to_size() {
    let env = Env::default();
    let contract_id = env.register(SizedGame, ());
    let key = symbol_short!("WORLD");

    env.as_contract(&contract_id, || {
        let mut world = SimpleWorld::new(&env);
        spawn_entities(&env, &mut world, 2, 1);
        let size = world.encoded_size();

        assert_eq!(world.try_save_to_instance(&env, &key, size), Ok(size));
        assert_eq!(
            world.try_save_to_instance(&env, &key, size - 1),
            Err(CougrError::WorldTooLarge)
        );
    });
}

#[test]
fn test_try_save_over_limit_leaves_stored_world_untouched() {
    let env = Env::default();
    let contract_id = env.register(SizedGame, ());
    let key = symbol_short!("WORLD");

    env.as_contract(&contract_id, || {
        let mut world = SimpleWorld::new(&env);
        spawn_entities(&env, &mut world, 1, 1);
        world.save_to_instance(&env, &key);
        let saved_size = world.encoded_size();

        spawn_entities(&env, &mut world, 10, 3);
        let result = world.try_save_to_instance(&env, &key, saved_size);
        assert_eq!(result, Err(CougrError::WorldTooLarge));

        let stored = SimpleWorld::load_from_instance(&env, &key);
        assert_eq!(stored.encoded_size(), saved_size);
        assert_eq!(stored.next_entity_id(), 2);
    });
}

#[test]
fn test_try_save_world_uses_game_key() {
    let env = Env::default();
    let contract_id = env.register(SizedGame, ());

    env.as_contract(&contract_id, || {
        let mut world = SizedGame::load_world(&env);
        let entity = world.spawn_entity();
        world.add_component(entity, symbol_short!("position"), Bytes::new(&env));

        assert!(SizedGame::try_save_world(&env, &world, ENTRY_LIMIT).is_ok());
        assert!(SizedGame::load_world(&env).has_component(entity, &symbol_short!("position")));
    });
}

#[test]
#[should_panic(expected = "ExceededLimit")]
fn test_unchecked_save_past_entry_limit_fails_in_host() {
    let env = Env::default();
    let client = SizedGameClient::new(&env, &env.register(SizedGame, ()));

    // 627 one-component entities push the instance entry just past 65536 bytes.
    client.save_unchecked(&627);
}

#[test]
fn test_checked_save_rejects_world_the_host_would_reject() {
    let env = Env::default();
    let client = SizedGameClient::new(&env, &env.register(SizedGame, ()));
    let max_bytes = ENTRY_LIMIT - INSTANCE_OVERHEAD;

    // 626 entities is the largest world the host accepts; 627 is rejected by
    // the guard with a contract error instead of a host error.
    assert!(client.try_save_checked(&626, &max_bytes).is_ok());
    assert_eq!(
        client.try_save_checked(&627, &max_bytes),
        Err(Ok(CougrError::WorldTooLarge))
    );
}

/// Grows a world one entity at a time and returns the first entity count whose
/// encoded size exceeds `limit`, with the size just before and at that point.
fn first_entity_over(limit: u32, components: usize) -> (u32, u32, u32) {
    let env = Env::default();
    env.cost_estimate().budget().reset_unlimited();
    let mut world = SimpleWorld::new(&env);
    let mut previous = world.encoded_size();
    let mut entities = 0;
    loop {
        spawn_entities(&env, &mut world, 1, components);
        entities += 1;
        let size = world.encoded_size();
        if size > limit {
            return (entities, previous, size);
        }
        previous = size;
    }
}

/// Source of the table in docs/PERFORMANCE.md (Instance Storage Size). Update
/// the table when these numbers change.
#[test]
fn test_world_growth_crossing_points() {
    let expected = [(1, 628, 626), (3, 240, 238), (5, 148, 147)];
    for (components, crosses_at, host_max) in expected {
        let (entities, before, after) = first_entity_over(ENTRY_LIMIT, components);
        let (host_entities, _, _) = first_entity_over(ENTRY_LIMIT - INSTANCE_OVERHEAD, components);
        println!(
            "{components} component(s): world exceeds {ENTRY_LIMIT} bytes at entity {entities} \
             ({before} -> {after} bytes); largest world the host accepts: {} entities",
            host_entities - 1
        );
        assert_eq!(entities, crosses_at);
        assert_eq!(host_entities - 1, host_max);
    }
}
