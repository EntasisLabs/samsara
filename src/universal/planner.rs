use super::*;
use anyhow::bail;
use grapheme_artifact::{MirExtensionItem as Item, MirExtensionSlotValue as Slot};
use grapheme_compiler::{self as compiler, SyntaxCatalog, ast::Definition};

pub fn plan(root: &Path, dir: &Path) -> Result<Plan> {
    let (source, text) = snapshot(root, None)?;
    lower(source, &text, &fs::read(dir.join("catalog.json"))?, |id| {
        Ok(fs::read(dir.join(format!("{id}.json")))?)
    })
}

/// Compile already pinned workflow bytes against an operator catalog.
pub fn lower(
    source: String,
    text: &str,
    lock: &[u8],
    read: impl Fn(&str) -> Result<Vec<u8>>,
) -> Result<Plan> {
    let ast = compiler::parse(text)?;
    ensure!(
        ast.imports.is_empty() && matches!(ast.definitions.as_slice(), [Definition::Extension(_)]),
        "expected one CI declaration without imports"
    );
    let grammar =
        SyntaxCatalog::compile_source(include_str!("../../vendor/automation/samsara.gr"))?.catalog;
    let hir = compiler::hir::lower_from_ast(&ast)?;
    let extensions = compiler::extensions::lower_and_verify(&ast, &hir, &grammar)?;
    let [pipeline] = extensions.as_slice() else {
        bail!("expected pipeline")
    };
    ensure!(
        pipeline.keyword == "pipeline" && !pipeline.items.is_empty(),
        "expected nonempty pipeline"
    );
    let catalog = automation::Catalog::resolve(lock, |id| read(id).map_err(|e| e.to_string()))
        .map_err(anyhow::Error::msg)?;
    let mut plan = Plan {
        schema: 1,
        source,
        workflow: digest(text.as_bytes()),
        catalog: digest(lock),
        jobs: vec![],
        conditions: BTreeMap::new(),
        steps: BTreeMap::new(),
        produces: BTreeMap::new(),
        consumes: BTreeMap::new(),
        reviews: BTreeMap::new(),
    };
    for item in &pipeline.items {
        let Item::Clause {
            slots, children, ..
        } = item
        else {
            bail!("expected job")
        };
        let Some(Slot::Literal(name)) = slots.get("name") else {
            bail!("missing job name")
        };
        let id = name.as_str().context("job name")?.to_owned();
        let mut job = dag::Job {
            id: id.clone(),
            ..Default::default()
        };
        let mut steps = Vec::new();
        let mut produced = Vec::new();
        let mut consumed = Vec::new();
        let mut review_mode: Option<String> = None;
        for child in children {
            let Item::Clause { clause, slots, .. } = child else {
                bail!("invalid job clause")
            };
            match (clause.as_str(), slots.values().next()) {
                ("needs", Some(Slot::Literal(v))) => {
                    job.needs.push(serde_json::from_value(v.clone())?)
                }
                ("max_attempts", Some(Slot::Literal(v))) => {
                    job.max_attempts = serde_json::from_value(v.clone())?
                }
                ("when", Some(Slot::Literal(v))) => {
                    plan.conditions
                        .insert(id.clone(), serde_json::from_value(v.clone())?);
                }
                ("step", Some(Slot::Call(call))) => {
                    let step = catalog
                        .lower(&call.call, &call.args)
                        .map_err(anyhow::Error::msg)?;
                    steps.push(step);
                }
                ("produces", Some(Slot::Literal(v))) => {
                    let path: String = serde_json::from_value(v.clone())?;
                    ensure!(
                        automation::valid_rel_path(&path, &[]) && !produced.contains(&path),
                        "invalid or duplicate produces path {path:?}"
                    );
                    produced.push(path);
                }
                ("consumes", Some(Slot::Literal(v))) => {
                    let path: String = serde_json::from_value(v.clone())?;
                    ensure!(
                        automation::valid_rel_path(&path, &[]) && !consumed.contains(&path),
                        "invalid or duplicate consumes path {path:?}"
                    );
                    consumed.push(path);
                }
                ("review", Some(Slot::Literal(v))) => {
                    let mode: String = serde_json::from_value(v.clone())?;
                    ensure!(
                        matches!(mode.as_str(), "visual" | "manual") && review_mode.is_none(),
                        "invalid or duplicate review mode {mode:?}"
                    );
                    review_mode = Some(mode);
                }
                _ => bail!("unsupported clause {clause}"),
            }
        }
        ensure!(!steps.is_empty() || review_mode.is_some(), "empty job");
        if !produced.is_empty() {
            plan.produces.insert(id.clone(), produced);
        }
        if !consumed.is_empty() {
            plan.consumes.insert(id.clone(), consumed);
        }
        if let Some(mode) = review_mode {
            plan.reviews.insert(id.clone(), mode);
        }
        plan.jobs.push(job);
        plan.steps.insert(id, steps);
    }
    plan.schedule()?;
    // Verify every consumed artifact is produced by an ancestor dependency in the DAG.
    let by_id: BTreeMap<&str, &dag::Job> = plan.jobs.iter().map(|j| (j.id.as_str(), j)).collect();
    for (job_id, consumed) in &plan.consumes {
        let mut ancestors = BTreeSet::new();
        let mut stack: Vec<&str> = by_id[job_id.as_str()]
            .needs
            .iter()
            .map(String::as_str)
            .collect();
        while let Some(dep) = stack.pop() {
            if ancestors.insert(dep) {
                if let Some(dep_job) = by_id.get(dep) {
                    stack.extend(dep_job.needs.iter().map(String::as_str));
                }
            }
        }
        for artifact in consumed {
            let supplied = ancestors.iter().any(|anc| {
                plan.produces
                    .get(*anc)
                    .is_some_and(|list| list.contains(artifact))
            });
            ensure!(
                supplied,
                "job {job_id}: consumed artifact {artifact:?} is not produced by any upstream dependency"
            );
        }
    }
    Ok(plan)
}
