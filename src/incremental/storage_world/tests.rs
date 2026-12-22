use super::StorageWorld;
use crate::error::CougrError;
use crate::simple_world::SimpleWorld;
use soroban_sdk::testutils::storage::Persistent as _;
use soroban_sdk::xdr::ToXdr;
use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short, Bytes, Env, Map, Symbol, Val,
};

#[contracttype]
#[derive(Clone)]
struct LegacyWorldMetadata {
    next_entity_id: u32,
    version: u64,
    entity_count: u32,
    entity_ids: soroban_sdk::Vec<u32>,
}

fn changed_storage_entries(env: &Env, before: &Map<Val, Val>, after: &Map<Val, Val>) -> u32 {
    let mut changed = 0;
    for (key, value) in before.iter() {
        if after.get(key).map(|updated| updated.to_xdr(env)) != Some(value.to_xdr(env)) {
            changed += 1;
        }
    }
    for (key, _) in after.iter() {
        if !before.contains_key(key) {
            changed += 1;
        }
    }
    changed
}

// Dummy contract for persistent storage context
#[contract]
pub struct TestContract;

#[contractimpl]
impl TestContract {}

#[test]
fn test_load_fresh_metadata() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let world = StorageWorld::load_metadata(&env).unwrap();
        assert_eq!(world.next_entity_id(), 1);
        assert_eq!(world.version(), 0);
        assert_eq!(world.entity_count(), 0);
    });
}

#[test]
fn test_spawn_entity() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let e1 = world.spawn_entity(&env);
        let e2 = world.spawn_entity(&env);
        assert_eq!(e1, 1);
        assert_eq!(e2, 2);
        assert_eq!(world.entity_count(), 2);
        assert_eq!(world.next_entity_id(), 3);
    });
}

#[test]
fn test_add_and_get_component() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let eid = world.spawn_entity(&env);

        let data = Bytes::from_array(&env, &[1, 2, 3, 4]);
        world
            .add_component(&env, eid, symbol_short!("pos"), data.clone())
            .unwrap();

        assert!(world.has_component(eid, &symbol_short!("pos")));
        assert_eq!(world.get_component(eid, &symbol_short!("pos")), Some(data));
        assert!(!world.has_component(eid, &symbol_short!("vel")));
    });
}

#[test]
fn test_remove_component() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let eid = world.spawn_entity(&env);

        let data = Bytes::from_array(&env, &[1]);
        world
            .add_component(&env, eid, symbol_short!("pos"), data)
            .unwrap();

        assert!(world.remove_component(eid, &symbol_short!("pos")));
        assert!(!world.has_component(eid, &symbol_short!("pos")));
        assert!(!world.remove_component(eid, &symbol_short!("pos")));
    });
}

#[test]
fn test_despawn_entity() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let eid = world.spawn_entity(&env);

        let data = Bytes::from_array(&env, &[1]);
        world
            .add_component(&env, eid, symbol_short!("pos"), data.clone())
            .unwrap();
        world
            .add_component(&env, eid, symbol_short!("vel"), data)
            .unwrap();

        assert!(world.despawn_entity(&env, eid));
        assert!(!world.has_component(eid, &symbol_short!("pos")));
        assert!(!world.has_component(eid, &symbol_short!("vel")));
        assert_eq!(world.entity_count(), 0);
    });
}

#[test]
fn test_flush_and_reload() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            let eid = world.spawn_entity(&env);
            let data = Bytes::from_array(&env, &[42, 43]);
            world
                .add_component(&env, eid, symbol_short!("pos"), data)
                .unwrap();
            world.flush(&env);
        }

        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            assert_eq!(world.next_entity_id(), 2);
            assert_eq!(world.entity_count(), 1);

            world.load_entity(&env, 1).unwrap();
            assert!(world.has_component(1, &symbol_short!("pos")));
            let data = world.get_component(1, &symbol_short!("pos")).unwrap();
            assert_eq!(data, Bytes::from_array(&env, &[42, 43]));
        }
    });
}

#[test]
fn test_flush_despawn_removes_storage() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            let eid = world.spawn_entity(&env);
            let data = Bytes::from_array(&env, &[1]);
            world
                .add_component(&env, eid, symbol_short!("pos"), data)
                .unwrap();
            world.flush(&env);
        }

        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            world.load_entity(&env, 1).unwrap();
            assert!(world.despawn_entity(&env, 1));
            world.flush(&env);
        }

        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            assert_eq!(world.entity_count(), 0);
            let result = world.load_entity(&env, 1);
            assert_eq!(result, Err(CougrError::EntityNotFound));
        }
    });
}

