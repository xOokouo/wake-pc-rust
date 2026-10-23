'use strict';
const $ = id => document.getElementById(id);
let auth = '';
try { auth = localStorage.getItem('wake-device') || ''; } catch {}
let timer, sending = false, data = null, uptimeStartedAt = 0, uptimeBase = null, uptimeLastSeenAt = 0, uptimeTick;
let shutdownHold = null;
const HOLD_MS = 1500;
const waiting = new Set(['waiting_for_shutdown', 'waiting_for_boot', 'starting_mihomo', 'waiting_for_proxy', 'starting_codex', 'confirming', 'shutting_down', 'reconnecting_codex']);
const messages = {
  offline: 'Wake your PC to start remote access.',
  online: 'Your PC is on. Start remote access when you need it.',
  pairing_required: 'Codex is connected, but a paired device has not been verified. Check the computer connection in ChatGPT on your iPad.',
  waiting_for_shutdown: 'Wake queued. We’ll keep trying while your PC finishes shutting down.',
  waiting_for_boot: 'Waiting for your PC. Wake packets repeat every 5 seconds for up to 10 minutes.',
  starting_mihomo: 'Your PC is online. Preparing its connection…',
  waiting_for_proxy: 'Getting the connection ready…',
  starting_codex: 'Connecting Codex…',
  shutting_down: 'Your PC is shutting down. You can queue a wake for when it’s ready.',
  confirming: 'Codex is connected. Waiting for the PC to confirm.',
  reconnecting_codex: 'Reconnecting Codex on your running PC.',
  ready: 'You’re all set. Open your paired PC connection on your iPad.',
  expired: 'The 10-minute request expired. Check PC power and network, then try again.'
};
function paired(value) {
  $('pair-panel').hidden = value;
  $('control-panel').hidden = !value;
}
function forget() {
  cancelShutdownHold();
  auth = ''; data = null; clearTimeout(timer);
  try { localStorage.removeItem('wake-device'); } catch {}
  $('shortcut-details').value = ''; $('shortcut-output').hidden = true; $('shortcut-message').hidden = true;
  uptimeBase = null; uptimeLastSeenAt = 0; updateUptime();
  paired(false); $('password').value = '';
}
async function api(path, method = 'GET', extraHeaders = {}) {
  const response = await fetch(path, { method, cache: 'no-store', credentials: 'omit',
    headers: { Authorization: auth, 'X-Wake-Request': '1', 'X-Wake-Token': data?.action_token || '', ...extraHeaders }, signal: AbortSignal.timeout(12000) });
  if (response.status === 401) {
    forget(); throw new Error('Password not accepted. Connect this device again.');
  }
  if (!response.ok) { const detail = await response.json().catch(() => ({})); throw new Error(detail.message || 'The phone could not complete that request. Try again.'); }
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
  uptimeBase = Number.isFinite(status.pc_uptime_seconds) ? Math.max(0, status.pc_uptime_seconds) : null;
  uptimeLastSeenAt = Number.isFinite(status.last_seen) ? status.last_seen * 1000 : 0;
  uptimeStartedAt = Date.now(); updateUptime();
  $('last-wake').textContent = formatTimestamp(status.last_successful_wake_at) || 'No successful wake yet';
  renderHistory(status.history);
  $('online-badge').textContent = status.pc_online ? 'Online' : 'Offline';
  $('online-badge').classList.toggle('online', status.pc_online);
  const age = status.last_seen ? Math.max(0, Math.round(Date.now() / 1000 - status.last_seen)) : null;
  $('last-seen').textContent = age === null ? 'No PC check-in yet' : !status.pc_online ? `${formatDowntime(age)} down` : age < 10 ? 'PC checked in just now' : `Last PC check-in ${formatDowntime(age)} ago`;
  const awaitingBoot = stage === 'waiting_for_boot' || stage === 'waiting_for_shutdown';
  const isNewBoot = status.pc_online && !awaitingBoot;
  step('step-request', pending || stage === 'ready' || stage === 'pairing_required', sending);
  step('step-boot', isNewBoot, awaitingBoot);
  step('step-apps', stage === 'ready', isNewBoot && stage !== 'ready');
  $('request-detail').textContent = pending || stage === 'ready' || stage === 'pairing_required' ? 'Request received.' : 'Ready when you are.';
  $('boot-detail').textContent = stage === 'waiting_for_shutdown' ? 'Finishing shutdown…' : isNewBoot ? 'Your PC is online.' : stage === 'waiting_for_boot' ? 'Waiting for the next boot…' : 'Waiting for your PC.';
  $('apps-detail').textContent = stage === 'ready' ? 'Codex is connected.' : stage === 'pairing_required' ? 'Device pairing needs attention.' : isNewBoot && pending ? 'Preparing your connection…' : 'Codex connects automatically.';
  $('wake-button').disabled = sending || (pending && stage !== 'shutting_down') || stage === 'ready' || stage === 'pairing_required';
  $('wake-button').classList.toggle('working', sending || (pending && stage !== 'shutting_down'));
  $('wake-button').classList.toggle('ready', stage === 'ready');
  $('wake-label').textContent = sending ? 'Sending…' : stage === 'shutting_down' ? 'Wake after shutdown' : awaitingBoot ? 'Wake queued' : pending ? 'Getting ready…' : stage === 'ready' ? 'Ready to connect' : stage === 'pairing_required' ? 'Check device pairing' : status.pc_online ? 'Start remote access' : 'Wake PC';
  $('wake-subtitle').textContent = stage === 'shutting_down' ? 'We’ll keep trying after it powers off.' : awaitingBoot ? 'Retrying automatically every 5 seconds.' : stage === 'ready' ? 'Your workspace is waiting.' : stage === 'pairing_required' ? 'Your PC is online. Check the paired connection.' : pending ? 'We’ll keep you updated here.' : status.pc_online ? 'Connect without restarting your PC.' : 'Start your PC and connect automatically.';
  $('shutdown-button').hidden = !status.pc_online;
  $('shutdown-button').disabled = sending || awaitingBoot || stage === 'shutting_down' || !status.shutdown_supported;
  if ($('shutdown-button').disabled || $('shutdown-button').hidden) cancelShutdownHold();
  if (!shutdownHold) $('shutdown-label').textContent = stage === 'shutting_down' ? 'Shutting down…' : status.shutdown_supported ? 'Hold to shut down' : 'Shutdown unavailable';
  $('shutdown-hint').hidden = !status.pc_online || !status.shutdown_supported || awaitingBoot || stage === 'shutting_down';
  $('reconnect-button').hidden = !status.pc_online || !status.reconnect_supported;
  $('reconnect-button').disabled = sending || pending || !status.pc_online || !status.reconnect_supported;
  $('reconnect-button').textContent = stage === 'reconnecting_codex' ? 'Reconnecting…' : 'Reconnect Codex';
  const message = stage === 'expired' && status.pc_online ? 'The earlier request expired, but your PC is online. Start remote access without rebooting.' : messages[stage] || 'Checking your PC…';
  if ($('status-message').textContent !== message) $('status-message').textContent = message;
  $('connection-error').hidden = true; $('live-label').textContent = 'LIVE';
}
function formatDowntime(seconds) {
  const minutes = Math.floor(Math.max(0, seconds) / 60), hours = Math.floor(minutes / 60);
  return hours ? `${hours}${hours === 1 ? 'hr' : 'hrs'} ${minutes % 60}min` : minutes ? `${minutes}min` : `${Math.floor(Math.max(0, seconds))}s`;
}
function formatTimestamp(value) {
  if (!value) return '';
  const date = new Date(typeof value === 'number' ? value * 1000 : value);
  return Number.isNaN(date.getTime()) ? '' : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}
