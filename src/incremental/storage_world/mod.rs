mod model;
#[cfg(test)]
mod tests;

pub use model::WorldMetadata;

use self::model::{
    component_types_contains, component_types_without, loaded_component_index, loaded_entity_index,
    LegacyWorldMetadata, LoadedComponent, LoadedEntity, ViewBaseline,
};
use super::dirty_tracker::DirtyTracker;
use super::keys;
use crate::component::ComponentStorage;
use crate::error::CougrError;
use crate::simple_world::{EntityId, SimpleWorld};
use alloc::vec::Vec;
use soroban_sdk::{Bytes, Env, Symbol, TryFromVal, Val};

const ENTITY_BUCKET_SIZE: u32 = 64;

struct CachedEntityBucket {
    bucket_number: u32,
    entity_ids: soroban_sdk::Vec<EntityId>,
    dirty: bool,
}

fn entity_bucket_number(entity_id: EntityId) -> u32 {
    entity_id.saturating_sub(1) / ENTITY_BUCKET_SIZE
}

/// Stable `StorageWorld` that reads/writes individual entities from Soroban
/// persistent storage.
///
/// Only dirty state is written back on `flush()`. Entities must be explicitly
/// loaded before they can be queried. Adding a component to an unloaded entity
/// reads its component-type list, but not its component data, to preserve the
/// existing list. A world namespace is selected by the contract author, not
/// supplied by callers. Use distinct constant symbols when a contract stores
/// more than one world.
pub struct StorageWorld {
    metadata: WorldMetadata,
    namespace: Symbol,
    loaded_entities: Vec<LoadedEntity>,
    loaded_components: Vec<LoadedComponent>,
    entity_buckets: Vec<CachedEntityBucket>,
    dirty: DirtyTracker,
    view_baseline: Option<ViewBaseline>,
}

impl StorageWorld {
    /// Load default-namespace world metadata from persistent storage.
    ///
    /// If no metadata exists, creates a fresh world. Returns
    /// `StorageLayoutMismatch` rather than treating metadata from the previous
    /// layout as a fresh world.
    pub fn load_metadata(env: &Env) -> Result<Self, CougrError> {
        Self::load_metadata_with_namespace(env, keys::default_namespace(env))
    }

    /// Load world metadata from persistent storage using a contract-chosen
    /// namespace.
    ///
    /// Pass a constant symbol selected by the contract author, never
    /// caller-provided input. The `cougr` namespace is reserved for the
    /// default layout and preserves its original metadata, entity, and
    /// component keys. A missing metadata entry creates a fresh world.
    pub fn load_metadata_with_namespace(env: &Env, namespace: Symbol) -> Result<Self, CougrError> {
        let key = keys::meta_key(env, &namespace);
        let metadata = match env.storage().persistent().get::<_, Val>(&key) {
            None => WorldMetadata {
                next_entity_id: 1,
                version: 0,
                entity_count: 0,
            },
            Some(value) => {
                if LegacyWorldMetadata::try_from_val(env, &value).is_ok() {
                    return Err(CougrError::StorageLayoutMismatch);
                }
                WorldMetadata::try_from_val(env, &value).map_err(|_| CougrError::StorageError)?
            }
        };

        Ok(Self {
            metadata,
            namespace,
            loaded_entities: Vec::new(),
            loaded_components: Vec::new(),
            entity_buckets: Vec::new(),
            dirty: DirtyTracker::new(),
            view_baseline: None,
        })
    }

    /// Load a single entity's component list and component data from storage.
    pub fn load_entity(&mut self, env: &Env, entity_id: EntityId) -> Result<(), CougrError> {
        if loaded_entity_index(&self.loaded_entities, entity_id).is_some() {
            return Ok(());
        }

        let key = keys::entity_key(env, &self.namespace, entity_id);
        let component_types: soroban_sdk::Vec<Symbol> = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(CougrError::EntityNotFound)?;

        for i in 0..component_types.len() {
            if let Some(component_type) = component_types.get(i) {
                let ckey = keys::component_key(env, &self.namespace, entity_id, &component_type);
                if let Some(data) = env.storage().persistent().get::<_, Bytes>(&ckey) {
                    self.loaded_components.push(LoadedComponent {
                        entity_id,
                        component_type,
                        data,
                    });
                }
            }
        }

        self.loaded_entities.push(LoadedEntity {
            entity_id,
            component_types,
        });

        Ok(())
    }

