use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use crate::{
    config::ConfigStore,
    ffi::VUSessionHandle,
    field_session::{
        FieldSession,
        protocol::{FieldSessionId, UiState},
    },
    registers::Registers,
};

static SESSION_REGISTRY: OnceLock<SessionRegistry> = OnceLock::new();

pub(super) fn session_registry() -> &'static SessionRegistry {
    SESSION_REGISTRY
        .get_or_init(|| SessionRegistry::new(ConfigStore::default()))
}

pub(super) struct SessionRegistry {
    config: ConfigStore,
    state: Mutex<SessionRegistryState>,
}

struct SessionRegistryState {
    next_handle: VUSessionHandle,
    sessions: HashMap<VUSessionHandle, FieldSession>,
    registers: Registers,
}

pub(super) enum SessionRegistryError {
    HandleExhausted,
    InvalidHandle,
    LockPoisoned,
}

pub(super) struct CreatedSession {
    pub(super) handle: VUSessionHandle,
    pub(super) ui_state: UiState,
}

impl SessionRegistry {
    fn new(config: ConfigStore) -> Self {
        let state = SessionRegistryState {
            next_handle: 1,
            sessions: HashMap::new(),
            registers: Registers::new(config.clone()),
        };

        Self {
            config,
            state: Mutex::new(state),
        }
    }

