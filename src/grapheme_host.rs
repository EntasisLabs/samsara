//! HP ownership seam: register bounded CI host hooks in real Grapheme SDK.
use crate::{CiResult, admission::AdmittedRun, contract::*};
pub trait WorkflowHost {
    /// Must compile exact admitted source, resolve entrypoint and verify host-call/job binding.
    fn validate_workflow(&self, workflow: &Workflow) -> CiResult<()>;
    fn execute(&self, run: &AdmittedRun, attempt: &AttemptIdentity) -> CiResult<RunResult>;
}
pub struct UnimplementedGrapheme;
impl WorkflowHost for UnimplementedGrapheme {
    fn validate_workflow(&self, _: &Workflow) -> CiResult<()> {
        Err("Grapheme compilation/host binding is not implemented".into())
    }
    fn execute(&self, _: &AdmittedRun, _: &AttemptIdentity) -> CiResult<RunResult> {
        Err("Grapheme execution is not implemented".into())
    }
}
