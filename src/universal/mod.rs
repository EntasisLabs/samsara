//! RFC0 trusted local host. Plans are inert; both processes check operator grants.
use crate::automation;
use crate::dag;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
mod planner;
pub use planner::{lower, plan};
mod worker;
pub use worker::execute;

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// Hash names, file contents, directory presence and executable bits. Never
// execute in the original; copy from the very bytes that were hashed.
fn snapshot(root: &Path, dest: Option<&Path>) -> Result<(String, String)> {
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "expected real stage directory"
    );
    let mut entries = BTreeMap::new();
    let mut pending = vec![PathBuf::new()];
    let mut workflow = None;
    while let Some(rel) = pending.pop() {
        let path = if rel.as_os_str().is_empty() {
            root.to_owned()
        } else {
            root.join(&rel)
        };
        let meta = path.symlink_metadata()?;
        let name = rel.to_str().context("non UTF-8 entry")?.to_string();
        if meta.is_dir() {
            if let Some(dst) = dest {
                fs::create_dir(dst.join(&rel))?;
            }
            entries.insert(name, (false, None));
            for child in fs::read_dir(path)? {
                pending.push(rel.join(child?.file_name()));
            }
        } else {
            ensure!(meta.is_file(), "not a regular file: {name}");
            let bytes = fs::read(path)?;
            let executable = meta.permissions().mode() & 0o111 != 0;
            if let Some(dst) = dest {
                let out = dst.join(&rel);
                fs::write(&out, &bytes)?;
                fs::set_permissions(
                    out,
                    fs::Permissions::from_mode(if executable { 0o700 } else { 0o600 }),
                )?;
            }
            if name == ".samsara/ci.gr" {
                workflow = Some(std::str::from_utf8(&bytes)?.to_owned());
            }
            entries.insert(name, (executable, Some(digest(&bytes))));
        }
    }
    Ok((
        digest(&serde_json::to_vec(&entries)?),
        workflow.context("missing .samsara/ci.gr")?,
    ))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    schema: u32,
    source: String,
    workflow: String,
    catalog: String,
    pub jobs: Vec<dag::Job>,
    conditions: BTreeMap<String, dag::Condition>,
    pub steps: BTreeMap<String, Vec<automation::Plan>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub produces: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub consumes: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviews: BTreeMap<String, String>,
}
impl Plan {
    pub fn schedule(&self) -> Result<dag::Plan> {
        dag::Plan::with_conditions(self.jobs.clone(), self.conditions.clone())
            .map_err(anyhow::Error::msg)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    path: PathBuf,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    os: String,
    arch: String,
    idle: bool,
    tools: BTreeMap<String, Tool>,
    #[serde(default)]
    pub traits: BTreeSet<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    plan_sha256: String,
    allow: BTreeSet<String>,
    workers: BTreeMap<String, Slot>,
}
pub struct Admission {
    plan: Plan,
    policy: Policy,
    policy_sha256: String,
}
impl Admission {
    pub fn schedule(&self) -> Result<dag::Plan> {
        self.plan.schedule()
    }
    pub fn policy_digest(&self) -> &str {
        &self.policy_sha256
    }

    pub fn read(plan: &Path, policy: &Path, source: &Path) -> Result<Self> {
        ensure!(
            !policy.canonicalize()?.starts_with(source.canonicalize()?),
            "policy must be outside staged source"
        );
        let bytes = fs::read(plan)?;
        let grants = fs::read(policy)?;
        let policy: Policy = serde_json::from_slice(&grants)?;
        ensure!(digest(&bytes) == policy.plan_sha256, "plan not approved");
        let plan: Plan = serde_json::from_slice(&bytes)?;
        ensure!(
            plan.schema == 1 && !plan.jobs.is_empty() && plan.jobs.len() == plan.steps.len(),
            "invalid plan"
        );
        plan.schedule()?;
        for job in &plan.jobs {
            let steps = plan.steps.get(&job.id).context("missing steps")?;
            let is_review = plan.reviews.contains_key(&job.id);
            ensure!(!steps.is_empty() || is_review, "empty job");
            for step in steps {
                ensure!(
                    step.argv.first() == Some(&step.tool)
                        && policy
                            .allow
                            .contains(&format!("{}/{}", step.package, step.operation)),
                    "operation denied: {}",
                    step.operation
                );
            }
        }
        ensure!(snapshot(source, None)?.0 == plan.source, "source mismatch");
        Ok(Self {
            plan,
            policy,
            policy_sha256: digest(&grants),
        })
    }
    pub fn compatible(&self, id: &str) -> impl Iterator<Item = &str> {
        self.policy
            .workers
            .iter()
            .filter(move |(_, slot)| {
                slot.idle
                    && slot.os == std::env::consts::OS
                    && slot.arch == std::env::consts::ARCH
                    && self.plan.steps.get(id).is_some_and(|steps| {
                        steps.iter().all(|step| {
                            slot.executable(&step.tool).is_some()
                                && slot.has_traits(&step.requires_traits)
                        })
                    })
            })
            .map(|(name, _)| name.as_str())
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
}

impl Slot {
    /// Remote routing uses declared inventory. Only the executing host can
    /// check its own filesystem and platform.
    pub fn offers(&self, tool: &str) -> bool {
        self.idle
            && !self.os.is_empty()
            && !self.arch.is_empty()
            && self.tools.get(tool).is_some_and(|t| {
                t.path.is_absolute()
                    && t.sha256.len() == 64
                    && t.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            })
    }
    pub fn has_traits(&self, required: &[String]) -> bool {
        required.iter().all(|t| self.traits.contains(t))
    }
    pub fn executable(&self, tool: &str) -> Option<&Path> {
        let t = self.tools.get(tool)?;
        (self.offers(tool)
            && self.os == std::env::consts::OS
            && self.arch == std::env::consts::ARCH
            && t.path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            && fs::read(&t.path).is_ok_and(|b| digest(&b) == t.sha256))
        .then_some(t.path.as_path())
    }
}
