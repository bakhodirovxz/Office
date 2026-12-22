//! `suite-serve`: one origin for the home shell (`/`), the converter (`/convert/`, `/api/v1`) and the four editors (`/docs/`,
//! `/sheets/`, `/slides/`, `/pdf/`), PLAN phase 4 sections 3.1-3.3.
//!
//! Security headers: every response gets the converter's baseline (`convert_api::routes::baseline_headers`), including the strict
//! CSP `script-src 'self'`. An editor route overrides it (F8): `'wasm-unsafe-eval'` plus the sha256 of each inline script and style
//! of that dist's `index.html`, read when the server starts, and `frame-ancestors 'self'` so only the shell may frame it. The shell
//! and the converter keep the strict CSP.
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use base64::Engine as _;
use convert_api::app::App;
use convert_api::routes::NO_FRAME_OPTIONS;
use docserver::Docserver;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use suite_core::plugins::{self, Enabled, Policy, Root};
use tower_http::services::{ServeDir, ServeFile};

/// The co-edit build of an editor (PLAN phase 9, P9-O13): (key, route, trunk dist dir). Served beside the editor when its dist is
/// built, and named in `shell-config.json` (`apps[].coedit`) so the docserver wrapper loads it, and only it, for a co-editing room.
pub const COEDIT: [(&str, &str, &str); 1] = [("docs", "docs-coedit", "docs-web-coedit")];

/// (route, trunk dist dir under `--dist`, key in `brand.toml [apps.*]`).
pub const EDITORS: [(&str, &str, &str); 4] = [
    ("docs", "docs-web", "docs"),
    ("sheets", "sheets-web", "sheets"),
    ("slides", "slides-web", "slides"),
    ("pdf", "pdf-web", "pdf"),
];

pub struct Layout {
    pub shell: PathBuf,
    pub dist: PathBuf,
    pub brand: PathBuf,
    /// Desktop mode (review M1): a per-launch secret, 64 hex digits. `GET /_k/<key>` sets it as an `HttpOnly` cookie and every
    /// other request needs that cookie, so another local user who finds the port gets 403. `None` (the web host) changes nothing.
    pub local_key: Option<String>,
}

impl Layout {
    /// The JSON the shell reads (`/shell-config.json`): the product name, the accent colours and each app's route, names and
    /// bridge prefix, all from `brand.toml`. No name is written in the shell itself.
    pub fn shell_config(&self) -> Result<String, String> {
        let text = std::fs::read_to_string(&self.brand)
            .map_err(|e| format!("{}: {e}", self.brand.display()))?;
        let coedit: Vec<&str> = COEDIT
            .iter()
            .filter(|(_, _, d)| self.dist.join(d).join("index.html").is_file())
            .map(|(k, _, _)| *k)
            .collect();
        brand_json(&text, self.local_key.is_some(), &coedit)
    }
}

fn brand_json(text: &str, local: bool, coedit: &[&str]) -> Result<String, String> {
    let t: toml::Table = text.parse().map_err(|e| format!("brand.toml: {e}"))?;
    let need = |p: &[&str]| -> Result<serde_json::Value, String> {
        let mut v = t.get(p[0]);
        for k in &p[1..] {
            v = v.and_then(|v| v.get(k));
        }
        v.and_then(|v| serde_json::to_value(v).ok())
            .ok_or_else(|| format!("brand.toml: {} is missing", p.join(".")))
    };
    let mut apps = vec![];
    for (route, _, key) in EDITORS {
        let mut app = serde_json::json!({
            "id": key, "route": format!("/{route}/"),
            "prefix": need(&["apps", key, "upstream"])?, "names": need(&["apps", key, "names"])?,
        });
        if let Some((_, r, _)) = COEDIT
            .iter()
            .find(|(k, _, _)| *k == key && coedit.contains(k))
        {
            app["coedit"] = format!("/{r}/").into();
        }
        apps.push(app);
    }
    Ok(serde_json::json!({
        "product": need(&["product", "name"])?,
        // the desktop host's server: the shell keeps no copies of documents in the browser it runs in (review M2)
        "local": local,
        "accent": {"light": need(&["colors", "accent_light"])?, "dark": need(&["colors", "accent_dark"])?},
        "apps": apps,
        "convert": {"route": "/convert/", "names": need(&["apps", "convert", "names"])?},
    })
    .to_string())
}

/// `shell-config.json` with the enabled plugins' descriptors added.
fn with_plugins(cfg: &str, list: &[Enabled]) -> String {
    let mut v: serde_json::Value = serde_json::from_str(cfg).unwrap_or_default();
    v["plugins"] = serde_json::Value::Array(plugins::local_descriptors(list));
    v.to_string()
}

