//! In-memory registry of channel adapters keyed by adapter name.

use std::collections::HashMap;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::types::{ChannelAdapter, ChannelError};

type AdapterMap = HashMap<String, Arc<dyn ChannelAdapter>>;

/// Shared adapter registry. Cloning the registry shares the same adapter map.
#[derive(Clone, Default)]
pub struct ChannelRegistry {
    adapters: Arc<RwLock<AdapterMap>>,
}

impl ChannelRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an adapter. Names must be unique and non-empty.
    pub fn register(&self, adapter: Arc<dyn ChannelAdapter>) -> Result<(), ChannelError> {
        let name = adapter.name().trim().to_owned();
        if name.is_empty() {
            return Err(ChannelError::Validation(
                "channel adapter name must not be empty".to_owned(),
            ));
        }
        let mut adapters = self.write();
        if adapters.contains_key(&name) {
            return Err(ChannelError::Conflict(format!(
                "channel adapter '{name}' is already registered"
            )));
        }
        adapters.insert(name, adapter);
        Ok(())
    }

    /// Convenience wrapper around [`ChannelRegistry::register`].
    pub fn register_adapter<A>(&self, adapter: A) -> Result<(), ChannelError>
    where
        A: ChannelAdapter + 'static,
    {
        self.register(Arc::new(adapter))
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn ChannelAdapter>> {
        self.read().get(name.trim()).cloned()
    }

    /// All adapters, sorted by name for deterministic output.
    pub fn list(&self) -> Vec<Arc<dyn ChannelAdapter>> {
        let mut adapters: Vec<_> = self.read().values().cloned().collect();
        adapters.sort_by_key(|adapter| adapter.name().to_owned());
        adapters
    }

    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.read().keys().cloned().collect();
        names.sort();
        names
    }

    pub fn len(&self) -> usize {
        self.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    fn read(&self) -> RwLockReadGuard<'_, AdapterMap> {
        self.adapters
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, AdapterMap> {
        self.adapters
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::CliAdapter;

    #[test]
    fn registers_gets_and_lists_adapters_by_name() {
        let registry = ChannelRegistry::new();
        assert!(registry.is_empty());

        registry
            .register_adapter(CliAdapter::with_name_silent("zeta"))
            .unwrap();
        registry
            .register_adapter(CliAdapter::with_name_silent("alpha"))
            .unwrap();

        assert_eq!(registry.len(), 2);
        assert_eq!(registry.names(), vec!["alpha", "zeta"]);
        assert_eq!(
            registry
                .list()
                .iter()
                .map(|adapter| adapter.name().to_owned())
                .collect::<Vec<_>>(),
            vec!["alpha", "zeta"]
        );
        assert!(registry.get("alpha").is_some());
        assert!(registry.get("missing").is_none());
    }

    #[test]
    fn rejects_duplicate_and_empty_names() {
        let registry = ChannelRegistry::new();
        registry
            .register_adapter(CliAdapter::with_name_silent("cli"))
            .unwrap();
        let duplicate = registry.register_adapter(CliAdapter::with_name_silent("cli"));
        assert!(matches!(duplicate, Err(ChannelError::Conflict(_))));

        let empty = registry.register_adapter(CliAdapter::with_name_silent("  "));
        assert!(matches!(empty, Err(ChannelError::Validation(_))));
        assert_eq!(registry.len(), 1);
    }
}
