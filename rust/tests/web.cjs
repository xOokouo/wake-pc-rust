const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const elements = new Map();
const documentEvents = new Map(), windowEvents = new Map(), timers = new Map();
let clock = 0, timerId = 0;
function element(id) {
  if (!elements.has(id)) {
    const classes = new Set(), events = new Map(), attributes = new Map();
    const children = [];
    const node = { hidden: false, disabled: false, textContent: '', value: '', className: '', dateTime: '', children, classes, events, style: { setProperty() {} },
      classList: { toggle(name, yes) { if (yes) classes.add(name); else classes.delete(name); }, remove(name) { classes.delete(name); } },
      addEventListener(name, fn) { events.set(name, fn); }, setAttribute(name, value) { attributes.set(name, value); }, removeAttribute(name) { attributes.delete(name); },
      replaceChildren(...items) { children.splice(0, children.length, ...items); }, append(...items) { children.push(...items); }, appendChild(item) { children.push(item); },
      querySelector() { return element(id + '-dot'); }, setPointerCapture() {},
      getBoundingClientRect() { return { left: 0, right: 300, top: 0, bottom: 50 }; } };
    elements.set(id, node);
  }
  return elements.get(id);
}
const context = { document: { hidden: true, getElementById: element, createElement() { return { textContent: '', className: '', dateTime: '', children: [], append(...items) { this.children.push(...items); } }; }, addEventListener(name, fn) { documentEvents.set(name, fn); } },
  window: { matchMedia() { return { matches: false }; }, addEventListener(name, fn) { windowEvents.set(name, fn); } },
  localStorage: { getItem() { return 'test-auth'; }, removeItem() {} }, navigator: {},
  setTimeout(fn, ms) { const id = ++timerId; timers.set(id, { fn, at: clock + ms }); return id; },
  clearTimeout(id) { timers.delete(id); }, setInterval() { return 1; }, clearInterval() {}, performance: { now() { return clock; } }, console, Date, Set, Error, AbortSignal,
  Intl, Number, Math, Array, Uint8Array, atob: global.atob, AbortSignal };
function advance(ms) { clock += ms; for (const [id, entry] of [...timers]) { if (entry.at <= clock && timers.delete(id)) entry.fn(); } }
vm.createContext(context);
vm.runInContext(fs.readFileSync(path.join(__dirname, '../web/app.js'), 'utf8'), context);
assert.equal(element('pair-panel').hidden, true);
assert.equal(element('control-panel').hidden, false);
context.render({ stage: 'offline', pc_online: false });
assert.equal(element('wake-button').disabled, false);
context.render({ stage: 'waiting_for_boot', pc_online: true });
assert.equal(element('wake-button').disabled, true);
assert(element('step-request').classes.has('done'));
assert(element('step-boot').classes.has('active'));
assert(!element('step-apps').classes.has('done'));
context.render({ stage: 'starting_mihomo', pc_online: true });
assert(element('step-boot').classes.has('done'));
assert(element('step-apps').classes.has('active'));
context.render({ stage: 'ready', pc_online: true });
assert(element('step-apps').classes.has('done'));
assert.equal(element('wake-label').textContent, 'Ready to connect');
context.render({ stage: 'pairing_required', pc_online: true });
assert.equal(element('wake-button').disabled, true);
assert.match(element('status-message').textContent, /paired device/);
context.render({ stage: 'online', pc_online: true, shutdown_supported: true });
assert.equal(element('wake-label').textContent, 'Start remote access');
assert.equal(element('wake-button').disabled, false);
assert.equal(element('shutdown-button').hidden, false);
assert.equal(element('shutdown-button').disabled, false);
context.document.hidden = false;
context.render({ stage: 'online', pc_online: true, shutdown_supported: true, reconnect_supported: true, pc_uptime_seconds: 3661,
  last_seen: Math.floor(Date.now() / 1000), last_successful_wake_at: 1792630800,
  history: [{ type: 'wake_requested', at: 1792630700 }, { type: 'wake_succeeded', at: 1792630750 }, { type: 'shutdown_acknowledged', at: 1792630760 },
    { type: 'codex_ready', at: 1792630770 }, { type: 'codex_reconnected', at: 1792630780 }, { type: '<img>', at: 'bad timestamp' }, { type: 'wake_requested', at: 1792630800 }] });
