//! `convert`: the command line (PLAN phase 3, section 2.2). Hand-rolled argument parsing, no clap: the grammar is small.
use convert::exec::{Config, Ctl, Exit, run_tool};
use convert::formats;
use convert::job::{self, Dest, FileReport};
use convert::plan::{
    self, Options, PageSpec, PdfEngine, SheetSel, SplitBy, Target, ToolId, Translit, TranslitDir,
};
use convert::{audit, xdfu};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

fn usage() -> String {
    USAGE.replace("@ALPHABET@", convert::plan::DEFAULT_ALPHABET)
}

const USAGE: &str = "\
usage:
  convert <inputs...> --to <fmt> [-o FILE | --out-dir DIR] [options]
      fmt: docx odt rtf html md txt pdf png xlsx csv pptx
      --translit cyrl|latn|auto   --alphabet 1995|2026|auto (default @ALPHABET@)   --apostrophe official|ascii
      --sheet NAME|active|all     (csv; default active)
      --pages 1,3-5               (png output; pdf to txt takes one page)
      --dpi N                     (png; 72-600, default 150)
      --pdf-engine sidecar|native (pdf to docx; default native; sidecar needs CONVERT_PDF2DOCX_URL)
      --locale en-US|ru|uz-Latn|uz-Cyrl   (how numbers and dates in csv, tsv and spreadsheets are read and written;
                                           default: your Windows user locale, en-US when that is not one of these)
      --timeout SECS  --max-mem MB  -j N  --json  --strict  --verify  --keep-work  --work-dir DIR  --max-input-mb N  --max-output-mb N
      --xdfu off|watermark|refuse (default off: nothing is detected, logged or marked)
          a document with the XDFU grif (XDFU, ХДФУ, ДСП, Для служебного пользования) is refused, or converted with a watermark
          (copy number, this computer's address, user, date and time) on every output; each such job goes in the audit log
      --xdfu-audit FILE   the hash-chained audit log (default: your data directory, convert/xdfu-audit.jsonl)
      --xdfu-audit-key FILE   the operator's key file (32+ random bytes, kept outside the log): the chain becomes an HMAC-SHA256 chain;
                          without it the chain only stops a naive edit, and this command says so
      --redact            leave file names out of the audit log
  convert pdf combine <a.pdf> <b.pdf>... -o out.pdf
  convert pdf split <in.pdf> (--every N | --before 3,7) --out-dir DIR
  convert pdf extract <in.pdf> --pages 1,3-5 -o out.pdf
  convert formats [--json]
  convert check
  convert xdfu-verify <audit.jsonl> [--key FILE]   check the hash chain of an audit log (exit 1 and the first bad line when it is broken);
                          a keyed log needs its key file
exit codes: 0 ok, 1 tool error, 2 usage, 3 unsupported, 4 timeout, 5 memory cap, 6 tool crashed, 7 tool missing,
            8 output failed validation, 9 input rejected, 10 warnings under --strict";

const VALUE_FLAGS: &[&str] = &[
    "--to",
    "-o",
    "--out-dir",
    "--translit",
    "--alphabet",
    "--apostrophe",
    "--sheet",
    "--pages",
    "--dpi",
    "--pdf-engine",
    "--locale",
    "--timeout",
    "--max-mem",
    "-j",
    "--every",
    "--before",
    "--work-dir",
    "--max-input-mb",
    "--max-output-mb",
    "--xdfu",
    "--xdfu-audit",
    "--xdfu-audit-key",
];
const BOOL_FLAGS: &[&str] = &["--json", "--strict", "--keep-work", "--verify", "--redact"];

struct Args {
    pos: Vec<String>,
    val: HashMap<String, String>,
    flag: Vec<String>,
}

fn parse(argv: Vec<String>) -> Result<Args, String> {
    let (mut pos, mut val, mut flag) = (vec![], HashMap::new(), vec![]);
    let mut it = argv.into_iter();
    while let Some(a) = it.next() {
        if VALUE_FLAGS.contains(&a.as_str()) {
            let v = it.next().ok_or(format!("{a} needs a value"))?;
            val.insert(a, v);
        } else if BOOL_FLAGS.contains(&a.as_str()) {
            flag.push(a);
        } else if a.starts_with('-') && a.len() > 1 {
            return Err(format!("unknown option {a}"));
        } else {
            pos.push(a);
        }
    }
    Ok(Args { pos, val, flag })
}

impl Args {
    fn num<T: std::str::FromStr>(&self, k: &str) -> Result<Option<T>, String> {
        self.val
            .get(k)
            .map(|v| {
                v.parse::<T>()
                    .map_err(|_| format!("{k} needs a number, got '{v}'"))
            })
            .transpose()
    }
}

fn usage_err(m: impl std::fmt::Display) -> ExitCode {
    eprintln!("convert: {m}\n\n{}", usage());
    ExitCode::from(Exit::Usage.code())
}

fn config(a: &Args) -> Result<Config, String> {
    let mut c = Config::from_env();
    c.timeout_s = a.num("--timeout")?;
    c.max_mem_mb = a.num("--max-mem")?;
    if let Some(m) = a.num("--max-input-mb")? {
        c.max_input_mb = m;
    }
    if let Some(m) = a.num("--max-output-mb")? {
        c.max_output_mb = m;
    }
    if let Some(d) = a.val.get("--work-dir") {
        c.work_dir = d.into();
    }
    c.keep_work = a.flag.iter().any(|f| f == "--keep-work");
    c.verify = a.flag.iter().any(|f| f == "--verify");
    // WP15: off (the default) installs nothing at all
    let mode = a.val.get("--xdfu").map_or(Ok(xdfu::Mode::Off), |m| {
        xdfu::Mode::parse(m).map_err(|e| e.replace("xdfu = ", "--xdfu "))
    })?;
    let redact = a.flag.iter().any(|f| f == "--redact");
    if mode == xdfu::Mode::Off {
        if a.val.contains_key("--xdfu-audit") || a.val.contains_key("--xdfu-audit-key") || redact {
            return Err("--xdfu-audit, --xdfu-audit-key and --redact need --xdfu watermark or --xdfu refuse".into());
        }
    } else {
        let path = a
            .val
            .get("--xdfu-audit")
            .map(PathBuf::from)
            .unwrap_or_else(xdfu::default_audit_path);
        let key = a.val.get("--xdfu-audit-key").map(PathBuf::from);
        let log = audit::AuditLog::open_keyed(&path, redact, key.as_deref())?;
        if !log.is_keyed() {
            eprintln!("convert: warning: {}", audit::UNKEYED_WARNING);
        }
        eprintln!(
            "convert: XDFU handling is on ({mode:?}); audit log {}",
            log.path().display()
        );
        c.hooks
            .push(Arc::new(xdfu::XdfuHook::new(mode, Arc::new(log), true)));
    }
    Ok(c)
}

fn options(a: &Args) -> Result<Options, String> {
    let mut o = Options::default();
    if let Some(t) = a.val.get("--translit") {
        let dir = match t.as_str() {
            "cyrl" => TranslitDir::Cyrl,
            "latn" => TranslitDir::Latn,
            "auto" => TranslitDir::Auto,
            _ => return Err(format!("--translit takes cyrl, latn or auto, got '{t}'")),
        };
        let alphabet = match a
            .val
            .get("--alphabet")
            .map(String::as_str)
            .unwrap_or(convert::plan::DEFAULT_ALPHABET)
        {
            "1995" => "1995",
            "2026" => "2026",
            "auto" => "auto",
            x => return Err(format!("--alphabet takes 1995, 2026 or auto, got '{x}'")),
        };
        let apostrophe = match a
            .val
            .get("--apostrophe")
            .map(String::as_str)
            .unwrap_or("official")
        {
            "official" => "official",
            "ascii" => "ascii",
            x => return Err(format!("--apostrophe takes official or ascii, got '{x}'")),
        };
        o.translit = Some(Translit {
            dir,
            alphabet,
            apostrophe,
        });
    } else if a.val.contains_key("--alphabet") || a.val.contains_key("--apostrophe") {
        return Err("--alphabet and --apostrophe need --translit".into());
    }
    o.sheet = match a.val.get("--sheet").map(String::as_str) {
        None | Some("active") => SheetSel::Active,
        Some("all") => SheetSel::All,
        Some(n) => SheetSel::Name(n.into()),
    };
    if let Some(p) = a.val.get("--pages") {
        o.pages = Some(PageSpec::parse(p)?);
    }
    if let Some(d) = a.num::<u32>("--dpi")? {
        if !(72..=600).contains(&d) {
            return Err("--dpi must be between 72 and 600".into());
        }
        o.dpi = d;
    }
    o.pdf_engine = match a.val.get("--pdf-engine").map(String::as_str) {
        None => PdfEngine::default(),
        Some("native") => PdfEngine::Native,
        Some("sidecar") => PdfEngine::Sidecar,
        Some(x) => return Err(format!("--pdf-engine takes sidecar or native, got '{x}'")),
    };
    o.locale = match a.val.get("--locale") {
        Some(l) => plan::NumLocale::parse(l)
            .ok_or_else(|| format!("--locale takes en-US, ru, uz-Latn or uz-Cyrl, got '{l}'"))?,
        None => regional_format()
            .or_else(|| {
                ["LC_ALL", "LANG"]
                    .iter()
                    .find_map(|k| std::env::var(k).ok())
            })
            .and_then(|l| plan::NumLocale::parse(&l))
            .unwrap_or_default(),
    };
    Ok(o)
}

/// The OS locale that formats numbers and dates. On Windows that is the regional format (`HKCU\Control Panel\International\LocaleName`,
/// what `GetUserDefaultLocaleName` returns), not the display language that `sys_locale` reads. B2, gate review.
#[cfg(windows)]
fn regional_format() -> Option<String> {
    // the full path: a `reg.exe` earlier on PATH or in the working directory must not be run (n3)
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let out = std::process::Command::new(std::path::Path::new(&root).join(r"System32\reg.exe"))
        .args([
            "query",
            r"HKCU\Control Panel\International",
            "/v",
            "LocaleName",
        ])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| l.contains("LocaleName"))
        .and_then(|l| l.split_whitespace().last().map(String::from))
}
#[cfg(not(windows))]
fn regional_format() -> Option<String> {
    sys_locale::get_locale()
}