function formatUptime(seconds) {
  if (!Number.isFinite(seconds)) return 'Unavailable';
  const total = Math.floor(Math.max(0, seconds)), days = Math.floor(total / 86400), hours = Math.floor(total % 86400 / 3600), minutes = Math.floor(total % 3600 / 60);
  return days ? `${days}d ${hours}h` : hours ? `${hours}h ${minutes}m` : `${minutes}m`;
}
function updateUptime() {
  if (uptimeBase === null) { $('pc-uptime').textContent = 'Unavailable'; return; }
  if (document.hidden) { $('pc-uptime').textContent = 'Paused'; return; }
  if (!uptimeLastSeenAt || Date.now() - uptimeLastSeenAt > 12000) { $('pc-uptime').textContent = 'Status stale'; return; }
  $('pc-uptime').textContent = formatUptime(uptimeBase + Math.max(0, Date.now() - uptimeStartedAt) / 1000);
}
const historyLabels = { wake_requested: 'Wake requested', wake_succeeded: 'PC woke successfully', shutdown_acknowledged: 'Shutdown started', codex_ready: 'Codex ready', codex_reconnected: 'Codex reconnected' };
function renderHistory(history) {
  const list = $('history-list'); list.replaceChildren();
  if (!Array.isArray(history) || history.length === 0) {
    const empty = document.createElement('li'); empty.className = 'history-empty'; empty.textContent = 'No recent activity.'; list.appendChild(empty); return;
  }
  for (const item of history.slice(-5).reverse()) {
    const row = document.createElement('li'), title = document.createElement('span'), time = document.createElement('time');
    title.textContent = historyLabels[item?.type] || 'PC activity';
    const stamp = formatTimestamp(item?.at); time.textContent = stamp || 'Time unavailable';
    if (stamp && item?.at) time.dateTime = new Date(typeof item.at === 'number' ? item.at * 1000 : item.at).toISOString();
    row.append(title, time); list.appendChild(row);
  }
}
function connectionFailed(error) {
  cancelShutdownHold();
  uptimeBase = null; uptimeLastSeenAt = 0; updateUptime();
  const message = error.message || 'Cannot reach your phone. Check your connection.';
  if (!auth) { $('pair-error').textContent = message; $('pair-error').hidden = false; return; }
  $('connection-error').textContent = 'Cannot reach the wake server. Status may be out of date. Try refreshing.';
  $('connection-error').hidden = false; $('live-label').textContent = 'CONNECTION LOST';
  $('online-badge').textContent = 'Unknown'; $('online-badge').classList.remove('online');
  $('status-message').textContent = 'Live status unavailable. A previous result may be out of date.';
  $('wake-label').textContent = 'Unavailable'; $('wake-subtitle').textContent = 'Reconnect to check your PC.';
  step('step-request', false, false); step('step-boot', false, false); step('step-apps', false, false);
  $('wake-button').disabled = true; $('wake-button').classList.remove('working');
  $('wake-button').classList.remove('ready');
  $('reconnect-button').disabled = true;
  $('request-detail').textContent = 'Status unavailable.';
  $('boot-detail').textContent = 'Check your connection.';
  $('apps-detail').textContent = 'Waiting for live status.';
  $('shutdown-button').disabled = true;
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
    render(await api('/api/browser/status'));
    await api('/api/browser/wake', 'POST');
    $('status-message').textContent = data?.stage === 'shutting_down' ? 'Wake queued for after shutdown.' : data?.pc_online ? 'Starting remote access on your running PC.' : 'Wake queued. Retrying until your PC checks in.';
  } catch (error) { connectionFailed(error); }
  finally { sending = false; refresh(); }
});
$('reconnect-button').addEventListener('click', async () => {
  if (sending || !auth || !data?.pc_online || !data?.reconnect_supported || waiting.has(data?.stage)) return;
  sending = true; clearTimeout(timer); $('reconnect-button').disabled = true;
  try {
    render(await api('/api/browser/status'));
    if (!data.pc_online || !data.reconnect_supported || waiting.has(data.stage)) return;
    await api('/api/browser/reconnect', 'POST');
    $('status-message').textContent = 'Codex reconnect requested.';
  } catch (error) { connectionFailed(error); }
  finally { sending = false; refresh(); }
});
async function submitShutdown() {
  if (sending || !auth || !data?.pc_online || !data?.shutdown_supported) return;
  sending = true; clearTimeout(timer); $('shutdown-button').disabled = true; $('wake-button').disabled = true;
  try {
    render(await api('/api/browser/status'));
    if (!data.pc_online || !data.shutdown_supported || data.stage === 'shutting_down') return;
    await api('/api/browser/shutdown', 'POST', {'X-Wake-Confirm':'shutdown'});
    $('status-message').textContent = 'Shutdown requested.';
  } catch (error) { connectionFailed(error); }
  finally { sending = false; refresh(); }
}
function cancelShutdownHold() {
  if (!shutdownHold) return;
  const progress = Math.min(1, Math.max(0, (performance.now() - shutdownHold.started) / HOLD_MS));
  clearTimeout(shutdownHold.timer); shutdownHold = null;
  $('shutdown-button').style.setProperty('--hold-return-from', progress);
  $('shutdown-button').classList.remove('holding');
  $('shutdown-button').classList.toggle('returning', true);
  $('shutdown-label').textContent = 'Hold to shut down';
}
function beginShutdownHold(kind, id) {
  if (shutdownHold || sending || !auth || document.hidden || !data?.pc_online || !data?.shutdown_supported || $('shutdown-button').disabled || $('shutdown-button').hidden) return;
  shutdownHold = { kind, id, started: performance.now() };
  $('shutdown-button').classList.remove('returning');
  $('shutdown-button').classList.toggle('holding', true);
  $('shutdown-label').textContent = 'Keep holding…';
  shutdownHold.timer = setTimeout(() => {
    if (!shutdownHold || document.hidden || performance.now() - shutdownHold.started < HOLD_MS) { cancelShutdownHold(); return; }
    cancelShutdownHold(); submitShutdown();
  }, HOLD_MS);
}
$('shutdown-button').addEventListener('pointerdown', event => {
  if (!event.isPrimary || event.button !== 0) return;
  event.preventDefault();
  beginShutdownHold('pointer', event.pointerId);
  if (shutdownHold) $('shutdown-button').setPointerCapture(event.pointerId);
});
$('shutdown-button').addEventListener('pointermove', event => {
  if (shutdownHold?.kind !== 'pointer' || shutdownHold.id !== event.pointerId) return;
  const rect = $('shutdown-button').getBoundingClientRect();
  if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) cancelShutdownHold();
});
document.addEventListener('pointerup', event => { if (shutdownHold?.kind === 'pointer' && shutdownHold.id === event.pointerId) cancelShutdownHold(); });
document.addEventListener('pointercancel', cancelShutdownHold);
document.addEventListener('pointerdown', event => { if (shutdownHold?.kind === 'pointer' && shutdownHold.id !== event.pointerId) cancelShutdownHold(); });
$('shutdown-button').addEventListener('lostpointercapture', cancelShutdownHold);
$('shutdown-button').addEventListener('contextmenu', event => event.preventDefault());
$('shutdown-button').addEventListener('click', event => event.preventDefault());
$('shutdown-button').addEventListener('keydown', event => {
  if (event.key === 'Escape') { cancelShutdownHold(); return; }
  if (event.key !== ' ' && event.key !== 'Enter') return;
  event.preventDefault(); if (!event.repeat) beginShutdownHold('key', event.key);
});
document.addEventListener('keyup', event => { if (shutdownHold?.kind === 'key' && shutdownHold.id === event.key) cancelShutdownHold(); });
$('shutdown-button').addEventListener('blur', cancelShutdownHold);
window.addEventListener('blur', cancelShutdownHold);
window.addEventListener('pagehide', cancelShutdownHold);
$('refresh-button').addEventListener('click', refresh);
$('forget-button').addEventListener('click', forget);
function base64UrlBytes(value) {
  const padded = value.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - value.length % 4) % 4);
  return Uint8Array.from(atob(padded), character => character.charCodeAt(0));
}
$('notify-button').addEventListener('click', async () => {
  const detail = $('notify-detail'), button = $('notify-button');
  if (!auth || !('serviceWorker' in navigator)) { detail.textContent = 'Notifications need an installed iPad web app. In Safari, use Share → Add to Home Screen.'; return; }
  const isIOS = /iPad|iPhone|iPod/.test(navigator.userAgent || '') || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
  if (isIOS && !(window.matchMedia('(display-mode: standalone)').matches || navigator.standalone)) { detail.textContent = 'On iPad, use Safari’s Share menu → Add to Home Screen, then open Wake from its Home Screen icon.'; return; }
  if (!('PushManager' in window) || !('Notification' in window)) { detail.textContent = 'On iPad, add this site to your Home Screen and open it as a web app to enable notifications.'; return; }
  try {
    const permissionRequest = Notification.requestPermission();
    button.disabled = true; detail.textContent = 'Setting up notifications…';
    const permission = await permissionRequest;
    if (permission !== 'granted') throw new Error('Notification permission was not granted. You can enable it in iPad Settings.');
    const status = await api('/api/browser/status'); render(status);
    const config = await api('/api/browser/push-config');
    if (!config.supported || !config.public_key) throw new Error('Push notifications are not available on this server yet.');
    const registration = await navigator.serviceWorker.ready;
    const subscription = await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: base64UrlBytes(config.public_key) });
    // Submit only after a fresh authenticated status check supplied the action token.
    const response = await fetch('/api/browser/push-subscribe', { method: 'POST', credentials: 'omit', cache: 'no-store', headers: { Authorization: auth, 'X-Wake-Request': '1', 'X-Wake-Token': data?.action_token || '', 'Content-Type': 'application/json' }, body: JSON.stringify({ subscription: subscription.toJSON() }), signal: AbortSignal.timeout(12000) });
    if (!response.ok) throw new Error('Could not save the notification subscription. Try again.');
    detail.textContent = 'You’ll be notified when Codex is ready.';
  } catch (error) { detail.textContent = error.message || 'Could not enable notifications. Try again.'; }
  finally { button.disabled = false; }
});
$('shortcut-button').addEventListener('click', async () => {
  const button = $('shortcut-button'), msg = $('shortcut-message'), output = $('shortcut-output'), textarea = $('shortcut-details');
  button.disabled = true; msg.hidden = true; output.hidden = true;
  try {
    const response = await fetch('/api/browser/shortcut-setup', { cache: 'no-store', credentials: 'omit', headers: { Authorization: auth, 'X-Wake-Request': '1' }, signal: AbortSignal.timeout(12000) });
    if (!response.ok) throw new Error('Shortcut setup is not available. Try again later.');
    const setup = await response.json();
    const recipe = `Wake my PC\n1. Get Contents of URL: ${setup.wake_url}\n2. Method: POST\n3. Headers: Authorization: ${setup.authorization}; User-Agent: Mozilla/5.0\n4. Get Dictionary Value: spoken_status\n5. Speak Text: Dictionary Value\n\nPC status\n1. Get Contents of URL: ${setup.status_url}\n2. Method: GET\n3. Headers: Authorization: ${setup.authorization}; User-Agent: Mozilla/5.0\n4. Get Dictionary Value: spoken_status\n5. Speak Text: Dictionary Value\n\nCreate these shortcuts in the Shortcuts app on your iPad. Say “Siri, Wake my PC” or “Siri, PC status”.`;
    textarea.value = recipe; output.hidden = false;
  } catch (error) { msg.textContent = error.message; msg.hidden = false; }
  finally { button.disabled = false; }
});
$('copy-shortcut-button').addEventListener('click', async () => {
  try { await navigator.clipboard.writeText($('shortcut-details').value); $('shortcut-message').textContent = 'Setup details copied.'; }
  catch { $('shortcut-message').textContent = 'Select and copy the setup details above.'; }
  $('shortcut-message').hidden = false;
});
document.addEventListener('visibilitychange', () => { if (document.hidden) { cancelShutdownHold(); clearTimeout(timer); } else refresh(); });
window.addEventListener('online', refresh);
if (window.matchMedia('(display-mode: standalone)').matches || navigator.standalone) $('install-tip').hidden = true;
paired(Boolean(auth)); if (auth) refresh();
uptimeTick = setInterval(updateUptime, 30000);
if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js').catch(() => {});
