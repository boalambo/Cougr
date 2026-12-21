# Cougr ECS Core

## Purpose

This document defines the defended conceptual model for Cougr's ECS runtime.

It is the answer to "what are the actual core primitives?" and "which path is the one new users should learn first?"

## Core Model

The stable conceptual model is:

- `Entity`: an opaque runtime identity
- `Component`: typed or raw data attached to entities
- `Query`: a declarative selection over entities by component presence
- `System`: logic that reads or mutates the world
- `CommandQueue`: deferred structural mutations
- `GameApp`: app-level orchestration over world + scheduler + plugins
- `RuntimeWorld` / `RuntimeWorldMut`: the shared backend contract for Soroban-first worlds

For Soroban gameplay contracts, the recommended path is:

- `app`
- `SimpleWorld`
- `SimpleQuery`
- `SimpleScheduler`
- `GameApp`

`ArchetypeWorld` is the alternate backend for heavier query workloads.

The shared stable overlap between those backends lives in:

- `ecs::RuntimeWorld`
- `ecs::RuntimeWorldMut`

## Backend Roles

### `SimpleWorld`

Use when:

- entity counts are modest
- table-backed scans dominate
- operational simplicity matters more than archetype migration costs

Cost profile:

- cheap add/remove/update
- indexed table and all-storage component lookups
- predictable query path for common gameplay loops

### `ArchetypeWorld`

Use when:

- multi-component queries dominate
- entity composition is relatively stable
- migration cost is acceptable in exchange for tighter query scopes

Cost profile:

- more expensive structural changes
- more selective scans for multi-component queries

## Learnability Rule

A new user should be able to learn the main Cougr runtime from:

1. `README.md`
2. `GameApp`
3. `SimpleWorld`
4. `SimpleQueryBuilder`
5. one or two canonical examples

If a concept requires diving outside the Soroban-first runtime path to understand basic gameplay flow, that is a product bug.

## Fallible Systems

A system that can reject the current move should be fallible instead of
panicking. Register it with `add_fallible_context_system`,
`add_fallible_world_system`, or `add_fallible_system` (on `GameApp` or
`SimpleScheduler`) and return `Err(SystemError::new(code))`:

```rust,ignore
# use cougr_core::app::{GameApp, SystemError};
# use cougr_core::SimpleWorld;
# use soroban_sdk::Env;
#
# fn invalid_move(_world: &SimpleWorld) -> bool {
#     false
# }
#
# let env = Env::default();
# let mut app = GameApp::new(&env);
app.add_fallible_context_system("validate_move", |context| {
    if invalid_move(context.world()) {
        return Err(SystemError::new(7));
    }
    Ok(())
});
```

When a fallible system fails:

- its own queued commands are discarded, never applied;
- later systems in the same stage do not run;
- `GameApp::run` / `run_stage` returns
  `ScheduleError::SystemFailed { system, code }`.

Commands applied by earlier systems in the stage remain applied, and
direct world writes the failing system made before returning the error
cannot be undone without a snapshot. The stage is not atomic; in a
contract call the transaction revert is what discards that state.

Map the code onto your contract error at the boundary:

```rust,ignore
# use cougr_core::app::{GameApp, ScheduleError};
# use soroban_sdk::{contracterror, Env};
#
#[contracterror]
pub enum GameError {
    InvalidMove = 7,
    Unknown = 8,
}

# fn play(app: &mut GameApp, env: &Env) -> Result<(), GameError> {
match app.run(env) {
    Ok(()) => Ok(()),
    Err(ScheduleError::SystemFailed { code, .. }) => Err(match code {
        7 => GameError::InvalidMove,
        _ => GameError::Unknown,
    }),
    Err(_) => Err(GameError::Unknown),
}
# }
```

Keep the `SystemError` codes and the `#[contracterror]` discriminants in
one shared list so the mapping stays a short match, not a second table
that can drift.

## Change Tracking

Change tracking is opt-in. Call `GameApp::enable_change_tracking()` or
`SimpleScheduler::enable_change_tracking()` to expose the in-memory
`ChangeTracker` through `SystemContext::change_tracker()`. It is not persisted
with `SimpleWorld`.

During a tracked schedule run, direct `SystemContext` mutation methods such as
`add_component()`, `remove_component()`, and `despawn_entity()` record changes
immediately. Mutations through `SystemContext::world_mut()` are detected by
comparing the world before and after the system returns. `CommandQueue`
mutations are recorded as they are applied. A later stage in the same full run
can read changes from earlier stages, so a `PostUpdate` system can observe
additions made in `Update`.

The tick boundary is the start of a schedule run: the tracker clears its
previous changes and advances its tick before systems run. `GameApp::run()` and
`SimpleScheduler::run_all()` each provide one boundary across all stages.
Calling `run_stage()` by itself starts a new tick for that stage, so separate
stage calls do not share changes. The current tick's changes remain readable
until the next boundary.

Raw writes through `SystemContext::world_mut()` that are reverted before the
system returns are not visible to its state comparison; use context mutation
methods to track every operation. Raw `SimpleWorld` access outside the
scheduler, such as setup via `GameApp::world_mut()`, is not tracked. Leave
tracking disabled when the game does not need change detection; the default
scheduler path does not allocate tracker state or perform tracking work.
