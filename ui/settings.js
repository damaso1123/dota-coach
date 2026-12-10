// settings.js - connection help, rank range, hand-entered draft, data and update buttons.
'use strict';

// Closing this window stops the whole coach (overlay included). The page tells the app as it goes away; a refresh reopens at once.
fetch('/api/ui/open', { method: 'POST' }).catch(() => {});
addEventListener('pagehide', (e) => { if (!e.persisted) navigator.sendBeacon('/api/ui/closing'); });

const hdr = document.getElementById('hdr'), sect = document.getElementById('sect');
let snap = null, heroes = [], picker = null, filter = '', msg = {};
const TABS = [['setup', 'Setup'], ['draft', 'Draft'], ['data', 'Data and updates']];
let tab = (TABS.find((t) => t[0] === location.hash.slice(1)) || TABS[0])[0], lastTab = null, dir = 'r';
const RANKS = ['Herald', 'Guardian', 'Crusader', 'Archon', 'Legend', 'Ancient', 'Divine', 'Immortal'];

connect((s) => {
  const hadData = snap && snap.data.ready;
  snap = s;
  if (s.data.ready && (!hadData || !heroes.length)) loadHeroes();
  render();
});
async function loadHeroes() { try { heroes = await (await fetch('/api/heroes')).json(); } catch (_) { heroes = []; } render(); }
const save = (patch) => post('/api/settings', patch);
const byId = (id) => heroes.find((x) => x.id === id) || { id, name: 'Hero ' + id, img: '' };

function chipList(key, label, max) {
  const ids = snap.settings[key];
  const chips = ids.map((id) => { const x = byId(id); return h('span', { class: 'chip', title: 'Click to remove', onclick: () => save({ [key]: ids.filter((i) => i !== id) }) }, heroImg(x.img, 'hero sm'), x.name, ' ✕'); });
  const add = h('button', { onclick: () => { picker = picker === key ? null : key; filter = ''; render(); } }, picker === key ? 'Close list' : (ids.length >= max ? 'Full' : '+ Add'));
  if (ids.length >= max) add.disabled = true;
  const block = h('div', { class: 'card' }, h('h3', {}, label), h('div', { class: 'chips' }, chips.length ? chips : h('span', { class: 'dim' }, 'none'), add));
  if (picker === key) {
    const taken = new Set([...snap.settings.manual_ally, ...snap.settings.manual_enemy, ...snap.settings.manual_bans]);
    const input = h('input', { type: 'search', placeholder: 'Search hero…', oninput: (e) => { filter = e.target.value; renderGrid(); } });
    input.value = filter;
    const grid = h('div', { class: 'grid', id: 'grid' });
    block.append(input, grid);
    const renderGrid = () => grid.replaceChildren(...heroes.filter((x) => !taken.has(x.id) && x.name.toLowerCase().includes(filter.toLowerCase())).map((x) => h('div', { class: 'opt', onclick: () => { save({ [key]: [...ids, x.id] }); } }, heroImg(x.img, 'hero sm'), x.name)));
    renderGrid();
    setTimeout(() => input.focus(), 0);
  }
  return block;
}

async function act(name, path, method) {
  msg[name] = '…'; render();
  try {
    const r = method === 'GET' ? await (await fetch(path)).json() : await post(path);
    msg[name] = r.error ? 'Failed: ' + r.error : (r.ok === false ? 'Failed' : (r.note ? r.note : (r.file ? 'Written to ' + r.file : 'Done')));
    if (name === 'update' && !r.error && r.available === false) msg[name] = 'You are on the latest version.';
    if (name === 'update' && r.available) msg[name] = `Version ${r.latest} is available.`;
  } catch (e) { msg[name] = 'Failed: ' + e; }
  render();
}

function setTab(t) {
  if (t === tab) return;
  dir = TABS.findIndex((x) => x[0] === t) > TABS.findIndex((x) => x[0] === tab) ? 'r' : 'l';
  tab = t; picker = null; history.replaceState(null, '', '#' + t); render();
}

function render() {
  if (!snap) { patch(sect, [h('p', { class: 'dim' }, 'Connecting…')]); return; }
  // typing in a box: do not rebuild the page under the person's fingers
  const a = document.activeElement;
  if (a && a.tagName === 'INPUT' && sect.contains(a)) return;
  patch(hdr, [h('h1', {}, 'DOTA 2 COACH'), h('div', { class: 'tabs' }, TABS.map(([id, label]) => h('button', { class: id === tab ? 'on' : '', onclick: () => setTab(id) }, label)))]);
  const body = { setup: setupCards, draft: draftCards, data: dataCards }[tab]();
  const fresh = tab !== lastTab ? dir : false;
  lastTab = tab;
  patch(sect, body, fresh);
}

