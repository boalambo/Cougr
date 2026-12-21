//! fog_explorer - canonical Cougr ZK circuits example for fog-of-war exploration.

#![no_std]
// `explore` takes one argument per public input of the fog-of-war circuit, and
// `#[contractimpl]` repeats that signature in generated code.
#![allow(clippy::too_many_arguments)]

use cougr_core::circuits::fog_of_war;
use cougr_core::zk::experimental::{FogOfWarSnapshot, FogOfWarTransition};
use cougr_core::zk::Groth16Proof;
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, symbol_short, Address, BytesN, Env, Symbol,
};

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum FogExplorerError {
    AlreadyInitialized = 1,
    NotInitialized = 2,
    InvalidMapConfig = 3,
    AlreadyRegistered = 4,
    ExplorerNotFound = 5,
    MapRootMismatch = 6,
    StaleExploredRoot = 7,
    UnchangedExploredRoot = 8,
    InvalidProof = 9,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MapConfig {
    pub width: u32,
    pub height: u32,
    pub visibility_radius: u32,
    pub map_root: BytesN<32>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExplorerState {
    pub player: Address,
    pub explored_root: BytesN<32>,
    pub reveals: u32,
}

#[contract]
#[derive(Clone)]
pub struct FogExplorer;

#[contractimpl]
impl FogExplorer {
    /// Configure the map once. The map root is stored so every exploration
    /// proof is checked against this map and not one the caller supplies.
    pub fn init_map(
        env: Env,
        width: u32,
        height: u32,
        visibility_radius: u32,
        map_root: BytesN<32>,
    ) -> Result<MapConfig, FogExplorerError> {
        if env.storage().instance().has(&map_key(&env)) {
            return Err(FogExplorerError::AlreadyInitialized);
        }
        fog_of_war(&env, width, height, visibility_radius)
            .map_err(|_| FogExplorerError::InvalidMapConfig)?;

        let config = MapConfig {
            width,
            height,
            visibility_radius,
            map_root,
        };
        env.storage().instance().set(&map_key(&env), &config);
        Ok(config)
    }

    pub fn register_explorer(
        env: Env,
        player: Address,
        explored_root: BytesN<32>,
    ) -> Result<ExplorerState, FogExplorerError> {
        player.require_auth();

        let key = explorer_key(&env, &player);
        if env.storage().instance().has(&key) {
            return Err(FogExplorerError::AlreadyRegistered);
        }

        let state = ExplorerState {
            player,
            explored_root,
            reveals: 0,
        };
        env.storage().instance().set(&key, &state);
        Ok(state)
    }

    /// Verify one exploration step and advance the player's explored root.
    ///
    /// `map_root` and `prior_explored_root` must equal the stored values: the
    /// proof only binds the transition to the roots given as public inputs, so
    /// accepting caller-chosen roots would let a player prove exploration of
    /// an invented map or from an arbitrary starting point.
    pub fn explore(
        env: Env,
        player: Address,
        map_root: BytesN<32>,
        prior_explored_root: BytesN<32>,
        next_explored_root: BytesN<32>,
        origin_x: i32,
        origin_y: i32,
        tile_x: i32,
        tile_y: i32,
        proof: Groth16Proof,
    ) -> Result<ExplorerState, FogExplorerError> {
        player.require_auth();

        let config = load_config(&env)?;
        if map_root != config.map_root {
            return Err(FogExplorerError::MapRootMismatch);
        }
        let key = explorer_key(&env, &player);
        let mut state = load_explorer(&env, &key)?;
        if prior_explored_root != state.explored_root {
            return Err(FogExplorerError::StaleExploredRoot);
        }
        // The circuit derives the next root by hashing the prior one, so a
        // valid proof never leaves it unchanged; reject before verifying.
        if next_explored_root == prior_explored_root {
            return Err(FogExplorerError::UnchangedExploredRoot);
        }

        let spec = fog_of_war(&env, config.width, config.height, config.visibility_radius)
            .map_err(|_| FogExplorerError::InvalidMapConfig)?;
        let snapshot = FogOfWarSnapshot {
            map_root: config.map_root,
            explored_root: state.explored_root.clone(),
            origin_x,
            origin_y,
            visibility_radius: config.visibility_radius,
        };
        let transition = FogOfWarTransition {
            prior_explored_root: state.explored_root.clone(),
            next_explored_root: next_explored_root.clone(),
            tile_x,
            tile_y,
        };
        let verified = spec
            .verify_fog_exploration(&env, &proof, &snapshot, &transition)
            .unwrap_or(false);
        if !verified {
            return Err(FogExplorerError::InvalidProof);
        }

        state.explored_root = next_explored_root;
        state.reveals = state.reveals.saturating_add(1);
        env.storage().instance().set(&key, &state);
        Ok(state)
    }

    pub fn explorer_state(env: Env, player: Address) -> Result<ExplorerState, FogExplorerError> {
        load_explorer(&env, &explorer_key(&env, &player))
    }
}

fn load_config(env: &Env) -> Result<MapConfig, FogExplorerError> {
    env.storage()
        .instance()
        .get(&map_key(env))
        .ok_or(FogExplorerError::NotInitialized)
}

fn load_explorer(env: &Env, key: &(Symbol, Address)) -> Result<ExplorerState, FogExplorerError> {
    env.storage()
        .instance()
        .get(key)
        .ok_or(FogExplorerError::ExplorerNotFound)
}

fn map_key(_env: &Env) -> Symbol {
    symbol_short!("map")
}

fn explorer_key(_env: &Env, player: &Address) -> (Symbol, Address) {
    (symbol_short!("expl"), player.clone())
}

#[cfg(test)]
mod tests;