#[test]
fn test_incremental_update() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            let e1 = world.spawn_entity(&env);
            let e2 = world.spawn_entity(&env);
            world
                .add_component(
                    &env,
                    e1,
                    symbol_short!("pos"),
                    Bytes::from_array(&env, &[10]),
                )
                .unwrap();
            world
                .add_component(
                    &env,
                    e2,
                    symbol_short!("pos"),
                    Bytes::from_array(&env, &[20]),
                )
                .unwrap();
            world.flush(&env);
        }

        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            world.load_entity(&env, 1).unwrap();
            world
                .add_component(
                    &env,
                    1,
                    symbol_short!("pos"),
                    Bytes::from_array(&env, &[99]),
                )
                .unwrap();
            world.flush(&env);
        }

        {
            let mut world = StorageWorld::load_metadata(&env).unwrap();
            world.load_entity(&env, 1).unwrap();
            world.load_entity(&env, 2).unwrap();

            assert_eq!(
                world.get_component(1, &symbol_short!("pos")),
                Some(Bytes::from_array(&env, &[99]))
            );
            assert_eq!(
                world.get_component(2, &symbol_short!("pos")),
                Some(Bytes::from_array(&env, &[20]))
            );
        }
    });
}

#[test]
fn test_add_to_unloaded_entity_preserves_component_list() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let existing = world.spawn_entity(&env);
        let empty = world.spawn_entity(&env);
        world
            .add_component(&env, existing, symbol_short!("pos"), bytes(&env, 1))
            .unwrap();
        world
            .add_component(&env, existing, symbol_short!("vel"), bytes(&env, 2))
            .unwrap();
        world.flush(&env);
        assert_eq!(empty, 2);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world
            .add_component(&env, 1, symbol_short!("health"), bytes(&env, 3))
            .unwrap();
        world
            .add_component(&env, 2, symbol_short!("marker"), bytes(&env, 4))
            .unwrap();
        world.flush(&env);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entities(&env, &[1, 2]).unwrap();
        assert!(world.has_component(1, &symbol_short!("pos")));
        assert!(world.has_component(1, &symbol_short!("vel")));
        assert!(world.has_component(1, &symbol_short!("health")));
        assert!(world.has_component(2, &symbol_short!("marker")));
    });
}

#[test]
fn test_remove_component_flush_deletes_storage_entry() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let entity_id = world.spawn_entity(&env);
        world
            .add_component(&env, entity_id, symbol_short!("pos"), bytes(&env, 1))
            .unwrap();
        world.flush(&env);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entity(&env, 1).unwrap();
        assert!(world.remove_component(1, &symbol_short!("pos")));
        world.flush(&env);

        let component_key = (Symbol::new(&env, "cougr_cmp"), 1u32, symbol_short!("pos"));
        assert!(!env.storage().persistent().has(&component_key));
    });
}

#[test]
fn test_remove_then_readd_component_preserves_storage_entry() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let entity_id = world.spawn_entity(&env);
        world
            .add_component(&env, entity_id, symbol_short!("pos"), bytes(&env, 1))
            .unwrap();
        world.flush(&env);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entity(&env, 1).unwrap();
        assert!(world.remove_component(1, &symbol_short!("pos")));
        world
            .add_component(&env, 1, symbol_short!("pos"), bytes(&env, 2))
            .unwrap();
        world.flush(&env);

        let component_key = (Symbol::new(&env, "cougr_cmp"), 1u32, symbol_short!("pos"));
        assert!(env.storage().persistent().has(&component_key));
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entity(&env, 1).unwrap();
        assert_eq!(
            world.get_component(1, &symbol_short!("pos")),
            Some(bytes(&env, 2))
        );
    });
}

#[test]
fn test_add_component_rejects_unknown_and_despawned_entities() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let version = world.version();
        let count = world.entity_count();
        assert_eq!(
            world.add_component(&env, 1, symbol_short!("pos"), bytes(&env, 1)),
            Err(CougrError::EntityNotFound)
        );
        assert_eq!(world.version(), version);
        assert_eq!(world.entity_count(), count);

        let entity_id = world.spawn_entity(&env);
        world.flush(&env);
        assert_eq!(entity_id, 1);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        assert!(world.despawn_entity(&env, 1));
        world.flush(&env);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let version = world.version();
        let count = world.entity_count();
        assert_eq!(
            world.add_component(&env, 1, symbol_short!("pos"), bytes(&env, 1)),
            Err(CougrError::EntityNotFound)
        );
        assert_eq!(world.version(), version);
        assert_eq!(world.entity_count(), count);
    });
}

