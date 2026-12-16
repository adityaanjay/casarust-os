/* CasaRust OS - minimal vanilla JS SPA */
const state = { token: null, csrf: null, page: 'dashboard' };

function el(id) { return document.getElementById(id); }
function esc(s) { const d = document.createElement('div'); d.textContent = s == null ? '' : String(s); return d.innerHTML; }

async function api(path, opts = {}) {
  const headers = Object.assign({ 'Content-Type': 'application/json' }, opts.headers || {});
  if (state.token) headers['Authorization'] = 'Bearer ' + state.token;
  if (state.csrf) headers['X-CSRF-Token'] = state.csrf;
  const res = await fetch('/api/v1' + path, Object.assign({}, opts, { headers }));
  const body = await res.json().catch(() => ({ success: false, message: 'invalid response' }));
  if (!res.ok || body.success === false) throw new Error(body.message || ('HTTP ' + res.status));
  return body.data;
}

function saveSession(s) {
  state.token = s.token; state.csrf = s.csrf_token;
  sessionStorage.setItem('casarust_token', s.token);
  sessionStorage.setItem('casarust_csrf', s.csrf_token);
}
function loadSession() {
  state.token = sessionStorage.getItem('casarust_token');
  state.csrf = sessionStorage.getItem('casarust_csrf');
}
function clearSession() {
  state.token = null; state.csrf = null;
  sessionStorage.removeItem('casarust_token');
  sessionStorage.removeItem('casarust_csrf');
}

async function boot() {
  loadSession();
  if (state.token) {
    try { await api('/users/current'); return showApp(); } catch (e) { clearSession(); }
  }
  const status = await api('/users/status');
  el('login-hint').textContent = status.initialized
    ? 'Sign in to your CasaRust account.'
    : 'Welcome! Create the first admin account.';
  el('login-btn').textContent = status.initialized ? 'Sign in' : 'Create admin';
  el('login-btn').onclick = async () => {
    try {
      const s = await api(status.initialized ? '/users/login' : '/users/register', {
        method: 'POST',
        body: JSON.stringify({ username: el('username').value, password: el('password').value }),
      });
      saveSession(s); showApp();
    } catch (e) { el('login-error').textContent = e.message; }
  };
  el('login-view').classList.remove('hidden');
}

function showApp() {
  el('login-view').classList.add('hidden');
  el('app-view').classList.remove('hidden');
  api('/users/current').then(u => { el('user-badge').textContent = u.username + ' (' + u.role + ')'; }).catch(() => {});
  document.querySelectorAll('#nav a').forEach(a => a.onclick = () => { state.page = a.dataset.page; render(); });
  el('logout-btn').onclick = async () => { try { await api('/users/logout', { method: 'POST' }); } catch (e) {} clearSession(); location.reload(); };
  render();
}

const pages = {
  dashboard: renderDashboard, apps: renderApps, store: renderStore, files: renderFiles,
  docker: renderDocker, terminal: renderTerminal, settings: renderSettings,
};

function render() {
  document.querySelectorAll('#nav a').forEach(a => a.classList.toggle('active', a.dataset.page === state.page));
  pages[state.page]().catch(e => { el('content').innerHTML = '<p class="error">' + esc(e.message) + '</p>'; });
}

async function renderDashboard() {
  const [hw, util] = await Promise.all([api('/sys/hardware'), api('/sys/utilization')]);
  const pct = (used, total) => total ? Math.round(100 * used / total) : 0;
  el('content').innerHTML = `
    <h2>Dashboard</h2>
    <p class="muted">${esc(hw.hostname)} · ${esc(hw.os)} · ${esc(hw.arch)} · ${hw.cpu_cores} cores · ${esc(hw.cpu_model)}</p>
    <div class="grid">
      <div class="card small"><h3>CPU</h3><div class="bar"><div style="width:${pct(util.cpu_percent, 100)}%"></div></div>
        <p>${util.cpu_percent.toFixed(1)}% · load ${util.load_avg['1'].toFixed(2)} / ${util.load_avg['5'].toFixed(2)}</p></div>
      <div class="card small"><h3>Memory</h3><div class="bar"><div style="width:${pct(util.mem_used, util.mem_total)}%"></div></div>
        <p>${fmtBytes(util.mem_used)} / ${fmtBytes(util.mem_total)}</p></div>
      <div class="card small"><h3>Disk</h3><div class="bar"><div style="width:${pct(util.disk_total - util.disk_free, util.disk_total)}%"></div></div>
        <p>${fmtBytes(util.disk_total - util.disk_free)} / ${fmtBytes(util.disk_total)}</p></div>
      <div class="card small"><h3>System</h3><p>uptime ${Math.round(util.uptime / 3600)}h · ${util.processes} processes</p>
        <p class="muted">${(util.networks || []).map(n => esc(n.name)).join(', ')}</p></div>
    </div>`;
}

