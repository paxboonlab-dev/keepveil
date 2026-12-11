//! Keepveil AI Agent credential broker, stealth blind reverse proxy, and selective HTTPS MITM proxy.
//!
//! Real secrets remain inside [`AgentBroker`] in the unlocked desktop process. Callers and AI
//! agents only receive revocable phantom tokens (`kvp_...`), non-secret metadata, and a local
//! proxy URL (`http://127.0.0.1:<port>/p/<slug>` or `HTTPS_PROXY=http://127.0.0.1:<port>`).

pub mod audit;
pub mod ca;
pub mod lease;
pub mod proxy;
pub mod scrub;
pub mod token_cache;

pub use audit::{sanitize_path_for_audit, AuditDecision, AuditEvent};
pub use ca::{CaBundlePaths, LocalCa};
pub use lease::{
    ActionApprovalRequest, AgentBroker, ApprovalHandler, ApprovalScope, LeaseGrantResponse,
    LeaseInfo, LeasedEnvVar, SecretMetadata, SlugGrantInput,
};
pub use proxy::{ProxyHandle, ReverseProxy};
pub use scrub::{Scrubber, StreamScrubber};

pub const DEFAULT_PROXY_PORT: u16 = 17443;
