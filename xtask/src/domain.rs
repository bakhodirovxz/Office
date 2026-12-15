//! `cargo xt gen-domain` and `cargo xt lockdiff` (PLAN WP3): generate a build domain that wraps the
//! unmodified upstream app sources, and check that its lock matches upstream's.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value};

type Res<T> = Result<T, String>;

const KINDS: [&str; 3] = ["desktop", "web", "cli"];

struct Domain {
    name: String,
    upstream: String,
    /// kind -> (upstream app dir name, our bin name, that app's own extension crates)
    apps: BTreeMap<String, (String, String, Vec<String>)>,
    /// kind -> `[<kind>] features`: a cargo feature of that app that links our crates (Phase 9: `coedit` = the co-edit build of
    /// the Docs web app, owner P9-O13); never a default feature
    features: BTreeMap<String, Vec<(String, Vec<String>)>>,
    /// `[extensions] crates`: our crates under `domains/<d>/crates/` that every app links through the `office-ext` feature
    /// (the carried install hook, e.g. patches/wordcraft/0120, is `#[cfg(feature = "office-ext")]`).
    extensions: Vec<String>,
}

fn read_doc(path: &Path) -> Res<DocumentMut> {
    fs::read_to_string(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .parse::<DocumentMut>()
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn load_domain(root: &Path, name: &str) -> Res<Domain> {
    let doc = read_doc(&root.join("domains").join(name).join("domain.toml"))?;
    let upstream = doc
        .get("upstream")
        .and_then(Item::as_str)
        .ok_or("domain.toml: missing `upstream`")?
        .to_string();
    let mut apps = BTreeMap::new();
    let mut features = BTreeMap::new();
    for kind in KINDS {
        let t = doc
            .get(kind)
            .ok_or(format!("domain.toml: missing [{kind}]"))?;
        let src = t
            .get("src")
            .and_then(Item::as_str)
            .ok_or(format!("domain.toml [{kind}]: missing src"))?;
        let bin = t
            .get("bin")
            .and_then(Item::as_str)
            .ok_or(format!("domain.toml [{kind}]: missing bin"))?;
        // `[<kind>] extensions = [...]`: our crates only this app links (Phase 9: docs-coedit in the CLI, never in the web app)
        let own = t
            .get("extensions")
            .and_then(Item::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        apps.insert(kind.to_string(), (src.to_string(), bin.to_string(), own));
        let strs = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        let feats = t
            .get("features")
            .and_then(Item::as_inline_table)
            .map(|f| f.iter().map(|(k, v)| (k.to_string(), strs(v))).collect())
            .unwrap_or_default();
        features.insert(kind.to_string(), feats);
    }
    let extensions = doc
        .get("extensions")
        .and_then(|t| t.get("crates"))
        .and_then(Item::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Ok(Domain {
        name: name.to_string(),
        upstream,
        apps,
        features,
        extensions,
    })
}

fn domain_names(root: &Path) -> Res<Vec<String>> {
    let mut v = Vec::new();
    for e in fs::read_dir(root.join("domains"))
        .map_err(|e| format!("domains: {e}"))?
        .flatten()
    {
        if e.path().join("domain.toml").exists() {
            v.push(e.file_name().to_string_lossy().to_string());
        }
    }
    v.sort();
    Ok(v)
}

/// `cargo xt domain-upstream <d>`
pub fn domain_upstream(root: &Path, d: &str) -> Res<String> {
    Ok(load_domain(root, d)?.upstream)
}

fn base_sha7(root: &Path, upstream: &str) -> String {
    let text =
        fs::read_to_string(root.join("patches").join(upstream).join("BASE")).unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("sha="))
        .map(|s| s.chars().take(7).collect())
        .unwrap_or_else(|| "unknown".into())
}

/// Normalise `a/b/../c` without touching the file system.
fn normalize(p: &str) -> Res<String> {
    let mut out: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if out.pop().is_none() {
                    return Err(format!("path '{p}' leaves the upstream tree"));
                }
            }
            c => out.push(c),
        }
    }
    Ok(out.join("/"))
}

