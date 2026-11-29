// A small CDP client for the test app's WebView devtools socket (`adb forward tcp:<port> localabstract:webview_devtools_remote_<pid>`):
// evaluate in one frame chosen by URL, trusted touch taps in CSS px of the page. Node's global WebSocket. MIT OR Apache-2.0.
export async function connect(port) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(list.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = bad; });
  let id = 0;
  const pend = new Map(), ctx = new Map();
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.id && pend.has(d.id)) { const [ok, bad] = pend.get(d.id); pend.delete(d.id); d.error ? bad(new Error(d.error.message)) : ok(d.result); }
    else if (d.method === 'Runtime.executionContextCreated') ctx.set(d.params.context.id, d.params.context);
    else if (d.method === 'Runtime.executionContextDestroyed') ctx.delete(d.params.executionContextId);
    else if (d.method === 'Runtime.executionContextsCleared') ctx.clear();
  };
  const send = (method, params = {}) => new Promise((ok, bad) => { const i = ++id; pend.set(i, [ok, bad]); ws.send(JSON.stringify({ id: i, method, params })); });
  await send('Runtime.enable');
  await send('Page.enable');
  const frames = async () => {
    const out = [];
    const walk = (n) => { out.push({ id: n.frame.id, url: n.frame.url }); (n.childFrames || []).forEach(walk); };
    walk((await send('Page.getFrameTree')).frameTree);
    return out;
  };
  /** Evaluate `expr` in the first frame whose URL matches `re` (the top page when null); the value, or throws. */
  const evalIn = async (re, expr, gesture = false) => {
    const fs = await frames();
    const f = re ? fs.find((x) => re.test(x.url)) : fs[0];
    if (!f) throw new Error('no frame ' + re);
    const c = [...ctx.values()].find((c) => c.auxData?.frameId === f.id && c.auxData?.isDefault);
    if (!c) throw new Error('no context for ' + f.url);
    const r = await send('Runtime.evaluate', { expression: expr, contextId: c.id, returnByValue: true, awaitPromise: true, userGesture: gesture });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  /** A finger tap at CSS px (x, y) of the top page: trusted input, as the screen would send it. */
  const tap = async (x, y) => {
    await send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
    await new Promise((r) => setTimeout(r, 80));
    await send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  };
  const key = async (k, code, mods = 0, text) => {
    await send('Input.dispatchKeyEvent', { type: text ? 'keyDown' : 'rawKeyDown', key: k, code, modifiers: mods, text, windowsVirtualKeyCode: k.length === 1 ? k.toUpperCase().charCodeAt(0) : { Enter: 13 }[k] ?? 0 });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, modifiers: mods, windowsVirtualKeyCode: k.length === 1 ? k.toUpperCase().charCodeAt(0) : { Enter: 13 }[k] ?? 0 });
  };
  return { send, frames, evalIn, tap, key, close: () => ws.close() };
}