function fmtBytes(b) {
  if (!b) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB']; let i = 0;
  while (b >= 1024 && i < units.length - 1) { b /= 1024; i++; }
  return b.toFixed(1) + ' ' + units[i];
}

async function renderApps() {
  const apps = await api('/apps');
  el('content').innerHTML = `<h2>Apps</h2><div class="row"><input id="ai-name" placeholder="name"><input id="ai-image" placeholder="image (e.g. nginx:alpine)">
    <input id="ai-port" placeholder="8080:80"><button onclick="installApp()">Install</button></div>
    <p class="muted">Or install from the App Store tab.</p>
    <table><tr><th>Name</th><th>Image</th><th>Status</th><th>Actions</th></tr>
    ${apps.map(a => `<tr><td>${esc(a.name)}</td><td class="muted">${esc(a.image)}</td><td><span class="badge ${a.status === 'running' ? 'ok' : 'stopped'}">${esc(a.status)}</span></td>
      <td><button onclick="appAction(${a.id},'start')">Start</button> <button class="secondary" onclick="appAction(${a.id},'stop')">Stop</button>
      <button class="secondary" onclick="appLogs(${a.id})">Logs</button> <button class="secondary" onclick="appDelete(${a.id})">Uninstall</button></td></tr>`).join('')}
    </table>`;
}
window.installApp = async () => {
  try {
    await api('/apps', { method: 'POST', body: JSON.stringify({
      name: el('ai-name').value, image: el('ai-image').value, port: el('ai-port').value }) });
    render();
  } catch (e) { alert(e.message); }
};
window.appAction = async (id, action) => { try { await api('/apps/' + id + '/' + action, { method: 'POST' }); render(); } catch (e) { alert(e.message); } };
window.appDelete = async (id) => { if (confirm('Uninstall app?')) { try { await api('/apps/' + id, { method: 'DELETE' }); render(); } catch (e) { alert(e.message); } } };
window.appLogs = async (id) => { try { const logs = await api('/apps/' + id + '/logs'); alert(logs.slice(-4000)); } catch (e) { alert(e.message); } };

async function renderStore() {
  const store = await api('/appstore');
  el('content').innerHTML = `<h2>App Store</h2><button onclick="syncStore()">Sync catalog</button>
    <div class="grid">${store.items.map(a => `<div class="card small"><h3>${esc(a.title)}</h3>
      <p class="muted">${esc(a.tagline || a.description)}</p>
      <p><span class="badge">${esc(a.category)}</span> <span class="muted">${esc(a.image)}</span></p>
      <button onclick="installStore(${a.id})">Install</button></div>`).join('')}</div>`;
}
window.syncStore = async () => { try { await api('/web/sync/appstore', { method: 'POST' }); render(); } catch (e) { alert(e.message); } };
window.installStore = async (id) => { try { await api('/apps', { method: 'POST', body: JSON.stringify({ store_id: id }) }); state.page = 'apps'; render(); } catch (e) { alert(e.message); } };

async function renderFiles() {
  el('content').innerHTML = `<h2>Files</h2><div class="row">
    <input id="fp" style="flex:1" value="/"><button onclick="listDir()">Go</button>
    <button class="secondary" onclick="mkdirHere()">New folder</button></div>
    <div id="filelist"></div>`;
  listDir();
}
window.listDir = async () => {
  try {
    const data = await api('/folder?path=' + encodeURIComponent(el('fp').value));
    el('filelist').innerHTML = `<table><tr><th>Name</th><th>Size</th><th>Type</th><th></th></tr>
      ${data.files.map(f => `<tr><td>${esc(f.name)}</td><td>${f.is_dir ? '' : fmtBytes(f.size)}</td><td>${f.is_dir ? 'dir' : 'file'}</td>
      <td>${f.is_dir ? `<button class="secondary" onclick="openDir('${esc(f.name).replace(/'/g, '')}')">Open</button>` : ''}
      <button class="secondary" onclick="deleteEntry('${esc(f.name).replace(/'/g, '')}')">Delete</button></td></tr>`).join('')}</table>`;
  } catch (e) { el('filelist').innerHTML = '<p class="error">' + esc(e.message) + '</p>'; }
};
function joinPath(dir, name) { return dir.replace(/\/+$/, '') + '/' + name; }
window.openDir = (name) => { el('fp').value = joinPath(el('fp').value, name); listDir(); };
window.mkdirHere = async () => {
  const name = prompt('Folder name'); if (!name) return;
  try { await api('/folder', { method: 'POST', body: JSON.stringify({ path: joinPath(el('fp').value, name) }) }); listDir(); }
  catch (e) { alert(e.message); }
};
window.deleteEntry = async (name) => {
  if (!confirm('Delete ' + name + '?')) return;
  try { await api('/batch', { method: 'DELETE', body: JSON.stringify({ paths: [joinPath(el('fp').value, name)] }) }); listDir(); }
  catch (e) { alert(e.message); }
};

