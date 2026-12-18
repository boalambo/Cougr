use crate::change_tracker::ChangeTracker;
use crate::commands::CommandQueue;
use crate::component::ComponentStorage;
use crate::scheduler::{ScheduleStage, SystemConfig};
use crate::simple_world::{EntityId, SimpleWorld};
use alloc::string::{String, ToString};
use soroban_sdk::{Bytes, Symbol};

/// Execution context for the Soroban-first `SimpleWorld` system API.
pub struct SystemContext<'w, 'e, 'c> {
    world: &'w mut SimpleWorld,
    env: &'e soroban_sdk::Env,
    commands: &'c mut CommandQueue,
    change_tracker: Option<&'c mut ChangeTracker>,
    world_before_mut: Option<SimpleWorld>,
}

impl<'w, 'e, 'c> SystemContext<'w, 'e, 'c> {
    pub fn new(
        world: &'w mut SimpleWorld,
        env: &'e soroban_sdk::Env,
        commands: &'c mut CommandQueue,
    ) -> Self {
        Self {
            world,
            env,
            commands,
            change_tracker: None,
            world_before_mut: None,
        }
    }

    pub(crate) fn with_change_tracker(
        world: &'w mut SimpleWorld,
        env: &'e soroban_sdk::Env,
        commands: &'c mut CommandQueue,
        change_tracker: &'c mut ChangeTracker,
    ) -> Self {
        Self {
            world,
            env,
            commands,
            change_tracker: Some(change_tracker),
            world_before_mut: None,
        }
    }

    pub fn world(&self) -> &SimpleWorld {
        self.world
    }

    /// Access the raw world directly. When tracking is enabled, changes are
    /// detected after the system returns; use context mutation methods to avoid
    /// diffing the world.
    pub fn world_mut(&mut self) -> &mut SimpleWorld {
        if self.change_tracker.is_some() && self.world_before_mut.is_none() {
            self.world_before_mut = Some(self.world.clone());
        }
        self.world
    }

    /// Spawn an entity in the current world.
    pub fn spawn_entity(&mut self) -> EntityId {
        self.world.spawn_entity()
    }

    /// Add a component and record whether it was added or modified.
    pub fn add_component(&mut self, entity_id: EntityId, component_type: Symbol, data: Bytes) {
        self.add_component_with_storage(entity_id, component_type, data, ComponentStorage::Table);
    }

    /// Add a component with explicit storage and record the mutation.
    pub fn add_component_with_storage(
        &mut self,
        entity_id: EntityId,
        component_type: Symbol,
        data: Bytes,
        storage: ComponentStorage,
    ) {
        let existed = self.world.has_component(entity_id, &component_type);
        self.world
            .add_component_with_storage(entity_id, component_type.clone(), data, storage);
        if self.world_before_mut.is_none() {
            if let Some(tracker) = self.change_tracker.as_deref_mut() {
                if existed {
                    tracker.record_modify(entity_id, component_type);
                } else {
                    tracker.record_add(entity_id, component_type);
                }
            }
        }
    }

    /// Remove a component and record it when the component existed.
    pub fn remove_component(&mut self, entity_id: EntityId, component_type: &Symbol) -> bool {
        let removed = self.world.remove_component(entity_id, component_type);
        if removed && self.world_before_mut.is_none() {
            if let Some(tracker) = self.change_tracker.as_deref_mut() {
                tracker.record_remove(entity_id, component_type.clone());
            }
        }
        removed
    }

    /// Despawn an entity and record removals for its components.
    pub fn despawn_entity(&mut self, entity_id: EntityId) {
        if let Some(types) = self.world.entity_components.get(entity_id) {
            if self.world_before_mut.is_none() {
                if let Some(tracker) = self.change_tracker.as_deref_mut() {
                    for index in 0..types.len() {
                        if let Some(component_type) = types.get(index) {
                            tracker.record_remove(entity_id, component_type);
                        }
                    }
                }
            }
        }
        self.world.despawn_entity(entity_id);
    }

    pub fn env(&self) -> &soroban_sdk::Env {
        self.env
    }

    pub fn commands(&mut self) -> &mut CommandQueue {
        self.commands
    }

    /// Access the tracker for this scheduled run when change tracking is enabled.
    pub fn change_tracker(&self) -> Option<&ChangeTracker> {
        self.change_tracker.as_deref()
    }

    pub(crate) fn record_pending_world_changes(&mut self) {
        if let Some(before) = self.world_before_mut.take() {
            if let Some(tracker) = self.change_tracker.as_deref_mut() {
                tracker.record_world_changes(&before, self.world);
            }
        }
    }
}

/// System trait for the `SimpleWorld`/Soroban runtime.
pub trait SimpleSystem {
    fn run(&mut self, context: &mut SystemContext<'_, '_, '_>);
}

/// Typed error a fallible system returns to stop its stage.
///
/// `code` is the contract-facing error code the caller maps onto its
/// own `#[contracterror]` type. `system` names the failing system; the
/// scheduler fills it in from the registered name when the system
/// leaves it empty, so most systems only set the code:
///
/// ```ignore
/// return Err(SystemError::new(7));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemError {
    code: u32,
    system: String,
}