// What the setup checklist shows: is the Dota config in place, is the launch option set (asked from the app, refreshed while not connected).
let setupInfo = null, adv = false;
async function loadSetup() { try { setupInfo = await (await fetch('/api/setup')).json(); } catch (_) { setupInfo = null; } render(); }
loadSetup();
setInterval(() => { if (snap && !snap.connected) loadSetup(); }, 6000);

function tick(ok, text, extra) {
  return h('div', { class: 'row', style: 'margin:6px 0;gap:8px;align-items:center' }, h('span', { class: 'dot' + (ok ? ' on' : '') }), h('span', { class: 'grow' }, text), extra || null);
}

function setupCard() {
  const si = setupInfo || {};
  if (snap.connected) {
    return h('div', { class: 'card' }, h('h3', {}, 'Ready'), h('p', {}, h('span', { class: 'dot on' }), ' Dota is sending game data. The panel appears by itself when a match starts and goes away when it ends. Nothing else to do.'));
  }
  const lo = si.launch_option;
  return h('div', { class: 'card' }, h('h3', {}, 'Get ready (about one minute, once)'),
    tick(si.cfg === true, 'Dota config file ' + (si.cfg === true ? 'is installed' : 'is not installed yet'),
      si.cfg === true ? null : h('button', { class: 'primary', onclick: async () => { await act('install', '/api/install-gsi'); loadSetup(); } }, 'Install it')),
    tick(lo === 'set', lo === 'set' ? 'Dota launch option is set' : (lo === 'missing' ? 'Dota launch option is missing: Dota sends nothing without it' : 'Dota launch option: could not check'),
      lo === 'set' ? null : h('button', { class: 'primary', onclick: async () => { await act('launch', '/api/steam/launch-option'); loadSetup(); } }, 'Add it for me')),
    msg.launch ? h('p', { class: 'note' }, msg.launch) : null,
    h('p', { class: 'note' }, 'Adding it for me needs Steam closed (Steam menu, Exit). Or do it by hand: Steam, right-click Dota 2, Properties, Launch options, type ', h('code', {}, '-gamestateintegration'), '.'),
    tick(false, 'Start Steam and Dota, then start a match or a hero demo. This card turns into "Ready" by itself.'),
    h('p', { class: 'note' }, 'In Dota: Settings, Video, Display Mode = Borderless Window, so the panel can show on top of the game.'));
}

