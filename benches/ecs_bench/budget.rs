//! Deterministic Soroban host costs for `cargo test --bench ecs_bench -- --budget`.

use cougr_core::query::{SimpleQueryBuilder, SimpleQueryCache};
use cougr_core::scheduler::{SimpleScheduler, SystemConfig};
use cougr_core::simple_world::SimpleWorld;
use soroban_sdk::{contract, contractimpl, symbol_short, testutils::EnvTestConfig, Bytes, Env};

#[contract]
struct BudgetContract;

#[contractimpl]
impl BudgetContract {}

struct Measurements<'a> {
    env: &'a Env,
    rows: Vec<String>,
}

impl Measurements<'_> {
    fn record<T>(&mut self, name: &str, operation: impl FnOnce() -> T) -> T {
        let mut budget = self.env.cost_estimate().budget();
        budget.reset_default();
        let result = operation();
        let cpu = budget.cpu_instruction_cost();
        let memory = budget.memory_bytes_cost();
        self.rows
            .push(format!(r#""{name}":{{"cpu":{cpu},"memory":{memory}}}"#));
        result
    }
}

fn measure_scheduler(env: &Env, costs: &mut Measurements<'_>) {
    let mut world = SimpleWorld::new(env);
    let mut scheduler = SimpleScheduler::new();
    scheduler.add_system_with_config(
        "spawn",
        |world: &mut SimpleWorld, env: &Env| {
            let id = world.spawn_entity();
            world.add_component(id, symbol_short!("spawned"), Bytes::from_slice(env, &[1]));
        },
        SystemConfig::new(),
    );
    scheduler.add_system_with_config(
        "mark",
        |world: &mut SimpleWorld, env: &Env| {
            for id in world.get_entities_with_component(&symbol_short!("spawned"), env) {
                world.add_component(id, symbol_short!("seen"), Bytes::from_slice(env, &[2]));
            }
        },
        SystemConfig::new().after("spawn"),
    );

    costs
        .record("scheduler_run", || scheduler.run_all(&mut world, env))
        .unwrap();
    assert_eq!(
        world
            .get_entities_with_component(&symbol_short!("seen"), env)
            .len(),
        1
    );
}

pub(super) fn run() {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    });
    let contract = env.register(BudgetContract, ());
    let mut costs = Measurements {
        env: &env,
        rows: Vec::new(),
    };
    let pos = symbol_short!("pos");
    let vel = symbol_short!("vel");
    let data = Bytes::from_slice(&env, &[7; 16]);

    let world = env.as_contract(&contract, || {
        let mut world = SimpleWorld::new(&env);
        // A native counter increment currently incurs no host charges.
        let first = world.next_entity_id();
        assert_eq!(costs.record("spawn", || world.spawn_entity()), first);
        assert_eq!(world.next_entity_id(), first + 1);
        world.add_component(first, pos.clone(), data.clone());
        for index in 1..16 {
            let id = world.spawn_entity();
            world.add_component(id, pos.clone(), data.clone());
            if index % 2 == 1 {
                world.add_component(id, vel.clone(), data.clone());
            }
        }
        costs.record("add_component", || {
            world.add_component(first, vel.clone(), data.clone())
        });
        assert_eq!(world.get_component(first, &vel), Some(data.clone()));
        assert!(costs.record("remove_component", || world.remove_component(first, &vel)));
        assert!(!world.has_component(first, &vel));

        let query = SimpleQueryBuilder::new(&env)
            .with_component(pos)
            .with_component(vel.clone())
            .build();
        let hits = costs.record("query", || query.execute(&world, &env).len());
        assert_eq!(hits, 8);
        let mut cache = SimpleQueryCache::from_query(query, &env);
        for name in ["cached_query_cold", "cached_query_hit"] {
            assert_eq!(
                costs.record(name, || cache.execute(&world, &env).len()),
                hits
            );
            assert!(cache.is_valid(world.version()));
        }
        world.add_component(first, vel.clone(), data.clone());
        assert!(!cache.is_valid(world.version()));
        let refreshed = costs.record("cached_query_refresh", || cache.execute(&world, &env).len());
        assert_eq!(refreshed, hits + 1);
        measure_scheduler(&env, &mut costs);
        world
    });

    // Instance storage is flushed on frame exit. Include the whole frame
    // for each operation so load also reads back the persisted world.
    let key = symbol_short!("world");
    costs.record("save", || {
        env.as_contract(&contract, || world.save_to_instance(&env, &key))
    });
    let loaded = costs.record("load", || {
        env.as_contract(&contract, || SimpleWorld::load_from_instance(&env, &key))
    });
    assert_eq!(loaded.next_entity_id(), world.next_entity_id());
    assert_eq!(loaded.get_entities_with_component(&vel, &env).len(), 9);

    println!("{{{}}}", costs.rows.join(","));
}
