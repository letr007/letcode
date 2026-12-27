use super::{ProtocolAdapter, ProtocolId, ProtocolIdError, adapters};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// An immutable registry of explicitly injected protocol adapters.
#[derive(Clone)]
pub struct ProtocolRegistry {
    adapters: Arc<BTreeMap<ProtocolId, Arc<dyn ProtocolAdapter>>>,
}

impl ProtocolRegistry {
    pub fn new(
        adapters: impl IntoIterator<Item = Arc<dyn ProtocolAdapter>>,
    ) -> Result<Self, RegistryError> {
        let mut registered = BTreeMap::new();
        for adapter in adapters {
            let protocol_id = adapter.protocol_id();
            if registered.insert(protocol_id.clone(), adapter).is_some() {
                return Err(RegistryError::DuplicateProtocol(protocol_id));
            }
        }
        Ok(Self {
            adapters: Arc::new(registered),
        })
    }

    /// Returns the executable built-in Responses, Completions, and Anthropic adapters.
    pub fn builtins() -> Self {
        Self::new(adapters::builtins()).expect("built-in protocol ids are unique")
    }

    pub fn lookup(&self, protocol_id: &ProtocolId) -> Option<Arc<dyn ProtocolAdapter>> {
        self.adapters.get(protocol_id).cloned()
    }

    pub fn lookup_str(&self, value: &str) -> Result<Arc<dyn ProtocolAdapter>, LookupError> {
        let protocol_id = ProtocolId::new(value).map_err(LookupError::InvalidId)?;
        self.lookup(&protocol_id)
            .ok_or(LookupError::NotRegistered(protocol_id))
    }

    pub fn ids(&self) -> impl Iterator<Item = &ProtocolId> {
        self.adapters.keys()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.adapters.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty()
    }
}

impl fmt::Debug for ProtocolRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProtocolRegistry")
            .field("protocol_ids", &self.ids().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    DuplicateProtocol(ProtocolId),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateProtocol(protocol_id) => {
                write!(f, "protocol adapter already registered: {protocol_id}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookupError {
    InvalidId(ProtocolIdError),
    NotRegistered(ProtocolId),
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(error) => error.fmt(f),
            Self::NotRegistered(protocol_id) => {
                write!(f, "protocol adapter is not registered: {protocol_id}")
            }
        }
    }
}

impl std::error::Error for LookupError {}