impl SystemError {
    pub fn new(code: u32) -> Self {
        Self {
            code,
            system: String::new(),
        }
    }

    pub fn with_system(code: u32, system: impl Into<String>) -> Self {
        Self {
            code,
            system: system.into(),
        }
    }

    pub fn code(&self) -> u32 {
        self.code
    }

    pub fn system(&self) -> &str {
        &self.system
    }

    pub(crate) fn named(mut self, registered_name: &str) -> Self {
        if self.system.is_empty() {
            self.system = registered_name.to_string();
        }
        self
    }
}

/// A system that can fail with a typed [`SystemError`].
///
/// When `run` returns `Err`, the scheduler discards this system's
/// queued commands, skips the remaining systems in the stage, and
/// returns `ScheduleError::SystemFailed` to the caller. Direct world
/// writes made before the error are not undone; only the deferred
/// command queue is discarded.
pub trait FallibleSystem {
    fn run(&mut self, context: &mut SystemContext<'_, '_, '_>) -> Result<(), SystemError>;
}

/// Adapter for fallible context-aware closures.
pub struct FallibleContextSystem<F> {
    function: F,
}

impl<F> FallibleContextSystem<F> {
    pub fn new(function: F) -> Self {
        Self { function }
    }
}

impl<F> FallibleSystem for FallibleContextSystem<F>
where
    F: for<'w, 'e, 'c> FnMut(&mut SystemContext<'w, 'e, 'c>) -> Result<(), SystemError>,
{
    fn run(&mut self, context: &mut SystemContext<'_, '_, '_>) -> Result<(), SystemError> {
        (self.function)(context)
    }
}

/// Adapter for fallible world/env closures.
pub struct FallibleWorldSystem<F> {
    function: F,
}

impl<F> FallibleWorldSystem<F> {
    pub fn new(function: F) -> Self {
        Self { function }
    }
}

impl<F> FallibleSystem for FallibleWorldSystem<F>
where
    F: FnMut(&mut SimpleWorld, &soroban_sdk::Env) -> Result<(), SystemError>,
{
    fn run(&mut self, context: &mut SystemContext<'_, '_, '_>) -> Result<(), SystemError> {
        let env = context.env().clone();
        (self.function)(context.world_mut(), &env)
    }
}

/// Wrap a fallible `FnMut(&mut SystemContext)` closure as a system.
pub fn fallible_context_system<F>(function: F) -> FallibleContextSystem<F>
where
    F: for<'w, 'e, 'c> FnMut(&mut SystemContext<'w, 'e, 'c>) -> Result<(), SystemError>,
{
    FallibleContextSystem::new(function)
}

/// Wrap a fallible `FnMut(&mut SimpleWorld, &Env)` closure as a system.
pub fn fallible_world_system<F>(function: F) -> FallibleWorldSystem<F>
where
    F: FnMut(&mut SimpleWorld, &soroban_sdk::Env) -> Result<(), SystemError>,
{
    FallibleWorldSystem::new(function)
}

/// Marker trait for systems that participate in the Soroban-first app runtime.
///
/// This is the preferred system model for `GameApp` and `SimpleScheduler`.
pub trait AppSystem: SimpleSystem {}

impl<T: SimpleSystem + ?Sized> AppSystem for T {}

/// Declarative registration spec for the Soroban-first runtime system APIs.
///
/// This is the preferred way to package a system together with its scheduler
/// metadata before handing it to `GameApp::add_systems()` or
/// `SimpleScheduler::add_systems()`.
pub struct SystemSpec<S> {
    name: &'static str,
    system: S,
    config: SystemConfig,
}

impl<S> SystemSpec<S> {
    pub fn new(name: &'static str, system: S) -> Self {
        Self {
            name,
            system,
            config: SystemConfig::default(),
        }
    }

    pub fn in_stage(mut self, stage: ScheduleStage) -> Self {
        self.config = self.config.in_stage(stage);
        self
    }

    pub fn after(mut self, system_name: impl Into<alloc::string::String>) -> Self {
        self.config = self.config.after(system_name);
        self
    }

    pub fn before(mut self, system_name: impl Into<alloc::string::String>) -> Self {
        self.config = self.config.before(system_name);
        self
    }

    pub fn in_set(mut self, set_name: impl Into<alloc::string::String>) -> Self {
        self.config = self.config.in_set(set_name);
        self
    }

    pub fn after_set(mut self, set_name: impl Into<alloc::string::String>) -> Self {
        self.config = self.config.after_set(set_name);
        self
    }

    pub fn before_set(mut self, set_name: impl Into<alloc::string::String>) -> Self {
        self.config = self.config.before_set(set_name);
        self
    }