    /// Load multiple entities from storage.
    pub fn load_entities(&mut self, env: &Env, entity_ids: &[EntityId]) -> Result<(), CougrError> {
        for &entity_id in entity_ids {
            self.load_entity(env, entity_id)?;
        }
        Ok(())
    }

    /// Spawn a new entity (assigns ID but doesn't write to storage until flush).
    pub fn spawn_entity(&mut self, env: &Env) -> EntityId {
        let entity_id = self.metadata.next_entity_id;
        self.metadata.next_entity_id += 1;
        self.metadata.entity_count += 1;
        let bucket_number = entity_bucket_number(entity_id);
        let bucket_index = self.load_entity_bucket(env, bucket_number);
        self.entity_buckets[bucket_index]
            .entity_ids
            .push_back(entity_id);
        self.entity_buckets[bucket_index].dirty = true;

        self.loaded_entities.push(LoadedEntity {
            entity_id,
            component_types: soroban_sdk::Vec::new(env),
        });

        self.dirty.mark_new_entity(entity_id);
        self.dirty.mark_entity_dirty(entity_id);
        entity_id
    }

    /// Add a component to a live entity.
    ///
    /// For an unloaded entity, this reads its stored component-type list but
    /// does not load component data. Returns `EntityNotFound` if the entity
    /// does not exist or was despawned during this invocation.
    pub fn add_component(
        &mut self,
        env: &Env,
        entity_id: EntityId,
        component_type: Symbol,
        data: Bytes,
    ) -> Result<(), CougrError> {
        if entity_id >= self.metadata.next_entity_id || self.dirty.despawned().contains(&entity_id)
        {
            return Err(CougrError::EntityNotFound);
        }

        self.ensure_loaded_entity(env, entity_id, &component_type)?;
        self.upsert_loaded_component(entity_id, &component_type, data);

        self.metadata.version += 1;
        self.dirty.mark_entity_dirty(entity_id);
        self.dirty.mark_component_dirty(entity_id, component_type);
        self.dirty.mark_meta_dirty();
        Ok(())
    }

    /// Get a component's data from loaded state.
    pub fn get_component(&self, entity_id: EntityId, component_type: &Symbol) -> Option<Bytes> {
        loaded_component_index(&self.loaded_components, entity_id, component_type)
            .map(|index| self.loaded_components[index].data.clone())
    }

    /// Check if a loaded entity has a component.
    pub fn has_component(&self, entity_id: EntityId, component_type: &Symbol) -> bool {
        loaded_component_index(&self.loaded_components, entity_id, component_type).is_some()
    }

    /// Remove a component from an entity.
    pub fn remove_component(&mut self, entity_id: EntityId, component_type: &Symbol) -> bool {
        let Some(component_index) =
            loaded_component_index(&self.loaded_components, entity_id, component_type)
        else {
            return false;
        };

        self.loaded_components.remove(component_index);
        if let Some(entity_index) = loaded_entity_index(&self.loaded_entities, entity_id) {
            let updated = component_types_without(
                &self.loaded_entities[entity_index].component_types,
                component_type,
            );
            self.loaded_entities[entity_index].component_types = updated;
        }

        self.metadata.version += 1;
        self.dirty.mark_entity_dirty(entity_id);
        self.dirty
            .mark_component_removed(entity_id, component_type.clone());
        self.dirty.mark_meta_dirty();
        true
    }