assert.equal(element('pc-uptime').textContent, '1h 1m');
assert.notEqual(element('last-wake').textContent, 'No successful wake yet');
assert.equal(element('history-list').children.length, 5, 'History is capped to five compact rows');
assert.equal(element('history-list').children[0].children[0].textContent, 'Wake requested', 'Newest history event is shown first');
assert.equal(element('history-list').children[1].children[0].textContent, 'PC activity', 'Unknown history labels render as text');
assert.equal(element('history-list').children[2].children[1].dateTime, new Date(1792630780 * 1000).toISOString(), 'Unix seconds render as the corresponding ISO timestamp');
assert.equal(element('reconnect-button').hidden, false);
context.render({ stage: 'online', pc_online: true, pc_uptime_seconds: 100, last_seen: Math.floor(Date.now() / 1000) - 20 });
assert.equal(element('pc-uptime').textContent, 'Status stale', 'Uptime stops advancing after a stale heartbeat');
context.render({ stage: 'offline', pc_online: false, reconnect_supported: true });
assert.equal(element('reconnect-button').hidden, true, 'Reconnect stays hidden while offline');
context.render({ stage: 'waiting_for_boot', pc_online: true, reconnect_supported: true });
assert.equal(element('reconnect-button').disabled, true, 'Reconnect is disabled while another startup action is pending');
context.render({ stage: 'online', pc_online: true, reconnect_supported: true });
assert.equal(element('reconnect-button').disabled, false);
context.render({ stage: 'online', pc_online: true, shutdown_supported: false });
assert.equal(element('shutdown-button').disabled, true);
context.render({ stage: 'shutting_down', pc_online: true, shutdown_supported: true });
assert.equal(element('wake-button').disabled, false);
assert.equal(element('wake-label').textContent, 'Wake after shutdown');
assert.equal(element('shutdown-button').disabled, true);
context.render({ stage: 'waiting_for_shutdown', pc_online: true, shutdown_supported: true });
assert.equal(element('wake-button').disabled, true);
assert.equal(element('wake-label').textContent, 'Wake queued');
assert.equal(element('shutdown-button').disabled, true);
assert(element('step-boot').classes.has('active'));
assert(!element('step-boot').classes.has('done'));
assert.match(element('status-message').textContent, /finishes shutting down/);
context.render({ stage: 'waiting_for_boot', pc_online: false });
assert.match(element('wake-subtitle').textContent, /every 5 seconds/);
context.connectionFailed(new Error('Offline'));
assert.equal(element('online-badge').textContent, 'Unknown');
assert.equal(element('wake-button').disabled, true);
assert.equal(element('shutdown-button').disabled, true);
assert(!element('step-apps').classes.has('done'));
context.render({ stage: 'expired', pc_online: false });
assert.equal(element('wake-button').disabled, false);
assert.match(element('status-message').textContent, /expired/);
assert.equal(element('shutdown-button').hidden, true);
async function holdTests() {
  context.document.hidden = false;
  const ready = { stage: 'ready', pc_online: true, shutdown_supported: true, reconnect_supported: true, action_token: 'fake-action-token' };
  context.render(ready);
  const calls = [];
  const shutdownCalls = () => calls.filter(call => call.url === '/api/browser/shutdown');
  context.fetch = async (url, options) => { calls.push({ url, options }); return { status: 200, ok: true, json: async () => ready }; };
  context.render({ stage: 'offline', pc_online: false, reconnect_supported: true });
  await element('reconnect-button').events.get('click')();
  assert.equal(calls.length, 0, 'Reconnect must not run while offline');
  context.render(ready);
  await element('reconnect-button').events.get('click')();
  for (let i = 0; i < 8; i++) await Promise.resolve();
  assert.deepEqual(calls.filter(call => call.url === '/api/browser/reconnect').map(call => call.options.method), ['POST'], 'Reconnect is a fresh-status-guarded POST');
  assert.equal(calls.find(call => call.url === '/api/browser/reconnect').options.headers['X-Wake-Token'], 'fake-action-token');
  calls.splice(0);
  context.window.confirm = () => { throw new Error('Hold shutdown must not display a popup'); };
  const event = { isPrimary: true, button: 0, pointerId: 1, preventDefault() {} };
  const press = () => element('shutdown-button').events.get('pointerdown')(event);
  const release = () => documentEvents.get('pointerup')(event);
  element('shutdown-button').events.get('click')(event);
  assert.equal(shutdownCalls().length, 0, 'A tap/click must never send shutdown');
  press(); advance(1499); release(); advance(10);
  assert.equal(shutdownCalls().length, 0, 'Early release must cancel shutdown');
  assert(!element('shutdown-button').classes.has('holding'));
  for (const cancel of [
    () => element('shutdown-button').events.get('pointermove')({ pointerId: 1, clientX: 301, clientY: 25 }),
    () => documentEvents.get('pointercancel')(),
    () => windowEvents.get('blur')(),
    () => { context.document.hidden = true; documentEvents.get('visibilitychange')(); context.document.hidden = false; },
    () => context.connectionFailed(new Error('Connection lost')),
    () => context.render({ stage: 'offline', pc_online: false })
  ]) {
    context.render(ready); press(); advance(600); cancel(); advance(1500);
    assert.equal(shutdownCalls().length, 0, 'Interrupted hold must never send shutdown');
  }
  context.render(ready);
  element('shutdown-button').events.get('keydown')({ key: ' ', repeat: false, preventDefault() {} });
  advance(500); documentEvents.get('keyup')({ key: ' ' }); advance(1500);
  assert.equal(shutdownCalls().length, 0, 'Early keyboard release must cancel');
  press(); advance(1500);
  for (let i = 0; i < 12; i++) await Promise.resolve();
  release(); advance(1000);
  const shutdowns = shutdownCalls();
  assert.equal(shutdowns.length, 1, 'Completed hold sends exactly one shutdown');
  assert.equal(shutdowns[0].options.method, 'POST');
  assert.equal(shutdowns[0].options.headers['X-Wake-Confirm'], 'shutdown');
  assert.equal(shutdowns[0].options.headers['X-Wake-Token'], 'fake-action-token');
  context.forget();
  assert.equal(element('pair-panel').hidden, false);
  console.log('PASS: connection states; hold shutdown completion, early release, drag-away, cancellation, blur, hidden tab, lost connection and keyboard release; authenticated action header preserved; no popup');
}
holdTests().catch(error => { console.error(error); process.exitCode = 1; });
