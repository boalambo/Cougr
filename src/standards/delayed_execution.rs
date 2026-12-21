use soroban_sdk::{contracttype, Bytes, Env, IntoVal, Symbol, Val, Vec};

use super::error::StandardsError;

const OPERATION_PREFIX: &str = "std_delay";
const OPERATION_IDS_PREFIX: &str = "std_delay_ids";
const NONCE_PREFIX: &str = "std_delay_n";
const PRUNE_CURSOR_PREFIX: &str = "std_delay_cursor";
const DEFAULT_MAX_PENDING: u32 = 32;
// Leave room in the transaction footprint for the integrating contract.
const MAX_PRUNE_BATCH: u32 = 64;
const TTL_BUFFER_LEDGERS: u64 = 1_024;

/// Storage-backed delayed execution queue.
///
/// The integrating contract must authenticate and authorize callers before
/// scheduling, cancelling or executing operations. This policy does not call
/// `require_auth`.
#[derive(Clone, Debug)]
pub struct DelayedExecutionPolicy {
    id: Symbol,
    max_pending: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DelayedOperation {
    pub operation_id: u64,
    pub action: Symbol,
    pub payload: Bytes,
    pub scheduled_at: u64,
    pub not_before: u64,
    pub expires_at: u64,
    pub executed: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DelayedExecutionScheduledEvent {
    pub operation_id: u64,
    pub action: Symbol,
    pub not_before: u64,
    pub expires_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DelayedExecutionCancelledEvent {
    pub operation_id: u64,
    pub action: Symbol,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DelayedExecutionExecutedEvent {
    pub operation_id: u64,
    pub action: Symbol,
    pub executed_at: u64,
}

impl DelayedExecutionPolicy {
    /// Allows up to 32 pending operations.
    pub fn new(id: Symbol) -> Self {
        Self::with_max_pending(id, DEFAULT_MAX_PENDING)
    }

    /// Use the same limit at every scheduling entrypoint for this ID.
    /// A zero limit disables scheduling without blocking cleanup or execution.
    /// Choose a limit that fits the contract's transaction budget. Scheduling
    /// may inspect every pending operation when the queue is full.
    pub fn with_max_pending(id: Symbol, max_pending: u32) -> Self {
        Self { id, max_pending }
    }

    /// Schedule an action after `delay` seconds with an inclusive `ttl` in seconds.
    /// The integrating contract must authenticate the caller first.
    pub fn schedule(
        &self,
        env: &Env,
        action: Symbol,
        payload: Bytes,
        delay: u64,
        ttl: u64,
    ) -> Result<DelayedExecutionScheduledEvent, StandardsError> {
        let now = env.ledger().timestamp();
        let not_before = now
            .checked_add(delay)
            .ok_or(StandardsError::ScheduleOverflow)?;
        let expires_at = not_before
            .checked_add(ttl)
            .ok_or(StandardsError::ScheduleOverflow)?;

        if self.max_pending == 0 {
            return Err(StandardsError::QueueFull);
        }
        let nonce_key = self.nonce_key(env);
        let current = env
            .storage()
            .persistent()
            .get::<_, u64>(&nonce_key)
            .unwrap_or(0);
        let operation_id = current
            .checked_add(1)
            .ok_or(StandardsError::ScheduleOverflow)?;

        let mut ids = self.operation_ids(env);
        if ids.len() >= self.max_pending {
            // Lowering the limit can leave an oversized queue. Require
            // explicit batches if one schedule would delete too many keys.
            let needed = ids.len() - self.max_pending + 1;
            if needed > MAX_PRUNE_BATCH {
                return Err(StandardsError::QueueFull);
            }
            let len = ids.len();
            let expired = self.drain_expired(env, &mut ids, 0..len, needed);
            if ids.len() >= self.max_pending {
                return Err(StandardsError::QueueFull);
            }
            self.delete_expired(env, expired);
        }

        let operation = DelayedOperation {
            operation_id,
            action: action.clone(),
            payload,
            scheduled_at: now,
            not_before,
            expires_at,
            executed: false,
        };

        let key = self.operation_key(env, operation_id);
        let storage = env.storage().persistent();
        storage.set(&key, &operation);
        // Timestamps are seconds, storage TTLs are ledgers. Budget one ledger
        // per second plus a buffer, capped before narrowing to u32.
        let lifetime = (expires_at - now)
            .saturating_add(TTL_BUFFER_LEDGERS)
            .min(u64::from(env.storage().max_ttl())) as u32;
        storage.extend_ttl(&key, lifetime, lifetime);

        ids.push_back(operation_id);
        Self::store_metadata(env, &self.operation_ids_key(env), &ids);
        Self::store_metadata(env, &nonce_key, &operation_id);

        Ok(DelayedExecutionScheduledEvent {
            operation_id,
            action,
            not_before: operation.not_before,
            expires_at: operation.expires_at,
        })
    }

    /// Executed operations retain their metadata with an empty payload.
    pub fn operation(&self, env: &Env, operation_id: u64) -> Option<DelayedOperation> {
        env.storage()
            .persistent()
            .get(&self.operation_key(env, operation_id))
    }

    pub fn pending_operations(&self, env: &Env) -> Vec<DelayedOperation> {
        let now = env.ledger().timestamp();
        let mut operations = Vec::new(env);

        for id in self.operation_ids(env) {
            if let Some(operation) = self.operation(env, id) {
                if !operation.executed && now <= operation.expires_at {
                    operations.push_back(operation);
                }
            }
        }

        operations
    }

    /// Inspect at most `max_to_prune` entries (up to 64) and return the number removed.
    /// Repeated calls continue toward the oldest entry, then start a new pass.
    pub fn prune_expired(&self, env: &Env, max_to_prune: u32) -> u32 {
        let max_to_prune = max_to_prune.min(MAX_PRUNE_BATCH);
        if max_to_prune == 0 {
            return 0;
        }
        let mut ids = self.operation_ids(env);
        let cursor = (Symbol::new(env, PRUNE_CURSOR_PREFIX), self.id.clone());
        let storage = env.storage().persistent();
        // Walk backwards so appending new IDs cannot starve older entries.
        // A full pass always covers the entire queue, even after a partial one.
        let end = if max_to_prune >= ids.len() {
            ids.len()
        } else {
            storage
                .get::<_, u32>(&cursor)
                .unwrap_or(ids.len())
                .min(ids.len())
        };
        let start = end.saturating_sub(max_to_prune);
        let expired = self.drain_expired(env, &mut ids, start..end, max_to_prune);
        let removed = expired.len();
        if removed > 0 {
            self.delete_expired(env, expired);
            Self::store_metadata(env, &self.operation_ids_key(env), &ids);
        }
        if start == 0 {
            storage.remove(&cursor);
        } else {
            Self::store_metadata(env, &cursor, &start);
        }
        removed
    }

    /// The integrating contract must authenticate the caller before cancellation.
    pub fn cancel(
        &self,
        env: &Env,
        operation_id: u64,
    ) -> Result<DelayedExecutionCancelledEvent, StandardsError> {
        let operation = self
            .operation(env, operation_id)
            .ok_or(StandardsError::OperationNotFound)?;

        if operation.executed {
            return Err(StandardsError::OperationAlreadyExecuted);
        }

        self.remove_operation(env, operation_id);

        Ok(DelayedExecutionCancelledEvent {
            operation_id,
            action: operation.action,
        })
    }

    /// Execute without returning the payload. The caller must be authenticated
    /// by the integrating contract.
    pub fn execute_ready(
        &self,
        env: &Env,
        operation_id: u64,
    ) -> Result<DelayedExecutionExecutedEvent, StandardsError> {
        self.execute_ready_payload(env, operation_id, None)
            .map(|(_, event)| event)
    }

    /// Verify the time window and optional action before consuming the operation.
    /// Authenticate the caller first, then use the returned payload in the same
    /// invocation. A mismatch leaves the operation pending.
    pub fn execute_ready_payload(
        &self,
        env: &Env,
        operation_id: u64,
        expected_action: Option<&Symbol>,
    ) -> Result<(DelayedOperation, DelayedExecutionExecutedEvent), StandardsError> {
        let mut operation = self
            .operation(env, operation_id)
            .ok_or(StandardsError::OperationNotFound)?;

        if operation.executed {
            return Err(StandardsError::OperationAlreadyExecuted);
        }

        let now = env.ledger().timestamp();
        if now < operation.not_before {
            return Err(StandardsError::OperationNotReady);
        }
        if now > operation.expires_at {
            return Err(StandardsError::OperationExpired);
        }
        if expected_action.is_some_and(|action| action != &operation.action) {
            return Err(StandardsError::OperationActionMismatch);
        }

        operation.executed = true;
        let marker = DelayedOperation {
            payload: Bytes::new(env),
            ..operation.clone()
        };
        env.storage()
            .persistent()
            .set(&self.operation_key(env, operation_id), &marker);
        self.remove_operation_id(env, operation_id);

        let event = DelayedExecutionExecutedEvent {
            operation_id,
            action: operation.action.clone(),
            executed_at: now,
        };
        Ok((operation, event))
    }

    // Shared keys must outlive the longest pending window, even when the
    // latest operation has a shorter delay.
    fn store_metadata(env: &Env, key: &(Symbol, Symbol), value: &impl IntoVal<Env, Val>) {
        let storage = env.storage().persistent();
        storage.set(key, value);
        let max = env.storage().max_ttl();
        storage.extend_ttl(key, max, max);
    }

    fn drain_expired(
        &self,
        env: &Env,
        ids: &mut Vec<u64>,
        range: core::ops::Range<u32>,
        max_removed: u32,
    ) -> Vec<u64> {
        let now = env.ledger().timestamp();
        let mut expired = Vec::new(env);
        for i in range.rev() {
            let id = ids.get_unchecked(i);
            if self
                .operation(env, id)
                .is_none_or(|op| !op.executed && now > op.expires_at)
            {
                expired.push_back(id);
                ids.remove(i);
                if expired.len() == max_removed {
                    break;
                }
            }
        }
        expired
    }

    fn delete_expired(&self, env: &Env, expired: Vec<u64>) {
        for id in expired {
            env.storage()
                .persistent()
                .remove(&self.operation_key(env, id));
        }
    }

    fn remove_operation(&self, env: &Env, operation_id: u64) {
        env.storage()
            .persistent()
            .remove(&self.operation_key(env, operation_id));
        self.remove_operation_id(env, operation_id);
    }

    fn remove_operation_id(&self, env: &Env, operation_id: u64) {
        let mut ids = self.operation_ids(env);
        if let Ok(index) = ids.binary_search(operation_id) {
            ids.remove(index);
            Self::store_metadata(env, &self.operation_ids_key(env), &ids);
        }
    }

    fn operation_ids(&self, env: &Env) -> Vec<u64> {
        env.storage()
            .persistent()
            .get(&self.operation_ids_key(env))
            .unwrap_or_else(|| Vec::new(env))
    }

    fn operation_key(&self, env: &Env, operation_id: u64) -> (Symbol, Symbol, u64) {
        (
            Symbol::new(env, OPERATION_PREFIX),
            self.id.clone(),
            operation_id,
        )
    }

    fn operation_ids_key(&self, env: &Env) -> (Symbol, Symbol) {
        (Symbol::new(env, OPERATION_IDS_PREFIX), self.id.clone())
    }

    fn nonce_key(&self, env: &Env) -> (Symbol, Symbol) {
        (Symbol::new(env, NONCE_PREFIX), self.id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soroban_sdk::{
        contract, contractimpl, symbol_short,
        testutils::{storage::Persistent as _, Ledger as _},
    };

    #[contract]
    struct TestContract;

    #[contractimpl]
    impl TestContract {}

    fn schedule_action(
        module: &DelayedExecutionPolicy,
        env: &Env,
        ttl: u64,
    ) -> Result<u64, StandardsError> {
        module
            .schedule(env, symbol_short!("ACT"), Bytes::new(env), 0, ttl)
            .map(|event| event.operation_id)
    }

    #[test]
    fn full_queue_rejects_without_consuming_an_operation_id() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let disabled = DelayedExecutionPolicy::with_max_pending(symbol_short!("delay"), 0);
        let module = DelayedExecutionPolicy::with_max_pending(symbol_short!("delay"), 1);

        env.as_contract(&contract_id, || {
            assert_eq!(
                schedule_action(&disabled, &env, 10),
                Err(StandardsError::QueueFull)
            );
            assert_eq!(schedule_action(&module, &env, 10), Ok(1));
            assert_eq!(
                schedule_action(&module, &env, 10),
                Err(StandardsError::QueueFull)
            );
            module.cancel(&env, 1).unwrap();
            assert_eq!(schedule_action(&module, &env, 10), Ok(2));
        });
    }

    #[test]
    fn lowering_the_limit_does_not_partially_prune_on_rejection() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let id = symbol_short!("delay");
        let original = DelayedExecutionPolicy::new(id.clone());
        let smaller = DelayedExecutionPolicy::with_max_pending(id, 1);

        env.as_contract(&contract_id, || {
            let expired = schedule_action(&original, &env, 0).unwrap();
            let live = schedule_action(&original, &env, 10).unwrap();
            env.ledger().set_timestamp(env.ledger().timestamp() + 1);
            assert_eq!(
                schedule_action(&smaller, &env, 10),
                Err(StandardsError::QueueFull)
            );
            assert!(smaller.operation(&env, expired).is_some());
            assert_eq!(smaller.prune_expired(&env, 2), 1);
            smaller.cancel(&env, live).unwrap();
            assert_eq!(schedule_action(&smaller, &env, 10), Ok(live + 1));
        });
    }

    #[test]
    fn schedule_reclaims_expired_slots_and_preserves_pending_order() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::with_max_pending(symbol_short!("delay"), 3);

        env.as_contract(&contract_id, || {
            env.ledger().with_mut(|li| li.timestamp = 100);
            let first = schedule_action(&module, &env, 10).unwrap();
            let expired = schedule_action(&module, &env, 5).unwrap();
            let last = schedule_action(&module, &env, 20).unwrap();

            env.ledger().with_mut(|li| li.timestamp = 110);
            let pending = module.pending_operations(&env);
            assert_eq!(pending.len(), 2);
            assert_eq!(pending.get(0).unwrap().operation_id, first);
            assert_eq!(pending.get(1).unwrap().operation_id, last);
            assert!(module.operation(&env, expired).is_some());

            let next = schedule_action(&module, &env, 10).unwrap();
            assert!(module.operation(&env, expired).is_none());
            assert_eq!(
                module.operation_ids(&env),
                Vec::from_array(&env, [first, last, next])
            );
        });
    }

    #[test]
    fn schedule_finds_an_expired_slot_beyond_the_first_pruning_batch() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module =
            DelayedExecutionPolicy::with_max_pending(symbol_short!("delay"), MAX_PRUNE_BATCH + 1);

        env.as_contract(&contract_id, || {
            for _ in 0..MAX_PRUNE_BATCH {
                schedule_action(&module, &env, 10).unwrap();
            }
            let expired = schedule_action(&module, &env, 0).unwrap();
            env.ledger().set_timestamp(env.ledger().timestamp() + 1);
            assert_eq!(schedule_action(&module, &env, 10), Ok(expired + 1));
            assert!(module.operation(&env, expired).is_none());
        });
    }

    #[test]
    fn large_queues_reclaim_one_slot_on_schedule_and_prune_in_batches() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let capacity = MAX_PRUNE_BATCH + 2;
        let module = DelayedExecutionPolicy::with_max_pending(symbol_short!("delay"), capacity);

        env.as_contract(&contract_id, || {
            for _ in 0..capacity {
                schedule_action(&module, &env, 0).unwrap();
            }
            env.ledger().set_timestamp(env.ledger().timestamp() + 1);
            let next = schedule_action(&module, &env, 10).unwrap();
            assert_eq!(module.operation_ids(&env).len(), capacity);
            // The first batch also inspects the newly scheduled, live entry.
            assert_eq!(module.prune_expired(&env, u32::MAX), MAX_PRUNE_BATCH - 1);
            assert_eq!(module.prune_expired(&env, u32::MAX), 2);
            assert_eq!(module.operation_ids(&env), Vec::from_array(&env, [next]));
        });
    }

    #[test]
    fn bounded_pruning_resumes_past_live_operations() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::with_max_pending(symbol_short!("delay"), 3);

        env.as_contract(&contract_id, || {
            env.ledger().with_mut(|li| li.timestamp = 100);
            let oldest = schedule_action(&module, &env, 1).unwrap();
            let middle = schedule_action(&module, &env, 2).unwrap();
            let live = schedule_action(&module, &env, 10).unwrap();
            env.ledger().with_mut(|li| li.timestamp = 110);

            assert_eq!(module.prune_expired(&env, 0), 0);
            assert_eq!(module.prune_expired(&env, 1), 0);
            assert_eq!(module.prune_expired(&env, 1), 1);
            assert!(module.operation(&env, middle).is_none());
            assert!(module.operation(&env, oldest).is_some());
            assert_eq!(module.prune_expired(&env, 1), 1);
            assert!(module.operation(&env, oldest).is_none());
            assert_eq!(module.operation_ids(&env), Vec::from_array(&env, [live]));
        });
    }