    pub(super) fn create(
        &self,
    ) -> Result<CreatedSession, SessionRegistryError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SessionRegistryError::LockPoisoned)?;

        let id = state.next_handle;

        state.next_handle = id
            .checked_add(1)
            .ok_or(SessionRegistryError::HandleExhausted)?;

        let session =
            FieldSession::new(FieldSessionId(id), self.config.clone());
        let ui_state = session.ui_state();
        state.sessions.insert(id, session);

        Ok(CreatedSession {
            handle: id,
            ui_state,
        })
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

    pub(super) fn with_session<T>(
        &self,
        handle: VUSessionHandle,
        operation: impl FnOnce(&mut FieldSession) -> T,
    ) -> Result<T, SessionRegistryError> {
        self.with_session_and_registers(handle, |session, _| operation(session))
    }

    /// Runs one synchronous operation while holding the registry lock.
    /// The result cannot borrow the session. Do not reenter this registry from
    /// the closure: its mutex remains locked until the closure returns.
    pub(super) fn with_session_and_registers<T>(
        &self,
        handle: VUSessionHandle,
        operation: impl FnOnce(&mut FieldSession, &mut Registers) -> T,
    ) -> Result<T, SessionRegistryError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| SessionRegistryError::LockPoisoned)?;

        // We need to borrow the underlying struct mutably in order to access
        // the fields.
        let state = &mut *guard;

        let session = state
            .sessions
            .get_mut(&handle)
            .ok_or(SessionRegistryError::InvalidHandle)?;

        let registers = &mut state.registers;

        Ok(operation(session, registers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::test_support::independent_store;
    use crate::field_session::protocol::Mode;

    mod registers {
        use super::*;
        use crate::config::ClipboardMode;
        use crate::config::test_support::config_with_clipboard;
        use crate::field_session::test_support::session_clipboard_mode;
        use crate::registers::{
            PutSource, RegisterOperation, RegisterStyle, RegisterTarget,
            RegisterValue, RegisterWrite,
        };

        fn save_delete(
            registry: &SessionRegistry,
            handle: VUSessionHandle,
            text: &str,
        ) -> RegisterValue {
            let value = RegisterValue {
                text: text.encode_utf16().collect(),
                style: RegisterStyle::Characterwise,
            };

            registry
                .with_session_and_registers(handle, |_, registers| {
                    registers.write(RegisterWrite {
                        target: RegisterTarget::Default,
                        operation: RegisterOperation::Delete,
                        value: value.clone(),
                    })
                })
                .ok()
                .expect("write through a live session");

            value
        }

        fn put_source(
            registry: &SessionRegistry,
            handle: VUSessionHandle,
        ) -> Option<PutSource> {
            registry
                .with_session_and_registers(handle, |_, registers| {
                    registers.put_source(RegisterTarget::Default)
                })
                .ok()
                .expect("read through a live session")
        }

        #[test]
        fn open_sessions_and_registers_share_live_clipboard_settings() {
            let config = independent_store();
            let registry = SessionRegistry::new(config.clone());
            let first = registry.create().ok().expect("create first session");
            let saved = save_delete(&registry, first.handle, "one ");
            let mode = |handle| {
                registry
                    .with_session(handle, |session| {
                        session_clipboard_mode(session)
                    })
                    .ok()
                    .expect("read a live session's config")
            };

            assert_eq!(mode(first.handle), ClipboardMode::Independent);

            config.update(config_with_clipboard(ClipboardMode::UnnamedPlus));
            let second = registry.create().ok().expect("create second session");

            assert_eq!(mode(first.handle), ClipboardMode::UnnamedPlus);
            assert_eq!(mode(second.handle), ClipboardMode::UnnamedPlus);
            assert_eq!(
                put_source(&registry, first.handle),
                Some(PutSource::SystemClipboard)
            );

            config.update(config_with_clipboard(ClipboardMode::Independent));

            assert_eq!(mode(first.handle), ClipboardMode::Independent);
            assert_eq!(mode(second.handle), ClipboardMode::Independent);
            assert_eq!(
                put_source(&registry, second.handle),
                Some(PutSource::Local(saved))
            );
        }

        #[test]
        fn a_new_session_can_put_text_after_the_writer_is_released() {
            let registry = SessionRegistry::new(independent_store());
            let first = registry.create().ok().expect("create first session");
            let saved = save_delete(&registry, first.handle, "one ");

            assert!(registry.release(first.handle).is_ok());
            let next = registry.create().ok().expect("create next session");

            assert_eq!(
                put_source(&registry, next.handle),
                Some(PutSource::Local(saved))
            );
        }

        #[test]
        fn registries_keep_their_unnamed_registers_separate() {
            let a = SessionRegistry::new(independent_store());
            let b = SessionRegistry::new(independent_store());
            let first = a.create().ok().expect("create session in A");
            let second = b.create().ok().expect("create session in B");

            let one = save_delete(&a, first.handle, "one ");
            assert_eq!(put_source(&b, second.handle), None);

            let two = save_delete(&b, second.handle, "two ");

            assert_eq!(
                put_source(&a, first.handle),
                Some(PutSource::Local(one))
            );
            assert_eq!(
                put_source(&b, second.handle),
                Some(PutSource::Local(two))
            );
        }
    }

    #[test]
    fn creates_distinct_nonzero_handles_for_insert_sessions() {
        let registry = SessionRegistry::new(independent_store());
        let first = registry.create().ok().expect("create first session");
        let second = registry.create().ok().expect("create second session");

        assert_ne!(first.handle, 0);
        assert_ne!(second.handle, 0);
        assert_ne!(first.handle, second.handle);

        let state = registry.state.lock().unwrap();
        for created in [first, second] {
            assert_eq!(created.ui_state.mode, Mode::Insert);
            assert!(created.ui_state.pending_input.is_empty());
            let stored_ui =
                state.sessions.get(&created.handle).unwrap().ui_state();
            assert_eq!(created.ui_state, stored_ui);
        }
    }

    #[test]
    fn releasing_one_session_preserves_another_and_does_not_reuse_handle() {
        let registry = SessionRegistry::new(independent_store());
        let first =
            registry.create().ok().expect("create first session").handle;
        let second = registry
            .create()
            .ok()
            .expect("create second session")
            .handle;

        assert!(registry.release(first).is_ok());
        assert!(matches!(
            registry.release(first),
            Err(SessionRegistryError::InvalidHandle)
        ));
        let third = registry
            .create()
            .ok()
            .expect("create replacement session")
            .handle;
        assert_ne!(third, first);
        assert_ne!(third, second);
        assert!(registry.release(second).is_ok());
        assert!(registry.release(third).is_ok());
        assert!(registry.state.lock().unwrap().sessions.is_empty());
    }

    #[test]
    fn rejects_zero_and_unknown_handles_without_removing_live_sessions() {
        let registry = SessionRegistry::new(independent_store());
        let live = registry.create().ok().expect("create session").handle;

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
        let registry = SessionRegistry::new(independent_store());
        registry.state.lock().unwrap().next_handle = u64::MAX - 1;
        let last = registry
            .create()
            .ok()
            .expect("create final usable handle")
            .handle;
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
        let registry = SessionRegistry::new(independent_store());
        let live = registry.create().ok().expect("create session").handle;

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
