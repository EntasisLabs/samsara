use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
struct CheckReport {
    name: String,
    path: String,
    passed: bool,
    details: Value,
}

#[derive(Serialize)]
struct ValidationReport {
    version: u32,
    passed: bool,
    checks: Vec<CheckReport>,
    errors: Vec<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn collect_triangles(val: &Value, max_found: &mut u64, count: &mut usize) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "triangles" | "triangle_count" | "retopo_triangles" | "lod_triangles"
                ) {
                    if let Some(n) = v.as_u64() {
                        *max_found = (*max_found).max(n);
                        *count += 1;
                    }
                }
                collect_triangles(v, max_found, count);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_triangles(item, max_found, count);
            }
        }
        _ => {}
    }
}

fn check_bounds(val: &Value, errors: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            if let (Some(Value::Array(min)), Some(Value::Array(max))) =
                (map.get("min"), map.get("max"))
                && min.len() == max.len()
            {
                for (i, (a, b)) in min.iter().zip(max.iter()).enumerate() {
                    if let (Some(lo), Some(hi)) = (a.as_f64(), b.as_f64()) {
                        if !lo.is_finite() || !hi.is_finite() || lo > hi {
                            errors.push(format!("invalid bounds axis {i}: min={lo} max={hi}"));
                        }
                    }
                }
            }
            for v in map.values() {
                check_bounds(v, errors);
            }
        }
        Value::Array(items) => {
            for item in items {
                check_bounds(item, errors);
            }
        }
        _ => {}
    }
}

fn validate_manifest(path: &Path, max_triangles: Option<u64>) -> (CheckReport, Vec<String>) {
    let mut errors = Vec::new();
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            errors.push(format!("failed to read manifest {}: {e}", path.display()));
            return (
                CheckReport {
                    name: "manifest".into(),
                    path: path.display().to_string(),
                    passed: false,
                    details: json!({"error": e.to_string()}),
                },
                errors,
            );
        }
    };
    let doc: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            errors.push(format!("invalid manifest JSON {}: {e}", path.display()));
            return (
                CheckReport {
                    name: "manifest".into(),
                    path: path.display().to_string(),
                    passed: false,
                    details: json!({"error": e.to_string()}),
                },
                errors,
            );
        }
    };
    if !doc.is_object() {
        errors.push(format!("manifest {} must be a JSON object", path.display()));
    }
    let mut max_tri = 0u64;
    let mut tri_fields = 0usize;
    collect_triangles(&doc, &mut max_tri, &mut tri_fields);
    if let Some(limit) = max_triangles
        && max_tri > limit
    {
        errors.push(format!(
            "manifest {} exceeds triangle budget: {max_tri} > {limit}",
            path.display()
        ));
    }
    check_bounds(&doc, &mut errors);
    let passed = errors.is_empty();
    (
        CheckReport {
            name: "manifest".into(),
            path: path.display().to_string(),
            passed,
            details: json!({
                "bytes": bytes.len(),
                "sha256": sha256_hex(&bytes),
                "max_triangles": max_tri,
                "triangle_fields": tri_fields,
                "triangle_budget": max_triangles,
            }),
        },
        errors,
    )
}

fn validate_glb(path: &Path, max_bytes: Option<u64>) -> (CheckReport, Vec<String>) {
    let mut errors = Vec::new();
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            errors.push(format!("failed to read glb {}: {e}", path.display()));
            return (
                CheckReport {
                    name: "glb".into(),
                    path: path.display().to_string(),
                    passed: false,
                    details: json!({"error": e.to_string()}),
                },
                errors,
            );
        }
    };
    let mut version = 0u32;
    let mut declared_len = 0u32;
    if bytes.len() < 12 {
        errors.push(format!("glb {} too small ({} bytes)", path.display(), bytes.len()));
    } else {
        if &bytes[0..4] != b"glTF" {
            errors.push(format!("glb {} missing glTF magic header", path.display()));
        }
        version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        declared_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        if version != 2 {
            errors.push(format!("glb {} unsupported version {version} (expected 2)", path.display()));
        }
        if declared_len as usize != bytes.len() {
            errors.push(format!(
                "glb {} length mismatch: header declares {declared_len}, file is {}",
                path.display(),
                bytes.len()
            ));
        }
    }
    if let Some(limit) = max_bytes
        && bytes.len() as u64 > limit
    {
        errors.push(format!(
            "glb {} exceeds byte budget: {} > {limit}",
            path.display(),
            bytes.len()
        ));
    }
    let passed = errors.is_empty();
    (
        CheckReport {
            name: "glb".into(),
            path: path.display().to_string(),
            passed,
            details: json!({
                "bytes": bytes.len(),
                "sha256": sha256_hex(&bytes),
                "version": version,
                "declared_length": declared_len,
                "byte_budget": max_bytes,
            }),
        },
        errors,
    )
}

const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

struct PngMeta {
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
    idat_bytes: usize,
    has_iend: bool,
}

fn parse_png(bytes: &[u8]) -> Result<PngMeta> {
    if bytes.len() < 33 || &bytes[0..8] != PNG_SIG {
        bail!("invalid PNG signature");
    }
    let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        bail!("missing or malformed IHDR chunk");
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    let bit_depth = bytes[24];
    let color_type = bytes[25];
    let mut pos = 8usize;
    let mut idat_bytes = 0usize;
    let mut has_iend = false;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let next = pos
            .checked_add(12)
            .and_then(|v| v.checked_add(len))
            .context("PNG chunk overflow")?;
        if next > bytes.len() {
            bail!("truncated PNG chunk");
        }
        if kind == b"IDAT" {
            idat_bytes += len;
        } else if kind == b"IEND" {
            has_iend = true;
            break;
        }
        pos = next;
    }
    Ok(PngMeta {
        width,
        height,
        bit_depth,
        color_type,
        idat_bytes,
        has_iend,
    })
}

