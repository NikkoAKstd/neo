//! Mémoire intégrée : `MEMORY.md` et `USER.md` bornés, instantané figé pour le prompt,
//! outil `memory` (formes d'upstream `tools/memory_tool*.py`).
//!
//! Le contenu des fichiers est une donnée non fiable : il est filtré (`threat`), borné et
//! ne peut ni fabriquer un séparateur d'entrée ni un en-tête de bloc.

mod provider;
mod store;
mod threat;
mod tool;

pub use provider::{
    is_trivial_prompt, sanitize_snippet, LocalProvider, ManagerSettings, ManagerStats,
    MemoryManager, MemoryProvider, ProviderInit, FENCE_CLOSE, FENCE_OPEN,
};
pub use store::{
    MemoryLimits, MemoryOp, MemoryOutcome, MemoryRefusal, MemorySnapshot, MemoryStore,
    MemoryTarget, ENTRY_DELIMITER, MAX_OPERATIONS,
};
pub use threat::threat_findings;
pub use tool::{MemoryResolver, MemoryTool, MemoryWriteObserver};
