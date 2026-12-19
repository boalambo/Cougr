//! Storage key construction helpers for per-entity persistent storage.
//!
//! Storage key layout in Soroban persistent storage:
//! - `("cougr_meta",)` -> `WorldMetadata`
//! - `("cougr_ent", entity_id)` -> `Vec<Symbol>` (component types)
//! - `("cougr_cmp", entity_id, component_type)` -> `Bytes` (component data)
//! - `("cougr_idx", bucket_number)` -> `Vec<EntityId>` (default namespace)
//!
//! Non-default namespaces prefix each key with the namespace symbol. The
//! default namespace preserves the original metadata, entity, and component
//! keys.

use crate::simple_world::EntityId;
use soroban_sdk::{Env, IntoVal, Symbol, Val};

/// The namespace used by the original unnamespaced storage layout.
pub fn default_namespace(env: &Env) -> Symbol {
    Symbol::new(env, "cougr")
}

/// Storage key for world metadata.
pub fn meta_key(env: &Env, namespace: &Symbol) -> Val {
    let prefix = Symbol::new(env, "cougr_meta");
    if namespace == &default_namespace(env) {
        prefix.into_val(env)
    } else {
        (namespace.clone(), prefix).into_val(env)
    }
}

/// Storage key for an entity's component type list.
pub fn entity_key(env: &Env, namespace: &Symbol, entity_id: EntityId) -> Val {
    let prefix = Symbol::new(env, "cougr_ent");
    if namespace == &default_namespace(env) {
        (prefix, entity_id).into_val(env)
    } else {
        (namespace.clone(), prefix, entity_id).into_val(env)
    }
}

/// Storage key for a specific component on an entity.
pub fn component_key(
    env: &Env,
    namespace: &Symbol,
    entity_id: EntityId,
    component_type: &Symbol,
) -> Val {
    let prefix = Symbol::new(env, "cougr_cmp");
    if namespace == &default_namespace(env) {
        (prefix, entity_id, component_type.clone()).into_val(env)
    } else {
        (namespace.clone(), prefix, entity_id, component_type.clone()).into_val(env)
    }
}

/// Storage key for a bounded page of live entity IDs.
pub fn entity_bucket_key(env: &Env, namespace: &Symbol, bucket_number: u32) -> Val {
    let prefix = Symbol::new(env, "cougr_idx");
    if namespace == &default_namespace(env) {
        (prefix, bucket_number).into_val(env)
    } else {
        (namespace.clone(), prefix, bucket_number).into_val(env)
    }
}
