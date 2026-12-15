//! `docs-cli coedit-apply` (`steps.md` section 5): the room's base plus the log in server order, applied headlessly as every
//! editor applies it, written as a .docx (the callback file) or a snapshot (.json). The server's fallback when no editor can
//! hand it the bytes (PLAN 6.4).
use std::io::Read;

use wordcraft_doc::Document;

use crate::apply::apply_group;
use crate::step::{Step, decode};

pub const USAGE: &str = "docs-cli coedit-apply <base.docx|base.json> <steps.jsonl|-> -o <out.docx|out.json> [--model-out <model.json>]";

/// What the apply did (printed as one JSON line).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub groups: usize,
    pub steps: usize,
    pub failed: usize,
    pub notices: usize,
}

/// Apply JSON-Lines payloads (one group per line, blank lines ignored) to `base`.
pub fn apply_lines(base: &mut Document, lines: &str) -> Result<Summary, String> {
    let mut sum = Summary::default();
    for line in lines.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        sum.groups += 1;
        // a group no replica can read is an empty group everywhere (docs-coedit `Client`, steps.md 3)
        let Ok(steps) = decode(line.as_bytes()) else {
            sum.failed += 1;
            apply_group(base, &[]);
            continue;
        };
        sum.steps += steps.len();
        sum.notices += steps.iter().filter(|s| matches!(s, Step::Notice { .. })).count();
        let (_, failed) = apply_group(base, &steps);
        sum.failed += failed;
    }
    Ok(sum)
}

fn read_base(path: &str) -> Result<Document, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if path.to_ascii_lowercase().ends_with(".json") { crate::from_snapshot(&bytes) } else { crate::base_from_bytes(path, &bytes) }
}

fn write_out(path: &str, d: &Document) -> Result<(), String> {
    let bytes = if path.to_ascii_lowercase().ends_with(".json") { crate::snapshot(d) } else { wordcraft_engine::io::save_bytes(path, d)? };
    std::fs::write(path, bytes).map_err(|e| format!("{path}: {e}"))
}

/// `coedit-apply` with the arguments after the subcommand. Returns the summary line for stdout.
pub fn main(args: &[String]) -> Result<String, String> {
    let mut pos = Vec::new();
    let (mut out, mut model_out) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--out" => out = Some(it.next().ok_or("-o needs a path")?.clone()),
            "--model-out" => model_out = Some(it.next().ok_or("--model-out needs a path")?.clone()),
            "-h" | "--help" => return Err(USAGE.into()),
            x if x.starts_with("--") => return Err(format!("unknown option {x}\n{USAGE}")),
            _ => pos.push(a.clone()),
        }
    }
    let [base, steps] = pos.as_slice() else {
        return Err(format!("expected <base> <steps>\n{USAGE}"));
    };
    let out = out.ok_or_else(|| format!("missing -o\n{USAGE}"))?;
    let mut d = read_base(base)?;
    let lines = if steps == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| format!("stdin: {e}"))?;
        s
    } else {
        std::fs::read_to_string(steps).map_err(|e| format!("{steps}: {e}"))?
    };
    let sum = apply_lines(&mut d, &lines)?;
    write_out(&out, &d)?;
    if let Some(m) = model_out {
        write_out(&m, &d)?;
    }
    Ok(format!(r#"{{"groups":{},"steps":{},"failed":{},"notices":{}}}"#, sum.groups, sum.steps, sum.failed, sum.notices))
}
