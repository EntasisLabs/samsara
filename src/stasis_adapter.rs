//! Lenovo ownership seam: use existing native Stasis jobs/consumer lifecycle.
//! No CI-owned leases, fences, retries or distributed scheduler are defined here.
use crate::{CiResult, admission::AdmittedRun, contract::*};
/// Async to preserve native Stasis SDK lifecycle; not a dyn-dispatch contract.
#[allow(async_fn_in_trait)]
pub trait RunStore {
    /// Return native stable job/run reference only after durable acceptance.
    async fn submit(&self, run: &AdmittedRun) -> CiResult<String>;
    async fn inspect(&self, native_run_id: &str) -> CiResult<Option<RunResult>>;
    async fn cancel(&self, native_run_id: &str) -> CiResult<()>;
}
pub struct UnimplementedStasis;
impl RunStore for UnimplementedStasis {
    async fn submit(&self, _: &AdmittedRun) -> CiResult<String> {
        Err("durable Stasis submission is not implemented".into())
    }
    async fn inspect(&self, _: &str) -> CiResult<Option<RunResult>> {
        Err("durable Stasis inspection is not implemented".into())
    }
    async fn cancel(&self, _: &str) -> CiResult<()> {
        Err("native Stasis cancellation is not implemented".into())
    }
}
