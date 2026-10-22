const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const elements = new Map();
function element(id) {
  if (!elements.has(id)) {
    const classes = new Set(), events = new Map(), attributes = new Map();
    const node = { hidden: false, disabled: false, textContent: '', value: '', classes, events,
      classList: { toggle(name, yes) { if (yes) classes.add(name); else classes.delete(name); }, remove(name) { classes.delete(name); } },
      addEventListener(name, fn) { events.set(name, fn); }, setAttribute(name, value) { attributes.set(name, value); }, removeAttribute(name) { attributes.delete(name); },
      querySelector() { return element(id + '-dot'); } };
    elements.set(id, node);
  }
  return elements.get(id);
}
const context = { document: { hidden: true, getElementById: element, addEventListener() {} },
  window: { matchMedia() { return { matches: false }; }, addEventListener() {} },
  localStorage: { getItem() { return 'test-auth'; }, removeItem() {} }, navigator: {},
  setTimeout() {}, clearTimeout() {}, console, Date, Set, Error };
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
context.render({ stage: 'starting_clash', pc_online: true });
assert(element('step-boot').classes.has('done'));
assert(element('step-apps').classes.has('active'));
context.render({ stage: 'ready', pc_online: true });
assert(element('step-apps').classes.has('done'));
assert.equal(element('wake-label').textContent, 'PC is ready');
context.connectionFailed(new Error('Offline'));
assert.equal(element('online-badge').textContent, 'Unknown');
assert.equal(element('wake-button').disabled, true);
assert(!element('step-apps').classes.has('done'));
context.render({ stage: 'expired', pc_online: false });
assert.equal(element('wake-button').disabled, false);
assert.match(element('status-message').textContent, /expired/);
context.forget();
assert.equal(element('pair-panel').hidden, false);
console.log('PASS: device pairing view, boot progress, ready, expiry, disconnect and stale-connection UI behavior');
