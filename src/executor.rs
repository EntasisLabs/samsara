//! HP ownership seam: concrete source materialization, sandbox and process tree cleanup deferred.
use crate::{CiResult, admission::AdmittedRun, contract::*};

/// Implement with native cancellation signals; a dropped future/timeout is NOT cleanup.
pub trait Cancellation {
    fn is_cancelled(&self) -> bool;
}
pub trait NativeExecutor {
    fn execute_job(
        &self,
        run: &AdmittedRun,
        job_id: &str,
        attempt: &AttemptIdentity,
        cancel: &dyn Cancellation,
    ) -> CiResult<JobResult>;
}
pub struct UnimplementedExecutor;
impl NativeExecutor for UnimplementedExecutor {
    fn execute_job(
        &self,
        _: &AdmittedRun,
        _: &str,
        _: &AttemptIdentity,
        _: &dyn Cancellation,
    ) -> CiResult<JobResult> {
        Err("native source/process executor is not implemented".into())
    }
}
