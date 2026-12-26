use super::*;
use anyhow::bail;
use grapheme_artifact::{MirExtensionItem as Item, MirExtensionSlotValue as Slot};
use grapheme_compiler::{
    self as compiler, SyntaxCatalog,
    ast::{Definition, ImportKind},
};

pub fn plan(root: &Path, dir: &Path) -> Result<Plan> {
    let (source, text) = snapshot(root, None)?;
    let lock = fs::read(dir.join("catalog.json"))?;
    let catalog = automation::Catalog::resolve(&lock, |id| {
        fs::read(dir.join(format!("{id}.json"))).map_err(|e| e.to_string())
    })
    .map_err(anyhow::Error::msg)?;
    let mut ast = compiler::parse(&text)?;
    ensure!(
        matches!(ast.definitions.as_slice(), [Definition::Extension(_)]),
        "expected one pipeline"
    );
    let mut imports = BTreeMap::new();
    for import in std::mem::take(&mut ast.imports) {
        ensure!(
            matches!(import.kind, ImportKind::Named) && !import.items.is_empty(),
            "expected named imports"
        );
        for item in import.items {
            ensure!(
                item.alias.is_none() && imports.insert(item.name, import.path.clone()).is_none(),
                "aliases and duplicate imports not supported"
            );
        }
    }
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
    let mut plan = Plan {
        schema: 1,
        source,
        workflow: digest(text.as_bytes()),
        catalog: digest(&lock),
        jobs: vec![],
        conditions: BTreeMap::new(),
        steps: BTreeMap::new(),
    };
    let mut used = BTreeSet::new();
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
                    if !imports.is_empty() {
                        ensure!(
                            imports.get(&step.operation)
                                == Some(&format!("automation/{}", step.package)),
                            "operation not imported"
                        );
                        used.insert(step.operation.clone());
                    }
                    steps.push(step);
                }
                _ => bail!("unsupported clause {clause}"),
            }
        }
        ensure!(!steps.is_empty(), "empty job");
        plan.jobs.push(job);
        plan.steps.insert(id, steps);
    }
    ensure!(used.len() == imports.len(), "unused import");
    plan.schedule()?;
    Ok(plan)
}