    /// Despawn an entity, removing all its components.
    ///
    /// Returns `false` without changing world state if the ID is unknown or
    /// the entity was already despawned during this invocation.
    pub fn despawn_entity(&mut self, env: &Env, entity_id: EntityId) -> bool {
        if entity_id >= self.metadata.next_entity_id || self.dirty.despawned().contains(&entity_id)
        {
            return false;
        }

        let entity_key = keys::entity_key(env, &self.namespace, entity_id);
        if !self.dirty.is_new_entity(entity_id) && !env.storage().persistent().has(&entity_key) {
            return false;
        }

        let bucket_number = entity_bucket_number(entity_id);
        let bucket_index = self.load_entity_bucket(env, bucket_number);

        let bucket = &mut self.entity_buckets[bucket_index];
        let mut slot = None;
        for index in 0..bucket.entity_ids.len() {
            if bucket.entity_ids.get(index) == Some(entity_id) {
                slot = Some(index);
                break;
            }
        }
        let Some(slot) = slot else {
            return false;
        };
        let last_index = bucket.entity_ids.len() - 1;
        if slot != last_index {
            if let Some(last_entity_id) = bucket.entity_ids.get(last_index) {
                bucket.entity_ids.set(slot, last_entity_id);
            }
        }
        bucket.entity_ids.pop_back();
        bucket.dirty = true;

        self.loaded_components
            .retain(|component| component.entity_id != entity_id);
        self.loaded_entities
            .retain(|entity| entity.entity_id != entity_id);

        self.metadata.entity_count = self.metadata.entity_count.saturating_sub(1);
        self.metadata.version += 1;

        self.dirty.mark_despawned(entity_id);
        self.dirty.mark_meta_dirty();
        true
    }

    /// Flush all dirty state to Soroban persistent storage.
    ///
    /// Only writes entries that have been modified since the last flush.
    pub fn flush(&mut self, env: &Env) {
        if !self.dirty.is_dirty() {
            return;
        }

        self.flush_metadata(env);
        self.flush_entity_buckets(env);
        self.flush_entity_component_lists(env);
        self.flush_components(env);
        self.flush_removed_components(env);
        self.flush_despawned_entities(env);
        self.entity_buckets.clear();
        self.dirty.clear();
    }

    /// Returns the current version counter.
    pub fn version(&self) -> u64 {
        self.metadata.version
    }

    /// Returns the next entity ID.
    pub fn next_entity_id(&self) -> EntityId {
        self.metadata.next_entity_id
    }

    /// Returns the number of live entities.
    pub fn entity_count(&self) -> u32 {
        self.metadata.entity_count
    }

    /// Returns the IDs in one bounded entity-index page.
    ///
    /// `page` is the bucket number, starting at zero. Each page contains at
    /// most 64 IDs. Empty pages are returned for buckets with no live
    /// entities. This replaces the former whole-world `entity_ids()` list.
    pub fn entity_ids_page(
        &self,
        env: &Env,
        page: u32,
    ) -> Result<soroban_sdk::Vec<EntityId>, CougrError> {
        if let Some(bucket) = self
            .entity_buckets
            .iter()
            .find(|bucket| bucket.bucket_number == page)
        {
            return Ok(bucket.entity_ids.clone());
        }

        let key = keys::entity_bucket_key(env, &self.namespace, page);
        let Some(value) = env.storage().persistent().get::<_, Val>(&key) else {
            return Ok(soroban_sdk::Vec::new(env));
        };
        soroban_sdk::Vec::<EntityId>::try_from_val(env, &value)
            .map_err(|_| CougrError::StorageError)
    }

    /// Build a `SimpleWorld` view of the loaded entities, for running systems
    /// that expect `SimpleWorld`.
    ///
    /// Components go through [`SimpleWorld::add_component_with_storage`], so
    /// index-backed queries such as `get_entities_with_component` see them.
    /// `StorageWorld` does not record a storage kind, so every component in
    /// the view is table-backed. Entities that were not loaded are absent.
    ///
    /// Building a view records its baseline (this world's version,
    /// `next_entity_id`, and loaded entity ids) for
    /// [`apply_simple_world`](Self::apply_simple_world). Building another view
    /// replaces the baseline.
    pub fn to_simple_world(&mut self, env: &Env) -> SimpleWorld {
        let mut world = SimpleWorld::new(env);
        let mut loaded_entity_ids = Vec::new();

        for entity in &self.loaded_entities {
            let entity_id = entity.entity_id;
            loaded_entity_ids.push(entity_id);
            for component_type in entity.component_types.iter() {
                if let Some(data) = self.get_component(entity_id, &component_type) {
                    world.add_component_with_storage(
                        entity_id,
                        component_type,
                        data,
                        ComponentStorage::Table,
                    );
                }
            }
            // Write-back reads a missing entity as despawned, so loaded
            // entities without components still need an entry.
            if !world.entity_components.contains_key(entity_id) {
                world
                    .entity_components
                    .set(entity_id, soroban_sdk::Vec::new(env));
            }
        }

        // Set after the inserts above, which bump the version.
        world.next_entity_id = self.metadata.next_entity_id;
        world.version = self.metadata.version;

        self.view_baseline = Some(ViewBaseline {
            version: self.metadata.version,
            next_entity_id: self.metadata.next_entity_id,
            loaded_entity_ids,
        });
        world
    }

