use crate::{CiResult, contract::*, validation::validate_request};

/// Operator-owned policy, never accepted from a submitted workflow.
#[derive(Debug, Clone, Default)]
pub struct AdmissionPolicy {
    pub execution_enabled: bool,
    pub trusted_repositories: Vec<String>,
    /// Exact workflow source approved by the operator (not merely an ID).
    pub trusted_workflows: Vec<Workflow>,
    pub supported_environment: Option<Environment>,
    pub capabilities: Vec<String>,
    pub ceiling: Option<Limits>,
    pub isolation_verified: bool,
}
/// Private constructor prevents bypassing validation through public field construction.
#[derive(Debug)]
pub struct AdmittedRun {
    request: RunRequest,
}
impl AdmittedRun {
    pub fn request(&self) -> &RunRequest {
        &self.request
    }
}
pub fn admit(request: RunRequest, policy: &AdmissionPolicy) -> CiResult<AdmittedRun> {
    validate_request(&request)?;
    if !policy.execution_enabled || !policy.isolation_verified {
        return Err("execution disabled or isolation unverified".into());
    }
    if !policy
        .trusted_repositories
        .contains(&request.source.repository)
        || !policy.trusted_workflows.contains(&request.workflow)
    {
        return Err("repository/workflow not explicitly trusted".into());
    }
    if policy.supported_environment.as_ref() != Some(&request.environment) {
        return Err("environment not admitted".into());
    }
    let c = policy.ceiling.as_ref().ok_or("resource ceiling missing")?;
    crate::validation::validate_limits(c)?;
    for step in request.workflow.jobs.iter().flat_map(|j| &j.steps) {
        let l = &step.limits;
        if !policy.capabilities.contains(&step.capability)
            || l.timeout_ms > c.timeout_ms
            || l.memory_bytes > c.memory_bytes
            || l.cpu_millis > c.cpu_millis
            || l.max_processes > c.max_processes
            || l.max_log_bytes > c.max_log_bytes
        {
            return Err("capability/resource request not admitted".into());
        }
    }
    Ok(AdmittedRun { request })
}