function setupCards() {
  const s = snap.settings;
  const out = [setupCard(),
    h('div', { class: 'card' }, h('h3', {}, 'Your role'),
      h('div', { class: 'row' }, [[null, 'Any'], [1, '1'], [2, '2'], [3, '3'], [4, '4'], [5, '5']].map(([v, t]) => h('button', { class: (s.role || null) === v ? 'primary' : '', onclick: () => save({ role: v }) }, t))),
      h('p', { class: 'note' }, '1 carry (safe lane), 2 mid, 3 offlane, 4 soft support, 5 hard support. Pick suggestions then only show heroes that are really played in your position. Pick it once and forget it, change it when you play another role.')),
    h('div', { class: 'card' }, h('h3', {}, 'Overlay in game'),
      h('div', { class: 'row' }, h('button', { class: s.overlay_visible ? 'primary' : '', onclick: () => save({ overlay_visible: true }) }, 'On'), h('button', { class: s.overlay_visible ? '' : 'primary', onclick: () => save({ overlay_visible: false }) }, 'Off')),
      h('p', { class: 'note' }, 'It shows by itself during a match. In game: ', h('code', {}, 'Ctrl + Alt + H'), ' hides or shows it, ', h('code', {}, 'Ctrl + Alt + PageUp / PageDown'), ' (or the arrow keys) scrolls it. The mouse wheel cannot scroll it because it ignores the mouse, so it never gets in the way of the game.')),
    h('div', { class: 'card' }, h('button', { onclick: () => { adv = !adv; render(); } }, adv ? 'Hide advanced options' : 'Advanced options'), h('span', { class: 'dim' }, '  you do not need these to start'))];
  if (!adv) return out;
  out.push(
    h('div', { class: 'card' }, h('h3', {}, 'Panel'),
      h('div', { class: 'row' }, h('span', {}, 'Side of the screen'), h('button', { class: s.panel_left ? '' : 'primary', onclick: () => save({ panel_left: false }) }, 'Right'), h('button', { class: s.panel_left ? 'primary' : '', onclick: () => save({ panel_left: true }) }, 'Left')),
      h('div', { class: 'row', style: 'margin-top:10px' }, h('span', {}, 'See-through'), slider(s.overlay_opacity, (v) => save({ overlay_opacity: v })), h('span', { class: 'dim' }, s.overlay_opacity + '%')),
      h('div', { class: 'row', style: 'margin-top:10px' }, h('span', {}, 'Show only during a match'), h('button', { class: s.overlay_auto ? 'primary' : '', onclick: () => save({ overlay_auto: !s.overlay_auto }) }, s.overlay_auto ? 'On' : 'Off')),
      h('div', { class: 'row', style: 'margin-top:10px' }, h('span', {}, 'Hero pick helper'), h('button', { class: s.show_draft ? 'primary' : '', onclick: () => save({ show_draft: !s.show_draft }) }, s.show_draft ? 'On' : 'Off'))),
    h('div', { class: 'card' }, h('h3', {}, 'Start with Windows'),
      h('div', { class: 'row' }, h('button', { class: (setupInfo || {}).autostart ? 'primary' : '', onclick: async () => { const on = !(setupInfo || {}).autostart; const r = await post('/api/autostart', { on }).catch(() => null); msg.autostart = r && r.ok === false ? 'Failed: ' + r.error : ''; loadSetup(); } }, (setupInfo || {}).autostart ? 'On' : 'Off'), h('span', { class: 'dim' }, msg.autostart || '')),
      h('p', { class: 'note' }, 'Starts the coach quietly when you sign in, so it is ready before Dota. Run the exe again any time to open this window. You can also switch it off in Windows, Task Manager, Startup apps.')),
    h('div', { class: 'card' }, h('h3', {}, 'Auto accept match'),
      h('div', { class: 'row' }, h('button', { class: s.auto_accept ? 'primary' : '', onclick: () => save({ auto_accept: !s.auto_accept }) }, s.auto_accept ? 'On' : 'Off'),
        h('span', { class: 'dim' }, s.auto_accept_last ? 'Last accepted ' + agoUnix(s.auto_accept_last) : '')),
      h('p', { class: 'note' }, 'Experimental and off unless you turn it on. It looks at a picture of your screen only while the Dota 2 window is in front, and clicks the green ACCEPT button when it sees it.')),
    h('div', { class: 'card' }, h('h3', {}, 'Rank range for the statistics'),
      h('div', { class: 'row' }, 'From ', rankSelect(s.bracket_lo, (v) => save({ bracket_lo: v, bracket_hi: Math.max(v, s.bracket_hi) })), ' to ', rankSelect(s.bracket_hi, (v) => save({ bracket_hi: v, bracket_lo: Math.min(v, s.bracket_lo) }))),
      h('p', { class: 'note' }, 'Win rates are counted only from games in these OpenDota rank brackets. Pick the range around your own rank.')),
    h('div', { class: 'card' }, h('h3', {}, 'Your team'),
      h('div', { class: 'row' }, ['auto', 'radiant', 'dire'].map((t) => h('button', { class: (s.team || 'auto') === t ? 'primary' : '', onclick: () => save({ team: t === 'auto' ? null : t }) }, t === 'auto' ? 'Automatic' : t[0].toUpperCase() + t.slice(1)))),
      h('p', { class: 'note' }, 'Automatic uses what Dota reports. Set it by hand only if the draft helper asks which team you are on.')));
  return out;
}

function draftCards() {
  if (!snap.data.ready) return [h('div', { class: 'card dim' }, 'Draft entry by hand needs the data file first (see Data and updates).')];
  return [h('div', { class: 'card' }, h('h3', {}, 'Draft by hand'), h('p', { class: 'note' }, 'Use this when Dota does not send the draft, or to try a hypothetical lineup. It overrides what Dota sends.'),
    h('button', { onclick: () => save({ manual_ally: [], manual_enemy: [], manual_bans: [] }) }, 'Clear everything')),
    chipList('manual_ally', 'Your heroes', 5), chipList('manual_enemy', 'Enemy heroes', 5), chipList('manual_bans', 'Banned heroes', 16)];
}

