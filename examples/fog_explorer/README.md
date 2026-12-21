# fog_explorer

**Canonical** ZK circuit example demonstrating `circuits::fog_of_war` for private exploration.

## Purpose and pattern

This example showcases a verifiable "fog of war" map exploration. Players move around a private map commitment, proving that they only reveal cells within their current line-of-sight visibility radius, without publishing the full map layout or their exact positions on the public blockchain.

## Public contract API

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `init_map` | `width: u32`, `height: u32`, `visibility_radius: u32`, `map_root: BytesN<32>` | `Result<MapConfig, FogExplorerError>` | Stores the map configuration and the map commitment that every exploration proof is checked against. Can run only once. |
| `register_explorer` | `player: Address`, `explored_root: BytesN<32>` | `Result<ExplorerState, FogExplorerError>` | Requires `player`'s auth. Registers the player's starting explored-map commitment; an existing explorer cannot be registered again. |
| `explore` | `player: Address`, `map_root: BytesN<32>`, `prior_explored_root: BytesN<32>`, `next_explored_root: BytesN<32>`, `origin_x: i32`, `origin_y: i32`, `tile_x: i32`, `tile_y: i32`, `proof: Groth16Proof` | `Result<ExplorerState, FogExplorerError>` | Requires `player`'s auth. `map_root` must equal the stored map root and `prior_explored_root` the player's stored explored root. Verifies the proof and advances the explored root. |
| `explorer_state` | `player: Address` | `Result<ExplorerState, FogExplorerError>` | Returns the player's current exploration state. |

`FogExplorerError` covers re-initialization (`AlreadyInitialized`), a missing map or explorer (`NotInitialized`, `ExplorerNotFound`), a repeated registration (`AlreadyRegistered`), a map or explored root that differs from the stored one (`MapRootMismatch`, `StaleExploredRoot`), a transition that leaves the explored root unchanged (`UnchangedExploredRoot`), and a proof that does not verify (`InvalidProof`).

## Architecture overview

```
                         ┌───────────────┐
                         │    Player     │
                         └──────┬────────┘
                                │ Moves & Generates ZK Proof
                     ┌──────────▼──────────┐
                     │     FogExplorer     │
                     │ (Soroban Contract)  │
                     └──────────┬──────────┘
                                │ Loads Spec
                     ┌──────────▼──────────┐
                     │ circuits::          │
                     │  fog_of_war         │
                     └─────────────────────┘
```

The player proves off-chain that the update from `prior_explored_root` to `next_explored_root` only uncovers the tile `(tile_x, tile_y)` within a visibility radius of their player coordinates. The circuit computes `next_explored_root` as a Poseidon hash of the map root, the prior explored root, and the tile, so the proof is only as meaningful as the roots it is checked against: the contract builds the public inputs from the map root stored at `init_map` and the player's stored explored root, never from caller-chosen values.

## Storage model

Player exploration commitments and map layouts are stored in **Instance Storage** on-chain. Using instance storage guarantees fast state reads and writes during hot loops.

## Main gameplay flow

1. **Map Config**: Call `init_map` once with the map dimensions, visibility radius, and map commitment.
2. **Registration**: The explorer signs `register_explorer` to record their initial explored-map commitment.
3. **Exploration**: The explorer signs `explore` with a Groth16 proof built from the stored map root and their current explored root. Each accepted proof replaces the explored root, so the same proof cannot be applied twice.

## Cougr APIs used

- `circuits::fog_of_war`: Configures and handles verification of private line-of-sight map calculations.
- `zk::experimental::{FogOfWarSnapshot, FogOfWarTransition}`: Input structs for ZK state transition logic.
- `zk::Groth16Proof`: Cryptographic proof data container.

## Recommended testing approach

Use `GameHarness` and `test_fixtures` to mock ZK inputs and pipeline proof bytes. This allows testing successful proof verification paths without running full proving ceremonies in unit tests.

## Build and test commands

```bash
cargo test
stellar contract build
```

## Known limitations

- Grid coordinates are simplified.
- Map generation and parsing are managed off-chain.
- `init_map` is guarded only by running once, so whoever calls it first sets the map. Deploy and initialize in the same transaction.
- The proof does not bind the player. Two explorers registered with the same starting root can reuse each other's proofs, each signing for themselves. Closing this needs the player in the circuit's public inputs, or a per-player salted starting root.
- `origin_x` and `origin_y` are supplied by the caller and the contract does not track positions, so the visibility check bounds the tile only relative to a claimed origin. Binding the origin needs stored positions with movement rules, and a circuit change to commit the position.
- Exploring the same tile again produces a new explored root and counts as another reveal, because the circuit hashes each step rather than updating a set of tiles.