    #[test]
    fn verified_execution_returns_the_scheduled_bytes_only_once() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::with_max_pending(symbol_short!("delay"), 1);

        env.as_contract(&contract_id, || {
            let action = symbol_short!("UPGRADE");
            let payload = Bytes::from_array(&env, &[0, 1, 255, 0]);
            let scheduled = module
                .schedule(&env, action.clone(), payload.clone(), 10, 5)
                .unwrap();
            let id = scheduled.operation_id;
            env.ledger().set_timestamp(scheduled.not_before);
            assert_eq!(
                module.execute_ready_payload(&env, id, Some(&symbol_short!("OTHER"))),
                Err(StandardsError::OperationActionMismatch)
            );
            assert_eq!(
                module.pending_operations(&env).get(0).unwrap().payload,
                payload
            );

            env.ledger().set_timestamp(scheduled.expires_at);
            let (operation, event) = module
                .execute_ready_payload(&env, id, Some(&action))
                .unwrap();
            assert_eq!(operation.payload, payload);
            assert!(operation.executed);
            assert_eq!(
                event,
                DelayedExecutionExecutedEvent {
                    operation_id: id,
                    action,
                    executed_at: scheduled.expires_at,
                }
            );
            let marker = module.operation(&env, id).unwrap();
            assert!(marker.executed);
            assert!(marker.payload.is_empty());
            assert!(module.operation_ids(&env).is_empty());
            assert_eq!(
                module.execute_ready_payload(&env, id, None),
                Err(StandardsError::OperationAlreadyExecuted)
            );
            assert_eq!(
                module.execute_ready(&env, id),
                Err(StandardsError::OperationAlreadyExecuted)
            );
            assert_eq!(schedule_action(&module, &env, 1), Ok(id + 1));
        });
    }

    #[test]
    fn execute_ready_enforces_both_ends_of_the_window() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::new(symbol_short!("delay"));

        env.as_contract(&contract_id, || {
            let scheduled = module
                .schedule(&env, symbol_short!("ACT"), Bytes::new(&env), 1, 0)
                .unwrap();
            let id = scheduled.operation_id;
            assert_eq!(
                module.execute_ready(&env, id),
                Err(StandardsError::OperationNotReady)
            );
            env.ledger().set_timestamp(scheduled.expires_at + 1);
            assert_eq!(
                module.execute_ready(&env, id),
                Err(StandardsError::OperationExpired)
            );
            assert_eq!(module.prune_expired(&env, 1), 1);
            assert_eq!(
                module.execute_ready(&env, id),
                Err(StandardsError::OperationNotFound)
            );
        });
    }

    #[test]
    fn schedule_extends_storage_and_index_updates_refresh_the_ttl() {
        let env = Env::default();
        env.ledger().set_min_persistent_entry_ttl(2);
        env.ledger().set_max_entry_ttl(10_000);
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::new(symbol_short!("delay"));

        env.as_contract(&contract_id, || {
            let storage = env.storage().persistent();
            let ids = module.operation_ids_key(&env);
            let nonce = module.nonce_key(&env);
            let long = module
                .schedule(&env, symbol_short!("ACT"), Bytes::new(&env), 2_000, 100)
                .unwrap();
            let lifetime = storage.get_ttl(&module.operation_key(&env, long.operation_id));
            assert!(lifetime > 2_100);
            assert!(storage.get_ttl(&ids) >= lifetime);
            assert!(storage.get_ttl(&nonce) >= lifetime);

            env.ledger()
                .set_sequence_number(env.ledger().sequence() + 1);
            let short = schedule_action(&module, &env, 1).unwrap();
            let max = env.storage().max_ttl();
            assert_eq!(storage.get_ttl(&nonce), max);
            env.ledger()
                .set_sequence_number(env.ledger().sequence() + 1);
            assert!(storage.get_ttl(&ids) < max);
            module.cancel(&env, short).unwrap();
            assert_eq!(storage.get_ttl(&ids), max);

            env.ledger().set_timestamp(0);
            let capped = schedule_action(&module, &env, u64::MAX).unwrap();
            assert_eq!(storage.get_ttl(&module.operation_key(&env, capped)), max);
        });
    }

    #[test]
    fn schedule_delay_overflow_returns_schedule_overflow() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::new(symbol_short!("delay"));

        env.as_contract(&contract_id, || {
            env.ledger().with_mut(|li| {
                li.timestamp = 100;
            });

            let res = module.schedule(&env, symbol_short!("ACT"), Bytes::new(&env), u64::MAX, 10);
            assert_eq!(res, Err(StandardsError::ScheduleOverflow));
        });
    }

    #[test]
    fn schedule_ttl_overflow_returns_schedule_overflow() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::new(symbol_short!("delay"));

        env.as_contract(&contract_id, || {
            env.ledger().with_mut(|li| {
                li.timestamp = 100;
            });

            let res = module.schedule(&env, symbol_short!("ACT"), Bytes::new(&env), 10, u64::MAX);
            assert_eq!(res, Err(StandardsError::ScheduleOverflow));
        });
    }

    #[test]
    fn cancel_on_executed_operation_returns_error_and_preserves_storage() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::new(symbol_short!("delay"));

        env.as_contract(&contract_id, || {
            env.ledger().with_mut(|li| {
                li.timestamp = 100;
            });

            let scheduled = module
                .schedule(&env, symbol_short!("ACT"), Bytes::new(&env), 10, 20)
                .unwrap();

            env.ledger().with_mut(|li| {
                li.timestamp = 111;
            });
            module.execute_ready(&env, scheduled.operation_id).unwrap();

            // Cancelling executed operation returns OperationAlreadyExecuted
            let cancel_res = module.cancel(&env, scheduled.operation_id);
            assert_eq!(cancel_res, Err(StandardsError::OperationAlreadyExecuted));

            // Record remains in storage with executed == true
            let op = module.operation(&env, scheduled.operation_id).unwrap();
            assert!(op.executed);
        });
    }

    #[test]
    fn next_operation_id_overflow_returns_schedule_overflow() {
        let env = Env::default();
        let contract_id = env.register(TestContract, ());
        let module = DelayedExecutionPolicy::new(symbol_short!("delay"));

        env.as_contract(&contract_id, || {
            env.storage()
                .persistent()
                .set(&module.nonce_key(&env), &u64::MAX);

            let res = module.schedule(&env, symbol_short!("ACT"), Bytes::new(&env), 10, 20);
            assert_eq!(res, Err(StandardsError::ScheduleOverflow));
        });
    }
}
