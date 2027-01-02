use std::sync::Arc;

use arc_swap::ArcSwap;

#[derive(Debug, Clone, Default)]
pub(crate) struct Config {
    pub clipboard: ClipboardConfig,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClipboardConfig {
    pub mode: ClipboardMode,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ClipboardMode {
    Independent,
    #[default]
    UnnamedPlus,
}

#[derive(Clone, Default)]
pub(crate) struct ConfigStore {
    config: Arc<ArcSwap<Config>>,
}

impl ConfigStore {
    pub(crate) fn new(config: Config) -> Self {
        Self {
            config: Arc::new(ArcSwap::from_pointee(config)),
        }
    }

    pub(crate) fn get(&self) -> Arc<Config> {
        self.config.load_full()
    }

    pub(crate) fn update(&self, config: Config) {
        self.config.store(Arc::new(config));
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn config_with_clipboard(mode: ClipboardMode) -> Config {
        Config {
            clipboard: ClipboardConfig { mode },
        }
    }

    pub(crate) fn independent_store() -> ConfigStore {
        ConfigStore::new(config_with_clipboard(ClipboardMode::Independent))
    }

    pub(crate) fn unnamed_plus_store() -> ConfigStore {
        ConfigStore::new(config_with_clipboard(ClipboardMode::UnnamedPlus))
    }
}

#[cfg(test)]
mod tests {
    mod config_store {
        use crate::config::ClipboardMode;
        use crate::config::test_support::{
            config_with_clipboard, independent_store, unnamed_plus_store,
        };

        #[test]
        fn updates_are_visible_across_clones() {
            let store = independent_store();
            let other = store.clone();

            store.update(config_with_clipboard(ClipboardMode::UnnamedPlus));

            assert_eq!(other.get().clipboard.mode, ClipboardMode::UnnamedPlus);

            other.update(config_with_clipboard(ClipboardMode::Independent));

            assert_eq!(store.get().clipboard.mode, ClipboardMode::Independent);
        }

        #[test]
        fn existing_snapshot_keeps_its_values_after_an_update() {
            let store = unnamed_plus_store();
            let snapshot = store.get();

            store.update(config_with_clipboard(ClipboardMode::Independent));

            assert_eq!(snapshot.clipboard.mode, ClipboardMode::UnnamedPlus);
            assert_eq!(store.get().clipboard.mode, ClipboardMode::Independent);
        }

        #[test]
        fn separately_created_stores_are_isolated() {
            let first = independent_store();
            let second = independent_store();

            first.update(config_with_clipboard(ClipboardMode::UnnamedPlus));

            assert_eq!(first.get().clipboard.mode, ClipboardMode::UnnamedPlus);
            assert_eq!(second.get().clipboard.mode, ClipboardMode::Independent);
        }
    }
}
