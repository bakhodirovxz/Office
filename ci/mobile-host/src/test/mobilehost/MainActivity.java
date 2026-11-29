// A generic integrator's Android app that embeds the document server's editor in a WebView through the public DocsAPI (Phase 6 WP17,
// owner requirement 2026-11-30). Written from scratch for this proof; test only. Licence: MIT OR Apache-2.0.
//
// Two ways to embed, chosen by the intent extra `mode`:
//   page    loads the integrator's own host page (its web origin) that calls `new DocsAPI.DocEditor(...)`;
//   inline  fetches the signed editor config natively and loads inline HTML with baseUrl = the document server (loadDataWithBaseURL);
//   opaque  the same inline HTML with no baseUrl (an opaque page origin; works only with DOCSERVER_ALLOW_OPAQUE_ORIGIN=1);
//   file    the same inline HTML with a file:///android_asset/ baseUrl (a page of the app's own assets).
// What every integrator app must set up is marked HOST-SETUP; everything is logged under the logcat tag MOBHOST for run.mjs.
package test.mobilehost;

import android.app.Activity;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;
import android.view.View;
import android.view.WindowInsets;
import android.webkit.ConsoleMessage;
import android.webkit.JavascriptInterface;
import android.webkit.PermissionRequest;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import org.json.JSONObject;

public class MainActivity extends Activity {
    static final String TAG = "MOBHOST";
    WebView wv;
    String host, ds, doc, query, mode, saveAs;

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        mode = extra("mode", "page");
        host = extra("host", "http://10.0.2.2:13080");
        ds = extra("ds", "http://10.0.2.2:18580");
        doc = extra("doc", "sample.docx");
        query = extra("q", "");
        saveAs = extra("saveas", "0");
        WebView.setWebContentsDebuggingEnabled(true);   // test only: run.mjs reads the page over the devtools socket