fn finish(mut reports: Vec<FileReport>, a: &Args) -> ExitCode {
    let strict = a.flag.iter().any(|f| f == "--strict");
    let json = a.flag.iter().any(|f| f == "--json");
    for r in &mut reports {
        if strict {
            r.apply_strict();
        }
        for w in &r.warnings {
            eprintln!("{}: warning [{}]: {}", r.input, w.code, w.text);
        }
        if r.code != 0 {
            eprintln!("{}: {} (exit {})", r.input, r.message, r.code);
        } else if !json {
            for o in &r.outputs {
                println!("{o}");
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&reports).expect("report serialises")
        );
    }
    ExitCode::from(job::batch_exit(&reports))
}

fn dest(a: &Args, many: bool) -> Result<Dest, String> {
    if a.val.contains_key("-o") && a.val.contains_key("--out-dir") {
        return Err("use either -o or --out-dir".into());
    }
    if a.val.contains_key("-o") && many {
        return Err("-o names one file; use --out-dir with several inputs".into());
    }
    Ok(Dest {
        out_dir: a
            .val
            .get("--out-dir")
            .map(PathBuf::from)
            .unwrap_or_else(|| ".".into()),
        out_file: a.val.get("-o").map(PathBuf::from),
    })
}

fn cmd_convert(a: Args) -> ExitCode {
    let Some(to) = a.val.get("--to") else {
        return usage_err("--to is required");
    };
    let Some(target) = Target::parse(to) else {
        return usage_err(format!("unknown target '{to}'"));
    };
    if a.pos.is_empty() {
        return usage_err("no input files");
    }
    let (cfg, opts, d) = match (config(&a), options(&a), dest(&a, a.pos.len() > 1)) {
        (Ok(c), Ok(o), Ok(d)) => (c, o, d),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return usage_err(e),
    };
    let j = match a.num::<usize>("-j") {
        Ok(j) => j.unwrap_or(1),
        Err(e) => return usage_err(e),
    };
    let inputs: Vec<PathBuf> = a.pos.iter().map(PathBuf::from).collect();
    job::sweep_stale(&cfg.work_dir);
    let reports = job::par_map(&inputs, j, |i| {
        job::guarded(&i.display().to_string(), target.ext(), || {
            job::convert_file(&cfg, i, target, &opts, &d)
        })
    });
    finish(reports, &a)
}