/// The contents of every inline `<tag>` (no `src=`) in `html`.
fn inline_blocks<'a>(html: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = vec![];
    let mut rest = html;
    while let Some(i) = rest.find(&open) {
        rest = &rest[i + open.len()..];
        let Some(gt) = rest.find('>') else { break };
        let (attrs, body) = (&rest[..gt], &rest[gt + 1..]);
        // the tag name must end here: `<scripts>` is not a script
        let named = attrs.is_empty() || attrs.starts_with(|c: char| c.is_whitespace());
        let Some(end) = body.find(&close) else { break };
        if named && !attrs.contains("src=") {
            out.push(&body[..end]);
        }
        rest = &body[end..];
    }
    out
}

/// The CSP of an editor page (F8).
pub fn editor_csp(index_html: &str) -> String {
    editor_csp_for(index_html, Some("'self'"))
}

/// The same with a given `frame-ancestors` source list: the docserver adds its providers' origins (PLAN phase 5, F5). None: no
/// `frame-ancestors` at all (the docserver's `allow_opaque_origin`, docs/phase5/dropin.md D3b).
pub fn editor_csp_for(index_html: &str, ancestors: Option<&str>) -> String {
    let frame = ancestors
        .map(|a| format!("frame-ancestors {a}; "))
        .unwrap_or_default();
    let hashes = |tag| {
        inline_blocks(index_html, tag)
            .iter()
            .map(|b| {
                format!(
                    " 'sha256-{}'",
                    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(b.as_bytes()))
                )
            })
            .collect::<String>()
    };
    format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'{}; style-src 'self'{}; img-src 'self' data: blob:; \
         object-src 'none'; {frame}base-uri 'none'; form-action 'self'",
        hashes("script"),
        hashes("style")
    )
}

/// The CSP of the plugin scripts under `/shell/plugins/` (PLAN phase 7 section 5.1). A Worker's script runs under the policy of its
/// own response: nothing may be fetched or imported from it, and WebAssembly may be compiled (the plugin module). The page host
/// script (`host.js`) gets it too; the header does nothing for a script that a page loads.
pub const WORKER_CSP: &str = "default-src 'none'; script-src 'wasm-unsafe-eval'";

async fn worker_csp(req: Request, next: Next) -> Response {
    let plugin_js =
        req.uri().path().starts_with("/shell/plugins/") && req.uri().path().ends_with(".js");
    let mut res = next.run(req).await;
    if plugin_js {
        res.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(WORKER_CSP),
        );
    }
    res
}

struct Editor {
    bare: String,
    slash: String,
    csp: HeaderValue,
    /// the docserver is on: other origins may frame the page, so no X-Frame-Options
    cross_site: bool,
}

/// An editor route: the dist, precompressed `.br` and `.gz` files when present (gzip is for clients that do not send `br`: plain http, F4), its own CSP, and the cache rule: `index.html` is revalidated,
/// every other file of a trunk dist has a content hash in its name and never changes.
fn editor(route: &str, dir: &Path, ds: Option<&Docserver>) -> Option<Router<Arc<App>>> {
    let html = std::fs::read_to_string(dir.join("index.html")).ok()?;
    let ed = Arc::new(Editor {
        bare: format!("/{route}"),
        slash: format!("/{route}/"),
        csp: HeaderValue::from_str(&match ds {
            Some(d) => editor_csp_for(&html, d.frame_ancestors().as_deref()),
            None => editor_csp(&html),
        })
        .ok()?,
        cross_site: ds.is_some(),
    });
    Some(
        Router::new()
            .nest_service(
                &format!("/{route}"),
                ServeDir::new(dir).precompressed_br().precompressed_gzip(),
            )
            .layer(middleware::from_fn_with_state(ed, editor_headers))
            .layer(middleware::from_fn(vary_encoding)),
    )
}

/// `docs-web-1a2b3c4d5e6f7a8b_bg.wasm`: `-` and 15 or 16 hex digits (trunk's hash), then `.` or `_`.
fn hashed(file: &str) -> bool {
    file.split('-').skip(1).any(|p| {
        let n = p.bytes().take_while(u8::is_ascii_hexdigit).count();
        (15..=16).contains(&n) && p[n..].starts_with(['.', '_'])
    })
}