/// A path relative to the upstream root -> a path from a manifest `depth` levels below the domain
/// root's parent, pointing into `upstream/<name>/`.
fn upstream_path(depth: usize, upstream: &str, rel_to_upstream_root: &str) -> Res<String> {
    let rel = normalize(rel_to_upstream_root)?;
    Ok(format!("{}upstream/{upstream}/{rel}", "../".repeat(depth)))
}

fn as_inline(item: &Item) -> Res<InlineTable> {
    match item {
        Item::Value(Value::String(s)) => {
            let mut t = InlineTable::new();
            t.insert("version", s.value().as_str().into());
            Ok(t)
        }
        Item::Value(Value::InlineTable(t)) => Ok(t.clone()),
        Item::Table(t) => Ok(t.clone().into_inline_table()),
        other => Err(format!("unsupported dependency form: {other}")),
    }
}

struct Ctx<'a> {
    upstream: &'a str,
    ws_deps: &'a Table,
    /// directory of the upstream app manifest, relative to the upstream root (e.g. `apps/gridcraft`)
    app_dir: String,
    /// levels from our manifest up to the repository root (apps/<pkg> inside domains/<d> -> 4)
    depth: usize,
}

fn resolve_dep(ctx: &Ctx, key: &str, local: &Item) -> Res<Item> {
    let mut t = as_inline(local)?;
    let is_ws = t.get("workspace").and_then(Value::as_bool).unwrap_or(false);
    let mut out;
    if is_ws {
        let ws = ctx.ws_deps.get(key).ok_or(format!(
            "dependency '{key}': not in [workspace.dependencies]"
        ))?;
        out = as_inline(ws)?;
        if let Some(path) = out.get("path").and_then(Value::as_str).map(str::to_string) {
            out.insert(
                "path",
                upstream_path(ctx.depth, ctx.upstream, &path)?.into(),
            );
        }
        if let Some(extra) = t.get("features").and_then(Value::as_array).cloned() {
            let mut feats = out
                .get("features")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let have: BTreeSet<String> = feats
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            for f in extra.iter().filter_map(Value::as_str) {
                if !have.contains(f) {
                    feats.push(f);
                }
            }
            out.insert("features", Value::Array(feats));
        }
        for k in ["optional", "default-features", "package"] {
            if let Some(v) = t.remove(k) {
                out.insert(k, v);
            }
        }
    } else {
        if let Some(path) = t.get("path").and_then(Value::as_str).map(str::to_string) {
            let joined = format!("{}/{}", ctx.app_dir, path);
            t.insert(
                "path",
                upstream_path(ctx.depth, ctx.upstream, &joined)?.into(),
            );
        }
        out = t;
    }
    // A bare `{ version = "x" }` is written back as a string.
    if out.len() == 1
        && let Some(v) = out.get("version").and_then(Value::as_str)
    {
        return Ok(Item::Value(v.into()));
    }
    Ok(Item::Value(Value::InlineTable(out)))
}

fn resolve_table(ctx: &Ctx, src: &Table) -> Res<Table> {
    let mut out = Table::new();
    for (k, v) in src.iter() {
        out.insert(k, resolve_dep(ctx, k, v)?);
    }
    Ok(out)
}

const HEADER: &str = "# GENERATED by cargo xt gen-domain";

fn header(d: &Domain, sha7: &str) -> String {
    format!(
        "{HEADER} {} from upstream/{}@{sha7}; edit domain.toml instead\n",
        d.name, d.upstream
    )
}

fn ws_true() -> Item {
    let mut t = InlineTable::new();
    t.insert("workspace", true.into());
    Item::Value(Value::InlineTable(t))
}