fn cmd_pdf(mut a: Args) -> ExitCode {
    if a.pos.is_empty() {
        return usage_err("pdf needs combine, split or extract");
    }
    let op = a.pos.remove(0);
    let cfg = match config(&a) {
        Ok(c) => c,
        Err(e) => return usage_err(e),
    };
    let d = match dest(&a, false) {
        Ok(d) => d,
        Err(e) => return usage_err(e),
    };
    let inputs: Vec<PathBuf> = a.pos.iter().map(PathBuf::from).collect();
    let steps = match op.as_str() {
        "combine" if inputs.len() >= 2 => plan::pdf_combine(inputs.len()),
        "combine" => return usage_err("combine needs at least two PDFs"),
        "extract" | "split" if inputs.len() != 1 => {
            return usage_err(format!("{op} takes exactly one PDF"));
        }
        "extract" => match a.val.get("--pages").map(|p| PageSpec::parse(p)) {
            Some(Ok(p)) => plan::pdf_extract(&p),
            Some(Err(e)) => return usage_err(e),
            None => return usage_err("extract needs --pages"),
        },
        "split" => {
            let by = match (a.num::<u32>("--every"), a.val.get("--before")) {
                (Ok(Some(n)), None) if n >= 1 => SplitBy::Every(n),
                (Ok(None), Some(b)) => match b
                    .split(',')
                    .map(|x| x.parse::<u32>().ok().filter(|n| *n >= 1))
                    .collect::<Option<Vec<_>>>()
                {
                    Some(v) if !v.is_empty() => SplitBy::Before(v),
                    _ => return usage_err("--before takes page numbers like 3,7"),
                },
                _ => {
                    return usage_err(
                        "split needs exactly one of --every N (N >= 1) or --before 3,7",
                    );
                }
            };
            if a.val.contains_key("-o") {
                return usage_err("split writes several files; use --out-dir");
            }
            plan::pdf_split(&by)
        }
        _ => return usage_err(format!("unknown pdf operation '{op}'")),
    };
    job::sweep_stale(&cfg.work_dir);
    let r = job::guarded(&op, "pdf", || job::pdf_op(&cfg, &op, &inputs, steps, &d));
    finish(vec![r], &a)
}