        FrameLayout root = new FrameLayout(this);
        wv = new WebView(this);
        root.addView(wv, new FrameLayout.LayoutParams(-1, -1));
        setContentView(root);
        // HOST-SETUP (Android 15+, target SDK 35+: edge to edge is enforced and adjustResize no longer shrinks the window): keep the
        // WebView inside the system bars and above the soft keyboard by padding the root with those insets.
        if (Build.VERSION.SDK_INT >= 30) {
            root.setOnApplyWindowInsetsListener((v, in) -> {
                android.graphics.Insets i = in.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.ime());
                v.setPadding(i.left, i.top, i.right, i.bottom);
                return WindowInsets.CONSUMED;
            });
        }

        WebSettings s = wv.getSettings();
        s.setJavaScriptEnabled(true);                                   // HOST-SETUP: the editor is a script
        s.setDomStorageEnabled(!"0".equals(extra("dom", "1")));         // HOST-SETUP: off by default in a WebView
        wv.addJavascriptInterface(new Bridge(), "HostApp");

        wv.setWebViewClient(new WebViewClient() {
            // HOST-SETUP: a link the user opens (a hyperlink in the document, help) must not replace the editor page: open it outside.
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest r) {
                String u = r.getUrl().toString();
                boolean ours = u.startsWith(host + "/") || u.startsWith(ds + "/") || u.equals(host) || u.equals(ds);
                log("navigate", new JSONObject(), "url", strip(u), "mainFrame", r.isForMainFrame(), "kept", ours);
                // a real app: startActivity(new Intent(Intent.ACTION_VIEW, r.getUrl())) when !ours
                return !ours;
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                log("pageFinished", new JSONObject(), "url", strip(url));
            }
        });
        wv.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onConsoleMessage(ConsoleMessage m) {
                Log.i(TAG, "console " + m.messageLevel() + " " + m.message());
                return true;
            }

            // HOST-SETUP: <input type=file> (Insert > Picture) asks the app; without this method the picker never opens. A real app
            // starts Intent.ACTION_GET_CONTENT; this test app answers with a picture it draws itself, so the run needs no picker UI.
            @Override
            public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> cb, FileChooserParams p) {
                try {
                    File f = new File(getCacheDir(), "picked.png");
                    Bitmap bm = Bitmap.createBitmap(96, 64, Bitmap.Config.ARGB_8888);
                    new Canvas(bm).drawColor(Color.rgb(220, 40, 40));
                    try (FileOutputStream o = new FileOutputStream(f)) { bm.compress(Bitmap.CompressFormat.PNG, 100, o); }
                    log("fileChooser", new JSONObject(), "accept", String.join(",", p.getAcceptTypes()), "answered", f.length());
                    cb.onReceiveValue(new Uri[] {Uri.fromFile(f)});
                } catch (Exception e) {
                    log("fileChooser", new JSONObject(), "error", String.valueOf(e));
                    cb.onReceiveValue(null);
                }
                return true;
            }

            @Override
            public void onPermissionRequest(PermissionRequest r) {
                log("permission", new JSONObject(), "resources", String.join(",", r.getResources()));
                r.deny();
            }
        });
        // HOST-SETUP: an attachment link (the editor's Export PDF without onRequestSaveAs / onDownloadAs) arrives here, as a plain
        // http(s) URL the app downloads itself. Without a listener the WebView drops it silently.
        if (!"none".equals(extra("dl", "listener"))) {
            wv.setDownloadListener((url, ua, disposition, mime, len) -> {
                String name = URLUtil.guessFileName(url, disposition, mime);
                log("downloadStart", new JSONObject(), "mime", mime, "name", name, "disposition", disposition);
                fetch(url, name, "listener");
            });
        }

        if ("page".equals(mode)) {
            wv.loadUrl(host + "/host?doc=" + doc + (query.isEmpty() ? "" : "&" + query) + ("1".equals(saveAs) ? "&saveas=1" : ""));
        } else {
            new Thread(this::loadInline).start();
        }
        wv.requestFocus();   // HOST-SETUP: without view focus the soft keyboard never shows for the editor's input
    }

    // Inline HTML as a native app builds it: the config from the app's backend, api.js from the document server.
    void loadInline() {
        try {
            String cfg = new String(get(host + "/config?doc=" + doc + (query.isEmpty() ? "" : "&" + query)), StandardCharsets.UTF_8);
            String html = "<!doctype html><html><head><meta charset=utf-8><meta name=viewport content=\"width=device-width, initial-scale=1\">"
                + "<style>html,body{margin:0;height:100%}#ph{height:100%}</style></head><body><div id=ph></div>"
                + "<script src=\"" + ds + "/web-apps/apps/api/documents/api.js\"></script><script>"
                + "var cfg=" + cfg + ";var ev=function(n){return function(e){HostApp.event(n,JSON.stringify(e&&e.data!==undefined?e.data:null));};};"
                + "cfg.events={onAppReady:ev('onAppReady'),onDocumentReady:ev('onDocumentReady'),onDocumentStateChange:ev('onDocumentStateChange'),"
                + "onError:ev('onError'),onWarning:ev('onWarning'),onSaved:ev('onSaved'),onClosed:ev('onClosed')};"
                + ("1".equals(saveAs) ? "cfg.events.onRequestSaveAs=function(e){HostApp.event('onRequestSaveAs',JSON.stringify(e.data));HostApp.download(e.data.url,e.data.title);};" : "")
                + "HostApp.event('boot',JSON.stringify({origin:location.origin,href:location.href.slice(0,60),secure:isSecureContext,api:typeof DocsAPI}));"
                + "window.__editor=new DocsAPI.DocEditor('ph',cfg);</script></body></html>";
            String base = "opaque".equals(mode) ? null : "file".equals(mode) ? "file:///android_asset/" : ds + "/";
            runOnUiThread(() -> wv.loadDataWithBaseURL(base, html, "text/html", "utf-8", null));
        } catch (Exception e) {
            log("inlineFailed", new JSONObject(), "error", String.valueOf(e));
        }
    }

    // HOST-SETUP: Back closes the editor first (the server then sends the final callback at once instead of after the idle close).
    @Override
    public void onBackPressed() {
        wv.evaluateJavascript("window.__editor && window.__editor.destroyEditor && window.__editor.destroyEditor()", null);
        log("back", new JSONObject());
        wv.postDelayed(super::onBackPressed, 3500);
    }

    final class Bridge {
        @JavascriptInterface
        public void event(String name, String json) { Log.i(TAG, "event " + name + " " + json); }

        @JavascriptInterface
        public void download(String url, String title) { fetch(url, title, "event"); }
    }

    // Downloads `url` into the app's own files (a real app would use DownloadManager or hand it to the user) and logs what arrived.
    void fetch(String url, String name, String via) {
        new Thread(() -> {
            try {
                byte[] b = get(url);
                File dir = new File(getExternalFilesDir(null), "downloads");
                dir.mkdirs();
                File f = new File(dir, new File(name).getName());
                try (FileOutputStream o = new FileOutputStream(f)) { o.write(b); }
                StringBuilder head = new StringBuilder();
                for (int i = 0; i < Math.min(8, b.length); i++) head.append(String.format("%02x", b[i]));
                log("downloaded", new JSONObject(), "via", via, "name", f.getName(), "size", b.length, "sha256", sha256(b), "head", head.toString(), "path", f.getAbsolutePath());
            } catch (Exception e) {
                log("downloadFailed", new JSONObject(), "via", via, "error", String.valueOf(e));
            }
        }).start();
    }

    static byte[] get(String url) throws Exception {
        HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection();
        c.setConnectTimeout(15000);
        c.setReadTimeout(60000);
        if (c.getResponseCode() != 200) throw new Exception("HTTP " + c.getResponseCode());
        try (InputStream in = c.getInputStream(); ByteArrayOutputStream o = new ByteArrayOutputStream()) {
            byte[] buf = new byte[65536];
            for (int n; (n = in.read(buf)) > 0; ) o.write(buf, 0, n);
            return o.toByteArray();
        }
    }

    static String sha256(byte[] b) throws Exception {
        StringBuilder s = new StringBuilder();
        for (byte x : MessageDigest.getInstance("SHA-256").digest(b)) s.append(String.format("%02x", x));
        return s.toString();
    }

    // no tokens in the log: a link's query is cut off
    static String strip(String u) { int q = u == null ? -1 : u.indexOf('?'); return q < 0 ? u : u.substring(0, q) + "?…"; }

    String extra(String k, String d) { String v = getIntent().getStringExtra(k); return v == null ? d : v; }

    static void log(String what, JSONObject o, Object... kv) {
        try { for (int i = 0; i + 1 < kv.length; i += 2) o.put((String) kv[i], kv[i + 1]); } catch (Exception e) { /* keys are strings */ }
        Log.i(TAG, "native " + what + " " + o);
    }
}