async function renderDocker() {
  try {
    const [info, containers] = await Promise.all([api('/docker/info'), api('/docker/containers')]);
    el('content').innerHTML = `<h2>Docker</h2>
      <p class="muted">${esc(info.version)} · ${info.containers_running}/${info.containers} containers · ${info.images} images</p>
      <table><tr><th>Name</th><th>Image</th><th>Status</th><th>Actions</th></tr>
      ${containers.map(c => `<tr><td>${esc(c.name)}</td><td class="muted">${esc(c.image)}</td>
      <td><span class="badge ${c.state === 'running' ? 'ok' : 'stopped'}">${esc(c.state)}</span></td>
      <td><button onclick="dc('${esc(c.id)}','${c.state === 'running' ? 'stop' : 'start'}')">${c.state === 'running' ? 'Stop' : 'Start'}</button>
      <button class="secondary" onclick="dc('${esc(c.id)}','restart')">Restart</button></td></tr>`).join('')}</table>`;
  } catch (e) {
    el('content').innerHTML = `<h2>Docker</h2><p class="error">${esc(e.message)}</p>`;
  }
}
window.dc = async (id, action) => { try { await api('/docker/containers/' + id + '/' + action, { method: 'POST' }); render(); } catch (e) { alert(e.message); } };

async function renderTerminal() {
  el('content').innerHTML = `<h2>Terminal</h2><p class="muted">Allowlisted commands only (admin).</p>
    <pre id="term">Ready.</pre><div class="row"><input id="cmd" style="flex:1" placeholder="e.g. df -h">
    <button onclick="runCmd()">Run</button></div>`;
  el('cmd').addEventListener('keydown', e => { if (e.key === 'Enter') runCmd(); });
}
window.runCmd = async () => {
  const cmd = el('cmd').value; if (!cmd) return;
  try {
    const r = await api('/terminal/exec', { method: 'POST', body: JSON.stringify({ command: cmd }) });
    el('term').textContent += '\n$ ' + cmd + '\n' + (r.output || '') + '(exit ' + r.exit_code + ')\n';
    el('cmd').value = '';
  } catch (e) { el('term').textContent += '\n' + e.message + '\n'; }
};

async function renderSettings() {
  const settings = await api('/settings');
  el('content').innerHTML = `<h2>Settings</h2>
    <div class="card small"><h3>Change password</h3>
    <input id="op" type="password" placeholder="old password"><input id="np" type="password" placeholder="new password">
    <button onclick="changePw()">Update</button></div>
    <div class="card small"><h3>System settings (key/value)</h3>
    <div class="row"><input id="sk" placeholder="key"><input id="sv" placeholder="value"><button onclick="setSetting()">Save</button></div>
    <pre>${esc(JSON.stringify(settings, null, 2))}</pre></div>
    <div class="card small"><h3>Backup</h3><button onclick="doBackup()">Create backup</button></div>`;
}
window.changePw = async () => {
  try { await api('/users/current/password', { method: 'PUT', body: JSON.stringify({ old_password: el('op').value, new_password: el('np').value }) }); alert('password updated'); }
  catch (e) { alert(e.message); }
};
window.setSetting = async () => {
  try { await api('/settings', { method: 'POST', body: JSON.stringify({ key: el('sk').value, value: el('sv').value }) }); render(); }
  catch (e) { alert(e.message); }
};
window.doBackup = async () => {
  try { const r = await api('/backup', { method: 'POST' }); alert('backup created: ' + r.file); }
  catch (e) { alert(e.message); }
};

boot().catch(e => { el('login-error').textContent = e.message; el('login-view').classList.remove('hidden'); });
