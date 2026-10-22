'use strict';
const $ = id => document.getElementById(id);
let auth = '';
try { auth = localStorage.getItem('wake-device') || ''; } catch {}
let timer, sending = false, data = null;
const waiting = new Set(['waiting_for_boot', 'starting_clash', 'waiting_for_proxy', 'starting_chatgpt', 'confirming']);
const messages = {
  offline: 'Your PC is offline, or Windows has not signed in yet.',
  online: 'Your PC is online. A wake request opens apps only after a new boot.',
  waiting_for_boot: 'Wake packet sent. Waiting for a new Windows boot and sign-in.',
  starting_clash: 'PC checked in. Starting Clash Verge…',
  waiting_for_proxy: 'Clash is starting. Waiting for its proxy to accept connections…',
  starting_chatgpt: 'Clash proxy is ready. Starting ChatGPT…',
  confirming: 'Both apps are running. Waiting for the PC to confirm.',
  ready: 'Your setup is ready. Clash and ChatGPT are running.',
  expired: 'The 10-minute request expired. Check power and Windows sign-in, then try again.'
};
function paired(value) {
  $('pair-panel').hidden = value;
  $('control-panel').hidden = !value;
}
function forget() {
  auth = ''; data = null; clearTimeout(timer);
  try { localStorage.removeItem('wake-device'); } catch {}
  paired(false); $('password').value = '';
}
async function api(path, method = 'GET') {
  const response = await fetch(path, { method, cache: 'no-store', credentials: 'omit',
    headers: { Authorization: auth, 'X-Wake-Request': '1' }, signal: AbortSignal.timeout(12000) });
  if (response.status === 401) {
    forget(); throw new Error('Password not accepted. Connect this device again.');
  }
  if (!response.ok) throw new Error('The phone could not complete that request. Try again.');
  return response.json();
}
function step(id, done, active) {
  const item = $(id);
  item.classList.toggle('done', done); item.classList.toggle('active', active);
  item.querySelector('.step-dot').textContent = done ? '✓' : ({ 'step-request': '1', 'step-boot': '2', 'step-apps': '3' })[id];
  if (active) item.setAttribute('aria-current', 'step'); else item.removeAttribute('aria-current');
}
function render(status) {
  data = status; const stage = status.stage, pending = waiting.has(stage);
  $('online-badge').textContent = status.pc_online ? 'Online' : 'Offline';
  $('online-badge').classList.toggle('online', status.pc_online);
  const age = status.last_seen ? Math.max(0, Math.round(Date.now() / 1000 - status.last_seen)) : null;
  $('last-seen').textContent = age === null ? 'No PC check-in yet' : age < 10 ? 'PC checked in just now' : `Last PC check-in ${age < 60 ? `${age}s` : `${Math.floor(age / 60)}m`} ago`;
  const isNewBoot = ['starting_clash', 'waiting_for_proxy', 'starting_chatgpt', 'confirming', 'ready'].includes(stage);
  step('step-request', pending || stage === 'ready', sending);
  step('step-boot', isNewBoot, stage === 'waiting_for_boot');
  step('step-apps', stage === 'ready', isNewBoot && stage !== 'ready');
  $('wake-button').disabled = sending || pending || stage === 'ready';
  $('wake-button').classList.toggle('working', sending || pending);
  $('wake-label').textContent = sending ? 'Sending…' : pending ? 'Getting ready…' : stage === 'ready' ? 'PC is ready' : 'Wake PC';
  $('wake-subtitle').textContent = stage === 'ready' ? 'Clash and ChatGPT are running.' : pending ? 'You can leave this open and watch.' : 'One tap. Your setup follows.';
  const message = messages[stage] || 'Checking your PC…';
  if ($('status-message').textContent !== message) $('status-message').textContent = message;
  $('connection-error').hidden = true; $('live-label').textContent = 'LIVE · EVERY 3 SEC';
}
function connectionFailed(error) {
  const message = error.message || 'Cannot reach your phone. Check your connection.';
  if (!auth) { $('pair-error').textContent = message; $('pair-error').hidden = false; return; }
  $('connection-error').textContent = 'Cannot reach the wake server. Status may be out of date. Try refreshing.';
  $('connection-error').hidden = false; $('live-label').textContent = 'CONNECTION LOST';
  $('online-badge').textContent = 'Unknown'; $('online-badge').classList.remove('online');
  $('status-message').textContent = 'Live status unavailable. A previous result may be out of date.';
  $('wake-label').textContent = 'Unavailable'; $('wake-subtitle').textContent = 'Reconnect to check your PC.';
  step('step-request', false, false); step('step-boot', false, false); step('step-apps', false, false);
  $('wake-button').disabled = true; $('wake-button').classList.remove('working');
}
async function refresh() {
  clearTimeout(timer);
  if (!auth || document.hidden) return;
  try { render(await api('/api/browser/status')); } catch (error) { connectionFailed(error); }
  finally { if (auth && !document.hidden) timer = setTimeout(refresh, 3000); }
}
$('pair-form').addEventListener('submit', async event => {
  event.preventDefault(); $('pair-button').disabled = true; $('pair-error').hidden = true;
  auth = 'Basic ' + btoa(unescape(encodeURIComponent('wake:' + $('password').value)));
  try {
    const status = await api('/api/browser/status');
    try { localStorage.setItem('wake-device', auth); } catch {}
    $('password').value = ''; paired(true); render(status); refresh();
  } catch (error) { auth = ''; $('pair-error').textContent = error.message; $('pair-error').hidden = false; }
  finally { $('pair-button').disabled = false; }
});
$('wake-button').addEventListener('click', async () => {
  if (sending || !auth) return;
  sending = true; clearTimeout(timer); $('wake-button').disabled = true; $('wake-label').textContent = 'Sending…';
  try {
    await api('/api/browser/wake', 'POST');
    $('status-message').textContent = 'Wake packet sent. Waiting for your PC.';
  } catch (error) { connectionFailed(error); }
  finally { sending = false; refresh(); }
});
$('refresh-button').addEventListener('click', refresh);
$('forget-button').addEventListener('click', forget);
document.addEventListener('visibilitychange', () => { if (document.hidden) clearTimeout(timer); else refresh(); });
window.addEventListener('online', refresh);
if (window.matchMedia('(display-mode: standalone)').matches || navigator.standalone) $('install-tip').hidden = true;
paired(Boolean(auth)); if (auth) refresh();
if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js').catch(() => {});