fn gen_app(
    root: &Path,
    d: &Domain,
    kind: &str,
    sha7: &str,
    ws_deps: &Table,
) -> Res<(PathBuf, String)> {
    let (src, bin, own) = &d.apps[kind];
    let pkg = format!("{}-{kind}", d.name);
    let up_root = root.join("upstream").join(&d.upstream);
    let up_doc = read_doc(&up_root.join("apps").join(src).join("Cargo.toml"))?;
    let ctx = Ctx {
        upstream: &d.upstream,
        ws_deps,
        app_dir: format!("apps/{src}"),
        depth: 4,
    };

    let mut doc = DocumentMut::new();
    let up_pkg = up_doc["package"]
        .as_table()
        .ok_or("upstream app: no [package]")?;
    let mut p = Table::new();
    p.insert("name", pkg.as_str().into());
    for k in ["version", "edition", "license", "rust-version"] {
        p.insert(k, ws_true());
    }
    if let Some(desc) = up_pkg.get("description") {
        p.insert("description", desc.clone());
    }
    p.insert("publish", false.into());
    if up_pkg.contains_key("default-run") {
        p.insert("default-run", bin.as_str().into());
    }
    if up_root.join("apps").join(src).join("build.rs").exists() {
        p.insert("build", "build.rs".into());
    }
    doc.insert("package", Item::Table(p));

    if up_doc.contains_key("lints") {
        doc.insert("lints", up_doc["lints"].clone());
    }

    let mut b = Table::new();
    b.insert("name", bin.as_str().into());
    b.insert(
        "path",
        format!("../../../../upstream/{}/apps/{src}/src/main.rs", d.upstream).into(),
    );
    let mut bins = ArrayOfTables::new();
    bins.push(b);
    doc.insert("bin", Item::ArrayOfTables(bins));

    for sect in ["dependencies", "build-dependencies", "dev-dependencies"] {
        if let Some(t) = up_doc.get(sect).and_then(Item::as_table) {
            doc.insert(sect, Item::Table(resolve_table(&ctx, t)?));
        }
    }
    if let Some(targets) = up_doc.get("target").and_then(Item::as_table) {
        let mut out = Table::new();
        out.set_implicit(true);
        for (cfg, tt) in targets.iter() {
            let Some(tt) = tt.as_table() else { continue };
            let mut ot = Table::new();
            for sect in ["dependencies", "build-dependencies", "dev-dependencies"] {
                if let Some(t) = tt.get(sect).and_then(Item::as_table) {
                    ot.insert(sect, Item::Table(resolve_table(&ctx, t)?));
                }
            }
            if !ot.is_empty() {
                ot.set_implicit(true);
                out.insert(cfg, Item::Table(ot));
            }
        }
        if !out.is_empty() {
            doc.insert("target", Item::Table(out));
        }
    }
    if let Some(f) = up_doc.get("features") {
        doc.insert("features", f.clone());
    }
    add_extensions(&mut doc, &[d.extensions.clone(), own.clone()].concat());
    add_features(
        &mut doc,
        d.features.get(kind).map_or(&[][..], Vec::as_slice),
    );
    let path = root
        .join("domains")
        .join(&d.name)
        .join("apps")
        .join(&pkg)
        .join("Cargo.toml");
    Ok((path, format!("{}{}", header(d, sha7), doc)))
}

/// Link the domain's own crates into an app: an optional path dependency each, switched on by the `office-ext` feature,
/// which is a default feature. The upstream manifest declares `office-ext = []` (patch 0120), so the upstream workspace
/// compiles the hook out; here the feature pulls the crates in.
fn add_extensions(doc: &mut DocumentMut, crates: &[String]) {
    if crates.is_empty() {
        return;
    }
    let mut deps = doc
        .get("dependencies")
        .and_then(Item::as_table)
        .cloned()
        .unwrap_or_default();
    let mut feat = Array::new();
    for c in crates {
        let mut t = InlineTable::new();
        t.insert("path", format!("../../crates/{c}").into());
        t.insert("optional", true.into());
        deps.insert(c, Item::Value(Value::InlineTable(t)));
        feat.push(format!("dep:{c}"));
    }
    doc.insert("dependencies", Item::Table(deps));
    let mut features = doc
        .get("features")
        .and_then(Item::as_table)
        .cloned()
        .unwrap_or_default();
    features.insert("office-ext", Item::Value(Value::Array(feat)));
    let mut default = Array::new();
    default.push("office-ext");
    features.insert("default", Item::Value(Value::Array(default)));
    doc.insert("features", Item::Table(features));
}

