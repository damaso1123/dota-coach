// overlay.js - draws the snapshot the Rust engine sends. It makes no decisions about the game: every number and every "why" comes from Rust.
'use strict';

const app = document.getElementById('app');
document.body.classList.toggle('inwin', location.search.includes('overlay=1'));
// the exe's window asks for this when you press Ctrl+Alt+Up / Down (the mouse wheel goes to the game, not to the panel)
window.__coachScroll = (dy) => app.scrollBy({ top: dy, behavior: 'smooth' });
let snap = null, t0 = 0, linked = false;
let moreSug = false; // draft: top 3 picks and 2 bans by default (keeps the panel short in game)
const expanded = new Set(); // suggestion rows the user expanded (kept across redraws)
let lastScreen = null; // which screen is showing (loading / draft / game ...): a change slides everything in

connect((s) => { snap = s; t0 = performance.now(); render(); }, (ok) => { linked = ok; render(); });
setInterval(() => { if (snap && snap.mode === 'game' && snap.game && !snap.game.paused) render(); }, 1000); // keeps countdowns moving between game-state messages

function elapsed() { return snap && snap.game && !snap.game.paused ? (performance.now() - t0) / 1000 : 0; }

function screenKey() {
  if (!snap) return 'loading';
  if (!snap.data.ready) return 'nodata:' + ((snap.data_status || {}).state || '');
  return snap.mode;
}

// Hide / opacity come from Settings (or the Ctrl+Alt+H hotkey). Hiding slides the panel away instead of cutting it off.
function applyLook() {
  const st = (snap && snap.settings) || {};
  document.body.classList.toggle('off', st.overlay_visible === false);
  document.body.classList.toggle('left', st.panel_left === true);
  app.style.setProperty('--ov', String((st.overlay_opacity || 100) / 100));
}

function render() {
  applyLook();
  if (!snap) { patch(app, [h('div', { class: 'card dim' }, linked ? 'Loading…' : 'Connecting to the coach…')]); return; }
  const parts = [topBar()];
  if (!snap.data.ready) parts.push(noData());
  else if (snap.mode === 'draft' && snap.settings && snap.settings.show_draft === false) parts.push(h('div', { class: 'card' }, h('h3', {}, 'Draft helper is off'), h('p', { class: 'note' }, 'Turn it on again in Settings, Setup, Overlay.')));
  else if (snap.mode === 'draft') parts.push(...draft());
  else if (snap.mode === 'game') parts.push(...game());
  else parts.push(idle());
  const key = screenKey(), fresh = key !== lastScreen;
  lastScreen = key;
  patch(app, parts, fresh ? 'r' : false);
}

// The see-through window ignores the mouse (so it never blocks the game): links in it cannot be clicked, so show a hint instead.
const IN_WINDOW = location.search.includes('overlay=1');
const SETTINGS_HINT = 'Settings: use the Coach Settings window (taskbar) or open localhost:' + location.port + '/settings in your browser';

function topBar() {
  const d = snap.data, bits = [h('span', { class: 'brand' }, 'COACH'), h('span', { class: 'dot' + (snap.connected ? ' on' : ''), title: snap.connected ? 'Dota is sending game data' : 'Waiting for Dota' })];
  if (snap.demo_mode || d.demo) bits.push(h('span', { class: 'badge demo', title: 'These numbers are made up, only for testing the screens' }, 'DEMO DATA'));
  if (d.ready && !d.demo) bits.push(h('span', { class: 'badge' + (d.age_hours != null && d.age_hours > 48 ? ' stale' : ''), title: 'Public data from OpenDota, ' + ago(d.age_hours) }, `Patch ${d.patch} · ${ago(d.age_hours)}`));
  if (snap.update && snap.update.available) bits.push(IN_WINDOW ? h('span', { class: 'badge upd', title: 'Open the Coach Settings window to update' }, `Update ${snap.update.latest} ready`) : h('a', { class: 'badge upd', href: '/settings', target: '_blank', rel: 'noopener', title: snap.update.notes || '' }, `Update ${snap.update.latest}`));
  bits.push(h('span', { class: 'grow' }), IN_WINDOW ? h('span', { class: 'badge', title: SETTINGS_HINT }, 'Settings: taskbar window') : h('a', { class: 'badge', href: '/settings', target: '_blank', rel: 'noopener' }, 'Settings'));
  return h('div', { class: 'card top' }, bits);
}