fn cmd_check(a: Args) -> ExitCode {
    let cfg = match config(&a) {
        Ok(c) => c,
        Err(e) => return usage_err(e),
    };
    // the tools run in a private job directory like in a conversion, not in the system temp dir
    let job = match job::JobDir::create(&cfg, &format!("{}-check", std::process::id())) {
        Ok(j) => j,
        Err(f) => return usage_err(f.msg),
    };
    let dir = job.path().to_path_buf();
    let mut missing = false;
    for t in ToolId::ALL {
        let ver = if t == ToolId::Sheets {
            "version"
        } else {
            "--version"
        };
        match cfg.resolve(t) {
            Err(f) => {
                missing = true;
                println!("{:<11} MISSING  {}", t.name(), f.msg);
            }
            Ok(p) => match run_tool(
                &cfg,
                &Ctl::default(),
                t,
                &[ver.to_string()],
                &dir,
                None,
                0.0,
                0,
                &mut vec![],
            ) {
                Ok(r) => println!(
                    "{:<11} ok       {}  {}",
                    t.name(),
                    p.display(),
                    String::from_utf8_lossy(&r.stdout)
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim()
                ),
                Err(f) => {
                    missing = true;
                    println!("{:<11} BROKEN   {}  {}", t.name(), p.display(), f.msg);
                }
            },
        }
    }
    if cfg.resolve(ToolId::Sheets).is_ok() {
        println!(
            "locale      {}",
            if convert::exec::sheets_honours_locale(&cfg) {
                "sheets-cli reads and writes numbers and dates in the job's locale (--locale, GRIDCRAFT_NUM_LOCALE)"
            } else {
                "sheets-cli ignores GRIDCRAFT_NUM_LOCALE: csv and pdf outputs keep their en-US warnings"
            }
        );
    }
    match cfg.pdf2docx_url.as_deref() {
        None => println!(
            "pdf2docx    not configured (set CONVERT_PDF2DOCX_URL to use --pdf-engine sidecar)"
        ),
        Some(u) => {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .proxy(None)
                .timeout_global(Some(std::time::Duration::from_secs(5)))
                .build()
                .into();
            match agent
                .get(format!("{}/healthz", u.trim_end_matches('/')))
                .call()
                .ok()
                .and_then(|mut r| r.body_mut().read_to_string().ok())
            {
                Some(h) => println!("pdf2docx    ok       {u}  {h}"),
                None => {
                    missing = true;
                    println!("pdf2docx    MISSING  {u} does not answer /healthz");
                }
            }
        }
    }
    println!("soffice     not wired in (.ppt is out of scope, owner decision O2)");
    ExitCode::from(if missing { Exit::Missing.code() } else { 0 })
}