    /// Write the changes a system made to a view from
    /// [`to_simple_world`](Self::to_simple_world) back into this world.
    ///
    /// For each entity loaded into the view, components added or changed in
    /// the view are written with [`add_component`](Self::add_component),
    /// components missing from the view are removed with
    /// [`remove_component`](Self::remove_component), and an entity missing
    /// from the view is despawned with [`despawn_entity`](Self::despawn_entity).
    /// `SimpleWorld` deletes an entity's entry when its last component is
    /// removed, so removing every component of an entity in the view despawns
    /// it here. Entities spawned in the view are spawned here with the same ids
    /// and their components added; an entity spawned in the view without
    /// components only consumes its id. Entities that were not loaded are left
    /// untouched. Changes reach storage on the next [`flush`](Self::flush).
    ///
    /// # Baseline rule
    ///
    /// Returns [`CougrError::StaleWorldView`] and changes nothing when:
    /// - no view was built, or the last view was already written back;
    /// - this world's version or `next_entity_id` changed since the view was
    ///   built;
    /// - the view's version or `next_entity_id` is below the baseline, which
    ///   a view built from this world cannot reach;
    /// - the view holds an entity below the baseline `next_entity_id` that was
    ///   not loaded, or an entity at or above its own `next_entity_id`.
    ///
    /// These checks catch stale or unrelated views; they are not an access
    /// control mechanism.
    ///
    /// # Cost
    ///
    /// Write-back visits only the entities loaded into the view plus those
    /// spawned in it, and dirties only components whose data changed. Lookups
    /// in the loaded cache are linear, so cost grows with the square of the
    /// loaded component count: load only the entities a system needs.
    pub fn apply_simple_world(&mut self, env: &Env, view: &SimpleWorld) -> Result<(), CougrError> {
        self.check_view_baseline(view)?;
        let baseline = self
            .view_baseline
            .take()
            .ok_or(CougrError::StaleWorldView)?;

        for &entity_id in &baseline.loaded_entity_ids {
            match view.entity_components.get(entity_id) {
                Some(view_types) => self.write_back_entity(env, view, entity_id, &view_types)?,
                None => {
                    self.despawn_entity(env, entity_id);
                }
            }
        }

        // Map keys iterate in ascending order, so spawned ids are replayed in
        // the order the view assigned them.
        for entity_id in view.entity_components.keys().iter() {
            if entity_id < baseline.next_entity_id {
                continue;
            }
            if let Some(view_types) = view.entity_components.get(entity_id) {
                self.metadata.next_entity_id = entity_id;
                self.spawn_entity(env);
                self.write_back_entity(env, view, entity_id, &view_types)?;
            }
        }

        if self.metadata.next_entity_id != view.next_entity_id {
            self.metadata.next_entity_id = view.next_entity_id;
            self.dirty.mark_meta_dirty();
        }
        Ok(())
    }

    /// Create a StorageWorld from a SimpleWorld (for migration).
    ///
    /// Marks everything as dirty so the next `flush()` writes all state. It
    /// never deletes entries; to write a view back into the world it came
    /// from, use [`apply_simple_world`](Self::apply_simple_world).
    pub fn from_simple_world(world: &SimpleWorld, env: &Env) -> Self {
        Self::from_simple_world_with_namespace(world, env, keys::default_namespace(env))
    }