function noData() {
  const st = snap.data_status || {};
  let body;
  if (st.state === 'building') body = [h('p', {}, `Building the data file from OpenDota: ${st.done || 0} of ${st.total || '…'} heroes.`), h('div', { class: 'meter busy' }, h('i', { style: `width:${st.total ? Math.max(4, Math.round(100 * st.done / st.total)) : 4}%` })), h('p', { class: 'note' }, st.note || 'Public rate limits make this take several minutes the first time.')];
  else if (st.state === 'error') body = [h('p', { class: 'bad' }, 'Could not get the data: ' + st.error), h('button', { onclick: () => post('/api/data/refresh') }, 'Try again')];
  else body = [h('p', {}, st.state === 'downloading' ? 'Downloading today\'s data file…' : 'No data yet.'), h('button', { class: 'primary', onclick: () => post('/api/data/refresh') }, 'Get data now')];
  return h('div', { class: 'card' }, h('h3', {}, 'Getting ready'), body);
}

function idle() {
  return h('div', { class: 'card' }, h('h3', {}, 'Waiting for Dota 2'),
    h('p', {}, snap.connected ? 'Connected. Start a match or the hero demo and this panel fills in.' : 'Start Dota 2. This panel switches to the draft helper at hero selection and to the in-game panel once the match starts.'),
    h('p', { class: 'note' }, 'Dota only sends data inside a match or hero demo, not in the main menu. Dota must run in Borderless Window mode for this panel to show on top of it.'),
    IN_WINDOW ? h('p', { class: 'note' }, SETTINGS_HINT + '.') : h('p', {}, h('a', { href: '/settings', target: '_blank', rel: 'noopener', class: 'pill' }, 'Open settings / set up draft by hand')));
}

// ---------- draft ----------
function slot(c) { return c ? h('div', { class: 'slot' }, heroImg(c.img, 'hero sm'), h('span', { class: 'nm' }, c.name)) : h('div', { class: 'slot empty' }, h('span', { class: 'nm dim' }, '—')); }

function sugRow(s, kind, i) {
  const key = kind + s.hero.id, isOpen = expanded.has(key), many = s.reasons.length > 2;
  const reasons = s.reasons.map((r, n) => h('li', { class: (r.good ? 'good' : 'bad') + (n >= 2 ? ' hide' : '') }, r.t));
  const toggle = many ? h('span', { class: 'more', onclick: () => { isOpen ? expanded.delete(key) : expanded.add(key); render(); } }, isOpen ? 'show less' : `+${s.reasons.length - 2} more reasons`) : null;
  const big = kind === 'pick' ? `${s.score.toFixed(1)}%` : `${s.wr.toFixed(1)}%`;
  const cap = kind === 'pick' ? 'expected win rate' : 'win rate';
  return h('div', { class: 'sug' + (isOpen ? ' open' : '') }, heroImg(s.hero.img),
    h('div', { class: 'grow' }, h('div', { class: 'row' }, h('span', { class: 'nm grow' }, h('span', { class: 'rk' }, i + 1), s.hero.name), h('span', { class: 'score' + ((kind === 'pick' ? s.score : s.wr) >= 52 ? ' up' : ''), title: cap }, big)), h('ul', { class: 'why' }, reasons), toggle));
}