/// `[<kind>] features = { name = [crates] }`: an optional path dependency per crate and the feature `name` switching them on (it
/// replaces the upstream manifest's own `name = []`, as `office-ext` does). Not a default feature: the default build does not link
/// them (Phase 9: `coedit`, owner P9-O13).
fn add_features(doc: &mut DocumentMut, feats: &[(String, Vec<String>)]) {
    if feats.is_empty() {
        return;
    }
    let mut deps = doc
        .get("dependencies")
        .and_then(Item::as_table)
        .cloned()
        .unwrap_or_default();
    let mut features = doc
        .get("features")
        .and_then(Item::as_table)
        .cloned()
        .unwrap_or_default();
    for (name, crates) in feats {
        let mut on = Array::new();
        for c in crates {
            let mut t = InlineTable::new();
            t.insert("path", format!("../../crates/{c}").into());
            t.insert("optional", true.into());
            deps.insert(c, Item::Value(Value::InlineTable(t)));
            on.push(format!("dep:{c}"));
        }
        features.insert(name, Item::Value(Value::Array(on)));
    }
    doc.insert("dependencies", Item::Table(deps));
    doc.insert("features", Item::Table(features));
}

fn gen_root(root: &Path, d: &Domain, sha7: &str) -> Res<(PathBuf, String, Table)> {
    let up = read_doc(&root.join("upstream").join(&d.upstream).join("Cargo.toml"))?;
    let ws = up["workspace"]
        .as_table()
        .ok_or("upstream root: no [workspace]")?;
    let mut doc = DocumentMut::new();
    let mut w = Table::new();
    let mut members = Array::new();
    members.push("apps/*");
    if root.join("domains").join(&d.name).join("crates").is_dir() {
        members.push("crates/*");
    }
    w.insert("members", Item::Value(Value::Array(members)));
    w.insert("resolver", "3".into());
    let up_pkg = ws
        .get("package")
        .and_then(Item::as_table)
        .ok_or("upstream: no [workspace.package]")?;
    let mut wp = Table::new();
    wp.insert("version", "0.1.0".into());
    wp.insert(
        "edition",
        up_pkg.get("edition").cloned().ok_or("no edition")?,
    );
    wp.insert(
        "license",
        up_pkg.get("license").cloned().ok_or("no license")?,
    );
    wp.insert(
        "rust-version",
        up_pkg
            .get("rust-version")
            .cloned()
            .ok_or("no rust-version")?,
    );
    w.insert("package", Item::Table(wp));
    if let Some(l) = ws.get("lints") {
        w.insert("lints", l.clone());
    }
    doc.insert("workspace", Item::Table(w));
    if let Some(pr) = up.get("profile") {
        doc.insert("profile", pr.clone());
    }
    if let Some(patch) = up.get("patch").and_then(Item::as_table) {
        let mut out = Table::new();
        for (reg, tbl) in patch.iter() {
            let Some(tbl) = tbl.as_table() else { continue };
            let mut ot = Table::new();
            for (k, v) in tbl.iter() {
                let mut t = as_inline(v)?;
                if let Some(path) = t.get("path").and_then(Value::as_str).map(str::to_string) {
                    t.insert("path", upstream_path(2, &d.upstream, &path)?.into());
                }
                ot.insert(k, Item::Value(Value::InlineTable(t)));
            }
            out.insert(reg, Item::Table(ot));
        }
        doc.insert("patch", Item::Table(out));
    }
    let ws_deps = ws
        .get("dependencies")
        .and_then(Item::as_table)
        .cloned()
        .unwrap_or_default();
    Ok((
        root.join("domains").join(&d.name).join("Cargo.toml"),
        format!("{}{}", header(d, sha7), doc),
        ws_deps,
    ))
}

fn generate(root: &Path, name: &str) -> Res<Vec<(PathBuf, String)>> {
    let d = load_domain(root, name)?;
    let sha7 = base_sha7(root, &d.upstream);
    let (rp, rt, ws_deps) = gen_root(root, &d, &sha7)?;
    let mut out = vec![(rp, rt)];
    for kind in KINDS {
        out.push(gen_app(root, &d, kind, &sha7, &ws_deps)?);
    }
    Ok(out)
}