    /// Create a StorageWorld from a SimpleWorld under a contract-chosen
    /// namespace (for migration).
    ///
    /// The namespace must be a constant selected by the contract author, not
    /// caller-provided input. Marks everything as dirty so the next `flush()`
    /// writes all state.
    pub fn from_simple_world_with_namespace(
        world: &SimpleWorld,
        env: &Env,
        namespace: Symbol,
    ) -> Self {
        let mut loaded_entities = Vec::new();
        let mut loaded_components = Vec::new();
        let mut entity_buckets: Vec<CachedEntityBucket> = Vec::new();
        let mut dirty = DirtyTracker::new();
        let mut entity_count: u32 = 0;

        for entity_id in world.entity_components.keys().iter() {
            let bucket_number = entity_bucket_number(entity_id);
            let bucket_index = entity_buckets
                .iter()
                .position(|bucket| bucket.bucket_number == bucket_number)
                .unwrap_or_else(|| {
                    entity_buckets.push(CachedEntityBucket {
                        bucket_number,
                        entity_ids: soroban_sdk::Vec::new(env),
                        dirty: true,
                    });
                    entity_buckets.len() - 1
                });
            entity_buckets[bucket_index].entity_ids.push_back(entity_id);
            entity_count += 1;

            if let Some(component_types) = world.entity_components.get(entity_id) {
                for i in 0..component_types.len() {
                    if let Some(component_type) = component_types.get(i) {
                        if let Some(data) = world.get_component(entity_id, &component_type) {
                            loaded_components.push(LoadedComponent {
                                entity_id,
                                component_type: component_type.clone(),
                                data,
                            });
                            dirty.mark_component_dirty(entity_id, component_type);
                        }
                    }
                }

                loaded_entities.push(LoadedEntity {
                    entity_id,
                    component_types,
                });
                dirty.mark_entity_dirty(entity_id);
                dirty.mark_new_entity(entity_id);
            }
        }

        dirty.mark_meta_dirty();

        Self {
            metadata: WorldMetadata {
                next_entity_id: world.next_entity_id,
                version: world.version,
                entity_count,
            },
            namespace,
            loaded_entities,
            loaded_components,
            entity_buckets,
            dirty,
            view_baseline: None,
        }
    }

    fn check_view_baseline(&self, view: &SimpleWorld) -> Result<(), CougrError> {
        let baseline = self
            .view_baseline
            .as_ref()
            .ok_or(CougrError::StaleWorldView)?;

        if self.metadata.version != baseline.version
            || self.metadata.next_entity_id != baseline.next_entity_id
            || view.version < baseline.version
            || view.next_entity_id < baseline.next_entity_id
        {
            return Err(CougrError::StaleWorldView);
        }

        for entity_id in view.entity_components.keys().iter() {
            let unknown_existing = entity_id < baseline.next_entity_id
                && !baseline.loaded_entity_ids.contains(&entity_id);
            if unknown_existing || entity_id >= view.next_entity_id {
                return Err(CougrError::StaleWorldView);
            }
        }
        Ok(())
    }

    fn write_back_entity(
        &mut self,
        env: &Env,
        view: &SimpleWorld,
        entity_id: EntityId,
        view_types: &soroban_sdk::Vec<Symbol>,
    ) -> Result<(), CougrError> {
        if let Some(entity_index) = loaded_entity_index(&self.loaded_entities, entity_id) {
            let stored_types = self.loaded_entities[entity_index].component_types.clone();
            for component_type in stored_types.iter() {
                if !component_types_contains(view_types, &component_type) {
                    self.remove_component(entity_id, &component_type);
                }
            }
        }

        for component_type in view_types.iter() {
            let Some(data) = view.get_component(entity_id, &component_type) else {
                continue;
            };
            if self.get_component(entity_id, &component_type).as_ref() != Some(&data) {
                self.add_component(env, entity_id, component_type, data)?;
            }
        }
        Ok(())
    }

