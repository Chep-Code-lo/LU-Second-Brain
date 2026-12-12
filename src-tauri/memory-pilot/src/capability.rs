//! Native product policy is independent of renderer flags, grants and runtime readiness.
use crate::{sql::R, Host, Purpose};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all="kebab-case")]
pub enum Capability {
    ManualCrud, ExplicitReview, ScopedSearch, SemanticSearch, DocumentLibrary,
    KnowledgeGraph, DeterministicExcerpts, DeterministicMaintenance, ConfirmedExperience,
    Dashboard, AutomaticContextInjection, AutomaticExtraction, ModelDreaming,
    AutonomousPublication, BackgroundInference, RemoteEnrichment, CloudSync, LearnedExecution,
    EncryptedBackupRestore,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all="kebab-case")]
pub enum Profile {
    ManualFirstC,
    // Deliberate research construction only; no renderer-selectable mode switch.
    #[cfg(any(test, feature="model-evaluation"))]
    AdaptiveResearch,
}
impl Profile {
    pub(crate) fn require(self, capability: Capability) -> R<()> {
        #[cfg(any(test, feature="model-evaluation"))]
        if self == Self::AdaptiveResearch { return Ok(()) }
        use Capability::*;
        if matches!(capability, ManualCrud | ExplicitReview | ScopedSearch | SemanticSearch |
            DocumentLibrary | KnowledgeGraph | DeterministicExcerpts |
            DeterministicMaintenance | ConfirmedExperience | Dashboard) {
            Ok(())
        } else { Err("capability disabled by Manual-first C policy".into()) }
    }
}
#[derive(Debug, Serialize)]
#[serde(rename_all="camelCase")]
pub struct Availability {
    pub capability: Capability,
    pub policy_allowed: bool,
    pub backend_ready: bool,
    pub reason: &'static str,
}
impl Host {
    pub fn product_profile(&self) -> Profile { self.profile }
    pub(crate) fn require_capability(&self, c: Capability) -> R<()> {
        if c==Capability::EncryptedBackupRestore && self.is_encrypted_storage(){return Ok(())}
        self.profile.require(c)
    }
    pub(crate) fn require_purpose(&self, p: Purpose) -> R<()> {
        use Capability::*;
        match p {
            Purpose::Context => self.require_capability(AutomaticContextInjection),
            Purpose::Suggest => self.require_capability(AutomaticExtraction),
            // Research scheduler stays intact, but is unavailable to Manual-first calls.
            Purpose::Dream => self.require_capability(ModelDreaming),
            Purpose::Backup | Purpose::Restore => self.require_capability(EncryptedBackupRestore),
            _ => Ok(()),
        }
    }
    /// Availability describes this native backend, never a claim of production readiness.
    pub fn capability_availability(&self) -> Vec<Availability> {
        use Capability::*;
        [ManualCrud, ExplicitReview, ScopedSearch, SemanticSearch, DocumentLibrary,
         KnowledgeGraph, DeterministicExcerpts, DeterministicMaintenance, ConfirmedExperience,
         Dashboard, AutomaticContextInjection, AutomaticExtraction, ModelDreaming,
         AutonomousPublication, BackgroundInference, RemoteEnrichment, CloudSync, LearnedExecution,
         EncryptedBackupRestore].into_iter().map(|capability| {
            let policy_allowed = self.require_capability(capability).is_ok();
            let reason = if !policy_allowed { "disabled-by-product-policy" }
                else { match capability {
                    SemanticSearch => "semantic-runtime-unavailable; explicit lexical search available",
                    DocumentLibrary => "selected-file-parser-isolation-pending",
                    DeterministicExcerpts | DeterministicMaintenance => "manual-maintenance-bridge-pending",
                    _ => "synthetic-native-backend-only; production-encryption-not-ready",
                }};
            Availability { capability, policy_allowed, backend_ready: false, reason }
        }).collect()
    }
}

#[cfg(test)]
mod tests;
