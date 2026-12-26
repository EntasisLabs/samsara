use anyhow::{Result, bail, ensure};
use rust_ci_engine::universal::*;
fn main() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    let [_, plan, policy, pin, source, id, worker, scratch] = args.as_slice() else {
        bail!("expected PLAN POLICY POLICY_SHA SOURCE JOB SLOT SCRATCH")
    };
    let admission = Admission::read(plan.as_ref(), policy.as_ref(), source.as_ref())?;
    ensure!(admission.policy_digest() == pin, "policy changed");
    if !execute(&admission, id, worker, source.as_ref(), scratch.as_ref())? {
        std::process::exit(2)
    }
    Ok(())
}
