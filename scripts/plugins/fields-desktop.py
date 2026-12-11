"""Phase 7 WP12 (gate item 1, desktop): plugin #2 (template-fields) in the real desktop Docs app (docs.exe), over the control channel
(the setup of scripts/plugins/evil-desktop.py) plus one UI Automation click on the plugin's own panel (egui exposes its widgets through
AccessKit).

    python -I scripts/plugins/fields-desktop.py <docs.exe> <template-fields package zip> [--port 7993] [--out <dir>]

The package is the output of `cargo xt plugin pack template-fields`. It is installed into a temporary per-user store (with its
`install.toml` record) and enabled; docs.exe opens a Word fixture; `plugin.template-fields.open` opens the panel; the panel button
"Insert: Sample text" (any UI language) is invoked through UI Automation (a panel click, as a user's); `plugin.template-fields.check` lists the fields; the
document is saved with `file.saveAs` (the control channel, not the plugin) and the saved docx must hold a content control tagged
`field_a`. Exit code 0 only if all of that holds. Our code, MIT OR Apache-2.0.
"""
import hashlib, json, os, re, shutil, socket, subprocess, sys, tempfile, time, zipfile

exe, pkg_zip = sys.argv[1], os.path.abspath(sys.argv[2])
port = int(sys.argv[sys.argv.index("--port") + 1]) if "--port" in sys.argv else 7993
out = os.path.abspath(sys.argv[sys.argv.index("--out") + 1]) if "--out" in sys.argv else tempfile.mkdtemp(prefix="fields-out-")
os.makedirs(out, exist_ok=True)
docx = os.path.abspath("domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx")
product = re.search(r'(?m)^name = "([^"]+)"', open("brand/brand.toml", encoding="utf-8").read().split("[product]")[1]).group(1)
appdata = tempfile.mkdtemp(prefix="fields-plugin-")
settings = os.path.join(appdata, product)
z = zipfile.ZipFile(pkg_zip)
manifest = z.read("plugin.toml").decode("utf-8")
version = re.search(r'(?m)^version = "([^"]+)"', manifest).group(1)
dest = os.path.join(settings, "plugins", "template-fields", version)
os.makedirs(dest)
for n in z.namelist():
    open(os.path.join(dest, n), "wb").write(z.read(n))
sha = lambda n: hashlib.sha256(open(os.path.join(dest, n), "rb").read()).hexdigest()
open(os.path.join(dest, "install.toml"), "w").write(f'sha256 = "{sha("plugin.wasm")}"\nmanifest_sha256 = "{sha("plugin.toml")}"\n')
open(os.path.join(settings, "settings.toml"), "w").write('[plugins]\nenabled = ["template-fields"]\n')
env = dict(os.environ, APPDATA=appdata)
keyfile = os.path.join(appdata, "WordCraft", f"control-key.local-{port}")
errfile = os.path.join(appdata, "stderr.txt")
proc = subprocess.Popen([exe, docx, "--control", str(port)], env=env, stdout=subprocess.DEVNULL, stderr=open(errfile, "w"))
ok, report = True, {}
try:
    key = None
    for _ in range(240):
        if os.path.exists(keyfile) and open(keyfile).read().strip():
            key = open(keyfile).read().strip()
            break
        time.sleep(0.5)
    s = socket.create_connection(("127.0.0.1", port), timeout=120)
    f = s.makefile("rw", encoding="utf-8", newline="\n")
    n = [0]

    def call(method, params=None):
        n[0] += 1
        req = {"id": n[0], "method": method, "params": params or {}}
        if key:
            req["key"] = key
        f.write(json.dumps(req) + "\n")
        f.flush()
        return json.loads(f.readline())

    def ids():
        cs = call("engine.commands").get("result", [])
        return [c.get("id") if isinstance(c, dict) else c for c in (cs.get("commands", cs) if isinstance(cs, dict) else cs)]

    for _ in range(120):
        if "plugin.template-fields.open" in ids():
            break
        time.sleep(0.5)
    else:
        raise SystemExit("plugin.template-fields.open never registered: the plugin did not load")
    time.sleep(2)
    r = call("engine.execute", {"command": "plugin.template-fields.open", "params": {}})
    report["open"] = {"ok": r.get("ok"), "result": str(r.get("result") or r.get("error"))[:200]}
    time.sleep(1.5)
    call("ui.screenshot", {"path": os.path.join(out, "fields-desktop-1-panel.png")})
    # the panel button's place from UI Automation (AccessKit names it), then a real pointer click through the control channel: AccessKit's
    # invoke reaches egui as an action the panel list item does not take, a click is what a user does
    ps = subprocess.run(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", os.path.abspath("scripts/plugins/uia-invoke.ps1"),
                         "-ProcessId", str(proc.pid), "-Name", "*: Sample text", "-Locate"], capture_output=True, text=True, encoding="utf-8")
    loc = json.loads(ps.stdout.strip() or "{}")
    win = call("ui.inspect").get("result", {}).get("window", [1, 1])
    if loc.get("found"):
        k = win[0] / loc["window"][0]   # physical pixels -> egui points
        r = call("ui.click", {"x": loc["at"][0] * k, "y": loc["at"][1] * k})
        report["panel_click"] = {"element": loc, "points": [round(loc["at"][0] * k, 1), round(loc["at"][1] * k, 1)], "ok": r.get("ok")}
    else:
        report["panel_click"] = {"element": loc}
    time.sleep(2)
    call("ui.screenshot", {"path": os.path.join(out, "fields-desktop-2-inserted.png")})
    r = call("engine.execute", {"command": "plugin.template-fields.check", "params": {}})
    report["check"] = {"ok": r.get("ok"), "result": str(r.get("result") or r.get("error"))[:200]}
    time.sleep(1)
    saved = os.path.join(out, "fields-desktop.docx")
    r = call("engine.execute", {"command": "file.saveAs", "params": {"path": saved}})
    report["save"] = {"ok": r.get("ok")}
    time.sleep(1)
    xml = zipfile.ZipFile(saved).read("word/document.xml").decode("utf-8") if os.path.exists(saved) else ""
    sdt = re.search(r'<w:sdt>(?:(?!</w:sdt>).)*?<w:tag w:val="field_a"/>.*?</w:sdt>', xml, re.S)
    report["sdt"] = sdt.group(0)[:400] if sdt else None
    ok = report["open"]["ok"] is True and report["panel_click"].get("ok") is True and report["save"]["ok"] is True and bool(sdt) and "Sample text" in (report["sdt"] or "")
finally:
    proc.kill()
    time.sleep(1)
    report["stderr_plugins"] = [l for l in open(errfile, encoding="utf-8", errors="replace").read().splitlines() if l.startswith("plugins:")][:10]
    shutil.rmtree(appdata, ignore_errors=True)
print(json.dumps(report, ensure_ascii=False, indent=1))
print("PASS" if ok else "FAIL")
sys.exit(0 if ok else 1)