#[test]
fn test_add_component_rejects_entity_despawned_in_same_invocation() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let entity_id = world.spawn_entity(&env);
        world
            .add_component(&env, entity_id, symbol_short!("pos"), bytes(&env, 1))
            .unwrap();
        world.flush(&env);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entity(&env, 1).unwrap();
        assert!(world.despawn_entity(&env, 1));
        let version = world.version();
        let count = world.entity_count();
        assert_eq!(
            world.add_component(&env, 1, symbol_short!("vel"), bytes(&env, 2)),
            Err(CougrError::EntityNotFound)
        );
        assert_eq!(world.version(), version);
        assert_eq!(world.entity_count(), count);
        world.flush(&env);

        let component_key = (Symbol::new(&env, "cougr_cmp"), 1u32, symbol_short!("pos"));
        assert!(!env.storage().persistent().has(&component_key));
    });
}

#[test]
fn test_despawn_invalid_or_twice_does_not_change_metadata() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        assert!(!world.despawn_entity(&env, 1));
        assert_eq!(world.entity_count(), 0);
        assert_eq!(world.version(), 0);

        let entity_id = world.spawn_entity(&env);
        world.flush(&env);
        assert!(world.despawn_entity(&env, entity_id));
        let version = world.version();
        let count = world.entity_count();
        assert!(!world.despawn_entity(&env, entity_id));
        assert_eq!(world.entity_count(), count);
        assert_eq!(world.version(), version);
    });
}

#[test]
fn test_version_tracking() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        assert_eq!(world.version(), 0);

        let eid = world.spawn_entity(&env);
        world
            .add_component(
                &env,
                eid,
                symbol_short!("pos"),
                Bytes::from_array(&env, &[1]),
            )
            .unwrap();
        let v1 = world.version();
        assert!(v1 > 0);

        world.remove_component(eid, &symbol_short!("pos"));
        assert!(world.version() > v1);
    });
}

#[test]
fn test_to_simple_world() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let e1 = world.spawn_entity(&env);
        let e2 = world.spawn_entity(&env);
        world
            .add_component(
                &env,
                e1,
                symbol_short!("pos"),
                Bytes::from_array(&env, &[1, 2]),
            )
            .unwrap();
        world
            .add_component(
                &env,
                e2,
                symbol_short!("vel"),
                Bytes::from_array(&env, &[3, 4]),
            )
            .unwrap();

        let simple = world.to_simple_world(&env);
        assert!(simple.has_component(e1, &symbol_short!("pos")));
        assert!(simple.has_component(e2, &symbol_short!("vel")));
        assert!(!simple.has_component(e1, &symbol_short!("vel")));
    });
}

#[test]
fn test_from_simple_world() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut simple = SimpleWorld::new(&env);
        let e1 = simple.spawn_entity();
        let e2 = simple.spawn_entity();
        simple.add_component(e1, symbol_short!("pos"), Bytes::from_array(&env, &[10, 20]));
        simple.add_component(e2, symbol_short!("vel"), Bytes::from_array(&env, &[30, 40]));

        let mut storage = StorageWorld::from_simple_world(&simple, &env);
        assert_eq!(storage.entity_count(), 2);
        assert!(storage.has_component(e1, &symbol_short!("pos")));
        assert!(storage.has_component(e2, &symbol_short!("vel")));

        storage.flush(&env);

        let mut reloaded = StorageWorld::load_metadata(&env).unwrap();
        reloaded.load_entity(&env, e1).unwrap();
        reloaded.load_entity(&env, e2).unwrap();
        assert_eq!(
            reloaded.get_component(e1, &symbol_short!("pos")),
            Some(Bytes::from_array(&env, &[10, 20]))
        );
        assert_eq!(
            reloaded.get_component(e2, &symbol_short!("vel")),
            Some(Bytes::from_array(&env, &[30, 40]))
        );
    });
}

#[test]
fn test_no_flush_when_clean() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.flush(&env);
        assert_eq!(world.version(), 0);
    });
}