function dataCards() {
  const d = snap.data, st = snap.data_status || {}, u = snap.update || {}, out = [];
  const dataTxt = !d.ready ? 'No data yet.' : d.demo ? 'Built-in demo data (made-up numbers).' : `Patch ${d.patch} (${d.patch_date}), updated ${ago(d.age_hours)}. Source: ${d.source}.`;
  out.push(h('div', { class: 'card' }, h('h3', {}, 'Data'), h('p', {}, dataTxt),
    st.state === 'building' ? h('p', {}, `Building: ${st.done || 0} of ${st.total || '…'} heroes`) : st.state === 'error' ? h('p', { class: 'bad' }, st.error) : st.state === 'downloading' ? h('p', {}, 'Downloading…') : null,
    snap.demo_mode ? null : h('button', { onclick: () => act('data', '/api/data/refresh') }, 'Refresh data now'), ' ', h('span', { class: 'dim' }, msg.data || ''),
    h('p', { class: 'note' }, 'Statistics come from OpenDota\'s public API (about 380 requests to build, so the app normally downloads a ready-made file refreshed daily). Heroes with few games are pulled toward 50% so a lucky small sample cannot fake a trend.')));

  const qs0 = snap.settings || {};
  out.push(h('div', { class: 'card' }, h('h3', {}, 'Updates'), h('p', {}, `Installed: v${snap.version}.`, u.latest ? ` Latest: v${u.latest}.` : '', u.error ? h('span', { class: 'dim' }, ' (' + u.error + ')') : ''),
    h('button', { onclick: () => act('update', '/api/update/check', 'GET') }, 'Check for updates'), ' ',
    u.available ? h('button', { class: 'primary', onclick: () => { msg.apply = 'Updating, the coach restarts by itself...'; render(); act('apply', '/api/update/apply'); } }, `Install v${u.latest}`) : null, ' ', h('span', { class: 'dim' }, msg.update || msg.apply || ''),
    h('div', { class: 'row', style: 'margin-top:10px' }, h('span', {}, 'Install updates by itself'), h('button', { class: qs0.auto_update ? 'primary' : '', onclick: () => post('/api/settings', { auto_update: !qs0.auto_update }) }, qs0.auto_update ? 'On' : 'Off')),
    h('p', { class: 'note' }, 'New versions come only from this app\'s GitHub releases and are checked against a SHA-256 file before they replace the exe. When an update is installed the coach restarts by itself and this window reloads. Automatic installs only happen when you are not in a match.')));

  const qs = snap.settings || {};
  out.push(h('div', { class: 'card' }, h('h3', {}, 'Closing the coach'),
    h('div', { class: 'row' }, h('span', {}, 'Closing this window stops everything'), h('button', { class: qs.quit_on_close ? 'primary' : '', onclick: () => post('/api/settings', { quit_on_close: !qs.quit_on_close }) }, qs.quit_on_close ? 'On' : 'Off')),
    h('p', { class: 'note' }, 'On: when you close this Settings window the coach and the in-game panel stop too, so there is nothing else to switch off. Keep this window open (minimised is fine) while you play. Off: the coach keeps running in the background and you stop it with the button below.'),
    h('button', { class: 'danger', onclick: quit }, 'Quit the coach now')));

  out.push(h('div', { class: 'card' }, h('h3', {}, 'Troubleshooting'), h('p', {}, 'Last game-state message from Dota: ', h('a', { href: '/api/raw', target: '_blank', rel: 'noopener' }, '/api/raw'), '.'),
    h('p', { class: 'note' }, 'Samples of each new message shape are saved in the data folder under raw/. They never contain your token.')));
  return out;
}

async function quit() {
  if (!confirm('Stop the coach? The in-game panel disappears until you open the exe again.')) return;
  try { await post('/api/quit'); } catch (_) { /* the app may already be gone */ }
  document.body.innerHTML = '<div style="display:grid;place-items:center;height:100vh;font:700 20px system-ui;color:#cfd6e6;text-align:center">The coach has stopped.<br><span style="font-weight:400;font-size:14px;opacity:.7">You can close this window. Double-click the exe to start it again.</span></div>';
}

function agoUnix(t) { const m = Math.max(0, Math.round((Date.now() / 1000 - t) / 60)); return m < 1 ? 'just now' : m + ' min ago'; }
function slider(value, onchange) { const i = h('input', { type: 'range', min: 30, max: 100, step: 5, style: 'flex:1;padding:0', onchange: (e) => onchange(Number(e.target.value)) }); i.value = value; return i; }
function rankSelect(value, onchange) { const sel = h('select', { onchange: (e) => onchange(Number(e.target.value)) }, RANKS.map((r, i) => h('option', { value: i, selected: i === value }, r))); return sel; }
