pub mod admission;
// Preserve the upstream 2021 edition source byte-for-byte.
#[allow(dead_code, clippy::collapsible_if)]
#[path = "../vendor/automation/src/lib.rs"]
pub mod automation;
pub mod contract;
pub mod dag;
pub mod executor;
pub mod grapheme_host;
pub mod onboarding;
pub mod stasis_adapter;
#[cfg(unix)]
pub mod storage;
pub mod validation;

pub type CiResult<T> = Result<T, String>;
#[cfg(unix)]
pub mod universal;