#[test]
fn test_namespaces_isolate_storage_worlds() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let namespace_a = symbol_short!("world_a");
        let namespace_b = symbol_short!("world_b");
        let mut world_a =
            StorageWorld::load_metadata_with_namespace(&env, namespace_a.clone()).unwrap();
        let mut world_b =
            StorageWorld::load_metadata_with_namespace(&env, namespace_b.clone()).unwrap();
        let entity_a = world_a.spawn_entity(&env);
        let entity_a_second = world_a.spawn_entity(&env);
        let entity_b = world_b.spawn_entity(&env);

        world_a
            .add_component(
                &env,
                entity_a,
                symbol_short!("pos"),
                Bytes::from_array(&env, &[1]),
            )
            .unwrap();
        world_b
            .add_component(
                &env,
                entity_b,
                symbol_short!("pos"),
                Bytes::from_array(&env, &[2]),
            )
            .unwrap();
        world_a.flush(&env);
        world_b.flush(&env);

        let mut reloaded_a = StorageWorld::load_metadata_with_namespace(&env, namespace_a).unwrap();
        let mut reloaded_b = StorageWorld::load_metadata_with_namespace(&env, namespace_b).unwrap();
        reloaded_a.load_entity(&env, entity_a).unwrap();
        reloaded_a.load_entity(&env, entity_a_second).unwrap();
        reloaded_b.load_entity(&env, entity_b).unwrap();

        assert!(reloaded_a.has_component(entity_a, &symbol_short!("pos")));
        assert_eq!(
            reloaded_a.get_component(entity_a, &symbol_short!("pos")),
            Some(Bytes::from_array(&env, &[1]))
        );
        assert_eq!(
            reloaded_b.get_component(entity_b, &symbol_short!("pos")),
            Some(Bytes::from_array(&env, &[2]))
        );
        assert_eq!(reloaded_a.entity_ids_page(&env, 0).unwrap().len(), 2);
        assert_eq!(reloaded_b.entity_ids_page(&env, 0).unwrap().len(), 1);
        assert_eq!(
            reloaded_b.load_entity(&env, entity_a_second),
            Err(CougrError::EntityNotFound)
        );
    });
}

#[test]
fn test_default_namespace_preserves_existing_keys() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let entity_id = world.spawn_entity(&env);
        world
            .add_component(
                &env,
                entity_id,
                symbol_short!("pos"),
                Bytes::from_array(&env, &[1]),
            )
            .unwrap();
        world.flush(&env);

        let metadata_key = Symbol::new(&env, "cougr_meta");
        let entity_key = (Symbol::new(&env, "cougr_ent"), entity_id);
        let component_key = (
            Symbol::new(&env, "cougr_cmp"),
            entity_id,
            symbol_short!("pos"),
        );
        let bucket_key = (Symbol::new(&env, "cougr_idx"), 0u32);
        assert!(env.storage().persistent().has(&metadata_key));
        assert!(env.storage().persistent().has(&entity_key));
        assert!(env.storage().persistent().has(&component_key));
        assert!(env.storage().persistent().has(&bucket_key));
    });
}

#[test]
fn test_legacy_metadata_returns_layout_error() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let key = Symbol::new(&env, "cougr_meta");
        env.storage().persistent().set(
            &key,
            &LegacyWorldMetadata {
                next_entity_id: 42,
                version: 7,
                entity_count: 1,
                entity_ids: soroban_sdk::vec![&env, 41],
            },
        );

        assert!(matches!(
            StorageWorld::load_metadata(&env),
            Err(CougrError::StorageLayoutMismatch)
        ));
    });
}