async fn editor_headers(State(ed): State<Arc<Editor>>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if path == ed.bare {
        // the page's relative URLs need the slash
        let q = req
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        return Redirect::permanent(&format!("{}{q}", ed.slash)).into_response();
    }
    // only a file with a trunk content hash in its name is immutable; every other name that may reach `index.html` (`/docs//`,
    // `/docs/INDEX.HTML`, an NTFS stream) is revalidated, 304 included (review m3)
    let immutable = hashed(path.rsplit('/').next().unwrap_or(""));
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, ed.csp.clone());
    h.insert(
        header::X_FRAME_OPTIONS,
        if ed.cross_site {
            NO_FRAME_OPTIONS
        } else {
            HeaderValue::from_static("SAMEORIGIN")
        },
    );
    if matches!(res.status(), StatusCode::OK | StatusCode::NOT_MODIFIED) {
        let cc = if immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(cc));
    }
    res
}

/// The answer depends on the client's `Accept-Encoding` (a `.br` or `.gz` file next to the original): a cache between must know.
async fn vary_encoding(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut()
        .append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    res
}

async fn no_cache(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// Equal in time that does not depend on where the first difference is (the length is not secret).
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// F17: cookies are not scoped by port, so a page on another 127.0.0.1 port could overwrite a fixed name. The name is derived from
/// the per-launch key (not guessable without it).
pub fn cookie_name(key: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    format!("k{:016x}", h.finish())
}

/// The desktop gate (M1). It sits outside the Host/Origin guard, so its answers carry only the headers set here.
async fn local_gate(State(key): State<Arc<str>>, req: Request, next: Next) -> Response {
    let plain = [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    let name = cookie_name(&key);
    if let Some(k) = req.uri().path().strip_prefix("/_k/") {
        if req.method() == Method::GET && same(k, &key) {
            let cookie = format!("{name}={key}; Path=/; HttpOnly; SameSite=Strict");
            return (
                StatusCode::SEE_OTHER,
                plain,
                [
                    (header::LOCATION, "/".to_string()),
                    (header::SET_COOKIE, cookie),
                ],
            )
                .into_response();
        }
        return (StatusCode::FORBIDDEN, plain).into_response();
    }
    let has_key = req
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| {
            c.trim()
                .strip_prefix(name.as_str())
                .and_then(|r| r.strip_prefix('='))
        })
        .any(|v| same(v, &key));
    if has_key {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, plain).into_response()
    }
}

/// The converter API router plus the shell and the editors. An editor whose dist is not built is not mounted (404).
pub fn router(app: Arc<App>, layout: &Layout, shell_config: String) -> Router {
    router_ds(app, layout, shell_config, None)
}

/// `router`, plus the docserver's `/ds/` routes when it is configured. Without it nothing changes: no `/ds/` route, and the editors
/// keep `frame-ancestors 'self'`. With it the editors may also be framed by the providers' `frame_origins` (F5).
pub fn router_ds(
    app: Arc<App>,
    layout: &Layout,
    shell_config: String,
    ds: Option<Arc<Docserver>>,
) -> Router {
    router_plugins(app, layout, shell_config, ds, None)
}

/// Where the enabled plugins come from (PLAN phase 7, section 8): folders of packages and, asked on every request, what is enabled and
/// granted (`settings.toml` on the desktop, the config file for the web host) and the machine policy.
pub struct PluginSource {
    pub roots: Vec<Root>,
    pub now: Box<dyn Fn() -> (plugins::State, Policy) + Send + Sync>,
    /// `Some`: the list is final (the web host's state is static), so nothing is rescanned or hashed per request; `/plugins/<sha256>`
    /// still reads the file again and compares it with the digest. `None`: worked out on every request (the desktop host).
    pub fixed: Option<Vec<Enabled>>,
}

impl PluginSource {
    fn enabled(&self) -> Vec<Enabled> {
        if let Some(f) = &self.fixed {
            return f.clone();
        }
        let (st, pol) = (self.now)();
        plugins::enabled(&self.roots, &st, &pol)
    }
}