    fn load_entity_bucket(&mut self, env: &Env, bucket_number: u32) -> usize {
        if let Some(index) = self
            .entity_buckets
            .iter()
            .position(|bucket| bucket.bucket_number == bucket_number)
        {
            return index;
        }

        let key = keys::entity_bucket_key(env, &self.namespace, bucket_number);
        let entity_ids = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| soroban_sdk::Vec::new(env));
        self.entity_buckets.push(CachedEntityBucket {
            bucket_number,
            entity_ids,
            dirty: false,
        });
        self.entity_buckets.len() - 1
    }

    fn ensure_loaded_entity(
        &mut self,
        env: &Env,
        entity_id: EntityId,
        component_type: &Symbol,
    ) -> Result<(), CougrError> {
        if let Some(entity_index) = loaded_entity_index(&self.loaded_entities, entity_id) {
            if !component_types_contains(
                &self.loaded_entities[entity_index].component_types,
                component_type,
            ) {
                self.loaded_entities[entity_index]
                    .component_types
                    .push_back(component_type.clone());
            }
            return Ok(());
        }

        let key = keys::entity_key(env, &self.namespace, entity_id);
        let mut component_types = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(CougrError::EntityNotFound)?;
        if !component_types_contains(&component_types, component_type) {
            component_types.push_back(component_type.clone());
        }
        self.loaded_entities.push(LoadedEntity {
            entity_id,
            component_types,
        });
        Ok(())
    }

    fn upsert_loaded_component(
        &mut self,
        entity_id: EntityId,
        component_type: &Symbol,
        data: Bytes,
    ) {
        if let Some(component_index) =
            loaded_component_index(&self.loaded_components, entity_id, component_type)
        {
            self.loaded_components[component_index].data = data;
            return;
        }

        self.loaded_components.push(LoadedComponent {
            entity_id,
            component_type: component_type.clone(),
            data,
        });
    }

    fn flush_metadata(&self, env: &Env) {
        if self.dirty.is_meta_dirty() {
            let key = keys::meta_key(env, &self.namespace);
            env.storage().persistent().set(&key, &self.metadata);
        }
    }

    fn flush_entity_buckets(&self, env: &Env) {
        for bucket in &self.entity_buckets {
            if !bucket.dirty {
                continue;
            }

            let key = keys::entity_bucket_key(env, &self.namespace, bucket.bucket_number);
            if bucket.entity_ids.is_empty() {
                env.storage().persistent().remove(&key);
            } else {
                env.storage().persistent().set(&key, &bucket.entity_ids);
            }
        }
    }

    fn flush_entity_component_lists(&self, env: &Env) {
        for &entity_id in self.dirty.dirty_entities() {
            if let Some(entity_index) = loaded_entity_index(&self.loaded_entities, entity_id) {
                let key = keys::entity_key(env, &self.namespace, entity_id);
                env.storage()
                    .persistent()
                    .set(&key, &self.loaded_entities[entity_index].component_types);
            }
        }
    }

    fn flush_components(&self, env: &Env) {
        for (entity_id, component_type) in self.dirty.dirty_components() {
            if self.dirty.despawned().contains(entity_id) {
                continue;
            }

            if let Some(component_index) =
                loaded_component_index(&self.loaded_components, *entity_id, component_type)
            {
                let key = keys::component_key(env, &self.namespace, *entity_id, component_type);
                env.storage()
                    .persistent()
                    .set(&key, &self.loaded_components[component_index].data);
            }
        }
    }

    fn flush_removed_components(&self, env: &Env) {
        for (entity_id, component_type) in self.dirty.removed_components() {
            let key = keys::component_key(env, &self.namespace, *entity_id, component_type);
            env.storage().persistent().remove(&key);
        }
    }

    fn flush_despawned_entities(&self, env: &Env) {
        for &entity_id in self.dirty.despawned() {
            let entity_key = keys::entity_key(env, &self.namespace, entity_id);
            if let Some(component_types) = env
                .storage()
                .persistent()
                .get::<_, soroban_sdk::Vec<Symbol>>(&entity_key)
            {
                for i in 0..component_types.len() {
                    if let Some(component_type) = component_types.get(i) {
                        let component_key =
                            keys::component_key(env, &self.namespace, entity_id, &component_type);
                        env.storage().persistent().remove(&component_key);
                    }
                }
            }
            env.storage().persistent().remove(&entity_key);
        }
    }
}