#[test]
fn test_spawn_and_despawn_flush_write_bounded_entries() {
    const ENTITY_COUNT: usize = 130;

    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let mut entity_ids = alloc::vec::Vec::new();

        for _ in 0..ENTITY_COUNT {
            entity_ids.push(world.spawn_entity(&env));
        }
        world.flush(&env);

        assert_eq!(world.entity_ids_page(&env, 0).unwrap().len(), 64);
        assert_eq!(world.entity_ids_page(&env, 1).unwrap().len(), 64);
        assert_eq!(world.entity_ids_page(&env, 2).unwrap().len(), 2);

        let before_spawn = env.storage().persistent().all();
        let additional_entity = world.spawn_entity(&env);
        world.flush(&env);
        let after_spawn = env.storage().persistent().all();
        assert!(
            changed_storage_entries(&env, &before_spawn, &after_spawn) <= 3,
            "spawning one entity changed more than three storage entries"
        );

        let before_despawn = env.storage().persistent().all();
        world.despawn_entity(&env, additional_entity);
        world.flush(&env);
        let after_despawn = env.storage().persistent().all();
        assert!(
            changed_storage_entries(&env, &before_despawn, &after_despawn) <= 3,
            "despawning one entity changed more than three storage entries"
        );

        for entity_id in entity_ids {
            world.despawn_entity(&env, entity_id);
        }
        world.flush(&env);

        assert_eq!(world.entity_count(), 0);
        assert!(world.entity_ids_page(&env, 0).unwrap().is_empty());
        assert!(world.entity_ids_page(&env, 1).unwrap().is_empty());
        assert!(world.entity_ids_page(&env, 2).unwrap().is_empty());
        assert!(!env
            .storage()
            .persistent()
            .has(&(Symbol::new(&env, "cougr_idx"), 0u32)));
    });
}

fn bytes(env: &Env, value: u8) -> Bytes {
    Bytes::from_array(env, &[value])
}

/// Persists entities 1..=4: 1 has pos and vel, 2 and 3 have pos, 4 has vel.
fn seed_four_entities(env: &Env) {
    let mut world = StorageWorld::load_metadata(env).unwrap();
    for _ in 0..4 {
        world.spawn_entity(env);
    }
    world
        .add_component(env, 1, symbol_short!("pos"), bytes(env, 10))
        .unwrap();
    world
        .add_component(env, 1, symbol_short!("vel"), bytes(env, 11))
        .unwrap();
    world
        .add_component(env, 2, symbol_short!("pos"), bytes(env, 20))
        .unwrap();
    world
        .add_component(env, 3, symbol_short!("pos"), bytes(env, 30))
        .unwrap();
    world
        .add_component(env, 4, symbol_short!("vel"), bytes(env, 40))
        .unwrap();
    world.flush(env);
}

#[test]
fn test_to_simple_world_answers_index_backed_queries() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || seed_four_entities(&env));
    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entities(&env, &[1, 2, 4]).unwrap();
        let view = world.to_simple_world(&env);

        let with_pos = view.get_entities_with_component(&symbol_short!("pos"), &env);
        assert_eq!(with_pos.len(), 2);
        assert!(with_pos.contains(1));
        assert!(with_pos.contains(2));
        // Entity 3 has pos in storage but was not loaded.
        assert!(!with_pos.contains(3));

        let with_vel = view.get_table_entities_with_component(&symbol_short!("vel"), &env);
        assert_eq!(with_vel.len(), 2);
        assert_eq!(view.component_count(&symbol_short!("vel")), 2);
        assert_eq!(view.next_entity_id(), 5);
        assert_eq!(view.version(), world.version());
    });
}

#[test]
fn test_apply_simple_world_persists_view_edits() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || seed_four_entities(&env));

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entities(&env, &[1, 2, 3]).unwrap();
        let mut view = world.to_simple_world(&env);

        view.add_component(1, symbol_short!("pos"), bytes(&env, 99));
        view.remove_component(1, &symbol_short!("vel"));
        view.despawn_entity(2);
        // Removing the only component drops the entity from the view, which
        // write-back treats as a despawn.
        view.remove_component(3, &symbol_short!("pos"));
        let spawned = view.spawn_entity();
        view.add_component(spawned, symbol_short!("pos"), bytes(&env, 50));

        world.apply_simple_world(&env, &view).unwrap();

        assert_eq!(
            world.get_component(1, &symbol_short!("pos")),
            Some(bytes(&env, 99))
        );
        assert!(!world.has_component(1, &symbol_short!("vel")));
        assert_eq!(world.entity_count(), 3);
        assert_eq!(world.next_entity_id(), 6);
        world.flush(&env);
    });

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        assert_eq!(world.entity_count(), 3);
        assert_eq!(world.next_entity_id(), 6);
        let ids = world.entity_ids_page(&env, 0).unwrap();
        assert_eq!(ids.len(), 3);
        assert!(ids.contains(1) && ids.contains(4) && ids.contains(5));

        world.load_entities(&env, &[1, 4, 5]).unwrap();
        assert_eq!(
            world.get_component(1, &symbol_short!("pos")),
            Some(bytes(&env, 99))
        );
        assert!(!world.has_component(1, &symbol_short!("vel")));
        // Entity 4 was not loaded into the view and stays as it was.
        assert_eq!(
            world.get_component(4, &symbol_short!("vel")),
            Some(bytes(&env, 40))
        );
        assert_eq!(
            world.get_component(5, &symbol_short!("pos")),
            Some(bytes(&env, 50))
        );

        assert_eq!(world.load_entity(&env, 2), Err(CougrError::EntityNotFound));
        assert_eq!(world.load_entity(&env, 3), Err(CougrError::EntityNotFound));
    });
}

