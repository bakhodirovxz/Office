//! The payload and the identity of one setup EXE, from the environment (scripts/build-setup.sh): SETUP_NAME, SETUP_VERSION, SETUP_MSI
//! and, for a product with an ARM64 package, SETUP_MSI_ARM64. Without SETUP_MSI (lints, tests) the payload is empty.
use std::{env, fs, path::Path};

fn main() {
    let var = |k: &str| {
        println!("cargo:rerun-if-env-changed={k}");
        env::var(k).ok().filter(|v| !v.is_empty())
    };
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("cargo sets it")).join("../..");
    let brand = root.join("brand/brand.toml");
    let ico = root.join("brand/logo/windows/hoshiya.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", brand.display());
    println!("cargo:rerun-if-changed={}", ico.display());
    let text = fs::read_to_string(&brand).unwrap_or_else(|e| panic!("{}: {e}", brand.display()));
    let doc: toml::Table = text.parse().unwrap_or_else(|e| panic!("brand.toml: {e}"));
    let get = |k: &str| {
        doc["product"][k]
            .as_str()
            .expect("brand.toml product key")
            .to_string()
    };
    let name = var("SETUP_NAME").unwrap_or_else(|| get("name"));
    let version = var("SETUP_VERSION").unwrap_or_else(|| get("version"));

    // (file name, bytes)
    let payload = |p: Option<String>| match p {
        Some(p) => {
            println!("cargo:rerun-if-changed={p}");
            let file = Path::new(&p).file_name().expect("an MSI file");
            format!("({file:?}, include_bytes!({p:?}))")
        }
        None => "(\"\", &[])".into(),
    };
    let (x64, arm64) = (payload(var("SETUP_MSI")), payload(var("SETUP_MSI_ARM64")));
    let out = Path::new(&env::var("OUT_DIR").expect("cargo sets it")).join("payload.rs");
    let code = format!(
        "const NAME: &str = {name:?};\ntype Msi = (&'static str, &'static [u8]);\nstatic MSI: Msi = {x64};\nstatic MSI_ARM64: Msi = {arm64};\n"
    );
    fs::write(out, code).expect("write payload.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let n: Vec<u64> = version
        .split('.')
        .map(|p| p.parse().expect("version X.Y.Z"))
        .collect();
    let packed = n[0] << 48 | n[1] << 32 | n[2] << 16;
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&ico.to_string_lossy())
        .set("ProductName", &name)
        .set("FileDescription", &format!("{name} setup"))
        .set("CompanyName", &get("vendor"))
        .set("LegalCopyright", &get("copyright"))
        .set("ProductVersion", &version)
        .set("FileVersion", &version)
        .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed)
        .set_manifest(MANIFEST);
    if let Err(e) = res.compile() {
        assert!(
            env::var_os("SUITE_REQUIRE_WINRES").is_none(),
            "embedding Windows resources failed: {e}"
        );
        println!("cargo:warning=built without icon/version resources: {e}");
    }
}

// asInvoker: Windows Installer asks for administrator rights itself, and only for a package that needs them.
const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware></windowsSettings></application>
</assembly>"#;
