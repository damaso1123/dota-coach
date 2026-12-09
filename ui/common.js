// common.js - tiny helpers shared by the overlay and settings pages. No game logic lives in the UI: it only draws what Rust sends.
'use strict';

const CDN = 'https://cdn.cloudflare.steamstatic.com/apps/dota2/images/dota_react/';

// h('div', {class:'x', onclick: fn}, child, 'text', ...) - builds elements with textContent only, so game data can never inject HTML.
function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k.startsWith('on') && typeof v === 'function') el.addEventListener(k.slice(2), v);
    else if (k === 'class') el.className = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const kid of kids.flat()) {
    if (kid == null || kid === false) continue;
    el.append(kid.nodeType ? kid : document.createTextNode(String(kid)));
  }
  return el;
}

const heroImg = (img, cls) => h('img', { class: cls || 'hero', src: img ? `${CDN}heroes/${encodeURIComponent(img)}.png` : '', alt: '', loading: 'lazy' });
const itemImg = (img) => h('img', { class: 'item', src: img ? `${CDN}items/${encodeURIComponent(img)}.png` : '', alt: '', loading: 'lazy' });

// A picture that fails to load (offline, wrong name) just disappears instead of showing a broken icon.
document.addEventListener('error', (e) => { if (e.target && e.target.tagName === 'IMG') e.target.style.visibility = 'hidden'; }, true);

async function post(path, body) {
  const r = await fetch(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body || {}) });
  return r.json().catch(() => ({}));
}

// Live connection to the Rust server (Server-Sent Events). Reconnects by itself.
function connect(onSnap, onState) {
  let es;
  const open = () => {
    es = new EventSource('/events');
    es.onopen = () => onState && onState(true);
    es.onmessage = (m) => { try { onSnap(JSON.parse(m.data)); } catch (_) { /* ignore a bad message */ } };
    es.onerror = () => { onState && onState(false); es.close(); setTimeout(open, 1500); };
  };
  open();
}

function ago(hours) {
  if (hours == null) return 'unknown age';
  if (hours < 1) return 'under 1 h ago';
  if (hours < 48) return `${hours} h ago`;
  return `${Math.floor(hours / 24)} days ago`;
}

function mmss(sec) {
  const s = Math.max(0, Math.round(sec));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

// patch(container, nodes, fresh) - updates the page WITHOUT rebuilding what did not change (so hover, scroll, focus and animations
// are not reset every second). `fresh` ('r' or 'l') means "a new screen": everything slides in from that side with a stagger.
function patch(container, nodes, fresh) {
  const sigs = nodes.map((n) => n.outerHTML);
  const play = (n, i, cls) => {
    n.style.setProperty('--i', i);
    n.classList.add(cls);
    n.addEventListener('animationend', (e) => { if (e.target === n) n.classList.remove(cls); });
  };
  if (fresh) {
    container.replaceChildren(...nodes);
    nodes.forEach((n, i) => { n.dataset.sig = sigs[i]; play(n, i, fresh === 'l' ? 'enter-l' : 'enter-r'); });
    return;
  }
  const old = [...container.children];
  nodes.forEach((n, i) => {
    n.dataset.sig = sigs[i];
    const o = old[i];
    if (!o) { container.append(n); play(n, 0, 'enter-up'); }
    else if (o.dataset.sig !== sigs[i]) o.replaceWith(n);
  });
  old.slice(nodes.length).forEach((o) => o.remove());
}
