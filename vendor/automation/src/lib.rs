//! Pure binding of Grapheme Call slots against an operator-pinned snapshot.
//! Loading is separate from lowering. A Plan describes work; it grants no authority.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub package: String,
    pub version: String,
    pub sha256: String,
    pub operation: String,
    pub tool: String,
    /// Includes the logical executable at index zero.
    pub argv: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    sdk: u32,
    packages: Vec<Pin>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    id: String,
    version: String,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    sdk: u32,
    id: String,
    version: String,
    operations: Vec<Operation>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub name: String,
    pub tool: String,
    pub parameters: Vec<Parameter>,
    args: Vec<Arg>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Arg {
    Literal(String),
    Flag { if_true: String, arg: String },
    Choice { value: String },
}
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Parameter {
    Bool { name: String, default: bool },
    Enum { name: String, choices: Vec<String> },
}
impl Parameter {
    pub fn name(&self) -> &str {
        match self {
            Self::Bool { name, .. } | Self::Enum { name, .. } => name,
        }
    }
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
fn exact(version: &str) -> bool {
    version.split('.').count() == 3
        && version
            .split('.')
            .all(|n| n.parse::<u64>().is_ok_and(|v| v.to_string() == n))
}
impl Operation {
    fn check(&self) -> Result<(), String> {
        if !ident(&self.name) || !ident(&self.tool) {
            return Err(format!(
                "invalid operation or tool: {} / {}",
                self.name, self.tool
            ));
        }
        let mut names = BTreeMap::new();
        for p in &self.parameters {
            if !ident(p.name()) || names.insert(p.name(), p).is_some() {
                return Err(format!("invalid or duplicate parameter {}", p.name()));
            }
            if let Parameter::Enum { choices, .. } = p {
                if choices.is_empty()
                    || choices.iter().any(|s| s.contains('\0'))
                    || choices.iter().collect::<BTreeSet<_>>().len() != choices.len()
                {
                    return Err(format!("invalid choices for {}", p.name()));
                }
            }
        }
        for arg in &self.args {
            let valid = match arg {
                Arg::Literal(s) => !s.contains('\0'),
                Arg::Flag { if_true, arg } => {
                    matches!(names.get(if_true.as_str()), Some(Parameter::Bool { .. }))
                        && !arg.contains('\0')
                }
                Arg::Choice { value } => {
                    matches!(names.get(value.as_str()), Some(Parameter::Enum { .. }))
                }
            };
            if !valid {
                return Err(format!("invalid argv binding for {}", self.name));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Catalog(BTreeMap<String, (Pin, Operation)>);
impl Catalog {
    pub fn bundled() -> Result<Self, String> {
        Self::resolve(include_bytes!("../packages/catalog.json"), |id| match id {
            "python" => Ok(include_bytes!("../packages/python.json").to_vec()),
            "node" => Ok(include_bytes!("../packages/node.json").to_vec()),
            _ => Err(format!("missing bundled package {id}")),
        })
    }
    /// The directory (including catalog.json) must be controlled by the operator.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let read = |id: &str| {
            std::fs::read(dir.join(format!("{id}.json"))).map_err(|e| format!("{id}.json: {e}"))
        };
        Self::resolve(&read("catalog")?, read)
    }
    pub fn resolve(
        lock: &[u8],
        mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let lock: Lock = serde_json::from_slice(lock).map_err(|e| format!("catalog: {e}"))?;
        if lock.sdk != 1 || lock.packages.is_empty() {
            return Err("unsupported or empty automation catalog".into());
        }
        let mut ids = BTreeSet::new();
        let mut ops = BTreeMap::new();
        for pin in lock.packages {
            if !ident(&pin.id)
                || pin.id == "catalog"
                || !ids.insert(pin.id.clone())
                || !exact(&pin.version)
            {
                return Err(format!("invalid or duplicate package pin {}", pin.id));
            }
            let bytes = read(&pin.id)?;
            if format!("{:x}", Sha256::digest(&bytes)) != pin.sha256 {
                return Err(format!("{} sha256 mismatch", pin.id));
            }
            let pkg: Package =
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", pin.id))?;
            if pkg.sdk != 1
                || pkg.id != pin.id
                || pkg.version != pin.version
                || pkg.operations.is_empty()
            {
                return Err(format!(
                    "{} incompatible sdk, identity/version mismatch or empty package",
                    pin.id
                ));
            }
            for op in pkg.operations {
                op.check()?;
                if ops.insert(op.name.clone(), (pin.clone(), op)).is_some() {
                    return Err("duplicate automation operation".into());
                }
            }
        }
        Ok(Self(ops))
    }
    pub fn operations(&self) -> impl Iterator<Item = &Operation> {
        self.0.values().map(|(_, op)| op)
    }
    pub fn lower(&self, call: &str, args: &BTreeMap<String, Value>) -> Result<Plan, String> {
        let (pin, op) = self
            .0
            .get(call)
            .ok_or_else(|| format!("unknown automation operation '{call}'"))?;
        for key in args.keys() {
            if !op.parameters.iter().any(|p| p.name() == key) {
                return Err(format!("{call}: unknown argument '{key}'"));
            }
        }
        let mut flags = BTreeMap::new();
        let mut choices = BTreeMap::new();
        for p in &op.parameters {
            match p {
                Parameter::Bool { name, default } => {
                    let value = match args.get(name) {
                        None => *default,
                        Some(Value::Bool(b)) => *b,
                        _ => return Err(format!("{call}: '{name}' expects Bool")),
                    };
                    flags.insert(name, value);
                }
                Parameter::Enum {
                    name,
                    choices: allowed,
                } => {
                    let value = args
                        .get(name)
                        .ok_or_else(|| format!("{call}: missing argument '{name}'"))?;
                    match value {
                        Value::String(s) if allowed.contains(s) => {
                            choices.insert(name, s);
                        }
                        _ => return Err(format!("{call}: '{name}' expects one of {allowed:?}")),
                    }
                }
            }
        }
        // check() verified every template reference before the snapshot was exposed.
        let mut argv = vec![op.tool.clone()];
        for arg in &op.args {
            match arg {
                Arg::Literal(s) => argv.push(s.clone()),
                Arg::Flag { if_true, arg } => {
                    if flags[if_true] {
                        argv.push(arg.clone())
                    }
                }
                Arg::Choice { value } => argv.push(choices[value].clone()),
            }
        }
        Ok(Plan {
            package: pin.id.clone(),
            version: pin.version.clone(),
            sha256: pin.sha256.clone(),
            operation: call.into(),
            tool: op.tool.clone(),
            argv,
        })
    }
}