fn validate_image(
    path: &Path,
    min_width: u32,
    min_height: u32,
    baseline: Option<&Path>,
) -> (CheckReport, Vec<String>) {
    let mut errors = Vec::new();
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            errors.push(format!("failed to read image {}: {e}", path.display()));
            return (
                CheckReport {
                    name: "image".into(),
                    path: path.display().to_string(),
                    passed: false,
                    details: json!({"error": e.to_string()}),
                },
                errors,
            );
        }
    };
    let meta = match parse_png(&bytes) {
        Ok(m) => m,
        Err(e) => {
            errors.push(format!("invalid PNG {}: {e}", path.display()));
            return (
                CheckReport {
                    name: "image".into(),
                    path: path.display().to_string(),
                    passed: false,
                    details: json!({"error": e.to_string()}),
                },
                errors,
            );
        }
    };
    if meta.width < min_width || meta.height < min_height {
        errors.push(format!(
            "image {} dimensions {}x{} below minimum {}x{}",
            path.display(),
            meta.width,
            meta.height,
            min_width,
            min_height
        ));
    }
    if meta.idat_bytes == 0 || !meta.has_iend {
        errors.push(format!("image {} missing IDAT or IEND chunk", path.display()));
    }
    let mut baseline_match = None;
    if let Some(base_path) = baseline {
        match fs::read(base_path).and_then(|b| {
            let m = parse_png(&b).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            Ok((b, m))
        }) {
            Ok((base_bytes, base_meta)) => {
                if base_meta.width != meta.width || base_meta.height != meta.height {
                    errors.push(format!(
                        "image {} dimensions {}x{} differ from baseline {}x{}",
                        path.display(),
                        meta.width,
                        meta.height,
                        base_meta.width,
                        base_meta.height
                    ));
                }
                baseline_match = Some(sha256_hex(&base_bytes) == sha256_hex(&bytes));
            }
            Err(e) => errors.push(format!("failed to read baseline {}: {e}", base_path.display())),
        }
    }
    let passed = errors.is_empty();
    (
        CheckReport {
            name: "image".into(),
            path: path.display().to_string(),
            passed,
            details: json!({
                "bytes": bytes.len(),
                "sha256": sha256_hex(&bytes),
                "width": meta.width,
                "height": meta.height,
                "bit_depth": meta.bit_depth,
                "color_type": meta.color_type,
                "idat_bytes": meta.idat_bytes,
                "baseline_exact_match": baseline_match,
            }),
        },
        errors,
    )
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mut manifest: Option<PathBuf> = None;
    let mut glb: Option<PathBuf> = None;
    let mut image: Option<PathBuf> = None;
    let mut baseline: Option<PathBuf> = None;
    let mut report_path: Option<PathBuf> = None;
    let mut max_triangles: Option<u64> = None;
    let mut max_bytes: Option<u64> = None;
    let mut min_width: u32 = 1;
    let mut min_height: u32 = 1;

    while let Some(flag) = args.next() {
        let next_val = |args: &mut std::iter::Skip<env::Args>, name: &str| -> Result<String> {
            args.next()
                .with_context(|| format!("missing value for {name}"))
        };
        match flag.as_str() {
            "--manifest" => manifest = Some(PathBuf::from(next_val(&mut args, "--manifest")?)),
            "--glb" => glb = Some(PathBuf::from(next_val(&mut args, "--glb")?)),
            "--image" => image = Some(PathBuf::from(next_val(&mut args, "--image")?)),
            "--baseline" => baseline = Some(PathBuf::from(next_val(&mut args, "--baseline")?)),
            "--report" => report_path = Some(PathBuf::from(next_val(&mut args, "--report")?)),
            "--max-triangles" => {
                max_triangles = Some(next_val(&mut args, "--max-triangles")?.parse()?)
            }
            "--max-bytes" => max_bytes = Some(next_val(&mut args, "--max-bytes")?.parse()?),
            "--min-width" => min_width = next_val(&mut args, "--min-width")?.parse()?,
            "--min-height" => min_height = next_val(&mut args, "--min-height")?.parse()?,
            other => bail!("unknown flag {other}"),
        }
    }

    if manifest.is_none() && glb.is_none() && image.is_none() {
        bail!("at least one of --manifest, --glb, or --image is required");
    }

    let mut checks = Vec::new();
    let mut errors = Vec::new();
    if let Some(p) = &manifest {
        let (rep, errs) = validate_manifest(p, max_triangles);
        checks.push(rep);
        errors.extend(errs);
    }
    if let Some(p) = &glb {
        let (rep, errs) = validate_glb(p, max_bytes);
        checks.push(rep);
        errors.extend(errs);
    }
    if let Some(p) = &image {
        let (rep, errs) = validate_image(p, min_width, min_height, baseline.as_deref());
        checks.push(rep);
        errors.extend(errs);
    }

    let report = ValidationReport {
        version: 1,
        passed: errors.is_empty(),
        checks,
        errors,
    };
    let json_out = serde_json::to_string_pretty(&report)?;
    if let Some(out) = &report_path {
        if let Some(parent) = out.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(out, &json_out)?;
    }
    println!("{json_out}");
    if !report.passed {
        std::process::exit(1);
    }
    Ok(())
}
