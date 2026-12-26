pub mod admission;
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