function draft() {
  const d = snap.draft, out = [];
  if (d.needs_team) {
    out.push(h('div', { class: 'card' }, h('h3', {}, 'Which team are you on?'), h('p', { class: 'note' }, 'Dota has not said yet. Pick one (or fill the draft by hand in Settings).'),
      h('span', { class: 'pill', onclick: () => post('/api/settings', { team: 'radiant' }) }, 'Radiant'), h('span', { class: 'pill', onclick: () => post('/api/settings', { team: 'dire' }) }, 'Dire')));
  }
  const fill = (a) => (a.length ? a.slice(0, 5).map(slot) : [slot(null)]); // only the heroes already picked: keeps the panel short
  out.push(h('div', { class: 'card' }, h('div', { class: 'teams' },
    h('div', {}, h('h3', {}, 'Your team'), fill(d.ally)), h('div', {}, h('h3', {}, 'Enemy'), fill(d.enemy))),
    d.bans.length ? h('div', {}, h('h3', { style: 'margin-top:8px' }, 'Banned'), h('div', { class: 'bans' }, d.bans.map((b) => heroImg(b.img)))) : null));
  const notes = [...d.ally_notes.map((n) => 'Your team: ' + n.t), ...d.enemy_notes.map((n) => 'Enemy: ' + n.t)];
  if (notes.length) out.push(h('div', { class: 'card' }, h('h3', {}, 'Team check'), h('ul', { class: 'why notes' }, notes.map((n) => h('li', {}, n)))));
  out.push(h('div', { class: 'card' }, h('h3', {}, 'Suggested picks'), d.picks.length ? d.picks.slice(0, moreSug ? 10 : 3).map((s, i) => sugRow(s, 'pick', i)) : h('p', { class: 'dim' }, 'No suggestions yet.'),
    h('p', { class: 'note' }, 'Expected win rate = hero\'s overall rate adjusted by how it does against the enemy heroes picked so far. Sample sizes are in each reason.')));
  out.push(h('div', { class: 'card' }, h('h3', {}, 'Suggested bans'), d.bans_suggested.slice(0, moreSug ? 10 : 2).map((s, i) => sugRow(s, 'ban', i))));
  if (!IN_WINDOW) out.push(h('div', { style: 'text-align:center' }, h('span', { class: 'more', onclick: () => { moreSug = !moreSug; render(); } }, moreSug ? 'show fewer suggestions' : 'show more suggestions')));
  if (IN_WINDOW) out.push(h('div', { class: 'note dim', style: 'text-align:center' }, 'Ctrl+Alt+PageDown scrolls this panel · Ctrl+Alt+H hides it'));
  return out;
}

// ---------- in game ----------
function meter(pct) { const cls = pct == null ? '' : pct >= 66 ? ' hi' : pct <= 33 ? ' lo' : ''; return h('div', { class: 'meter' + cls }, h('i', { style: `width:${pct == null ? 0 : Math.max(3, pct)}%` })); }
function statRow(label, value, pct, extra) {
  return h('div', { class: 'stat' }, h('span', { class: 'dim' }, label), h('div', {}, h('b', {}, value), extra ? h('span', { class: 'dim' }, ' ' + extra) : null, meter(pct)), h('span', { class: pct == null ? 'dim tiny' : '' }, pct == null ? 'after 10:00' : `top ${100 - pct}%`));
}