#[test]
fn test_apply_simple_world_keeps_untouched_zero_component_entity() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let empty = world.spawn_entity(&env);
        world.flush(&env);

        world.load_entity(&env, empty).unwrap();
        let view = world.to_simple_world(&env);
        world.apply_simple_world(&env, &view).unwrap();

        assert_eq!(world.entity_count(), 1);
        assert!(world.entity_ids_page(&env, 0).unwrap().contains(empty));
    });
}

#[test]
fn test_apply_simple_world_skips_unspawned_component_free_ids() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        let mut view = world.to_simple_world(&env);
        let skipped = view.spawn_entity();
        let kept = view.spawn_entity();
        view.add_component(kept, symbol_short!("pos"), bytes(&env, 1));

        world.apply_simple_world(&env, &view).unwrap();

        assert_eq!(world.next_entity_id(), 3);
        assert_eq!(world.entity_count(), 1);
        assert!(!world.entity_ids_page(&env, 0).unwrap().contains(skipped));
        assert!(world.has_component(kept, &symbol_short!("pos")));
        assert_eq!(
            world.add_component(&env, skipped, symbol_short!("pos"), bytes(&env, 2)),
            Err(CougrError::EntityNotFound)
        );
        assert!(!world.despawn_entity(&env, skipped));
        assert_eq!(world.entity_count(), 1);
    });
}

#[test]
fn test_apply_simple_world_rejects_stale_view() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || seed_four_entities(&env));
    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entities(&env, &[1, 2]).unwrap();

        // No view built yet.
        let unbuilt = SimpleWorld::new(&env);
        assert_eq!(
            world.apply_simple_world(&env, &unbuilt),
            Err(CougrError::StaleWorldView)
        );

        // The world changed after the view was built.
        let mut view = world.to_simple_world(&env);
        view.despawn_entity(1);
        world
            .add_component(&env, 2, symbol_short!("vel"), bytes(&env, 1))
            .unwrap();
        assert_eq!(
            world.apply_simple_world(&env, &view),
            Err(CougrError::StaleWorldView)
        );
        assert_eq!(world.entity_count(), 4);

        // A view can be written back only once.
        let fresh = world.to_simple_world(&env);
        world.apply_simple_world(&env, &fresh).unwrap();
        assert_eq!(
            world.apply_simple_world(&env, &fresh),
            Err(CougrError::StaleWorldView)
        );
    });
}

#[test]
fn test_apply_simple_world_rejects_foreign_view() {
    let env = Env::default();
    let contract_id = env.register(TestContract, ());

    env.as_contract(&contract_id, || seed_four_entities(&env));
    env.as_contract(&contract_id, || {
        let mut world = StorageWorld::load_metadata(&env).unwrap();
        world.load_entities(&env, &[1, 2]).unwrap();
        let _view = world.to_simple_world(&env);

        // A fresh world sits below the baseline next_entity_id; accepting it
        // would despawn every loaded entity.
        let fresh = SimpleWorld::new(&env);
        assert_eq!(
            world.apply_simple_world(&env, &fresh),
            Err(CougrError::StaleWorldView)
        );

        // A world that reaches the baseline but holds entity 3, which exists
        // in storage and was not loaded.
        let mut unrelated = SimpleWorld::new(&env);
        for _ in 0..5 {
            unrelated.spawn_entity();
        }
        unrelated.add_component(1, symbol_short!("pos"), bytes(&env, 1));
        unrelated.add_component(2, symbol_short!("pos"), bytes(&env, 1));
        unrelated.add_component(3, symbol_short!("pos"), bytes(&env, 1));
        assert_eq!(
            world.apply_simple_world(&env, &unrelated),
            Err(CougrError::StaleWorldView)
        );

        assert_eq!(world.entity_count(), 4);
        assert_eq!(
            world.get_component(1, &symbol_short!("pos")),
            Some(bytes(&env, 10))
        );
    });
}