/// `cargo xt gen-domain [--check] <d|all>`
pub fn gen_domain(root: &Path, check: bool, which: &str) -> Res<String> {
    let names = if which == "all" {
        domain_names(root)?
    } else {
        vec![which.to_string()]
    };
    let mut drift = Vec::new();
    for n in &names {
        for (path, text) in generate(root, n)? {
            if check {
                if fs::read_to_string(&path).map(|t| t != text).unwrap_or(true) {
                    drift.push(path.display().to_string());
                }
            } else {
                fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
                fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
    }
    if !drift.is_empty() {
        return Err(format!("drift in:\n  {}", drift.join("\n  ")));
    }
    Ok(if check {
        format!("{} domains up to date", names.len())
    } else {
        format!("generated {} domains", names.len())
    })
}

type Pkgs = BTreeMap<(String, String), BTreeSet<String>>;

fn read_lock(path: &Path) -> Res<Pkgs> {
    let doc = read_doc(path)?;
    let mut m: Pkgs = BTreeMap::new();
    for p in doc
        .get("package")
        .and_then(Item::as_array_of_tables)
        .ok_or("lock: no packages")?
        .iter()
    {
        let name = p
            .get("name")
            .and_then(Item::as_str)
            .unwrap_or_default()
            .to_string();
        let ver = p
            .get("version")
            .and_then(Item::as_str)
            .unwrap_or_default()
            .to_string();
        let src = p
            .get("source")
            .and_then(Item::as_str)
            .unwrap_or("")
            .to_string();
        m.entry((name, src)).or_default().insert(ver);
    }
    Ok(m)
}

/// Our shared crates whose private dependencies are ours, not upstream's drift.
const OWN_ROOTS: [&str; 4] = ["suite-core", "xdfu-core", "plugin-api", "plugin-host"];

/// Lock entries that only our native plugin host explains, and that no build compiles. The lock resolver follows wasmtime's optional
/// `futures` dependency (feature `async`, which none of our crates enable), and that widens the lock entry of `futures-util`
/// (+ `futures-channel`, `futures-sink`), which upstream's lock has with fewer. `cargo tree --target all -e all -i futures-sink` in
/// `domains/docs` prints nothing, so no upstream build links them; the lock cannot show features, so own_private_deps sees them as
/// shared with `futures-util`. Recorded here with the version, so a new or changed entry still fails the check. (name, version)
const LOCK_ONLY_VIA_WASMTIME: [(&str, &str); 2] =
    [("futures-channel", "0.3.34"), ("futures-sink", "0.3.34")];

/// "name", "name version" or "name version (source)": a dependency entry of a lock package, as (name, version).
fn dep_key(entry: &str) -> (String, Option<String>) {
    let mut it = entry.split_whitespace();
    (
        it.next().unwrap_or_default().to_string(),
        it.next().map(str::to_string),
    )
}

/// Packages of the domain lock that only our own roots (`OWN_ROOTS`) pull in: the closure of the roots minus anything a
/// package outside that closure also depends on. Those are recorded as ours; they never reach an upstream build.
fn own_private_deps(path: &Path) -> Res<BTreeSet<(String, String)>> {
    let doc = read_doc(path)?;
    let pkgs = doc
        .get("package")
        .and_then(Item::as_array_of_tables)
        .ok_or("lock: no packages")?;
    let ident = |p: &toml_edit::Table| {
        let f = |k| {
            p.get(k)
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_string()
        };
        (f("name"), f("version"))
    };
    let deps_of = |p: &toml_edit::Table| -> Vec<(String, String)> {
        let arr = p.get("dependencies").and_then(Item::as_array);
        let mut out = Vec::new();
        for e in arr.into_iter().flatten().filter_map(|v| v.as_str()) {
            let (n, v) = dep_key(e);
            // a bare name means the only version of that package
            for q in pkgs
                .iter()
                .map(ident)
                .filter(|q| q.0 == n && v.as_ref().is_none_or(|v| *v == q.1))
            {
                out.push(q);
            }
        }
        out
    };
    let mut closure: BTreeSet<(String, String)> = BTreeSet::new();
    let mut todo: Vec<(String, String)> = pkgs
        .iter()
        .map(ident)
        .filter(|i| OWN_ROOTS.contains(&i.0.as_str()))
        .collect();
    while let Some(i) = todo.pop() {
        let p = pkgs
            .iter()
            .find(|p| ident(p) == i)
            .ok_or("lock: dangling dependency")?;
        for q in deps_of(p) {
            if closure.insert(q.clone()) {
                todo.push(q);
            }
        }
    }
    // drop anything that a package outside the closure (and not a root) depends on
    loop {
        let shared: Vec<_> = pkgs
            .iter()
            .filter(|p| !closure.contains(&ident(p)) && !OWN_ROOTS.contains(&ident(p).0.as_str()))
            .flat_map(&deps_of)
            .filter(|q| closure.contains(q))
            .collect();
        if shared.is_empty() {
            break;
        }
        for q in shared {
            closure.remove(&q);
            // what q pulls in is shared too, unless another member still needs it: recompute from the roots next round
        }
        // recompute reachability through the remaining members only
        let mut reach = BTreeSet::new();
        let mut todo: Vec<_> = pkgs
            .iter()
            .map(ident)
            .filter(|i| OWN_ROOTS.contains(&i.0.as_str()))
            .collect();
        while let Some(i) = todo.pop() {
            let p = pkgs
                .iter()
                .find(|p| ident(p) == i)
                .ok_or("lock: dangling dependency")?;
            for q in deps_of(p) {
                if closure.contains(&q) && reach.insert(q.clone()) {
                    todo.push(q);
                }
            }
        }
        closure = reach;
    }
    Ok(closure)
}

/// `cargo xt lockdiff <domain-lock> <upstream-lock>`
pub fn lockdiff(domain: &Path, upstream: &Path) -> Res<String> {
    let (mut d, u) = (read_lock(domain)?, read_lock(upstream)?);
    // our own crates' private dependencies are ours, not drift: count them out and report the number
    let own = own_private_deps(domain)?;
    for (n, v) in &own {
        for ((dn, _), vs) in d.iter_mut() {
            if dn == n && !u.iter().any(|((un, _), uv)| un == n && uv.contains(v)) {
                vs.remove(v);
            }
        }
    }
    d.retain(|_, vs| !vs.is_empty());
    let (mut changes, mut removed, mut foreign) = (Vec::new(), 0usize, Vec::new());
    for ((name, src), vers) in &d {
        match u.get(&(name.clone(), src.clone())) {
            Some(uv) => {
                for v in vers.difference(uv) {
                    changes.push(format!(
                        "{name} {v} ({}) not in upstream lock",
                        if src.is_empty() { "path" } else { src }
                    ));
                }
            }
            None if src.is_empty() => {} // a path package of ours
            None => {
                let vers: Vec<_> = vers
                    .iter()
                    .filter(|v| !LOCK_ONLY_VIA_WASMTIME.contains(&(name.as_str(), v.as_str())))
                    .collect();
                if !vers.is_empty() {
                    foreign.push(format!("{name} {vers:?} {src}"));
                }
            }
        }
    }
    for (k, uv) in &u {
        match d.get(k) {
            Some(dv) => removed += uv.difference(dv).count(),
            None => removed += uv.len(),
        }
    }
    let line = format!(
        "{} version changes, {removed} removed (dev/xtask), {} foreign additions, {} ours via {}",
        changes.len(),
        foreign.len(),
        own.len(),
        OWN_ROOTS.join("+")
    );
    if changes.is_empty() && foreign.is_empty() {
        Ok(line)
    } else {
        Err(format!(
            "{line}\n  {}",
            changes
                .into_iter()
                .chain(foreign)
                .collect::<Vec<_>>()
                .join("\n  ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockdiff_allows_the_recorded_wasmtime_only_entries_at_their_version() {
        let dir = std::env::temp_dir().join(format!("lockdiff-w-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let reg = "source = \"registry+https://github.com/rust-lang/crates.io-index\"";
        let lock = |v: &str| {
            format!(
                "version = 4
[[package]]
name = \"app\"
version = \"1.0.0\"
[[package]]
name = \"futures-sink\"
version = \"{v}\"
{reg}
"
            )
        };
        let up = dir.join("up.lock");
        fs::write(
            &up,
            "version = 4
[[package]]
name = \"app\"
version = \"1.0.0\"
",
        )
        .unwrap();
        let (ok, bad) = (dir.join("ok.lock"), dir.join("bad.lock"));
        fs::write(&ok, lock("0.3.34")).unwrap();
        fs::write(&bad, lock("0.3.99")).unwrap();
        assert!(lockdiff(&ok, &up).is_ok());
        assert!(lockdiff(&bad, &up).is_err());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn lockdiff_counts_private_deps_of_our_roots_as_ours() {
        let dir = std::env::temp_dir().join(format!("lockdiff-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let reg = "source = \"registry+https://github.com/rust-lang/crates.io-index\"";
        let lock = |extra: &str| {
            format!(
                "version = 4
[[package]]
name = \"app\"
version = \"1.0.0\"
dependencies = [\"shared\"]
                 [[package]]
name = \"shared\"
version = \"1.0.0\"
{reg}
{extra}"
            )
        };
        let up = dir.join("up.lock");
        fs::write(&up, lock("")).unwrap();
        let own = format!(
            "[[package]]
name = \"suite-core\"
version = \"0.1.0\"
dependencies = [\"priv\", \"shared\"]
             [[package]]
name = \"priv\"
version = \"2.0.0\"
{reg}
"
        );
        let ok = dir.join("ok.lock");
        fs::write(&ok, lock(&own)).unwrap();
        assert!(lockdiff(&ok, &up).unwrap().contains("1 ours"));
        // a package that upstream code also depends on is not private to us
        let bad = dir.join("bad.lock");
        fs::write(
            &bad,
            lock(&own).replace(
                "dependencies = [\"shared\"]",
                "dependencies = [\"shared\", \"priv\"]",
            ),
        )
        .unwrap();
        assert!(lockdiff(&bad, &up).is_err());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn features_add_optional_path_dependencies_behind_a_non_default_feature() {
        let mut doc: DocumentMut = "[package]
name = \"x\"
[dependencies]
serde_json = \"1\"
[features]
coedit = []
office-ext = [\"dep:docs-office\"]
default = [\"office-ext\"]
"
        .parse()
        .unwrap();
        add_features(
            &mut doc,
            &[("coedit".to_string(), vec!["docs-coedit-web".to_string()])],
        );
        let t = doc.to_string();
        assert!(
            t.contains(
                "docs-coedit-web = { path = \"../../crates/docs-coedit-web\", optional = true }"
            ),
            "{t}"
        );
        assert!(t.contains("coedit = [\"dep:docs-coedit-web\"]"), "{t}");
        assert!(t.contains("default = [\"office-ext\"]"), "{t}");
        let mut same: DocumentMut = "[package]
name = \"x\"
"
        .parse()
        .unwrap();
        add_features(&mut same, &[]);
        assert_eq!(
            same.to_string(),
            "[package]
name = \"x\"
"
        );
    }

    #[test]
    fn extensions_add_an_optional_path_dependency_and_a_default_feature() {
        let mut doc: DocumentMut = "[package]
name = \"x\"
[dependencies]
serde_json = \"1\"
[features]
office-ext = []
"
        .parse()
        .unwrap();
        add_extensions(&mut doc, &["docs-translit".to_string()]);
        let t = doc.to_string();
        assert!(
            t.contains(
                "docs-translit = { path = \"../../crates/docs-translit\", optional = true }"
            ),
            "{t}"
        );
        assert!(t.contains("office-ext = [\"dep:docs-translit\"]"), "{t}");
        assert!(t.contains("default = [\"office-ext\"]"), "{t}");
        assert!(t.contains("serde_json"), "{t}");
        // no extensions: untouched
        let mut same: DocumentMut = "[package]
name = \"x\"
"
        .parse()
        .unwrap();
        add_extensions(&mut same, &[]);
        assert_eq!(
            same.to_string(),
            "[package]
name = \"x\"
"
        );
    }
}
