use anyhow::{Result, bail, ensure};
use grapheme_artifact::{MirExtensionItem as Item, MirExtensionSlotValue as Slot};
use grapheme_compiler::{CompileOptions, SyntaxCatalog, compile_program, parse};
use rust_ci_engine::{dag, universal};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const SYNTAX: &str = include_str!("../../../capabilities/ci/syntax.gr");
const ENTRY: &str = include_str!("../../../capabilities/ci/entry.gr");
pub const LONG: &str = include_str!("../../../workflows/stasis.gr");
pub const SHORT: &str = include_str!("../../../workflows/short.gr");
pub const WORKSPACE: &str = include_str!("../../../capabilities/ci/templates/rustci/ci.gr");
const STASIS: &[&str] = &["lint_core", "lint_sim", "test_core", "test_sim"];
const ENGINE: &[&str] = &["lint", "test"];
const RUST: &[&str] = &["fmt", "clippy", "test"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub source: String,
    pub ir: Value,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GraphPlan {
    pub source: String,
    pub ir: Value,
    /// Declaration order, not necessarily topological order.
    pub jobs: Vec<PlannedJob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedJob {
    pub id: String,
    pub needs: Vec<String>,
    pub max_attempts: u32,
    pub steps: Vec<PlannedStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub produces: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedStep {
    pub id: String,
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires_traits: Vec<String>,
}

fn step(task: &str, allowed: &[&str]) -> Result<PlannedStep> {
    ensure!(allowed.contains(&task), "forbidden check {task}");
    // Legacy syntax is an alias for a sealed SDK package. Preserve v1 wire IDs.
    Ok(PlannedStep {
        id: task.into(),
        argv: rust_ci_engine::onboarding::compatibility_argv(task)?
            .iter()
            .map(|s| s.to_string())
            .collect(),
        requires_traits: vec![],
    })
}

/// Legacy execution only understands the original native job and profiles.
pub fn compile(profile: &str, text: &str) -> Result<Plan> {
    ensure!(matches!(profile, "stasis" | "engine"), "unknown repository");
    let GraphPlan { source, ir, jobs } = compile_graph(profile, text)?;
    ensure!(
        jobs.len() == 1 && jobs[0].id == "native",
        "expected one native job"
    );
    ensure!(
        ir["extensions"][0]["keyword"] == "rustci"
            || ir["extensions"][0]["items"][0]["children"]
                .as_array()
                .is_some_and(|items| items.iter().all(|item| item["clause"] == "check")),
        "unsupported native job metadata"
    );
    let commands = jobs[0]
        .steps
        .iter()
        .map(|step| step.argv.join(" "))
        .collect();
    Ok(Plan {
        source,
        ir,
        commands,
    })
}

/// The trusted caller selects policy, never the workflow itself.
pub fn compile_graph(profile: &str, text: &str) -> Result<GraphPlan> {
    let (graph, schedule) = compile_conditional_graph(profile, text)?;
    ensure!(
        schedule.conditions().is_empty(),
        "when requires compile_conditional_graph"
    );
    Ok(graph)
}

/// Keep the returned scheduler with the graph: the latter alone omits gates
/// from its job descriptors to preserve legacy consumers and wire format.
pub fn compile_conditional_graph(profile: &str, text: &str) -> Result<(GraphPlan, dag::Plan)> {
    let (name, suite, allowed) = match profile {
        "stasis" => ("Stasis", "stasis", STASIS),
        "engine" => ("Engine", "workspace", ENGINE),
        "rust" => ("Rust", "rust", RUST),
        _ => bail!("unknown repository"),
    };
    let source = format!("{ENTRY}\n{text}");
    let program = parse(&source)?;
    ensure!(
        program.imports.is_empty() && program.definitions.len() == 2,
        "expected only the entry query and one CI declaration"
    );
    let artifact = compile_program(
        program,
        CompileOptions {
            syntax_catalog: SyntaxCatalog::compile_source(SYNTAX)?.catalog,
            ..Default::default()
        },
    )?;
    let extensions = &artifact.mir.extensions;
    let ir = grapheme_artifact::ext_ir_document(extensions);
    ensure!(
        ir["$ir"] == "grapheme-ext/1" && extensions.len() == 1,
        "expected one CI declaration"
    );
    let ext = &extensions[0];
    ensure!(ext.name == name, "expected {name}");
    let mut conditions = BTreeMap::new();
    let jobs = match ext.keyword.as_str() {
        "pipeline" => ext
            .items
            .iter()
            .map(|item| lower_job(item, allowed, &mut conditions))
            .collect::<Result<Vec<_>>>()?,
        "rustci" => {
            let [item] = ext.items.as_slice() else {
                bail!("expected one suite")
            };
            ensure!(literal(item, "suite", "profile")? == suite, "wrong suite");
            vec![PlannedJob {
                id: "native".into(),
                needs: vec![],
                max_attempts: 1,
                steps: allowed
                    .iter()
                    .map(|task| step(task, allowed))
                    .collect::<Result<_>>()?,
                produces: vec![],
                consumes: vec![],
                review: None,
            }]
        }
        _ => bail!("unknown extension"),
    };
    ensure!(!jobs.is_empty(), "empty pipeline");
    let schedule = dag::Plan::with_conditions(
        jobs.iter().map(|job| dag::Job {
            id: job.id.clone(),
            needs: job.needs.clone(),
            max_attempts: job.max_attempts,
        }),
        conditions,
    )
    .map_err(anyhow::Error::msg)?;
    Ok((GraphPlan { source, ir, jobs }, schedule))
}

fn literal<'a>(item: &'a Item, expected: &str, key: &str) -> Result<&'a Value> {
    let Item::Clause { clause, slots, .. } = item else {
        bail!("expected clause")
    };
    ensure!(clause == expected, "expected {expected}");
    let Some(Slot::Literal(value)) = slots.get(key) else {
        bail!("missing literal {key}")
    };
    Ok(value)
}

fn lower_job(
    item: &Item,
    allowed: &[&str],
    conditions: &mut BTreeMap<String, dag::Condition>,
) -> Result<PlannedJob> {
    let Item::Clause { children, .. } = item else {
        bail!("expected job")
    };
    let id = literal(item, "job", "name")?
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("missing job id"))?;
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "invalid job id {id:?}"
    );
    let mut needs = Vec::new();
    let mut attempts = None;
    let mut steps = Vec::new();
    for child in children {
        let Item::Clause { clause, .. } = child else {
            bail!("expected job clause")
        };
        match clause.as_str() {
            "needs" => {
                let dep = literal(child, clause, "dependency")?
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("missing dependency"))?;
                needs.push(dep.to_owned());
            }
            "when" => {
                let condition = serde_json::from_value(literal(child, clause, "outcome")?.clone())?;
                ensure!(
                    conditions.insert(id.into(), condition).is_none(),
                    "duplicate when"
                );
            }
            "max_attempts" => {
                ensure!(attempts.is_none(), "duplicate max_attempts");
                let count = literal(child, clause, "count")?
                    .as_u64()
                    .ok_or_else(|| anyhow::anyhow!("invalid attempts"))?;
                attempts = Some(u32::try_from(count)?);
            }
            "check" => {
                let task = literal(child, clause, "task")?
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("missing task"))?;
                ensure!(
                    !steps.iter().any(|s: &PlannedStep| s.id == task),
                    "duplicate check {task}"
                );
                steps.push(step(task, allowed)?);
            }
            _ => bail!("unsupported job clause"),
        }
    }
    ensure!(!steps.is_empty(), "no checks in {id}");
    Ok(PlannedJob {
        id: id.into(),
        needs,
        max_attempts: attempts.unwrap_or(1),
        steps,
        produces: vec![],
        consumes: vec![],
        review: None,
    })
}