    pub fn with_config(mut self, config: SystemConfig) -> Self {
        self.config = config;
        self
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn config(&self) -> &SystemConfig {
        &self.config
    }

    pub(crate) fn into_parts(self) -> (&'static str, SystemConfig, S) {
        (self.name, self.config, self.system)
    }
}

/// Adapter for context-aware closures.
pub struct ContextSystem<F> {
    function: F,
}

impl<F> ContextSystem<F> {
    pub fn new(function: F) -> Self {
        Self { function }
    }
}

impl<F> SimpleSystem for ContextSystem<F>
where
    F: for<'w, 'e, 'c> FnMut(&mut SystemContext<'w, 'e, 'c>),
{
    fn run(&mut self, context: &mut SystemContext<'_, '_, '_>) {
        (self.function)(context);
    }
}

/// Adapter for world/env systems to preserve the original onboarding path.
pub struct WorldSystem<F> {
    function: F,
}

impl<F> WorldSystem<F> {
    pub fn new(function: F) -> Self {
        Self { function }
    }
}

impl<F> SimpleSystem for WorldSystem<F>
where
    F: FnMut(&mut SimpleWorld, &soroban_sdk::Env),
{
    fn run(&mut self, context: &mut SystemContext<'_, '_, '_>) {
        let env = context.env().clone();
        (self.function)(context.world_mut(), &env);
    }
}

/// Wrap a `FnMut(&mut SystemContext)` closure as a runtime system.
pub fn context_system<F>(function: F) -> ContextSystem<F>
where
    F: for<'w, 'e, 'c> FnMut(&mut SystemContext<'w, 'e, 'c>),
{
    ContextSystem::new(function)
}

/// Wrap a `FnMut(&mut SimpleWorld, &Env)` closure as a runtime system.
pub fn world_system<F>(function: F) -> WorldSystem<F>
where
    F: FnMut(&mut SimpleWorld, &soroban_sdk::Env),
{
    WorldSystem::new(function)
}

/// Wrap a world/env closure together with its registration name.
pub fn named_system<F>(name: &'static str, function: F) -> SystemSpec<WorldSystem<F>>
where
    F: FnMut(&mut SimpleWorld, &soroban_sdk::Env),
{
    SystemSpec::new(name, world_system(function))
}

/// Wrap a context-aware closure together with its registration name.
pub fn named_context_system<F>(name: &'static str, function: F) -> SystemSpec<ContextSystem<F>>
where
    F: for<'w, 'e, 'c> FnMut(&mut SystemContext<'w, 'e, 'c>),
{
    SystemSpec::new(name, context_system(function))
}

/// Wrap a pre-built runtime system together with its registration name.
pub fn named_app_system<S>(name: &'static str, system: S) -> SystemSpec<S>
where
    S: AppSystem,
{
    SystemSpec::new(name, system)
}

#[cfg(test)]
mod tests {
    use super::{
        named_context_system, named_system, AppSystem, ContextSystem, SimpleSystem, SystemContext,
        WorldSystem,
    };
    use crate::commands::CommandQueue;
    use crate::simple_world::SimpleWorld;
    use soroban_sdk::{symbol_short, Bytes, Env};

    #[test]
    fn world_system_wraps_world_and_env_closure() {
        let env = Env::default();
        let mut world = SimpleWorld::new(&env);
        let mut commands = CommandQueue::new();
        let mut system = WorldSystem::new(|world: &mut SimpleWorld, env: &Env| {
            let entity = world.spawn_entity();
            world.add_component(entity, symbol_short!("tag"), Bytes::from_array(env, &[1]));
        });
        let mut context = SystemContext::new(&mut world, &env, &mut commands);

        system.run(&mut context);

        assert!(world.has_component(1, &symbol_short!("tag")));
    }

    #[test]
    fn context_system_wraps_context_closure() {
        let env = Env::default();
        let mut world = SimpleWorld::new(&env);
        let mut commands = CommandQueue::new();
        let mut system = ContextSystem::new(|context: &mut SystemContext<'_, '_, '_>| {
            context.commands().spawn();
        });
        let mut context = SystemContext::new(&mut world, &env, &mut commands);

        system.run(&mut context);
        let spawned = commands.apply(&mut world);

        assert_eq!(spawned.len(), 1);
    }

    #[test]
    fn named_helpers_preserve_registration_name() {
        let world_spec = named_system("tick", |_world: &mut SimpleWorld, _env: &Env| {});
        let context_spec = named_context_system("ctx", |_context| {});

        assert_eq!(world_spec.name(), "tick");
        assert_eq!(context_spec.name(), "ctx");
    }

    fn accepts_app_system<S: AppSystem>(_system: &S) {}

    #[test]
    fn runtime_adapters_implement_app_system() {
        let world_system = WorldSystem::new(|_world: &mut SimpleWorld, _env: &Env| {});
        let context_system = ContextSystem::new(|_context: &mut SystemContext<'_, '_, '_>| {});

        accepts_app_system(&world_system);
        accepts_app_system(&context_system);
    }
}