function game() {
  const g = snap.game, el = elapsed(), out = [];
  out.push(h('div', { class: 'card' }, h('div', { class: 'hero-head' }, heroImg(g.hero.img),
    h('div', {}, h('div', { class: 'nm' }, g.hero.name), h('div', { class: 'dim tiny' }, `Level ${g.level}${g.alive ? '' : ' · dead'}`)),
    h('div', { class: 'kda', style: 'margin-left:10px' }, `${g.kda[0]}/${g.kda[1]}/${g.kda[2]}`),
    h('div', { class: 'clock' }, (g.paused ? '⏸ ' : '') + g.clock_text)),
    statRow('GPM', g.gpm.value, g.gpm.pct),
    statRow('XPM', g.xpm.value, g.xpm.pct),
    h('div', { class: 'stat' }, h('span', { class: 'dim' }, 'Farm'), h('div', {}, h('b', {}, `${g.last_hits}`), h('span', { class: 'dim' }, ` last hits · ${g.denies} denies${g.lhpm != null ? ` · ${g.lhpm}/min` : ''}`)), h('span', {})),
    h('p', { class: 'note' }, 'Percentiles compare you with all players of this hero (whole-game averages), so read them as a pace check.')));

  // Dead? show the respawn countdown. Buyback: ready, on cooldown, or how much gold is still missing (all reported by Dota).
  const bb = g.buyback;
  if (!g.alive || bb) {
    const rows = [];
    if (!g.alive) rows.push(h('div', { class: 'timer urgent' }, h('span', {}, 'Respawn in'), h('span', {}), h('span', { class: 't' }, mmss(Math.max(0, g.respawn - el)))));
    if (bb) {
      const txt = bb.cooldown > 0 ? `cooldown ${mmss(Math.max(0, bb.cooldown - el))}` : bb.short > 0 ? `${bb.short} gold short` : 'ready';
      rows.push(h('div', { class: 'timer' + (bb.cooldown <= 0 && bb.short <= 0 ? '' : '') }, h('span', {}, 'Buyback'), h('span', { class: 'dim tiny' }, `${bb.cost} gold`), h('span', { class: 't', style: 'font-weight:600' }, txt)));
    }
    out.push(h('div', { class: 'card' }, h('h3', {}, g.alive ? 'Buyback' : 'You are dead'), rows));
  }

  const rosh = g.roshan;
  const timers = g.timers.map((t) => { const left = Math.max(0, t.in - el); return h('div', { class: 'timer' + (t.urgent ? ' urgent' : '') , title: t.note }, h('span', {}, t.label), h('span', { class: 'dim tiny' }, `at ${t.at}`), h('span', { class: 't' }, mmss(left))); });
  if (rosh) {
    const txt = rosh.state === 'alive' ? 'alive' : (rosh.left != null ? `${rosh.state === 'respawn_base' ? 'earliest back in' : 'may be back within'} ${mmss(Math.max(0, rosh.left - el))}` : rosh.state);
    timers.push(h('div', { class: 'timer', title: 'Reported by Dota itself, so it follows the current patch rules.' }, h('span', {}, 'Roshan'), h('span', { class: 't', style: 'font-weight:600' }, txt)));
  }
  out.push(h('div', { class: 'card' }, h('h3', {}, 'Timers'), timers, h('p', { class: 'note' }, `Rune and Tormentor times checked against patch ${snap.rules_patch}.`)));

  const phase = (lbl, list) => list.length ? h('div', { class: 'phase' }, h('div', { class: 'lbl' }, lbl), h('div', { class: 'items' }, list.map((i) => h('div', { class: 'pi' + (i.owned ? ' owned' : ''), title: `${i.name} · ${i.cost}g · bought ${i.bought}×` }, itemImg(i.img), h('div', { class: 'bar', style: `width:${Math.round(i.rel * 100)}%` }))))) : null;
  out.push(h('div', { class: 'card' }, h('h3', {}, `What ${g.hero.name} players buy`), phase('Start', g.plan.start), phase('Early', g.plan.early), phase('Mid', g.plan.mid), phase('Late', g.plan.late),
    h('p', { class: 'note' }, 'Bar = how often it is bought compared with the top item of that phase. It shows what players buy, not a proof it wins. Hover for names.')));

  out.push(h('div', { class: 'card' }, h('h3', {}, 'Gold'),
    h('div', { class: 'row' }, h('span', { class: 'dim' }, 'Your net worth'), h('b', { class: 'grow', style: 'text-align:right' }, g.net_worth != null ? g.net_worth.toLocaleString() : '—')),
    h('p', { class: 'note' }, 'Team net-worth difference is not shown: Dota does not give a normal player the enemy team\'s gold or items, so any number here would be a guess.')));
  return out;
}