#[cfg(test)]
#[path = "condition_tests.rs"]
mod condition_tests;

#[cfg(test)]
#[path = "planner_tests.rs"]
mod graph_tests;

#[test]
fn equivalent() -> Result<()> {
    let long = compile("stasis", LONG)?;
    let short = compile("stasis", SHORT)?;
    assert_eq!(long.commands, short.commands);
    assert!(
        long.commands
            .iter()
            .map(String::as_str)
            .eq(super::NATIVE.lines())
    );
    assert_eq!(compile("engine", WORKSPACE)?.commands.len(), 2);
    assert_eq!(
        compile("stasis", &LONG.replace("check test_sim", ""))?
            .commands
            .len(),
        3
    );
    Ok(())
}
#[test]
fn rejects() {
    for s in [
        SHORT.replace("stasis", "workspace"),
        LONG.replace("native", "other"),
        LONG.replace("test_sim", "lint"),
        LONG.replace("test_sim", "test_core"),
        LONG.replace("test_sim", "shell"),
        format!("{LONG}\n{SHORT}"),
        "pipeline Stasis {}".into(),
    ] {
        assert!(compile("stasis", &s).is_err(), "{s}");
    }
}

/// Project the same typed plan used by the standalone planner into native
/// execution records. Keep the entire IR in the graph identity, not just argv.
pub fn package_graph(
    commit: &str,
    text: &str,
    allowed: &[String],
) -> Result<(GraphPlan, dag::Plan)> {
    let dir = std::env::current_dir()?.join("packages");
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "expected real packages directory"
    );
    let lock = rust_ci_engine::onboarding::operator_file(&dir.join("catalog.json"))?;
    let plan = universal::lower(commit.into(), text, &lock, |id| {
        rust_ci_engine::onboarding::operator_file(&dir.join(format!("{id}.json")))
    })?;
    let dag = plan.schedule()?;
    let mut jobs = Vec::new();
    for job in &plan.jobs {
        ensure!(
            (1..=64).contains(&job.id.len())
                && job
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "unsafe job id"
        );
        let mut seen = std::collections::BTreeSet::new();
        let mut steps = Vec::new();
        for (i, op) in plan.steps[&job.id].iter().enumerate() {
            let qualified = format!("{}/{}", op.package, op.operation);
            ensure!(
                allowed.contains(&qualified),
                "operation denied: {}",
                op.operation
            );
            ensure!(i < 64 && qualified.len() <= 112, "oversized package job");
            let id = if seen.insert(&op.operation) {
                op.operation.clone()
            } else {
                format!("{}-{}", op.operation, i + 1)
            };
            steps.push(PlannedStep {
                id,
                argv: op.argv.clone(),
                requires_traits: op.requires_traits.clone(),
            });
        }
        jobs.push(PlannedJob {
            id: job.id.clone(),
            needs: job.needs.clone(),
            max_attempts: job.max_attempts,
            steps,
            produces: plan.produces.get(&job.id).cloned().unwrap_or_default(),
            consumes: plan.consumes.get(&job.id).cloned().unwrap_or_default(),
            review: plan.reviews.get(&job.id).cloned(),
        });
    }
    Ok((
        GraphPlan {
            source: text.into(),
            ir: serde_json::to_value(plan)?,
            jobs,
        },
        dag,
    ))
}