fn cmd_xdfu_verify(args: &[String]) -> ExitCode {
    let (path, key) = match args {
        [p] => (p, None),
        [p, f, k] if f == "--key" => (p, Some(k)),
        _ => return usage_err("xdfu-verify takes one audit log file and optionally --key FILE"),
    };
    let key = match key
        .map(|k| audit::load_key(std::path::Path::new(k)))
        .transpose()
    {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{path}: {e}");
            return ExitCode::from(Exit::Usage.code());
        }
    };
    match audit::verify_keyed(std::path::Path::new(path), key.as_deref()) {
        Ok(v) => {
            println!(
                "{path}: the chain is intact ({}), {} lines, last hash {}",
                if key.is_some() {
                    "HMAC checked"
                } else {
                    "no key: a rewrite by someone who could write the file would not show"
                },
                v.lines,
                v.last_hash
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{path}: the audit log is broken at {e}");
            ExitCode::from(Exit::ToolError.code())
        }
    }
}

fn main() -> ExitCode {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", usage());
        return ExitCode::from(if argv.is_empty() {
            Exit::Usage.code()
        } else {
            0
        });
    }
    let sub = argv[0].clone();
    if sub == "xdfu-verify" {
        return cmd_xdfu_verify(&argv[1..]);
    }
    let rest = if matches!(sub.as_str(), "formats" | "check" | "pdf") {
        argv.drain(1..).collect()
    } else {
        std::mem::take(&mut argv)
    };
    let a = match parse(rest) {
        Ok(a) => a,
        Err(e) => return usage_err(e),
    };
    match sub.as_str() {
        "formats" => {
            if a.flag.iter().any(|f| f == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&formats::formats_json()).expect("json")
                );
            } else {
                print!("{}", formats::formats_text());
            }
            ExitCode::SUCCESS
        }
        "check" => cmd_check(a),
        "pdf" => cmd_pdf(a),
        _ => cmd_convert(a),
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn the_regional_format_is_read_from_the_registry() {
        let l = super::regional_format().expect("HKCU Control Panel International LocaleName");
        assert!(l.contains('-'), "{l}");
    }
}
