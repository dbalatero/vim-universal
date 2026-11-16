use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use crate::{
    ffi::VUSessionHandle, field_session::FieldSession,
    field_session_protocol::FieldSessionId,
};

static SESSION_REGISTRY: OnceLock<SessionRegistry> = OnceLock::new();

pub(super) fn session_registry() -> &'static SessionRegistry {
    SESSION_REGISTRY.get_or_init(SessionRegistry::new)
}

pub(super) struct SessionRegistry {
    state: Mutex<SessionRegistryState>,
}

struct SessionRegistryState {
    next_handle: VUSessionHandle,
    sessions: HashMap<VUSessionHandle, FieldSession>,
}

pub(super) enum SessionRegistryError {
    HandleExhausted,
    InvalidHandle,
    LockPoisoned,
}

impl SessionRegistry {
    fn new() -> Self {
        let state = SessionRegistryState {
            next_handle: 1,
            sessions: HashMap::new(),
        };

        Self {
            state: Mutex::new(state),
        }
    }

    pub(super) fn create(
        &self,
    ) -> Result<VUSessionHandle, SessionRegistryError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SessionRegistryError::LockPoisoned)?;

        let id = state.next_handle;

        state.next_handle = id
            .checked_add(1)
            .ok_or(SessionRegistryError::HandleExhausted)?;

        let session = FieldSession::new(FieldSessionId(id));
        state.sessions.insert(id, session);

        Ok(id)
    }

    pub(super) fn release(
        &self,
        handle: VUSessionHandle,
    ) -> Result<(), SessionRegistryError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SessionRegistryError::LockPoisoned)?;

        state
            .sessions
            .remove(&handle)
            .map(|_| ())
            .ok_or(SessionRegistryError::InvalidHandle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field_session_protocol::Mode;

    #[test]
    fn creates_distinct_nonzero_handles_for_insert_sessions() {
        let registry = SessionRegistry::new();
        let first = registry.create().ok().expect("create first session");
        let second = registry.create().ok().expect("create second session");

        assert_ne!(first, 0);
        assert_ne!(second, 0);
        assert_ne!(first, second);

        let state = registry.state.lock().unwrap();
        for handle in [first, second] {
            let ui = state.sessions.get(&handle).unwrap().ui_state();
            assert_eq!(ui.mode, Mode::Insert);
            assert!(ui.pending_input.is_empty());
        }
    }

    #[test]
    fn releasing_one_session_preserves_another_and_does_not_reuse_handle() {
        let registry = SessionRegistry::new();
        let first = registry.create().ok().expect("create first session");
        let second = registry.create().ok().expect("create second session");

        assert!(registry.release(first).is_ok());
        assert!(matches!(
            registry.release(first),
            Err(SessionRegistryError::InvalidHandle)
        ));
        let third = registry.create().ok().expect("create replacement session");
        assert_ne!(third, first);
        assert_ne!(third, second);
        assert!(registry.release(second).is_ok());
        assert!(registry.release(third).is_ok());
        assert!(registry.state.lock().unwrap().sessions.is_empty());
    }

    #[test]
    fn rejects_zero_and_unknown_handles_without_removing_live_sessions() {
        let registry = SessionRegistry::new();
        let live = registry.create().ok().expect("create session");

        for handle in [0, u64::MAX] {
            assert!(matches!(
                registry.release(handle),
                Err(SessionRegistryError::InvalidHandle)
            ));
        }
        assert!(registry.release(live).is_ok());
    }

    #[test]
    fn exhaustion_does_not_wrap_or_remove_existing_sessions() {
        let registry = SessionRegistry::new();
        registry.state.lock().unwrap().next_handle = u64::MAX - 1;
        let last = registry.create().ok().expect("create final usable handle");
        assert_eq!(last, u64::MAX - 1);

        // Repeated failures must not advance or wrap the counter.
        for _ in 0..2 {
            assert!(matches!(
                registry.create(),
                Err(SessionRegistryError::HandleExhausted)
            ));
        }
        {
            let state = registry.state.lock().unwrap();
            assert_eq!(state.next_handle, u64::MAX);
            assert_eq!(state.sessions.len(), 1);
        }
        assert!(registry.release(last).is_ok());
        assert!(matches!(
            registry.create(),
            Err(SessionRegistryError::HandleExhausted)
        ));
    }

    #[test]
    fn poisoned_registry_rejects_creation_and_release() {
        let registry = SessionRegistry::new();
        let live = registry.create().ok().expect("create session");

        let panic = std::panic::catch_unwind(|| {
            let _guard = registry.state.lock().unwrap();
            panic!("simulate a panic while modifying the registry");
        });
        assert!(panic.is_err());

        assert!(matches!(
            registry.create(),
            Err(SessionRegistryError::LockPoisoned)
        ));
        assert!(matches!(
            registry.release(live),
            Err(SessionRegistryError::LockPoisoned)
        ));
    }
}