/// `GET /plugins/<sha256>`: the `plugin.wasm` of an enabled plugin, read again and compared with the digest. Anything else is 404.
async fn plugin_wasm(
    State(src): State<Arc<PluginSource>>,
    axum::extract::Path(sha): axum::extract::Path<String>,
) -> Response {
    let bytes = tokio::task::spawn_blocking(move || {
        let e = src
            .enabled()
            .into_iter()
            .find(|e| e.package.sha256 == sha)?;
        plugins::read_wasm(&e.package).ok()
    })
    .await
    .ok()
    .flatten();
    match bytes {
        Some(b) => ([(header::CONTENT_TYPE, "application/wasm")], b).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The home page's CSP with `connect-src` widened to the origins the user (or the operator) granted to an enabled plugin: a granted
/// `fetch` runs in this page (PLAN phase 7, 5.3), and no other address is added.
async fn shell_csp(State(src): State<Arc<PluginSource>>, req: Request, next: Next) -> Response {
    let home = req.uri().path() == "/";
    let mut res = next.run(req).await;
    if home {
        let src = src.clone();
        let o = tokio::task::spawn_blocking(move || plugins::granted_origins(&src.enabled()))
            .await
            .unwrap_or_default();
        if !o.is_empty()
            && let Ok(v) = HeaderValue::from_str(&format!(
                "{}; connect-src 'self' {}",
                convert_api::routes::CSP,
                o.join(" ")
            ))
        {
            res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
        }
    }
    res
}

/// `router_ds`, plus the local plugins: `/shell-config.json` lists the enabled ones (descriptors made by `suite_core::plugins`),
/// `/plugins/<sha256>` serves their wasm and the home page's CSP allows exactly the granted origins.
pub fn router_plugins(
    app: Arc<App>,
    layout: &Layout,
    shell_config: String,
    ds: Option<Arc<Docserver>>,
    plugins: Option<Arc<PluginSource>>,
) -> Router {
    let mut extra: Router<Arc<App>> = Router::new();
    for (route, dist) in EDITORS
        .iter()
        .map(|(r, d, _)| (*r, *d))
        .chain(COEDIT.iter().map(|(_, r, d)| (*r, *d)))
    {
        let dir = layout.dist.join(dist);
        match editor(route, &dir, ds.as_deref()) {
            Some(r) => extra = extra.merge(r),
            None if COEDIT.iter().any(|(_, r, _)| *r == route) => eprintln!(
                // with co-editing on, the wrapper then has no co-edit editor: every session of a key gets its own copy (review Low)
                "suite-serve: WARNING /{route}/ is not served ({}/index.html is missing): co-editing falls back to one private copy per session",
                dir.display()
            ),
            None => eprintln!(
                "suite-serve: /{route}/ is not served: {}/index.html is missing",
                dir.display()
            ),
        }
    }
    let shell = Router::new()
        .route_service(
            "/",
            ServeFile::new(layout.shell.join("index.html"))
                .precompressed_br()
                .precompressed_gzip(),
        )
        .nest_service(
            "/shell",
            ServeDir::new(&layout.shell)
                .precompressed_br()
                .precompressed_gzip(),
        )
        .route(
            "/shell-config.json",
            get({
                let src = plugins.clone();
                move || {
                    let c = shell_config.clone();
                    let src = src.clone();
                    async move {
                        let c = match src {
                            Some(s) => {
                                tokio::task::spawn_blocking(move || with_plugins(&c, &s.enabled()))
                                    .await
                                    .unwrap_or_default()
                            }
                            None => c,
                        };
                        ([(header::CONTENT_TYPE, "application/json")], c)
                    }
                }
            }),
        )
        .route(
            "/convert",
            get(|| async { Redirect::permanent("/convert/") }),
        )
        .route(
            "/convert/",
            get(|| async { convert_api::routes::converter_page() }),
        )
        .layer(middleware::from_fn(no_cache))
        .layer(middleware::from_fn(vary_encoding))
        .layer(middleware::from_fn(worker_csp));
    if let Some(d) = &ds {
        extra = extra.merge(d.routes());
    }
    let mut shell = shell;
    if let Some(src) = plugins {
        extra = extra.merge(
            Router::new()
                .route("/plugins/{sha}", get(plugin_wasm))
                .with_state(src.clone()),
        );
        shell = shell.layer(middleware::from_fn_with_state(src, shell_csp));
    }
    let router = convert_api::routes::router_with(app, extra.merge(shell));
    let router = match &ds {
        Some(d) => d.share_port(router),
        None => router,
    };
    match &layout.local_key {
        Some(k) => {
            assert!(
                k.len() >= 32 && k.bytes().all(|c| c.is_ascii_alphanumeric()),
                "local_key must be 32 or more letters and digits"
            );
            router.layer(middleware::from_fn_with_state(
                Arc::<str>::from(k.as_str()),
                local_gate,
            ))
        }
        None => router,
    }
}

/// Starts the docserver's internal listener (F4) on a socket the caller already bound (and turned into a tokio listener, so a failure
/// to do so is a refusal to start), with the same connection limits as the public one. Call it inside the runtime. If the serve task
/// ends or panics it says so on stderr: the internal file route is then gone.
pub fn spawn_internal(app: &Arc<App>, ds: &Arc<Docserver>, l: tokio::net::TcpListener) {
    println!(
        "docserver internal listener on http://{}",
        l.local_addr().map(|a| a.to_string()).unwrap_or_default()
    );
    let task = tokio::spawn(convert_api::tls::serve(
        l,
        None,
        ds.internal_router(),
        convert_api::tls::ConnLimits::from_settings(&app.r),
        std::future::pending(),
    ));
    tokio::spawn(async move {
        match task.await {
            Ok(()) => eprintln!("docserver: the internal listener stopped"),
            Err(e) => eprintln!("docserver: the internal listener failed: {e}"),
        }
    });
}

/// The docserver's secrets must differ from the converter's own `secret_file` (compared as the config reads it: trailing white space
/// trimmed): one leaked key must not open both token systems. Names the key, never a value.
pub fn check_secrets_distinct(
    s: &convert_api::config::Settings,
    ds: &Docserver,
) -> Result<(), String> {
    let Some(path) = &s.secret_file else {
        return Ok(());
    };
    let own = std::fs::read(path).map_err(|e| format!("cannot read secret_file: {e}"))?;
    let own = own.trim_ascii_end();
    if ds.server_secret == own {
        return Err(
            "docserver: server_secret_file holds the same secret as the converter's secret_file"
                .into(),
        );
    }
    if let Some(p) = ds.providers.iter().find(|p| p.secret == own) {
        return Err(format!(
            "docserver: provider \"{}\": secret_file holds the same secret as the converter's secret_file",
            p.name
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_trunk_hashed_names_are_immutable() {
        for f in [
            "docs-web-1a2b3c4d5e6f7a8b_bg.wasm",
            "docs-web-1a2b3c4d5e6f7a8.js",
            "x-ABCDEF0123456789.css",
        ] {
            assert!(hashed(f), "{f}");
        }
        for f in [
            "index.html",
            "",
            "INDEX.HTML",
            "index.html::$DATA",
            "docs-web-abc_bg.wasm",
            "docs-web-1a2b3c4d5e6f7a8b9c.js",
            "a1b2c3d4e5f6a7b8.js",
        ] {
            assert!(!hashed(f), "{f}");
        }
    }

    #[test]
    fn hashes_inline_script_and_style_only() {
        let html = r#"<script src="a.js"></script><script type="module">x()</script><style>b{}</style><link rel="x">"#;
        assert_eq!(inline_blocks(html, "script"), ["x()"]);
        assert_eq!(inline_blocks(html, "style"), ["b{}"]);
        let csp = editor_csp(html);
        assert!(
            csp.contains("'wasm-unsafe-eval' 'sha256-") && csp.contains("frame-ancestors 'self'")
        );
    }

    #[test]
    fn the_docserver_secrets_differ_from_the_converters() {
        let d = std::env::temp_dir().join(format!("serve-secrets-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let w = |f: &str, b: u8, nl: bool| {
            let mut v = vec![b; 40];
            if nl {
                v.push(b'\n');
            }
            std::fs::write(d.join(f), v).unwrap();
            d.join(f).to_string_lossy().replace('\\', "/")
        };
        let (conv, server, prov) = (
            w("conv", b'c', true),
            w("server", b's', false),
            w("prov", b'p', false),
        );
        let data = d.join("data").to_string_lossy().replace('\\', "/");
        let ds = |server: &str, prov: &str| {
            let t: toml::Table = format!(
                "server_secret_file = \"{server}\"
data_dir = \"{data}\"
[[providers]]
name = \"one\"
issuer = \"i\"
secret_file = \"{prov}\"
fetch_allow = [\"http://api:8000\"]
frame_origins = [\"https://app.test\"]
"
            )
            .parse()
            .unwrap();
            Docserver::from_table(t, None).unwrap()
        };
        let s = convert_api::config::Settings {
            secret_file: Some(conv.clone().into()),
            ..Default::default()
        };
        assert!(check_secrets_distinct(&s, &ds(&server, &prov)).is_ok());
        // the same key, with and without the trailing newline the config trims
        let same = w("same", b'c', false);
        let e = check_secrets_distinct(&s, &ds(&same, &prov)).unwrap_err();
        assert!(
            e.contains("server_secret_file") && !e.contains("cccc"),
            "{e}"
        );
        let e = check_secrets_distinct(&s, &ds(&server, &same)).unwrap_err();
        assert!(e.contains("provider \"one\""), "{e}");
        assert!(
            check_secrets_distinct(&convert_api::config::Settings::default(), &ds(&same, &prov))
                .is_ok()
        );
    }
}
