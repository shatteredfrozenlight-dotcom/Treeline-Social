// Treeline desktop: the window's logic. Everything private or networked
// happens in the Rust back end; this file draws it and passes clicks along.
'use strict';

// Wear the last theme straight away (see applyTheme), so nothing, the lock
// screen included, flashes in the wrong colours while settings load.
try {
  const t = localStorage.getItem('treeline-theme');
  document.documentElement.dataset.theme = ['autumn', 'winter', 'northern'].includes(t) ? t : 'autumn';
} catch (_) { document.documentElement.dataset.theme = 'autumn'; }

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];

const state = {
  view: 'home',
  filter: '',
  kind: 'story',
  attachments: [],
  thread: null, // {type:'dm'|'group', id, name}
  unreadDm: 0,
  me: null,
  media: new Map(),
  drafts: {},       // unsent text per conversation
  spaceTitle: '',
  spaceRecord: false,
  noteClip: null,   // a recorded voice note waiting to be posted
  playing: null,    // {hash, pos, dur} of the clip playing now
  clipLengths: {},  // hash -> ms, learnt when played
  quoting: null,    // the post being quoted in the composer
  video: null,      // {pct} while a video is being prepared
  openComments: new Set(), // posts whose comments are showing
  commentDrafts: {},       // unsent comment per post
  commentFocus: null,      // the post whose comment box had the cursor
  marketTab: 'all',        // 'all' | 'mine'
  sellPhotos: [],          // photos picked for a new listing (checked by Shield)
  selling: false,          // the sell form is open
  sellApp: null,           // the app being sold (Shield's report), when selling an app
};

// ---------- reactions ----------

const REACTS = [[1, '👍', 'Thumbs up'], [2, '👎', 'Thumbs down'], [3, '🖕', 'Middle finger']];

// 👍 👎 🖕 with counts. Clicking yours again takes it back.
function reactBar(counts, mine, onPick, compact = false) {
  const n = [0, counts.up, counts.down, counts.finger];
  return el('div', { class: 'reacts' + (compact ? ' compact' : '') }, ...REACTS.map(([i, e, label]) =>
    el('button', {
      class: 'react' + (mine === i ? ' on' : '') + (n[i] ? ' has' : ''), type: 'button',
      title: mine === i ? `${label} (yours, click to take it back)` : label, 'aria-label': `${label}: ${n[i]}`, 'aria-pressed': String(mine === i),
      onclick: (ev) => { ev.stopPropagation(); onPick(i); },
    }, el('span', { class: 'e', text: e }), el('span', { class: 'n', text: n[i] ? String(n[i]) : '' }))));
}

async function commentsBlock(target) {
  let list = [];
  try { list = await invoke('post_comments', { id: target }); } catch { /* gone */ }
  const input = el('input', { class: 'field', maxlength: '600', placeholder: 'Write a comment…', 'aria-label': 'Write a comment', 'data-comment-for': target });
  input.value = state.commentDrafts[target] || '';
  input.addEventListener('input', () => { state.commentDrafts[target] = input.value; });
  input.addEventListener('focus', () => { state.commentFocus = target; });
  input.addEventListener('blur', () => { if (state.commentFocus === target) state.commentFocus = null; });
  const send = async () => {
    const text = input.value.trim();
    if (!text) return;
    try {
      await invoke('comment_post', { id: target, text });
      state.commentDrafts[target] = '';
      state.commentFocus = target;
      renderFeed();
    } catch (e) { toast(String(e)); }
  };
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); send(); } });
  return el('div', { class: 'comments' },
    ...(list.length ? list.map((c) => el('div', { class: 'pcomment' },
      avatar(c.author_name, c.author),
      el('div', { class: 'grow' },
        el('div', { class: 'meta' }, nameButton(c.author_name, c.author), badgeRow(c.badges), c.trusted && !c.mine ? mapleBadge() : null, el('span', { class: 'times', text: when(c.sent_at) })),
        el('div', { class: 'ctext', text: c.text }),
        reactBar(c.reactions, c.my_reaction, async (i) => {
          try { await invoke('react_post', { id: c.id, emoji: i }); } catch (e) { toast(String(e)); }
          renderFeed();
        }, true))))
      : [el('div', { class: 'sub', text: 'No comments yet. Be the first.' })]),
    el('div', { class: 'cform' }, input, el('button', { class: 'btn small', type: 'button', text: 'Comment', onclick: send })));
}

// ---------- helpers ----------

function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k === 'text') e.textContent = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? '' : v);
  }
  for (const k of kids.flat()) if (k !== null && k !== undefined && k !== false) e.append(k instanceof Node ? k : document.createTextNode(String(k)));
  return e;
}

const clock = (s) => new Date(s * 1000).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
const day = (s) => {
  const d = new Date(s * 1000), now = new Date();
  return d.toDateString() === now.toDateString() ? '' : d.toLocaleDateString([], { month: 'short', day: 'numeric' }) + ' ';
};
const when = (s) => day(s) + clock(s);
const initials = (name) => (name || '?').replace(/\(you\)/, '').trim().split(/\s+/).map((w) => w[0]).join('').slice(0, 2) || '?';

function toast(text) {
  // Nothing shows over the lock screen (a toast could give away a name or a message).
  if (state.locked) return;
  const t = el('div', { class: 'toast', text });
  $('#toasts').append(t);
  setTimeout(() => t.remove(), 4500);
}

function avatar(name, colorSeed) {
  // Their own picture, if it's on this computer (Shield-checked here).
  const photo = state.photos && colorSeed && state.photos[colorSeed];
  if (photo) {
    const box = el('div', { class: 'avatar photo', 'aria-hidden': 'true' });
    const img = photoBadge(photo, 'avatar-img');
    img.addEventListener('error', () => box.replaceWith(avatarInitials(name, colorSeed)));
    box.append(img);
    return box;
  }
  return avatarInitials(name, colorSeed);
}

function avatarInitials(name, colorSeed) {
  // Five colour pairs per theme (style.css --av0b ... --av4f).
  let h = 0;
  for (const c of colorSeed || name || '') h = (h * 31 + c.charCodeAt(0)) >>> 0;
  const i = h % 5;
  return el('div', { class: 'avatar', style: `background:var(--av${i}b);color:var(--av${i}f)`, 'aria-hidden': 'true', text: initials(String(name || '').split(' ~')[0]) });
}

function svgIcon(path) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('fill', 'none');
  s.setAttribute('stroke', 'currentColor');
  s.setAttribute('stroke-width', '1.8');
  s.setAttribute('aria-hidden', 'true');
  s.innerHTML = path; // static, trusted markup only
  return s;
}

// ---------- navigation ----------

function show(view) {
  state.view = view;
  $$('.nav button[data-view]').forEach((b) => b.classList.toggle('on', b.dataset.view === view));
  $$('.view').forEach((v) => v.classList.toggle('on', v.id === 'view-' + view));
  if (view === 'messages') { state.unreadDm = 0; badge('#dm-badge', 0); }
  if (view === 'people') renderMyWallet(); // not on every refresh: it would undo typing
  refresh();
}

function badge(sel, n) {
  const b = $(sel);
  b.textContent = n;
  b.classList.toggle('show', n > 0);
}

$$('.nav button[data-view]').forEach((b) => b.addEventListener('click', () => show(b.dataset.view)));

// ---------- community alerts ----------

const ALERT_ICON = ['🔥', '🌊', '⚡', '🚧', '🏠', '🧍', '⚠️'];
state.alerts = [];
state.alertKinds = ['Fire', 'Flood', 'Power out', 'Road closed', 'Shelter / help', 'Missing person', 'Other danger'];
invoke('alert_kinds').then((k) => { state.alertKinds = k; }).catch(() => {});
// Banners you closed, per version of the alert (an update shows again).
const dismissedAlerts = (() => {
  try { return new Set(JSON.parse(localStorage.getItem('treeline-dismissed-alerts') || '[]')); } catch (_) { return new Set(); }
})();
const alertVersion = (a) => `${a.id}:${a.at}`;
function dismissAlert(a) {
  dismissedAlerts.add(alertVersion(a));
  try { localStorage.setItem('treeline-dismissed-alerts', JSON.stringify([...dismissedAlerts].slice(-200))); } catch (_) {}
  renderAlertBanner();
}

const agoText = (s) => {
  const m = Math.max(0, Math.round((Date.now() / 1000 - s) / 60));
  if (m < 1) return 'just now';
  if (m < 60) return `${m} min ago`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${h} h ago` : clock(s);
};

function alertMeta(a) {
  const bits = [a.mine ? 'From you' : `From ${a.author}`, agoText(a.at)];
  if (a.confirms) bits.push(`confirmed by ${a.confirms} ${a.confirms === 1 ? 'person' : 'people'} you trust`);
  else if (a.confirms_all) bits.push(`${a.confirms_all} ${a.confirms_all === 1 ? 'person says' : 'people say'} they see it too`);
  if (a.falses_all) bits.push(`${a.falses_all} ${a.falses_all === 1 ? 'says' : 'say'} it's a false alarm`);
  bits.push(`until ${clock(a.expires_at)}`);
  return bits.join(' · ');
}

async function loadAlerts() {
  const list = await invoke('alerts', { withMuted: true }).catch(() => null);
  if (!list) return;
  state.alerts = list;
  badge('#alert-badge', list.filter((a) => a.loud).length);
  renderAlertBanner();
  if (state.view === 'alerts') renderAlertList();
}

function renderAlertBanner() {
  const bar = $('#alert-banner');
  const live = state.alerts.filter((a) => a.loud && !dismissedAlerts.has(alertVersion(a)));
  if (!live.length) {
    bar.hidden = true;
    document.documentElement.style.setProperty('--banner-h', '0px');
    return;
  }
  const a = live[0];
  const more = live.length - 1;
  bar.replaceChildren(
    el('div', { class: 'ab-icon', 'aria-hidden': 'true', text: ALERT_ICON[a.kind] || '⚠️' }),
    el('div', { class: 'ab-body' },
      el('div', { class: 'ab-title', text: `${a.kind_name} · ${a.area}${a.updated ? ' · updated' : ''}` }),
      el('div', { class: 'ab-text', text: a.text }),
      el('div', { class: 'ab-meta', text: alertMeta(a) + (more ? ` · ${more} more alert${more === 1 ? '' : 's'}` : '') })),
    el('div', { class: 'ab-actions' },
      state.view === 'alerts' ? null : el('button', { class: 'solid', text: 'View', onclick: () => show('alerts') }),
      el('button', { text: 'Dismiss', 'aria-label': 'Dismiss this alert banner', onclick: () => dismissAlert(a) })));
  bar.hidden = false;
  document.documentElement.style.setProperty('--banner-h', `${bar.offsetHeight}px`);
}

async function voteAlert(a, says) {
  try {
    await invoke('vote_alert', { id: a.id, says: a.my_vote === (says === 'confirm' ? 1 : 2) ? 'none' : says });
  } catch (e) { toast(String(e)); }
  loadAlerts();
}

function renderAlertList() {
  const box = $('#alert-list');
  if (!state.alerts.length) {
    box.replaceChildren(el('div', { class: 'empty', text: 'No alerts nearby. When someone sends one, it shows here and, if it\u2019s from someone you trust, across the top of every screen.' }));
    return;
  }
  box.replaceChildren(...state.alerts.map((a) => {
    const status = a.all_clear ? el('span', { class: 'atag clear', text: 'ALL CLEAR' })
      : a.loud ? el('span', { class: 'atag trusted', text: a.mine ? 'SENT BY YOU' : a.trusted_author ? 'FROM SOMEONE YOU TRUST' : 'CONFIRMED' })
      : a.falses >= 2 ? el('span', { class: 'atag false', text: 'FLAGGED AS FALSE' })
      : el('span', { class: 'atag unverified', text: 'UNVERIFIED' });
    const actions = [];
    if (a.mine) {
      if (!a.all_clear) {
        actions.push(el('button', { class: 'btn small ghost', text: 'Update', onclick: () => openAlertModal({ update: a }) }));
        actions.push(el('button', { class: 'btn small', text: 'All clear', onclick: () => openAlertModal({ update: a, allClear: true }) }));
      }
    } else if (a.muted) {
      actions.push(el('button', { class: 'btn small ghost', text: `Unmute ${a.author}`, onclick: async () => { await invoke('mute_alerts_from', { author: a.author_id, on: false }).catch((e) => toast(String(e))); loadAlerts(); } }));
    } else {
      actions.push(el('button', { class: 'btn small' + (a.my_vote === 1 ? '' : ' ghost'), text: a.my_vote === 1 ? '✓ You see this too' : 'I see this too', onclick: () => voteAlert(a, 'confirm') }));
      actions.push(el('button', { class: 'btn small ghost', text: a.my_vote === 2 ? '✓ You said false alarm' : 'False alarm', onclick: () => voteAlert(a, 'false') }));
      actions.push(el('button', { class: 'btn small ghost', text: 'Mute sender', onclick: async () => {
        if (!(await askConfirm(`Mute alerts from ${a.author}? You won't see their alerts or banners on this computer.`, 'Mute'))) return;
        await invoke('mute_alerts_from', { author: a.author_id, on: true }).catch((e) => toast(String(e)));
        loadAlerts();
      } }));
    }
    return el('div', { class: 'alert-card' + (a.loud ? ' loud' : '') + (a.all_clear ? ' clear' : '') + (a.muted ? ' muted' : '') },
      el('div', { class: 'ac-top' }, el('span', { 'aria-hidden': 'true', text: ALERT_ICON[a.kind] || '⚠️' }), el('span', { class: 'ac-kind', text: a.kind_name }), el('span', { class: 'ac-area', text: a.area }), status),
      el('div', { class: 'ac-text', text: a.text }),
      el('div', { class: 'ac-meta', text: alertMeta(a) + (a.muted ? ' · muted' : '') }),
      actions.length ? el('div', { class: 'ac-actions' }, ...actions) : null);
  }));
}

// The form: a new alert, an update, or the all-clear.
state.alertForm = null;
function openAlertModal(mode = {}) {
  state.alertForm = { kind: mode.update ? mode.update.kind : -1, update: mode.update || null, allClear: !!mode.allClear };
  $('#am-title').textContent = mode.allClear ? 'Call the all-clear' : mode.update ? 'Update your alert' : 'Send a community alert';
  $('#am-area').value = mode.update ? mode.update.area : '';
  $('#am-text').value = mode.allClear ? 'All clear: the danger has passed.' : mode.update ? mode.update.text : '';
  $('#am-hours-row').hidden = !!mode.allClear;
  $('#am-send').textContent = mode.allClear ? 'Send the all-clear' : mode.update ? 'Send the update' : 'Send alert';
  $('#am-msg').textContent = '';
  renderAlertKinds();
  updateAlertCount();
  $('#alert-modal').classList.add('on');
  (mode.update ? $('#am-text') : $('#am-area')).focus();
}
function renderAlertKinds() {
  const f = state.alertForm;
  $('#am-kinds').replaceChildren(...state.alertKinds.map((k, i) => el('button', {
    type: 'button', role: 'radio', 'aria-checked': String(f.kind === i), class: f.kind === i ? 'on' : '',
    disabled: !!f.update, text: `${ALERT_ICON[i] || ''} ${k}`,
    onclick: () => { f.kind = i; renderAlertKinds(); },
  })));
}
function updateAlertCount() { $('#am-count').textContent = `${[...$('#am-text').value].length} / 280`; }
$('#am-text').addEventListener('input', updateAlertCount);
$('#alert-open').addEventListener('click', () => openAlertModal());
$('#am-cancel').addEventListener('click', () => $('#alert-modal').classList.remove('on'));
$('#am-send').addEventListener('click', async () => {
  const f = state.alertForm;
  const msg = $('#am-msg');
  if (f.kind < 0) { msg.textContent = 'Pick what kind of alert it is.'; return; }
  const btn = $('#am-send');
  const label = btn.textContent;
  btn.disabled = true;
  btn.textContent = 'Working… a few seconds';
  msg.textContent = '';
  try {
    await invoke('send_alert', {
      kind: f.kind, area: $('#am-area').value, text: $('#am-text').value,
      hours: Number($('#am-hours').value), updateOf: f.update ? f.update.id : null, allClear: f.allClear,
    });
    $('#alert-modal').classList.remove('on');
    toast(f.allClear ? 'All-clear sent. It replaces your alert everywhere it reached.' : f.update ? 'Update sent.' : 'Alert sent. It goes first to everyone nearby.');
    loadAlerts();
  } catch (e) {
    msg.textContent = String(e);
  } finally {
    btn.disabled = false;
    btn.textContent = label;
  }
});

// ---------- home ----------

$$('[data-filter]').forEach((b) => b.addEventListener('click', () => {
  state.filter = b.dataset.filter;
  $$('[data-filter]').forEach((x) => x.classList.toggle('on', x === b));
  renderFeed();
}));
$('#only-met').addEventListener('change', renderFeed);

$$('[data-kind]').forEach((b) => b.addEventListener('click', () => {
  state.kind = b.dataset.kind;
  $$('[data-kind]').forEach((x) => x.classList.toggle('on', x === b));
  $('#post-title').hidden = state.kind !== 'article';
  $('#post-text').placeholder = state.kind === 'voice' ? 'Say what it’s about (optional)' : state.kind === 'article' ? 'Write your article…' : 'Share a story, a photo, a thought…';
  if (state.kind !== 'story' && state.quoting) { state.quoting = null; renderQuoting(); }
  renderRecorder();
  updateCount();
}));

// ---------- voice notes ----------

const mmss = (ms) => { const s = Math.round(ms / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };
let noteTimer = null;

function meter(level) {
  return el('span', { class: 'meter', 'aria-hidden': 'true' }, el('span', { style: `width:${Math.max(2, level)}%` }));
}

function renderRecorder(status) {
  const box = $('#recorder');
  box.hidden = state.kind !== 'voice';
  if (box.hidden) return;
  if (status && status.recording) {
    // Update in place: rebuilding the buttons every tick made clicks on
    // Stop / Cancel get lost (the button was replaced mid-click).
    if (box.dataset.mode === 'rec') {
      box.querySelector('.rectime').textContent = `Recording ${mmss(status.ms)}`;
      box.querySelector('.meter > span').style.width = `${Math.max(2, status.level)}%`;
      box.querySelector('.reclimit').textContent = status.full ? 'That’s the 3-minute limit.' : 'up to 3:00';
      return;
    }
    box.dataset.mode = 'rec';
    box.replaceChildren(
      el('span', { class: 'recdot', 'aria-hidden': 'true' }),
      el('strong', { class: 'rectime', text: `Recording ${mmss(status.ms)}` }),
      meter(status.level),
      el('span', { class: 'sub reclimit', text: status.full ? 'That’s the 3-minute limit.' : 'up to 3:00' }),
      el('span', { style: 'margin-left:auto;display:flex;gap:8px' },
        el('button', { class: 'btn ghost small', text: 'Cancel', onclick: cancelNote }),
        el('button', { class: 'btn small', text: '■ Stop', onclick: stopNote })));
    return;
  }
  box.dataset.mode = '';
  if (state.noteClip) {
    const c = state.noteClip;
    box.replaceChildren(clipPlayer(c, true),
      el('span', { class: 'sub', text: `Voice note · ${mmss(c.duration_ms)} · ✓ Shield` }),
      el('span', { style: 'margin-left:auto;display:flex;gap:8px' },
        el('button', { class: 'btn ghost small', text: 'Delete', onclick: () => { state.noteClip = null; renderRecorder(); } }),
        el('button', { class: 'btn ghost small', text: 'Re-record', onclick: startNote })));
  } else {
    box.replaceChildren(
      el('button', { class: 'btn maple', text: '● Record a voice note', onclick: startNote }),
      el('span', { class: 'sub', text: 'Up to 3 minutes. Nothing is sent until you post.' }));
  }
}

async function startNote() {
  try { await invoke('note_start'); } catch (e) { notice('bad', String(e)); return; }
  state.noteClip = null;
  clearInterval(noteTimer);
  state.noteBusy = false;
  noteTimer = setInterval(async () => {
    const s = await invoke('note_status').catch(() => null);
    if (state.noteBusy) return; // Stop or Cancel already pressed
    if (!s || !s.recording) { clearInterval(noteTimer); renderRecorder(); return; }
    renderRecorder(s);
  }, 120);
}

async function stopNote() {
  if (state.noteBusy) return;
  state.noteBusy = true;
  clearInterval(noteTimer);
  const box = $('#recorder');
  box.dataset.mode = '';
  box.replaceChildren(el('span', { class: 'sub', text: 'Checking the voice note with Shield…' }));
  try {
    const m = await invoke('note_stop');
    state.noteClip = m;
    if (m.silent) notice('bad', 'The microphone only picked up silence. Check it isn’t muted, then re-record.');
    else notice('good', 'Voice note ready. Checked by Shield.');
  } catch (e) { notice('bad', String(e)); }
  renderRecorder();
}

async function cancelNote() {
  if (state.noteBusy) return;
  state.noteBusy = true;
  clearInterval(noteTimer);
  await invoke('note_cancel').catch(() => {});
  renderRecorder();
}

// ---------- playing voice clips (through the app, not the web view) ----------

let playTimer = null;

function clipPlayer(m, compact) {
  const on = state.playing && state.playing.hash === m.hash;
  // Decide at click time, so the button never needs replacing while playing.
  const toggle = () => (state.playing && state.playing.hash === m.hash ? stopClip() : playClip(m.hash));
  return el('div', { class: 'player' + (compact ? ' compact' : ''), 'data-clip': m.hash, 'data-len': m.duration_ms || '' },
    el('button', { class: 'playbtn', 'aria-label': on ? 'Stop' : 'Play voice clip', text: on ? '■' : '▶', onclick: toggle }),
    el('span', { class: 'track' }, el('span', { class: 'fill', style: `width:${on && state.playing.dur ? (100 * state.playing.pos) / state.playing.dur : 0}%` })),
    el('span', { class: 'time', text: on ? `${mmss(state.playing.pos)} / ${mmss(state.playing.dur)}` : m.duration_ms ? mmss(m.duration_ms) : 'Voice' }));
}

// Updates every player in place (replacing them mid-click lost the click).
function refreshPlayers() {
  $$('[data-clip]').forEach((p) => {
    const hash = p.dataset.clip;
    const on = state.playing && state.playing.hash === hash;
    const len = state.clipLengths[hash] || Number(p.dataset.len) || 0;
    // Only touch what changed: WebKit drops a click if the text inside the
    // pressed button is replaced, even with the same text.
    const setText = (node, t) => { if (node.textContent !== t) node.textContent = t; };
    const btn = p.querySelector('.playbtn');
    setText(btn, on ? '■' : '▶');
    btn.setAttribute('aria-label', on ? 'Stop' : 'Play voice clip');
    p.querySelector('.fill').style.width = `${on && state.playing.dur ? (100 * state.playing.pos) / state.playing.dur : 0}%`;
    setText(p.querySelector('.time'), on ? `${mmss(state.playing.pos)} / ${mmss(state.playing.dur)}` : len ? mmss(len) : 'Voice');
  });
}

async function playClip(hash) {
  try {
    const r = await invoke('play_media', { hash });
    state.playing = { hash, pos: 0, dur: r.dur_ms };
    state.clipLengths[hash] = r.dur_ms;
  } catch (e) { toast(String(e)); return; }
  refreshPlayers();
  clearInterval(playTimer);
  playTimer = setInterval(async () => {
    const p = await invoke('playback').catch(() => null);
    if (!p || !state.playing || p.hash !== state.playing.hash) { state.playing = null; clearInterval(playTimer); refreshPlayers(); return; }
    state.playing.pos = p.pos_ms;
    refreshPlayers();
  }, 200);
}

async function stopClip() {
  await invoke('stop_playback').catch(() => {});
  state.playing = null;
  clearInterval(playTimer);
  refreshPlayers();
}

function limitFor(kind) { return kind === 'article' ? 20000 : kind === 'voice' ? 280 : 600; }
function updateCount() {
  const n = [...$('#post-text').value].length, max = limitFor(state.kind);
  $('#count').textContent = `${n} / ${max}`;
  $('#count').style.color = n > max ? 'var(--maple-text)' : '';
}
$('#post-text').addEventListener('input', updateCount);

function notice(kind, text) {
  const box = $('#compose-notice');
  box.replaceChildren(el('div', { class: `notice ${kind}`, text }));
  setTimeout(() => { if (box.firstChild && box.firstChild.textContent === text) box.replaceChildren(); }, 7000);
}

$('#attach').addEventListener('click', async () => {
  try {
    const m = await invoke('attach_file');
    if (!m) return;
    if (m && m.preparing) {
      state.video = { pct: 0 };
      renderAttachments();
      notice('good', 'Shrinking and rebuilding the video on this computer. Nothing is sent until you post.');
      return;
    }
    state.attachments.push(m);
    renderAttachments();
    notice('good', `Checked by Shield: ${m.name} is clean${m.kind === 'image' ? ', location and camera data removed' : ''}.`);
  } catch (e) {
    notice('bad', `Not attached. ${e}`);
  }
});

const sizeText = (b) => (b >= 1048576 ? `${(b / 1048576).toFixed(1)} MB` : `${(b / 1024).toFixed(0)} KB`);

function renderAttachments() {
  const chips = state.attachments.map((m, i) =>
    el('div', { class: 'att' },
      el('span', { class: 'ok', text: '✓ Shield' }),
      el('span', { text: m.kind === 'video' ? `🎬 Video · ${mmss(m.duration_ms || 0)} · ${sizeText(m.size)}` : `${m.name} · ${sizeText(m.size)}` }),
      el('button', { 'aria-label': `Remove ${m.name}`, text: '✕', onclick: () => { state.attachments.splice(i, 1); renderAttachments(); } })));
  if (state.video) {
    chips.push(el('div', { class: 'att preparing' },
      el('span', { text: `🎬 Preparing video… ${state.video.pct}%` }),
      el('span', { class: 'meter' }, el('span', { style: `width:${state.video.pct}%` })),
      el('button', { 'aria-label': 'Cancel the video', text: '✕', onclick: async () => { await invoke('cancel_video').catch(() => {}); state.video = null; renderAttachments(); } })));
  }
  $('#attachments').replaceChildren(...chips);
}

$('#post').addEventListener('click', async () => {
  const text = $('#post-text').value.trim();
  const title = $('#post-title').value.trim();
  if (state.video) { notice('bad', `The video is still being prepared (${state.video.pct}%). Post when it's ready.`); return; }
  if (state.kind === 'voice' && !state.noteClip) { notice('bad', 'Record a voice note first.'); return; }
  if (!text && !state.attachments.length && !state.noteClip && !state.quoting) return;
  $('#post').disabled = true;
  try {
    const hashes = state.attachments.map((a) => a.hash);
    if (state.kind === 'voice' && state.noteClip) hashes.unshift(state.noteClip.hash);
    await invoke('publish', { kind: state.kind, text, title: state.kind === 'article' ? title : null, attachments: hashes, quote: state.quoting ? state.quoting.id : null });
    state.quoting = null;
    renderQuoting();
    $('#post-text').placeholder = state.kind === 'voice' ? 'Say what it’s about (optional)' : 'Share a story, a photo, a thought…';
    if (state.kind === 'voice') { state.clipLengths[state.noteClip.hash] = state.noteClip.duration_ms; state.noteClip = null; renderRecorder(); }
    $('#post-text').value = '';
    $('#post-title').value = '';
    state.attachments = [];
    renderAttachments();
    updateCount();
    renderFeed();
  } catch (e) {
    notice('bad', `Not posted: ${e}`);
  } finally {
    $('#post').disabled = false;
    refreshPostStatus();
  }
});
refreshPostStatus();

// Videos load when you press play, straight from the app (Shield-checked on
// this computer, never from the web). The same player is kept across feed
// refreshes so playback carries on.
const videoEls = new Map();
function videoEl(m) {
  if (videoEls.has(m.hash)) return videoEls.get(m.hash);
  const box = el('div', { class: 'videobox' });
  const start = async () => {
    box.replaceChildren(el('div', { class: 'pending', text: 'Loading video…' }));
    try {
      const buf = await invoke('video_bytes', { hash: m.hash });
      const url = URL.createObjectURL(new Blob([buf], { type: 'video/mp4' }));
      const v = el('video', { class: 'video', controls: true, playsinline: true, preload: 'auto', src: url });
      // Linux's web engine gets stuck at the end of a finished video: press
      // play again and it jumps straight back to the end. Reloading it the
      // moment it finishes puts it back at the start, ready to play again.
      v.addEventListener('ended', () => {
        jumpedTo = null;
        v.src = url;
        v.load();
      });
      // On some Linux systems the engine's player also gets stuck after you
      // jump back or forward: the time stays put and play does nothing. A
      // freshly loaded player starts fine at any spot, so if it hasn't moved
      // after a jump, it's reloaded starting right where you jumped to.
      let jumpedTo = null;
      let rescues = 0; // never more than twice in a row, so it can't loop
      const restartAt = (t, play) => {
        jumpedTo = null;
        if (rescues >= 2) return;
        rescues++;
        v.src = `${url}#t=${Math.max(0, t).toFixed(2)}`;
        v.load();
        if (play) v.play().catch(() => {});
      };
      v.addEventListener('seeking', () => {
        const at = v.currentTime;
        jumpedTo = at;
        // A jump that never finishes.
        setTimeout(() => { if (v.seeking && jumpedTo === at) restartAt(at, !v.paused); }, 2000);
      });
      v.addEventListener('timeupdate', () => {
        // Moving again after the jump: all is well.
        if (jumpedTo != null && !v.paused && Math.abs(v.currentTime - jumpedTo) > 0.25) { jumpedTo = null; rescues = 0; }
      });
      v.addEventListener('play', () => {
        const at = jumpedTo;
        if (at == null) return;
        // Pressed play after a jump: it should be moving within a moment.
        setTimeout(() => { if (jumpedTo === at && !v.paused && !v.ended) restartAt(at, true); }, 2500);
      });
      box.replaceChildren(v);
      v.play().catch(() => {});
    } catch (e) {
      box.replaceChildren(el('div', { class: 'pending', text: String(e) }));
    }
  };
  box.append(el('button', { class: 'videoplay', 'aria-label': 'Play video', onclick: start },
    el('span', { class: 'big', text: '▶' }), el('span', { text: `Video · ${mmss(m.duration_ms || 0)} · ${sizeText(m.size)}` })));
  videoEls.set(m.hash, box);
  return box;
}

async function mediaEl(m, ready, waitingText) {
  if (!ready) return el('div', { class: 'pending', text: `${m.kind === 'image' ? 'Photo' : m.kind === 'audio' ? 'Voice clip' : m.kind === 'video' ? `Video (${mmss(m.duration_ms || 0)}, ${sizeText(m.size)})` : 'File'} on its way: ${waitingText || 'it arrives when a Wi-Fi link to someone who has it comes up.'}` });
  if (m.kind === 'audio') return clipPlayer({ hash: m.hash, duration_ms: state.clipLengths[m.hash] || m.duration_ms });
  if (m.kind === 'video') return videoEl(m);
  if (m.kind === 'image') {
    let url = state.media.get(m.hash);
    if (!url) {
      try { url = await invoke('media_data', { hash: m.hash }); state.media.set(m.hash, url); } catch (e) { return el('div', { class: 'pending', text: String(e) }); }
    }
    return el('img', { src: url, alt: m.name || 'Photo' });
  }
  return el('div', { class: 'filechip' },
    el('span', { text: '📄' }),
    el('span', { style: 'flex:1', text: `${m.name || 'file'} · ${(m.size / 1024).toFixed(0)} KB` }),
    el('button', { class: 'btn small ghost', text: 'Save', onclick: async () => {
      invoke('save_media', { hash: m.hash, name: m.name || 'file' }).then((ok) => { if (ok) toast('Saved (checked by Shield on this device).'); }).catch((e) => toast(String(e)));
    } }));
}

// A post shown inside a quote or repost.
async function quoteCard(q, big) {
  if (q.hidden) return el('div', { class: 'qcard muted', text: 'From someone you’ve hidden.' });
  const media = await Promise.all(q.media.map((m, i) => mediaEl(m, q.media_ready[i])));
  const text = !big && q.kind === 'article' && q.text.length > 320 ? q.text.slice(0, 320).trimEnd() + '…' : q.text;
  return el('div', { class: 'qcard' + (big ? ' big' : '') },
    el('div', { class: 'meta' }, avatar(q.author_name, q.author), nameButton(q.author_name, q.author), badgeRow(q.badges), el('span', { class: 'times', text: `Sent ${when(q.sent_at)}` })),
    q.kind === 'article' ? el('span', { class: 'kicker', text: 'ARTICLE' }) : null,
    q.kind === 'voice' ? el('span', { class: 'kicker', text: 'VOICE' }) : null,
    q.title ? el('h2', { class: 'title', text: q.title }) : null,
    text ? el('p', { class: 'text', text }) : null,
    media.length ? el('div', { class: 'media' }, ...media) : null,
    q.quoted ? el('div', { class: 'qline', text: q.quoted.hidden ? 'Quoting someone you’ve hidden' : `Quoting ${q.quoted.author_name}: ${q.quoted.title || q.quoted.text}`.slice(0, 140) }) : null);
}

const MAPLE_PATH = 'M12 2l1.6 4.2 3-1.5-.8 4.3 3.6-1.2-1.6 3.6 3.2 1.1-4.6 3.4.9 2.3-4.3-.8V22h-2v-5.6l-4.3.8.9-2.3L2.8 11.5 6 10.4 4.4 6.8 8 8l-.8-4.3 3 1.5Z';
function mapleBadge() {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('class', 'maple-badge');
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', 'Vouched for');
  const t = document.createElementNS(ns, 'title');
  t.textContent = 'Met in person, or vouched for by someone you trust';
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', MAPLE_PATH);
  svg.append(t, path);
  return svg;
}

// "Walked here": how a post reached this device.
function trailLine(p) {
  if (p.mine) return null;
  const via = p.via ? ` over ${p.via}` : '';
  const what = p.hops === 0
    ? el('span', {}, el('strong', { text: 'Straight from them' }), via)
    : el('span', {}, el('strong', { text: 'Walked here' }), ` · passed through ${p.hops} ${p.hops === 1 ? 'person' : 'people'}`, p.via ? ` · last hop${via}` : '');
  return el('div', { class: 'trail' }, footprints(), what);
}

function footprints() {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '3 5 18 16');
  svg.setAttribute('aria-hidden', 'true');
  for (const d of ['M7 20c-1.5 0-2.5-1.2-2.3-3l.6-4c.2-1.4 1.5-2 2.6-1.4 1 .5 1.4 1.7 1.2 3l-.6 3.6C8.3 19.3 7.8 20 7 20Z', 'M16 14c-1.4 0-2.3-1.1-2.1-2.8l.5-3.7c.2-1.3 1.4-1.9 2.4-1.3.9.5 1.3 1.6 1.1 2.8l-.5 3.4c-.2 1-.7 1.6-1.4 1.6Z']) {
    const path = document.createElementNS(ns, 'path');
    path.setAttribute('d', d);
    svg.append(path);
  }
  return svg;
}

function actions(p, target) {
  // target: the post a repost or quote points at (the original, for reposts).
  const open = state.openComments.has(p.target);
  return el('div', { class: 'actions' },
    reactBar(p.reactions, p.my_reaction, async (i) => {
      try { await invoke('react_post', { id: p.target, emoji: i }); } catch (e) { toast(String(e)); }
      renderFeed();
    }),
    el('button', { class: 'act' + (open ? ' on' : ''), title: open ? 'Hide comments' : 'Comments', 'aria-expanded': String(open), onclick: () => {
      if (open) state.openComments.delete(p.target); else { state.openComments.add(p.target); state.commentFocus = p.target; }
      renderFeed();
    } }, '💬 ', el('span', { text: p.comments ? String(p.comments) : 'Comment' })),
    el('button', { class: 'act' + (p.reposted_by_me ? ' on' : ''), title: p.reposted_by_me ? 'You reposted this' : 'Repost: pass it on unchanged', disabled: target.hidden, onclick: async () => {
      if (p.reposted_by_me) { toast('You’ve already reposted this.'); return; }
      try { await invoke('repost', { id: target.id }); toast('Reposted.'); } catch (e) { toast(String(e)); }
      refreshPostStatus(); renderFeed();
    } }, '🔁 ', el('span', { text: p.reposts ? String(p.reposts) : 'Repost' })),
    el('button', { class: 'act', title: 'Quote: add your words on top', disabled: target.hidden, onclick: () => startQuote(target) }, '❝ ', el('span', { text: p.quotes ? String(p.quotes) : 'Quote' })));
}

async function renderFeed() {
  let items;
  try { items = await invoke('feed', { includeUnvouched: !$('#only-met').checked, kind: state.filter || null }); } catch (e) { return; }
  const feed = $('#feed');
  if (!items.length) {
    feed.replaceChildren(el('div', { class: 'empty' }, el('strong', { text: 'Quiet out here' }), 'Posts from people nearby show up as their phones and computers come into range. Write the first one.'));
    return;
  }
  const hideBtn = (id, name) => el('button', { class: 'hide-btn', title: 'Hide this person on this computer (spam or bots). Undo on the People tab.', text: 'Hide', onclick: async () => {
    try { await invoke('hide_person', { id }); toast(`Hidden ${name}. Undo on the People tab.`); renderFeed(); } catch (e) { toast(String(e)); }
  } });
  const nodes = await Promise.all(items.map(async (p) => {
    const times = p.mine ? `Sent ${when(p.sent_at)}` : `Sent ${when(p.sent_at)} · Received ${clock(p.received_at)}`;
    if (p.kind === 'repost' && p.quoted) {
      // "Juniper reposted" over the original.
      const o = p.quoted;
      return el('article', { class: 'post repost' },
        el('div', { class: 'rehead' }, el('span', { text: '🔁' }), el('span', { text: `${p.mine ? 'You' : p.author_name} reposted · ${times}` }), !p.mine ? hideBtn(p.author, p.author_name) : null),
        el('div', { class: 'body' }, await quoteCard(o, true), actions(p, o),
          state.openComments.has(p.target) ? await commentsBlock(p.target) : null));
    }
    const media = await Promise.all(p.media.map((m, i) => mediaEl(m, p.media_ready[i])));
    const av = avatar(p.author_name, p.author);
    av.classList.add('clickable');
    av.addEventListener('click', () => openProfile(p.author));
    return el('article', { class: 'post' },
      av,
      el('div', { class: 'body' },
        el('div', { class: 'meta' },
          nameButton(p.author_name, p.author),
          badgeRow(p.badges),
          p.trusted && !p.mine ? mapleBadge() : null,
          el('span', { class: 'times', text: times }),
          !p.mine ? hideBtn(p.author, p.author_name) : null),
        p.kind === 'article' ? el('span', { class: 'kicker', text: 'ARTICLE' }) : null,
        p.kind === 'voice' ? el('span', { class: 'kicker', text: 'VOICE' }) : null,
        p.title ? el('h2', { class: 'title', text: p.title }) : null,
        p.text ? el('p', { class: 'text', text: p.text }) : null,
        media.length ? el('div', { class: 'media' }, ...media) : null,
        p.quoted ? await quoteCard(p.quoted, false) : null,
        trailLine(p),
        actions(p, p),
        state.openComments.has(p.target) ? await commentsBlock(p.target) : null));
  }));
  feed.replaceChildren(...nodes);
  // Keep the cursor in the comment box you were typing in.
  if (state.commentFocus) {
    const box = feed.querySelector(`[data-comment-for="${state.commentFocus}"]`);
    if (box) { box.focus(); box.setSelectionRange(box.value.length, box.value.length); }
  }
}

// ---------- badges & profiles ----------

// Badges people pick for their name (Material icons, Apache-2.0). Ids match
// treeline_core::profile::BADGES; unknown ids from newer versions are skipped.
const BADGES = {
  pine: ['Pine', 'M17 12h2L12 2 5.05 12H7l-3.9 6h6.92v4h3.96v-4H21z'],
  forest: ['Forest', 'M16 12 9 2 2 12h1.86L0 18h7v4h4v-4h7l-3.86-6z M20.14 12H22L15 2l-2.39 3.41L17.92 13h-1.95l3.22 5H24zM13 19h4v3h-4z'],
  mountain: ['Mountains', 'm14 6-3.75 5 2.85 3.8-1.6 1.2C9.81 13.75 7 10 7 10l-6 8h22L14 6z'],
  snow: ['Snowflake', 'M22 11h-4.17l3.24-3.24-1.41-1.42L15 11h-2V9l4.66-4.66-1.42-1.41L13 6.17V2h-2v4.17L7.76 2.93 6.34 4.34 11 9v2H9L4.34 6.34 2.93 7.76 6.17 11H2v2h4.17l-3.24 3.24 1.41 1.42L9 13h2v2l-4.66 4.66 1.42 1.41L11 17.83V22h2v-4.17l3.24 3.24 1.42-1.41L13 15v-2h2l4.66 4.66 1.41-1.42L17.83 13H22z'],
  fire: ['Campfire', 'm12 12.9-2.13 2.09c-.56.56-.87 1.29-.87 2.07C9 18.68 10.35 20 12 20s3-1.32 3-2.94c0-.78-.31-1.52-.87-2.07L12 12.9z m16 6-.44.55C14.38 8.02 12 7.19 12 5.3V2S4 6 4 13c0 2.92 1.56 5.47 3.89 6.86-.56-.79-.89-1.76-.89-2.8 0-1.32.52-2.56 1.47-3.5L12 10.1l3.53 3.47c.95.93 1.47 2.17 1.47 3.5 0 1.02-.31 1.96-.85 2.75 1.89-1.15 3.29-3.06 3.71-5.3.66-3.55-1.07-6.9-3.86-8.52z'],
  cabin: ['Cabin', 'M10 1c0 1.66-1.34 3-3 3-.55 0-1 .45-1 1H4c0-1.66 1.34-3 3-3 .55 0 1-.45 1-1h2zm2 2L6 7.58V6H4v3.11L1 11.4l1.21 1.59L4 11.62V21h16v-9.38l1.79 1.36L23 11.4 12 3zm1.94 4h-3.89L12 5.52 13.94 7zm-6.5 2h9.12L18 10.1v.9H6v-.9L7.44 9zM18 13v2H6v-2h12zM6 19v-2h12v2H6z'],
  hike: ['Hiking', 'M13.5 5.5c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zm4 5.28c-1.23-.37-2.22-1.17-2.8-2.18l-1-1.6c-.41-.65-1.11-1-1.84-1-.78 0-1.59.5-1.78 1.44S7 23 7 23h2.1l1.8-8 2.1 2v6h2v-7.5l-2.1-2 .6-3c1 1.15 2.41 2.01 4 2.34V23H19V9h-1.5v1.78zM7.43 13.13l-2.12-.41a.999.999 0 0 1-.79-1.17l.76-3.93a2 2 0 0 1 2.34-1.58l1.16.23-1.35 6.86z'],
  kayak: ['Kayak', 'M21 23c-1.03 0-2.06-.25-3-.75-1.89 1-4.11 1-6 0-1.89 1-4.11 1-6 0-.95.5-1.97.75-3 .75H2v-2h1c1.04 0 2.08-.35 3-1 1.83 1.3 4.17 1.3 6 0 1.83 1.3 4.17 1.3 6 0 .91.65 1.96 1 3 1h1v2h-1zM12 5.5c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm12 12s-1.52.71-3.93 1.37c-.82-.23-1.53-.75-2.07-1.37-.73.84-1.8 1.5-3 1.5s-2.27-.66-3-1.5c-.73.84-1.8 1.5-3 1.5s-2.27-.66-3-1.5c-.54.61-1.25 1.13-2.07 1.37C1.52 18.21 0 17.5 0 17.5s2.93-1.36 7.13-2.08l1.35-4.17c.31-.95 1.32-1.47 2.27-1.16.09.03.19.07.27.11l2.47 1.3 2.84-1.5 1.65-3.71-.51-1.32L18.8 2 22 3.43 20.67 6.4l-1.31.5-3.72 8.34c4.85.63 8.36 2.26 8.36 2.26zm-8.98-4.54-1.52.8-1.75-.92-.71 2.17c.32 0 .64-.01.96-.01.71 0 1.4.03 2.07.08l.95-2.12z'],
  row: ['Rowing', 'M8.5 14.5 4 19l1.5 1.5L9 17h2l-2.5-2.5zM15 1c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm6 20.01L18 24l-2.99-3.01V19.5l-7.1-7.09c-.31.05-.61.07-.91.07v-2.16c1.66.03 3.61-.87 4.67-2.04l1.4-1.55c.35-.39.99-.73 1.65-.73h.03C15.99 6.01 17 7.02 17 8.26v5.75c0 .84-.35 1.61-.92 2.16l-3.58-3.58v-2.27c-.63.52-1.43 1.02-2.29 1.39L16.5 18H18l3 3.01z'],
  sail: ['Sailing', 'M11 13.5V2L3 13.5h8zm10 0C21 6.5 14.5 1 12.5 1c0 0 1 3 1 6.5s-1 6-1 6H21zm1 1.5H2a6.233 6.233 0 0 0 2.33 3.73c.65-.27 1.22-.72 1.67-1.23.73.84 1.8 1.5 3 1.5s2.27-.66 3-1.5c.73.84 1.8 1.5 3 1.5s2.26-.66 3-1.5c.45.51 1.02.96 1.67 1.23 1.17-.89 2.02-2.2 2.33-3.73zm0 8v-2h-1c-1.04 0-2.08-.35-3-1-1.83 1.3-4.17 1.3-6 0-1.83 1.3-4.17 1.3-6 0-.91.65-1.96 1-3 1H2v2h1c1.03 0 2.05-.25 3-.75 1.89 1 4.11 1 6 0 1.89 1 4.11 1 6 0 .95.5 1.97.75 3 .75h1z'],
  fish: ['Fishing', 'M19 9c0-1.3-.84-2.4-2-2.82V2h-2v4.18C13.84 6.6 13 7.7 13 9s.84 2.4 2 2.82V15c0 2.21-1.79 4-4 4s-4-1.79-4-4v-1h3L5 9v6c0 3.31 2.69 6 6 6s6-2.69 6-6v-3.18c1.16-.42 2-1.52 2-2.82zm-3 1c-.55 0-1-.45-1-1s.45-1 1-1 1 .45 1 1-.45 1-1 1z'],
  ski: ['Skiing', 'M18.5 4.5c0 1.1-.9 2-2 2s-2-.9-2-2 .9-2 2-2 2 .9 2 2zm-2.72 16.4.76.27a5.933 5.933 0 0 0 4.34-.17L22 22.13c-1.05.55-2.24.87-3.5.87-.86 0-1.68-.14-2.45-.41L2 17.47l.5-1.41 6.9 2.51 1.72-4.44-3.57-3.73c-.89-.94-.67-2.47.45-3.12l3.48-2.01c1.1-.64 2.52-.1 2.91 1.11l.33 1.08a5.017 5.017 0 0 0 2.83 3.14l.52-1.6 1.43.46-1.12 3.45A7.029 7.029 0 0 1 13 8.59l-2.53 1.45 3.03 3.46-2.22 5.76 3.09 1.12 2.1-6.44c.46.18.94.31 1.44.41l-2.13 6.55z'],
  board: ['Snowboard', 'M14 3c0-1.1.9-2 2-2s2 .9 2 2-.9 2-2 2-2-.9-2-2zm7.4 17.09a.748.748 0 0 0-.64.17c-.69.6-1.64.88-2.6.67L17 20.69l-1-6.19-3.32-2.67 1.8-2.89A6.507 6.507 0 0 0 20 12v-2c-1.85 0-3.44-1.12-4.13-2.72l-.52-1.21C15.16 5.64 14.61 5 13.7 5H8L5.5 9l1.7 1.06L9.1 7h2.35l-2.51 3.99c-.28.45-.37 1-.25 1.52L9.5 16 6 18.35l-.47-.1c-.96-.2-1.71-.85-2.1-1.67a.744.744 0 0 0-.51-.42c-.43-.09-.82.2-.9.58-.04.14-.02.31.05.46.58 1.24 1.71 2.2 3.15 2.51l12.63 2.69c1.44.31 2.86-.11 3.9-1.01.13-.11.21-.26.24-.41.07-.38-.16-.8-.59-.89zM8.73 18.93l3.02-2.03-.44-3.32 2.84 2.02.75 4.64-6.17-1.31z'],
  hockey: ['Hockey', 'M2 17v3h2v-4H3c-.55 0-1 .45-1 1zm7-1H5v4l4.69-.01c.38 0 .72-.21.89-.55l.87-1.9-1.59-3.48L9 16zm12.71.29A.997.997 0 0 0 21 16h-1v4h2v-3c0-.28-.11-.53-.29-.71zm-8.11-3.45L17.65 4H14.3l-1.76 3.97-.49 1.1-.05.14L9.7 4H6.35l4.05 8.84 1.52 3.32.08.18 1.42 3.1c.17.34.51.55.89.55L19 20v-4h-4l-1.4-3.16z'],
  bike: ['Cycling', 'M15.5 5.5c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zM5 12c-2.8 0-5 2.2-5 5s2.2 5 5 5 5-2.2 5-5-2.2-5-5-5zm0 8.5c-1.9 0-3.5-1.6-3.5-3.5s1.6-3.5 3.5-3.5 3.5 1.6 3.5 3.5-1.6 3.5-3.5 3.5zm5.8-10 2.4-2.4.8.8c1.3 1.3 3 2.1 5.1 2.1V9c-1.5 0-2.7-.6-3.6-1.5l-1.9-1.9c-.5-.4-1-.6-1.6-.6s-1.1.2-1.4.6L7.8 8.4c-.4.4-.6.9-.6 1.4 0 .6.2 1.1.6 1.4L11 14v5h2v-6.2l-2.2-2.3zM19 12c-2.8 0-5 2.2-5 5s2.2 5 5 5 5-2.2 5-5-2.2-5-5-5zm0 8.5c-1.9 0-3.5-1.6-3.5-3.5s1.6-3.5 3.5-3.5 3.5 1.6 3.5 3.5-1.6 3.5-3.5 3.5z'],
  waves: ['Waves', 'M17 16.99c-1.35 0-2.2.42-2.95.8-.65.33-1.18.6-2.05.6-.9 0-1.4-.25-2.05-.6-.75-.38-1.57-.8-2.95-.8s-2.2.42-2.95.8c-.65.33-1.17.6-2.05.6v1.95c1.35 0 2.2-.42 2.95-.8.65-.33 1.17-.6 2.05-.6s1.4.25 2.05.6c.75.38 1.57.8 2.95.8s2.2-.42 2.95-.8c.65-.33 1.18-.6 2.05-.6.9 0 1.4.25 2.05.6.75.38 1.58.8 2.95.8v-1.95c-.9 0-1.4-.25-2.05-.6-.75-.38-1.6-.8-2.95-.8zm0-4.45c-1.35 0-2.2.43-2.95.8-.65.32-1.18.6-2.05.6-.9 0-1.4-.25-2.05-.6-.75-.38-1.57-.8-2.95-.8s-2.2.43-2.95.8c-.65.32-1.17.6-2.05.6v1.95c1.35 0 2.2-.43 2.95-.8.65-.35 1.15-.6 2.05-.6s1.4.25 2.05.6c.75.38 1.57.8 2.95.8s2.2-.43 2.95-.8c.65-.35 1.15-.6 2.05-.6s1.4.25 2.05.6c.75.38 1.58.8 2.95.8v-1.95c-.9 0-1.4-.25-2.05-.6-.75-.38-1.6-.8-2.95-.8zm2.95-8.08c-.75-.38-1.58-.8-2.95-.8s-2.2.42-2.95.8c-.65.32-1.18.6-2.05.6-.9 0-1.4-.25-2.05-.6-.75-.37-1.57-.8-2.95-.8s-2.2.42-2.95.8c-.65.33-1.17.6-2.05.6v1.93c1.35 0 2.2-.43 2.95-.8.65-.33 1.17-.6 2.05-.6s1.4.25 2.05.6c.75.38 1.57.8 2.95.8s2.2-.43 2.95-.8c.65-.32 1.18-.6 2.05-.6.9 0 1.4.25 2.05.6.75.38 1.58.8 2.95.8V5.04c-.9 0-1.4-.25-2.05-.58zM17 8.09c-1.35 0-2.2.43-2.95.8-.65.35-1.15.6-2.05.6s-1.4-.25-2.05-.6c-.75-.38-1.57-.8-2.95-.8s-2.2.43-2.95.8c-.65.35-1.15.6-2.05.6v1.95c1.35 0 2.2-.43 2.95-.8.65-.32 1.18-.6 2.05-.6s1.4.25 2.05.6c.75.38 1.57.8 2.95.8s2.2-.43 2.95-.8c.65-.32 1.18-.6 2.05-.6.9 0 1.4.25 2.05.6.75.38 1.58.8 2.95.8V9.49c-.9 0-1.4-.25-2.05-.6-.75-.38-1.6-.8-2.95-.8z'],
  water: ['Water', 'M12 2c-5.33 4.55-8 8.48-8 11.8 0 4.98 3.8 8.2 8 8.2s8-3.22 8-8.2c0-3.32-2.67-7.25-8-11.8zM7.83 14c.37 0 .67.26.74.62.41 2.22 2.28 2.98 3.64 2.87.43-.02.79.32.79.75 0 .4-.32.73-.72.75-2.13.13-4.62-1.09-5.19-4.12a.75.75 0 0 1 .74-.87z'],
  paw: ['Paw', 'M17.34 14.86c-.87-1.02-1.6-1.89-2.48-2.91-.46-.54-1.05-1.08-1.75-1.32-.11-.04-.22-.07-.33-.09-.25-.04-.52-.04-.78-.04s-.53 0-.79.05c-.11.02-.22.05-.33.09-.7.24-1.28.78-1.75 1.32-.87 1.02-1.6 1.89-2.48 2.91-1.31 1.31-2.92 2.76-2.62 4.79.29 1.02 1.02 2.03 2.33 2.32.73.15 3.06-.44 5.54-.44h.18c2.48 0 4.81.58 5.54.44 1.31-.29 2.04-1.31 2.33-2.32.31-2.04-1.3-3.49-2.61-4.8z M2 9.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0z M6.5 5.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0z M12.5 5.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0z M17 9.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0z'],
  bee: ['Nature', 'M21.94 4.88A1.32 1.32 0 0 0 20.68 4H19.6l-.31-.97C19.15 2.43 18.61 2 18 2s-1.15.43-1.29 1.04L16.4 4h-1.07c-.57 0-1.08.35-1.26.88-.19.56.04 1.17.56 1.48l.87.52-.4 1.24c-.23.58-.04 1.25.45 1.62.23.17.51.26.78.26.31 0 .61-.11.86-.32l.81-.7.81.7c.25.21.55.32.86.32.27 0 .55-.09.78-.26.5-.37.68-1.04.45-1.62l-.39-1.24.87-.52c.51-.31.74-.92.56-1.48zM18 7c-.55 0-1-.45-1-1s.45-1 1-1 1 .45 1 1-.45 1-1 1zm-4.51 3.51c-.43-.43-.94-.73-1.49-.93V8h-1v1.38c-.11-.01-.23-.03-.34-.03-1.02 0-2.05.39-2.83 1.17-.16.16-.3.34-.43.53L6 10.52a3.01 3.01 0 0 0-3.83 1.82c-.27.75-.23 1.57.12 2.29.23.48.58.87 1 1.16-.38 1.35-.06 2.85 1 3.91a3.981 3.981 0 0 0 3.91 1c.29.42.68.77 1.16 1 .42.2.85.3 1.29.3.34 0 .68-.06 1.01-.17a3.007 3.007 0 0 0 1.82-3.85l-.52-1.37c.18-.13.36-.27.53-.43.87-.87 1.24-2.04 1.14-3.17H16v-1h-1.59c-.19-.55-.49-1.06-.92-1.5zm-8.82 3.78c-.25-.09-.45-.27-.57-.51s-.13-.51-.04-.76c.19-.52.76-.79 1.26-.61l3.16 1.19c-1.15.6-2.63 1.11-3.81.69zm6.32 5.65c-.25.09-.52.08-.76-.04a.989.989 0 0 1-.51-.57c-.42-1.18.09-2.65.7-3.8l1.18 3.13c.18.52-.09 1.1-.61 1.28zm1.21-5.34-.61-1.61c0-.01-.01-.02-.02-.03l-.06-.12a.673.673 0 0 0-.07-.11l-.09-.09-.09-.09c-.03-.03-.07-.05-.11-.07-.04-.02-.07-.05-.12-.06-.01 0-.02-.01-.03-.02l-1.6-.6a1.966 1.966 0 0 1 2.67.13c.73.73.77 1.88.13 2.67z'],
  flower: ['Flower', 'M12 22a9 9 0 0 0 9-9 9 9 0 0 0-9 9zM5.6 10.25a2.5 2.5 0 0 0 3.92 2.06l-.02.19a2.5 2.5 0 0 0 5 0l-.02-.19c.4.28.89.44 1.42.44a2.5 2.5 0 0 0 2.5-2.5c0-1-.59-1.85-1.43-2.25.84-.4 1.43-1.25 1.43-2.25a2.5 2.5 0 0 0-3.92-2.06l.02-.19a2.5 2.5 0 0 0-5 0l.02.19c-.4-.28-.89-.44-1.42-.44a2.5 2.5 0 0 0-2.5 2.5c0 1 .59 1.85 1.43 2.25-.84.4-1.43 1.25-1.43 2.25zM12 5.5a2.5 2.5 0 0 1 0 5 2.5 2.5 0 0 1 0-5zM3 13a9 9 0 0 0 9 9 9 9 0 0 0-9-9z'],
  star: ['Star', 'M12 17.27 18.18 21l-1.64-7.03L22 9.24l-7.19-.61L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21z'],
  moon: ['Night', 'M11.1 12.08c-2.33-4.51-.5-8.48.53-10.07C6.27 2.2 1.98 6.59 1.98 12c0 .14.02.28.02.42.62-.27 1.29-.42 2-.42 1.66 0 3.18.83 4.1 2.15A4.01 4.01 0 0 1 11 18c0 1.52-.87 2.83-2.12 3.51.98.32 2.03.5 3.11.5 3.5 0 6.58-1.8 8.37-4.52-2.36.23-6.98-.97-9.26-5.41z M7 16h-.18C6.4 14.84 5.3 14 4 14c-1.66 0-3 1.34-3 3s1.34 3 3 3h3c1.1 0 2-.9 2-2s-.9-2-2-2z'],
  sun: ['Sun', 'm6.76 4.84-1.8-1.79-1.41 1.41 1.79 1.79 1.42-1.41zM4 10.5H1v2h3v-2zm9-9.95h-2V3.5h2V.55zm7.45 3.91-1.41-1.41-1.79 1.79 1.41 1.41 1.79-1.79zm-3.21 13.7 1.79 1.8 1.41-1.41-1.8-1.79-1.4 1.4zM20 10.5v2h3v-2h-3zm-8-5c-3.31 0-6 2.69-6 6s2.69 6 6 6 6-2.69 6-6-2.69-6-6-6zm-1 16.95h2V19.5h-2v2.95zm-7.45-3.91 1.41 1.41 1.79-1.8-1.41-1.41-1.79 1.8z'],
  heart: ['Heart', 'm12 21.35-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z'],
  coffee: ['Coffee', 'M20 3H4v10c0 2.21 1.79 4 4 4h6c2.21 0 4-1.79 4-4v-3h2a2 2 0 0 0 2-2V5c0-1.11-.89-2-2-2zm0 5h-2V5h2v3zM4 19h16v2H4z'],
  music: ['Music', 'M12 3v10.55c-.59-.34-1.27-.55-2-.55-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4V7h4V3h-6z'],
  headphones: ['Headphones', 'M12 3a9 9 0 0 0-9 9v7c0 1.1.9 2 2 2h4v-8H5v-1c0-3.87 3.13-7 7-7s7 3.13 7 7v1h-4v8h4c1.1 0 2-.9 2-2v-7a9 9 0 0 0-9-9z'],
  mic: ['Mic', 'M12 14c1.66 0 2.99-1.34 2.99-3L15 5c0-1.66-1.34-3-3-3S9 3.34 9 5v6c0 1.66 1.34 3 3 3zm5.3-3c0 3-2.54 5.1-5.3 5.1S6.7 14 6.7 11H5c0 3.41 2.72 6.23 6 6.72V21h2v-3.28c3.28-.48 6-3.3 6-6.72h-1.7z'],
  camera: ['Camera', 'M9 2 7.17 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2h-3.17L15 2H9zm3 15c-2.76 0-5-2.24-5-5s2.24-5 5-5 5 2.24 5 5-2.24 5-5 5z M8.8 12a3.2 3.2 0 1 0 6.4 0a3.2 3.2 0 1 0 -6.4 0z'],
  book: ['Books', 'M21 5c-1.11-.35-2.33-.5-3.5-.5-1.95 0-4.05.4-5.5 1.5-1.45-1.1-3.55-1.5-5.5-1.5S2.45 4.9 1 6v14.65c0 .25.25.5.5.5.1 0 .15-.05.25-.05C3.1 20.45 5.05 20 6.5 20c1.95 0 4.05.4 5.5 1.5 1.35-.85 3.8-1.5 5.5-1.5 1.65 0 3.35.3 4.75 1.05.1.05.15.05.25.05.25 0 .5-.25.5-.5V6c-.6-.45-1.25-.75-2-1zm0 13.5c-1.1-.35-2.3-.5-3.5-.5-1.7 0-4.15.65-5.5 1.5V8c1.35-.85 3.8-1.5 5.5-1.5 1.2 0 2.4.15 3.5.5v11.5z M17.5 10.5c.88 0 1.73.09 2.5.26V9.24c-.79-.15-1.64-.24-2.5-.24-1.7 0-3.24.29-4.5.83v1.66c1.13-.64 2.7-.99 4.5-.99zM13 12.49v1.66c1.13-.64 2.7-.99 4.5-.99.88 0 1.73.09 2.5.26V11.9c-.79-.15-1.64-.24-2.5-.24-1.7 0-3.24.3-4.5.83zm4.5 1.84c-1.7 0-3.24.29-4.5.83v1.66c1.13-.64 2.7-.99 4.5-.99.88 0 1.73.09 2.5.26v-1.52c-.79-.16-1.64-.24-2.5-.24z'],
  art: ['Art', 'M12 2C6.49 2 2 6.49 2 12s4.49 10 10 10a2.5 2.5 0 0 0 2.5-2.5c0-.61-.23-1.2-.64-1.67a.528.528 0 0 1-.13-.33c0-.28.22-.5.5-.5H16c3.31 0 6-2.69 6-6 0-4.96-4.49-9-10-9zm5.5 11c-.83 0-1.5-.67-1.5-1.5s.67-1.5 1.5-1.5 1.5.67 1.5 1.5-.67 1.5-1.5 1.5zm-3-4c-.83 0-1.5-.67-1.5-1.5S13.67 6 14.5 6s1.5.67 1.5 1.5S15.33 9 14.5 9zM5 11.5c0-.83.67-1.5 1.5-1.5s1.5.67 1.5 1.5S7.33 13 6.5 13 5 12.33 5 11.5zm6-4c0 .83-.67 1.5-1.5 1.5S8 8.33 8 7.5 8.67 6 9.5 6s1.5.67 1.5 1.5z'],
  brush: ['Brush', 'M7 14c-1.66 0-3 1.34-3 3 0 1.31-1.16 2-2 2 .92 1.22 2.49 2 4 2 2.21 0 4-1.79 4-4 0-1.66-1.34-3-3-3zm13.71-9.37-1.34-1.34a.996.996 0 0 0-1.41 0L9 12.25 11.75 15l8.96-8.96a.996.996 0 0 0 0-1.41z'],
  code: ['Code', 'M9.4 16.6 4.8 12l4.6-4.6L8 6l-6 6 6 6 1.4-1.4zm5.2 0 4.6-4.6-4.6-4.6L16 6l6 6-6 6-1.4-1.4z'],
  games: ['Games', 'm21.58 16.09-1.09-7.66A3.996 3.996 0 0 0 16.53 5H7.47C5.48 5 3.79 6.46 3.51 8.43l-1.09 7.66a2.545 2.545 0 0 0 4.32 2.16L9 16h6l2.25 2.25c.48.48 1.13.75 1.8.75 1.56 0 2.75-1.37 2.53-2.91zM11 11H9v2H8v-2H6v-1h2V8h1v2h2v1zm4-1c-.55 0-1-.45-1-1s.45-1 1-1 1 .45 1 1-.45 1-1 1zm2 3c-.55 0-1-.45-1-1s.45-1 1-1 1 .45 1 1-.45 1-1 1z'],
  lotus: ['Calm', 'M8.55 12zm10.43-1.61zm-3.49-.76c-.18-2.79-1.31-5.51-3.43-7.63a12.188 12.188 0 0 0-3.55 7.63c1.28.68 2.46 1.56 3.49 2.63 1.03-1.06 2.21-1.94 3.49-2.63zm-6.5 2.65c-.14-.1-.3-.19-.45-.29.15.11.31.19.45.29zm6.42-.25c-.13.09-.27.16-.4.26.13-.1.27-.17.4-.26zM12 15.45C9.85 12.17 6.18 10 2 10c0 5.32 3.36 9.82 8.03 11.49.63.23 1.29.4 1.97.51.68-.12 1.33-.29 1.97-.51C18.64 19.82 22 15.32 22 10c-4.18 0-7.85 2.17-10 5.45z'],
};

function badgeSvg(id, size) {
  const b = BADGES[id];
  if (!b) return null;
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('class', 'badge-icon');
  if (size) { svg.setAttribute('width', size); svg.setAttribute('height', size); }
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', b[0]);
  const t = document.createElementNS(ns, 'title');
  t.textContent = b[0];
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', b[1]);
  svg.append(t, path);
  return svg;
}

// Someone's own picture badge (already checked by Shield on this computer).
function photoBadge(hash, cls = 'photo-badge') {
  if (!hash) return null;
  const img = el('img', { class: cls, alt: 'Picture badge', title: 'Their picture badge' });
  const cached = state.media.get(hash);
  if (cached) img.src = cached;
  else invoke('media_data', { hash }).then((url) => { state.media.set(hash, url); img.src = url; }).catch(() => img.remove());
  return img;
}

function badgeRow(ids, photo) {
  const icons = [photoBadge(photo), ...(ids || []).map((id) => badgeSvg(id))].filter(Boolean);
  return icons.length ? el('span', { class: 'badges' }, ...icons) : null;
}

// The name on a post: click it (or the avatar) to see their profile.
function nameButton(name, id) {
  return el('button', { class: 'name linkish', text: name, title: 'See profile', onclick: () => openProfile(id) });
}

async function openProfile(id) {
  let v;
  try { v = await invoke('profile_view', { id }); } catch (e) { toast(String(e)); return; }
  const sheet = $('#profile-sheet');
  const close = () => $('#profile-modal').classList.remove('on');
  const how = v.mine ? 'This is you' : v.met ? 'Met in person' : v.trusted ? 'Vouched for by people you trust' : 'Not vouched for yet';
  const posts = v.posts.map((p) => el('div', { class: 'pv-post' },
    el('div', { class: 'sub', text: `${p.kind === 'article' ? 'Article · ' : p.kind === 'voice' ? 'Voice · ' : p.kind === 'repost' ? 'Repost · ' : ''}${when(p.sent_at)}` }),
    el('div', { text: (p.title ? p.title + ' — ' : '') + (p.text || (p.quoted ? p.quoted.text : '') || (p.media.length ? '(attachment)' : '')).slice(0, 220) })));
  const big = avatar(v.name, v.id);
  big.classList.add('big');
  sheet.replaceChildren(
    el('div', { class: 'pv-head' }, big,
      el('div', { class: 'grow' },
        el('div', { class: 'pv-name' }, el('h2', { id: 'pm-name', text: v.name }), badgeRow(v.badges), v.trusted && !v.mine ? mapleBadge() : null),
        el('div', { class: 'sub', text: `id ${v.short} · ${how}` }))),
    v.place ? el('div', { class: 'pv-place' }, svgIcon('<path d="M12 21s-6-5.3-6-10a6 6 0 1 1 12 0c0 4.7-6 10-6 10z"/><circle cx="12" cy="11" r="2.2"/>'), el('span', { text: v.place })) : null,
    v.bio ? el('p', { class: 'pv-bio', text: v.bio }) : el('p', { class: 'sub', text: v.has_card || v.mine ? 'No bio yet.' : 'Their profile hasn’t reached this computer yet. It comes along with their posts.' }),
    el('h3', { class: 'sub pv-label', text: posts.length ? `POSTS ON THIS COMPUTER (${posts.length})` : 'NO POSTS ON THIS COMPUTER YET' }),
    el('div', { class: 'pv-posts' }, ...posts),
    el('div', { style: 'display:flex;gap:8px;justify-content:flex-end' },
      v.mine ? el('button', { class: 'btn ghost', text: 'Edit profile', onclick: () => { close(); show('people'); $('#my-name').focus(); } }) : null,
      !v.mine && v.trusted ? el('button', { class: 'btn ghost', text: 'Message', onclick: () => { close(); state.thread = { type: 'dm', id: v.id, name: v.name }; show('messages'); } }) : null,
      el('button', { class: 'btn', text: 'Close', onclick: close })));
  $('#profile-modal').classList.add('on');
}
$('#profile-modal').addEventListener('click', (e) => { if (e.target.id === 'profile-modal') e.currentTarget.classList.remove('on'); });
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') $('#profile-modal').classList.remove('on'); });

// ---------- quoting ----------

async function startQuote(target) {
  state.quoting = target;
  $$('[data-kind]').forEach((x) => x.classList.toggle('on', x.dataset.kind === 'story'));
  state.kind = 'story';
  $('#post-title').hidden = true;
  renderRecorder();
  await renderQuoting();
  $('#post-text').placeholder = 'Add your thoughts';
  $('#post-text').focus();
  window.scrollTo({ top: 0, behavior: 'smooth' });
  $('.composer').scrollIntoView({ behavior: 'smooth' });
}

async function renderQuoting() {
  const box = $('#quoting');
  if (!state.quoting) { box.replaceChildren(); box.hidden = true; return; }
  box.hidden = false;
  box.replaceChildren(el('div', { class: 'qhead' }, el('span', { class: 'sub', text: 'Quoting' }),
    el('button', { class: 'btn small ghost', text: 'Don’t quote', onclick: () => { state.quoting = null; $('#post-text').placeholder = 'Share a story, a photo, a thought…'; renderQuoting(); } })),
    await quoteCard(state.quoting, false));
}

// ---------- the 7-post limit ----------

let cooldownTimer = null;

async function refreshPostStatus() {
  const s = await invoke('post_status').catch(() => null);
  if (!s) return;
  const box = $('#post-limit');
  const btn = $('#post');
  clearInterval(cooldownTimer);
  if (s.wait_secs > 0) {
    btn.disabled = true;
    let left = s.wait_secs;
    const show = () => { box.textContent = `7 posts done · next in ${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`; box.className = 'limit wait'; };
    show();
    cooldownTimer = setInterval(() => {
      left -= 1;
      if (left <= 0) { clearInterval(cooldownTimer); refreshPostStatus(); return; }
      show();
    }, 1000);
  } else {
    btn.disabled = false;
    box.textContent = s.left < 7 ? `${s.left} of 7 left` : '';
    box.className = 'limit' + (s.left <= 2 ? ' low' : '');
  }
}

// ---------- messages ----------

async function renderMessages() {
  // Everyone you've paired with, and anyone who has messaged you (even if
  // you haven't paired back on this computer yet). Newest first.
  const [contacts, groups, invites] = await Promise.all([invoke('conversations'), invoke('groups'), invoke('group_invites').catch(() => [])]);
  const dmList = $('#dm-list');
  if (state.thread && state.thread.type === 'dm') {
    const c = contacts.find((x) => x.id === state.thread.id);
    if (c) Object.assign(state.thread, { name: c.name, paired: c.paired, words: c.words });
  }
  dmList.replaceChildren(...contacts.map((p) =>
    el('button', { class: 'item' + (state.thread && state.thread.id === p.id ? ' on' : ''), onclick: () => openThread({ type: 'dm', id: p.id, name: p.name, paired: p.paired, words: p.words }) },
      avatar(p.name, p.id),
      el('span', { class: 'convo' },
        el('span', { class: 'cname', text: p.name }),
        p.paired ? null : el('span', { class: 'unpaired', text: 'Not paired back yet' }),
        p.last ? el('div', { class: 'sub', text: p.last }) : null))));
  if (!contacts.length) dmList.append(el('div', { class: 'sub', style: 'padding:8px 16px', text: 'Pair with someone in People.' }));
  // Groups you were added to by someone you haven't paired back with: they
  // wait for a yes or no, like a message request.
  const inviteRows = invites.map((g) =>
    el('div', { class: 'item invite' },
      avatar(g.name, g.id),
      el('span', { class: 'convo' },
        el('span', { class: 'cname', text: g.name }),
        el('div', { class: 'sub', text: `${g.from} added you · ${g.members} members · not paired back yet` }),
        el('div', { class: 'invite-actions' },
          el('button', { class: 'btn small', text: 'Join', onclick: async () => {
            try {
              await invoke('accept_group_invite', { id: g.id });
              openThread({ type: 'group', id: g.id, name: g.name });
            } catch (e) { toast(String(e)); }
          } }),
          el('button', { class: 'btn small ghost', text: 'Decline', onclick: async () => {
            await invoke('decline_group_invite', { id: g.id }).catch((e) => toast(String(e)));
            renderMessages();
          } })))));
  if (state.thread && state.thread.type === 'group') {
    const g = groups.find((x) => x.id === state.thread.id);
    if (g) state.thread.name = g.name;
  }
  const groupSub = (g) => !g.in_group ? 'You’re no longer in this group'
    : g.closed ? 'Closed'
    : [`${g.members} ${g.members === 1 ? 'member' : 'members'}`, g.role === 'owner' ? 'you own it' : g.role === 'admin' ? 'you’re an admin' : null].filter(Boolean).join(' · ');
  // A group you left and were invited back to shows once, as the invite.
  const invited = new Set(invites.map((g) => g.id));
  $('#group-list').replaceChildren(...inviteRows, ...groups.filter((g) => !invited.has(g.id)).sort((a, b) => b.last_at - a.last_at).map((g) =>
    el('button', { class: 'item' + (state.thread && state.thread.id === g.id ? ' on' : ''), onclick: () => openThread({ type: 'group', id: g.id, name: g.name }) },
      avatar(g.name, g.id), el('span', { class: 'convo' }, el('span', { class: 'cname', text: g.name }), el('div', { class: 'sub', text: groupSub(g) })))));
  if (!groups.length && !invites.length) $('#group-list').append(el('div', { class: 'sub', style: 'padding:8px 16px', text: 'No groups yet.' }));
  if (state.thread) renderThread();
}

function openThread(t) {
  state.thread = t;
  renderMessages();
}

async function renderThread() {
  const t = state.thread;
  const [items, ginfo] = await Promise.all([
    invoke(t.type === 'dm' ? 'dm_thread' : 'group_thread', { id: t.id }),
    t.type === 'group' ? invoke('group_info', { id: t.id }).catch(() => null) : null]);
  if (state.thread !== t) return;
  const thread = $('#thread');
  // They messaged you, but you haven't paired with them on this computer.
  let pairBack = null;
  if (t.type === 'dm' && t.paired === false) {
    state.pairName = state.pairName || {};
    const wasTyping = document.activeElement && document.activeElement.classList.contains('pairname');
    const nameIn = el('input', { class: 'pairname', value: state.pairName[t.id] ?? t.name.replace(/ ~.*$/, ''), maxlength: '40', 'aria-label': 'Their name' });
    nameIn.addEventListener('input', () => { state.pairName[t.id] = nameIn.value; });
    if (wasTyping) setTimeout(() => { nameIn.focus(); nameIn.setSelectionRange(nameIn.value.length, nameIn.value.length); });
    pairBack = el('div', { class: 'pairback', role: 'note' },
      el('div', {}, el('strong', { text: `You haven't paired with ${t.name} on this computer. ` }),
        'Their messages are end-to-end encrypted. To be sure it’s really them, compare these words with “Your check words” on their People tab:'),
      el('div', { class: 'words', text: (t.words || []).join(' · ') }),
      el('div', { class: 'row' }, nameIn,
        el('button', { class: 'btn small', text: 'They match: pair', onclick: async () => {
          try { await invoke('confirm_sender', { id: t.id, name: nameIn.value }); toast('Paired, and vouched for: you checked in person.'); } catch (e) { toast(String(e)); }
          renderMessages();
        } })));
  }
  const mediaFor = await Promise.all(items.map((m) => Promise.all((m.media || []).map((x) =>
    mediaEl(x, x.here, 'it comes sealed inside the conversation, piece by piece, and shows up here when every piece has arrived.')))));
  const wallets = await Promise.all(items.map((m) => m.wallet ? walletBlock(m.wallet, false, m.mine
    ? { title: `You sent your ${m.wallet.coin} wallet`, note: 'So they can pay you. It goes only to this conversation.', copied: 'Address copied.' }
    : { title: `${t.name.replace(/ ~.*$/, '')}’s ${m.wallet.coin} wallet, to pay them`, note: 'Sent privately in this conversation. Pay only for work or things you’ve agreed, and check the address with them before you pay: payments can’t be undone. Treeline never handles money.', copied: 'Address copied. Check it with them before you pay.' }) : null));
  const bubbles = el('div', { class: 'bubbles' + (t.type === 'group' ? ' group' : '') }, ...items.map((m, mi) => {
    if (m.system) return el('div', { class: 'sysline', role: 'note' }, el('span', { text: m.text }), el('span', { class: 't', text: clock(m.sent_at) }));
    let times;
    if (m.mine) {
      times = t.type === 'dm'
        ? (m.delivered_at ? `Sent ${clock(m.sent_at)} · Delivered ${clock(m.delivered_at)} ✓✓` : el('span', {}, `Sent ${clock(m.sent_at)} · `, el('span', { class: 'wait', text: `Waiting for ${t.name} to be in range` })))
        : `Sent ${clock(m.sent_at)}`;
    } else {
      times = `Sent ${clock(m.sent_at)} · Received ${clock(m.received_at)}`;
    }
    // In a group, everyone else's messages carry their name and picture;
    // a run of messages from one person shows them once.
    const prev = items[mi - 1];
    const sameAsPrev = prev && !prev.system && !prev.mine && !m.mine && prev.from === m.from;
    const groupOther = t.type === 'group' && !m.mine;
    const bubble = el('div', { class: 'b' + (m.mine ? ' mine' : '') },
      groupOther && !sameAsPrev ? el('span', { class: 'from', style: `color:var(--av${nameHue(m.from)}f)` }, m.from, m.machine ? el('span', { class: 'ai', text: 'AI' }) : null) : null,
      mediaFor[mi].length ? el('div', { class: 'bmedia' }, ...mediaFor[mi]) : null,
      wallets[mi] || (m.text ? el('div', { class: 'txt', text: m.text }) : null),
      el('span', { class: 't' }, times),
      reactBar(m.counts || { up: 0, down: 0, finger: 0 }, m.my_reaction || 0, async (i) => {
        try { await invoke('react_message', { kind: t.type, thread: t.id, message: m.id, emoji: i }); } catch (e) { toast(String(e)); }
        renderThread();
      }, true));
    if (!groupOther) return bubble;
    return el('div', { class: 'grow' + (sameAsPrev ? ' cont' : '') }, sameAsPrev ? el('div', { class: 'avspace' }) : avatarInitials(m.from, m.from), bubble);
  }));
  const old = $('#thread .sendbar input');
  const hadFocus = old && document.activeElement === old;
  const input = el('input', { placeholder: `Message ${t.name}`, maxlength: '4000', 'aria-label': 'Message' });
  input.value = state.drafts[t.id] || '';
  input.addEventListener('input', () => { state.drafts[t.id] = input.value; });
  const att = chatAtt(t.id);
  const send = async () => {
    const text = input.value.trim();
    if (!text && !att.length) return;
    if (state.chatNote) return toast('Stop the voice note first.');
    if (state.chatVideo) return toast('Wait for the video to finish preparing.');
    const media = att.map((m) => m.hash);
    try {
      await invoke(t.type === 'dm' ? 'send_dm' : 'send_group', { id: t.id, text, media });
      input.value = '';
      state.drafts[t.id] = '';
      state.chatAtt[t.id] = [];
    } catch (e) { toast(`Not sent: ${e}`); }
    renderThread();
  };
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') send(); });
  let top;
  if (t.type === 'group' && ginfo) {
    const names = (ginfo.members || []).map((p) => p.me ? 'you' : p.name.replace(/ ~.*$/, ''));
    const sub = !ginfo.in_group ? 'You’re no longer in this group'
      : `${ginfo.members.length} ${ginfo.members.length === 1 ? 'member' : 'members'} · ${names.slice(0, 4).join(', ')}${names.length > 4 ? ` and ${names.length - 4} more` : ''}`;
    top = el('div', { class: 'top' },
      el('button', { class: 'ghead', 'aria-label': `Group info for ${t.name}`, title: 'Group info and members', onclick: () => openGroupInfo(t.id) },
        avatar(t.name, t.id),
        el('span', { class: 'gtitle' }, el('strong', { text: t.name }), el('span', { class: 'sub', text: sub }))),
      el('span', { class: 'pill', style: 'margin-left:auto', text: '🔒 End-to-end encrypted' }),
      el('button', { class: 'btn small ghost', text: 'Group info', onclick: () => openGroupInfo(t.id) }));
  } else {
    top = el('div', { class: 'top' }, avatar(t.name, t.id), el('strong', { text: t.name }),
      el('span', { class: 'pill', style: 'margin-left:auto', text: '🔒 End-to-end encrypted' }),
      el('span', { class: 'pill', text: 'Sealed on the mesh' }));
  }
  // Groups where you can't send: say why, instead of a send bar.
  let locked = null;
  if (t.type === 'group' && ginfo && (!ginfo.in_group || ginfo.closed || !ginfo.can_post)) {
    const why = !ginfo.in_group ? 'You’re no longer in this group. You can still read what’s here.'
      : ginfo.closed ? 'This group was closed. Nobody can send messages any more.'
      : 'Only admins can send messages in this group.';
    locked = el('div', { class: 'sendbar locked', role: 'note' }, el('span', { text: why }),
      !ginfo.in_group ? el('button', { class: 'btn small ghost', text: 'Delete conversation', onclick: () => groupAct(t.id, 'delete', [], 'Delete this group conversation from this computer? Its messages and files go too.', 'Delete') }) : null);
  }
  thread.replaceChildren(...[
    top,
    pairBack,
    bubbles,
    locked ? null : chatTray(t),
    locked || el('div', { class: 'sendbar' },
      el('button', { class: 'iconbtn', 'aria-label': 'Attach a photo, video, PDF or text file', title: 'Attach a photo, video, PDF or text file (up to 3 MB, sealed)', onclick: () => chatAttach(t) }, svgIcon(ICON_CLIP)),
      el('button', { class: 'iconbtn', 'aria-label': 'Record a voice note', title: 'Record a voice note', onclick: () => chatNoteStart(t) }, svgIcon(ICON_MIC)),
      t.type === 'dm' ? el('button', { class: 'iconbtn', 'aria-label': 'Send your wallet so they can pay you', title: 'Send your wallet so they can pay you', onclick: () => sendMyWallet(t) }, svgIcon(ICON_WALLET)) : null,
      input, el('button', { class: 'btn', text: 'Send', onclick: send }))].filter(Boolean));
  bubbles.scrollTop = bubbles.scrollHeight;
  if (!locked && (hadFocus || !old)) {
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
  }
}

// ---- Attachments and voice notes in DMs and group chats. They're checked
// by Shield here, then travel sealed inside the conversation (never on the
// public timeline or in the public media store).
const ICON_CLIP = '<path d="M21 11.5 12.5 20a5.5 5.5 0 0 1-7.8-7.8l8.5-8.5a3.7 3.7 0 0 1 5.2 5.2l-8.5 8.5a1.8 1.8 0 0 1-2.6-2.6l7.8-7.8"/>';
const ICON_MIC = '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/>';
state.chatAtt = {};
const chatAtt = (id) => (state.chatAtt[id] = state.chatAtt[id] || []);
let chatNoteTimer = null;

function chatTray(t) {
  const chips = chatAtt(t.id).map((m, i) => el('div', { class: 'att' },
    el('span', { class: 'ok', text: '✓ Shield' }),
    el('span', { text: m.kind === 'audio' ? `🎙 Voice note · ${mmss(m.duration_ms || 0)}` : m.kind === 'video' ? `🎬 Video · ${mmss(m.duration_ms || 0)} · ${sizeText(m.size)}` : `${m.name || 'file'} · ${sizeText(m.size)}` }),
    el('button', { class: 'x', 'aria-label': 'Remove', text: '✕', onclick: () => { chatAtt(t.id).splice(i, 1); renderThread(); } })));
  if (state.chatVideo) chips.push(el('div', { class: 'att' }, el('span', { text: `Preparing video… ${state.chatVideo.pct}%` }), el('span', { class: 'meter' }, el('span', { style: `width:${state.chatVideo.pct}%` })),
    el('button', { class: 'x', 'aria-label': 'Cancel', text: '✕', onclick: () => invoke('cancel_video') })));
  if (state.chatNote) {
    chips.push(el('div', { class: 'att chatrec' },
      el('span', { class: 'recdot', 'aria-hidden': 'true' }),
      el('strong', { class: 'rectime', text: `Recording ${mmss(state.chatNote.ms || 0)}` }),
      meter(state.chatNote.level || 0),
      el('button', { class: 'btn ghost small', text: 'Cancel', onclick: chatNoteCancel }),
      el('button', { class: 'btn small', text: '■ Stop', onclick: () => chatNoteStop(t) })));
  }
  return chips.length ? el('div', { class: 'chattray' }, ...chips) : null;
}

async function chatAttach(t) {
  try {
    const m = await invoke('attach_file', { private: true });
    if (!m) return;
    if (m.preparing) { state.chatVideo = { pct: 0, thread: t.id }; renderThread(); return; }
    chatAtt(t.id).push(m);
    renderThread();
  } catch (e) { toast(`Not attached. ${e}`); }
}

async function chatNoteStart(t) {
  if (state.chatNote) return;
  try { await invoke('note_start'); } catch (e) { toast(String(e)); return; }
  state.chatNote = { ms: 0, level: 0, thread: t.id };
  renderThread();
  clearInterval(chatNoteTimer);
  chatNoteTimer = setInterval(async () => {
    const s = await invoke('note_status').catch(() => null);
    if (!state.chatNote) { clearInterval(chatNoteTimer); return; }
    if (!s || !s.recording) { clearInterval(chatNoteTimer); return; }
    state.chatNote.ms = s.ms;
    state.chatNote.level = s.level;
    // Update in place (rebuilding the buttons mid-click loses the click).
    const tm = $('#thread .chatrec .rectime');
    const lv = $('#thread .chatrec .meter > span');
    if (tm) tm.textContent = s.full ? 'That’s 3:00, the most a voice note holds' : `Recording ${mmss(s.ms)}`;
    if (lv) lv.style.width = `${Math.max(2, s.level)}%`;
  }, 120);
}

async function chatNoteStop(t) {
  if (!state.chatNote) return;
  clearInterval(chatNoteTimer);
  state.chatNote = null;
  try {
    const m = await invoke('note_stop', { private: true });
    if (m.silent) toast('The microphone only picked up silence. Check it isn’t muted.');
    chatAtt(t.id).push(m);
  } catch (e) { toast(String(e)); }
  renderThread();
}

async function chatNoteCancel() {
  clearInterval(chatNoteTimer);
  state.chatNote = null;
  await invoke('note_cancel').catch(() => {});
  renderThread();
}

$('#new-group').addEventListener('click', async () => {
  const people = (await invoke('people')).filter((p) => p.trusted);
  $('#group-members').replaceChildren(...people.map((p) => el('label', {}, el('input', { type: 'checkbox', value: p.id }), p.name)));
  if (!people.length) $('#group-members').append(el('div', { class: 'sub', text: 'Pair with people first.' }));
  $('#group-modal').classList.add('on');
  $('#group-name').focus();
});
$('#gm-cancel').addEventListener('click', () => $('#group-modal').classList.remove('on'));
$('#gm-create').addEventListener('click', async () => {
  const name = $('#group-name').value.trim();
  const members = $$('#group-members input:checked').map((i) => i.value);
  if (!name || !members.length) return toast('Give the group a name and pick at least one person.');
  try {
    const id = await invoke('create_group', { name, members });
    $('#group-modal').classList.remove('on');
    $('#group-name').value = '';
    openThread({ type: 'group', id, name });
  } catch (e) { toast(String(e)); }
});

// ---- Group info: members, roles, settings, and the owner's and admins'
// controls. Owners can do everything; admins add and remove members (not
// the owner or other admins), rename and change who can send; anyone can
// leave. Every change shows as a line in the conversation.

function nameHue(s) {
  let h = 0;
  for (const c of s || '') h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return h % 5;
}

// A yes/no question inside the app (the system dialog doesn't show in
// every desktop webview, so it can't be trusted to ask).
function askConfirm(text, yes = 'OK') {
  return new Promise((resolve) => {
    const m = $('#ask-modal');
    $('#ask-text').textContent = text;
    $('#ask-yes').textContent = yes;
    const done = (v) => { m.classList.remove('on'); $('#ask-yes').onclick = null; $('#ask-no').onclick = null; resolve(v); };
    $('#ask-yes').onclick = () => done(true);
    $('#ask-no').onclick = () => done(false);
    m.classList.add('on');
    $('#ask-no').focus();
  });
}

async function groupAct(id, action, args, ask, yes) {
  if (ask && !(await askConfirm(ask, yes))) return false;
  try {
    await invoke('group_manage', { id, action, args });
  } catch (e) {
    toast(String(e));
    return false;
  }
  if (action === 'delete') {
    state.thread = null;
    $('#ginfo-modal').classList.remove('on');
    renderMessages();
    return true;
  }
  renderMessages();
  if ($('#ginfo-modal').classList.contains('on')) openGroupInfo(id);
  return true;
}

const ROLE_LABEL = { owner: 'Owner', admin: 'Admin' };

async function openGroupInfo(id) {
  let g;
  try { g = await invoke('group_info', { id }); } catch (e) { return toast(String(e)); }
  const box = $('#ginfo-body');
  const first = (n) => n.replace(/ ~.*$/, '');
  // Name and description: editable by the owner and admins.
  const nameIn = el('input', { class: 'field', value: g.name, maxlength: '80', 'aria-label': 'Group name' });
  const aboutIn = el('textarea', { class: 'field', rows: '2', maxlength: '300', placeholder: 'What the group is for (optional)', 'aria-label': 'Description' });
  aboutIn.value = g.about || '';
  const head = el('div', { class: 'pv-head' }, avatar(g.name, g.id),
    el('div', { class: 'ginfo-title' },
      el('h2', { id: 'gi-title', text: g.name }),
      el('div', { class: 'sub', text: !g.in_group ? 'You’re no longer in this group'
        : `${g.members.length} ${g.members.length === 1 ? 'member' : 'members'} · ${g.closed ? 'closed' : g.role === 'owner' ? 'you own it' : g.role === 'admin' ? 'you’re an admin' : 'you’re a member'}` })));
  const parts = [head];
  if (g.about) parts.push(el('p', { class: 'pv-bio', text: g.about }));
  if (g.can_manage) {
    parts.push(el('details', { class: 'gedit' }, el('summary', { text: 'Edit name and description' }),
      nameIn, aboutIn,
      el('div', { class: 'row-end' }, el('button', { class: 'btn small', text: 'Save', onclick: () => groupAct(g.id, 'edit', [nameIn.value, aboutIn.value]) }))));
    parts.push(switchRow('Only admins can send messages', 'For announcements: everyone else can read and react, but not post',
      !!g.only_admins_post, false, (on) => groupAct(g.id, 'only_admins', [on ? 'on' : 'off'])));
  } else if (g.in_group && g.only_admins_post) {
    parts.push(el('div', { class: 'sub', text: 'Only admins can send messages in this group.' }));
  }
  // Members, owner first, then admins.
  if (g.in_group) {
    parts.push(el('div', { class: 'sub pv-label', text: `MEMBERS (${g.members.length})` }));
    const rows = g.members.map((p) => {
      const acts = [];
      if (!p.me && !g.closed) {
        if (p.can_message) acts.push(el('button', { class: 'btn small ghost', text: 'Message', onclick: () => { $('#ginfo-modal').classList.remove('on'); openThread({ type: 'dm', id: p.id, name: p.name }); } }));
        if (g.role === 'owner' && !p.machine) {
          if (p.role === 'admin') acts.push(el('button', { class: 'btn small ghost', text: 'Remove as admin', onclick: () => groupAct(g.id, 'admin', [p.id, 'off']) }));
          else acts.push(el('button', { class: 'btn small ghost', text: 'Make admin', onclick: () => groupAct(g.id, 'admin', [p.id, 'on']) }));
          acts.push(el('button', { class: 'btn small ghost', text: 'Make owner', onclick: () => groupAct(g.id, 'owner', [p.id], `Make ${first(p.name)} the owner of “${g.name}”? They’ll be able to do everything, including removing you. You’ll stay on as an admin.`, 'Make owner') }));
        }
        const canRemove = g.role === 'owner' || (g.role === 'admin' && p.role === 'member');
        if (canRemove) acts.push(el('button', { class: 'btn small ghost danger', text: 'Remove', onclick: () => groupAct(g.id, 'remove', [p.id], `Remove ${first(p.name)} from “${g.name}”? They won’t be able to read anything sent after this.`, 'Remove') }));
      }
      return el('div', { class: 'gmember' },
        avatar(p.name, p.id),
        el('span', { class: 'convo' },
          el('span', { class: 'cname' }, p.me ? 'You' : p.name, p.machine ? el('span', { class: 'ai', text: 'AI' }) : null,
            ROLE_LABEL[p.role] ? el('span', { class: 'role ' + p.role, text: ROLE_LABEL[p.role] }) : null),
          !p.me && !p.trusted ? el('div', { class: 'sub', text: 'Not someone you’ve paired with' }) : null),
        acts.length ? el('div', { class: 'gacts' }, ...acts) : null);
    });
    parts.push(el('div', { class: 'gmembers' }, ...rows));
  }
  // Add people (owner and admins): people you've paired with who aren't in it.
  if (g.can_manage) {
    const inIt = new Set(g.members.map((p) => p.id));
    const people = (await invoke('people')).filter((p) => p.trusted && !inIt.has(p.id));
    const list = el('div', { class: 'checklist' }, ...people.map((p) => el('label', {}, el('input', { type: 'checkbox', value: p.id }), p.name)));
    if (!people.length) list.append(el('div', { class: 'sub', text: 'Everyone you’ve paired with is already in it.' }));
    parts.push(el('details', { class: 'gedit' }, el('summary', { text: 'Add people' }), list,
      people.length ? el('div', { class: 'row-end' }, el('button', { class: 'btn small', text: 'Add', onclick: () => {
        const ids = [...list.querySelectorAll('input:checked')].map((i) => i.value);
        if (!ids.length) return toast('Pick at least one person.');
        groupAct(g.id, 'add', ids);
      } })) : null));
  }
  // Leaving, closing, deleting.
  const end = [];
  if (g.in_group && !g.closed) {
    const ownerNote = g.role === 'owner' && g.members.length > 1
      ? ' You own it, so it goes to an admin (or the next person) first.' : '';
    end.push(el('button', { class: 'btn small ghost danger', text: 'Leave group', onclick: () => groupAct(g.id, 'leave', [], `Leave “${g.name}”? You’ll keep what’s here but won’t get new messages.${ownerNote}`, 'Leave') }));
  }
  if (g.is_owner) end.push(el('button', { class: 'btn small ghost danger', text: 'Close group', onclick: () => groupAct(g.id, 'close', [], `Close “${g.name}” for everyone? Nobody will be able to send messages in it again. This can’t be undone.`, 'Close group') }));
  if (!g.in_group || g.closed) end.push(el('button', { class: 'btn small ghost danger', text: 'Delete conversation', onclick: async () => {
    if (g.in_group && !(await groupAct(g.id, 'leave', [], `Delete “${g.name}” from this computer? Its messages and files go too.`, 'Delete'))) return;
    groupAct(g.id, 'delete', [], g.in_group ? null : `Delete “${g.name}” from this computer? Its messages and files go too.`, 'Delete');
  } }));
  if (end.length) parts.push(el('div', { class: 'gend' }, ...end));
  box.replaceChildren(...parts);
  $('#ginfo-modal').classList.add('on');
}
$('#gi-close').addEventListener('click', () => $('#ginfo-modal').classList.remove('on'));

// ---------- voices ----------

function switchRow(label, hint, checked, disabled, onchange) {
  const input = el('input', { type: 'checkbox', role: 'switch', 'aria-label': label });
  input.checked = checked;
  input.disabled = disabled;
  input.addEventListener('change', () => onchange(input.checked));
  return el('div', { class: 'setting' }, el('div', { class: 'l' }, el('span', { text: label }), el('small', { text: hint })), el('label', { class: 'switch' }, input, el('span')));
}

const act = (action, extra = {}) => invoke('space_action', { action, ...extra }).catch((e) => toast(String(e))).finally(renderVoices);

// The comments live outside the room's re-rendered box, so what you're
// typing (and the scroll position) survives every refresh.
let commentsKey = '';
// Kept as references: the panel moves in and out of the room as it redraws.
const CP = {
  panel: $('#space-comments'), list: $('#comments-list'), form: $('#comments-form'),
  note: $('#comments-note'), input: $('#comment-text'),
};
function renderComments(v) {
  const panel = CP.panel;
  const live = v && v.in_space && v.speakers && !v.connecting;
  panel.hidden = !live;
  if (!live) { commentsKey = ''; return; }
  const on = v.comments_on;
  CP.form.hidden = !on;
  CP.note.textContent = on
    ? 'Public to everyone in this Space · gone when it ends'
    : (v.is_host ? 'Comments are off. Turn them on in your controls.' : 'The host has turned comments off.');
  const list = CP.list;
  const key = JSON.stringify(v.comments.map((c) => [c.id, c.at, c.text])) + on;
  if (key === commentsKey) return;
  commentsKey = key;
  const atBottom = list.scrollHeight - list.scrollTop - list.clientHeight < 40;
  list.replaceChildren(...(v.comments.length ? v.comments.map((c) => el('div', { class: 'comment' + (c.me ? ' mine' : '') },
    avatar(c.name, c.id),
    el('div', { class: 'grow' },
      el('div', { class: 'meta' }, nameButton(c.name, c.id), badgeRow(c.badges), c.trusted && !c.me ? mapleBadge() : null, el('span', { class: 'times', text: clock(c.at) })),
      el('div', { class: 'ctext', text: c.text }))))
    : [el('div', { class: 'sub', text: on ? 'No comments yet. Say hello.' : 'No comments.' })]));
  if (atBottom) list.scrollTop = list.scrollHeight;
}

CP.form.addEventListener('submit', async (e) => {
  e.preventDefault();
  const input = CP.input;
  const text = input.value.trim();
  if (!text) return;
  try {
    await invoke('space_comment', { text });
    input.value = '';
    const v = await invoke('space_view');
    renderComments(v);
    CP.list.scrollTop = CP.list.scrollHeight;
  } catch (err) { toast(String(err)); }
});

async function renderVoices() {
  const box = $('#voices');
  const v = await invoke('space_view');
  renderComments(v);
  if (v.in_space && v.connecting && !v.is_host) {
    box.replaceChildren(el('div', { class: 'empty' }, el('strong', { text: 'Finding a way in…' }), v.joining_over_bluetooth
      ? 'Joining over Bluetooth, from someone right next to you. It works, but the sound may break up now and then; on the same Wi-Fi it’s smooth.'
      : 'Looking for someone in the Space nearby.', el('div', { style: 'margin-top:14px' }, el('button', { class: 'btn ghost', text: 'Cancel', onclick: () => act('leave') }))));
    return;
  }
  if (v.in_space && v.speakers) return renderRoom(v);

  const spaces = await invoke('spaces');
  const oldTitle = $('#voices .startbox input[type=text]');
  const titleFocused = oldTitle && document.activeElement === oldTitle;
  const title = el('input', { type: 'text', placeholder: 'What are you talking about?', maxlength: '100', 'aria-label': 'Space title' });
  title.value = state.spaceTitle;
  title.addEventListener('input', () => { state.spaceTitle = title.value; });
  const rec = el('input', { type: 'checkbox', id: 'rec' });
  rec.checked = state.spaceRecord;
  rec.addEventListener('change', () => { state.spaceRecord = rec.checked; });
  const start = el('div', { class: 'startbox' },
    el('strong', { text: 'Start a Space' }), title,
    el('label', { class: 'toggle', style: 'margin:0' }, rec, 'Record it: saved as a video on this computer, never posted (everyone is told before they speak)'),
    el('div', {}, el('button', { class: 'btn', text: 'Go live', onclick: async () => {
      if (!title.value.trim()) return toast('Give your Space a title.');
      try { await invoke('start_space', { title: title.value.trim(), recording: rec.checked }); state.spaceTitle = ''; state.spaceRecord = false; } catch (e) { toast(String(e)); }
      renderVoices();
    } })));
  const cards = el('div', { class: 'cards' }, el('div', { class: 'sub', style: 'font-weight:700;letter-spacing:.08em', text: 'LIVE NEARBY' }));
  const recNote = state.recordingNote ? el('div', { class: 'banner recnote', role: 'status' }, el('span', { class: 'dot' }), el('span', { text: state.recordingNote })) : null;
  if (!spaces.length) cards.append(el('div', { class: 'sub', text: 'No Spaces nearby right now.' }));
  for (const s of spaces) {
    cards.append(el('article', { class: 'card' + (s.in_reach ? ' live' : ' far') },
      el('div', { style: 'display:flex;gap:8px;align-items:center;flex-wrap:wrap' }, el('span', { class: 'live-tag', text: 'LIVE' }),
        el('span', { class: 'sub', text: `Started ${clock(s.started_at)} · hosted by ${s.host}${s.recording ? ' · recorded' : ''}` })),
      el('h3', { text: s.title }),
      el('div', { class: 'sub', text: `${s.speakers.join(', ')} on stage · ${s.listeners} listening` }),
      s.in_reach
        ? el('div', { style: 'display:flex;gap:12px;align-items:center;flex-wrap:wrap' },
          el('button', { class: 'btn', text: 'Listen', onclick: async () => { try { await invoke('join_space', { id: s.id }); } catch (e) { toast(String(e)); } renderVoices(); } }),
          s.bluetooth_only ? el('span', { class: 'sub', text: 'Close by, over Bluetooth: the sound may break up now and then.' }) : null)
        : el('div', { class: 'sub', text: 'Out of reach right now: whoever told you about it has moved away. Move closer to someone in it, or connect to a relay.' })));
  }
  box.replaceChildren(...[recNote, start, cards].filter(Boolean));
  if (titleFocused) { title.focus(); title.setSelectionRange(title.value.length, title.value.length); }
}

let micTimer = null;
let recTimer = null;

function floorBox(v) {
  const mic = v.mic || {};
  const f = v.floor;
  const box = el('div', { class: 'floorbox' + (f ? ' busy' : '') });
  // Who has the floor.
  if (f) {
    box.append(el('div', { class: 'floorline' },
      el('span', { class: 'onair', text: f.me ? 'YOU’RE LIVE' : 'SPEAKING' }),
      el('strong', { text: f.me ? 'You have the floor' : `${f.name} has the floor` }),
      el('span', { class: 'sub', text: `since ${clock(f.since)} · nobody can talk over them` }),
      f.me ? meter(mic.level || 0) : null,
      v.is_host && !f.me ? el('button', { class: 'btn small ghost', style: 'margin-left:auto', text: 'Close their mic', onclick: () => act('close_mic', { who: f.id }) }) : null));
  } else {
    box.append(el('div', { class: 'floorline' }, el('span', { class: 'onair idle', text: 'OPEN' }), el('strong', { text: 'The floor is open' }),
      el('span', { class: 'sub', text: v.is_speaker ? 'Open your mic to speak.' : 'Speakers take turns, one at a time.' })));
  }
  // Who's waiting.
  if (v.up_next.length) {
    box.append(el('div', { class: 'upnext' }, el('span', { class: 'sub', text: 'Up next' }),
      ...v.up_next.map((u, n) => el('span', { class: 'chip on' + (u.me ? ' me' : '') }, `${n + 1}. ✋ ${u.me ? 'You' : u.name}`,
        v.is_host && !u.me ? el('button', { class: 'x', 'aria-label': `Take ${u.name} out of the line`, text: '✕', onclick: () => act('close_mic', { who: u.id }) }) : null))));
  }
  // My controls (speakers only).
  if (v.is_speaker) {
    let ctl;
    if (mic.needs_ok) ctl = el('span', { class: 'sub', text: 'The host is recording: tap “I’m OK to speak” above to use your mic.' });
    else if (mic.live) ctl = el('button', { class: 'btn maple', text: '■ Close mic', onclick: () => act('mic_close') });
    else if (mic.wants && mic.place_in_line != null) ctl = el('span', { style: 'display:flex;gap:10px;align-items:center' },
      el('span', {}, el('strong', { text: mic.place_in_line === 0 ? '✋ You’re next.' : `✋ You’re #${mic.place_in_line + 1} in line.` }), el('span', { class: 'sub', text: ' Your mic opens by itself when it’s your turn.' })),
      el('button', { class: 'btn small ghost', text: 'Leave line', onclick: () => act('mic_close') }));
    else if (mic.wants) ctl = el('span', { class: 'sub', text: 'Asking for the floor…' });
    else if (f && !f.me) ctl = el('button', { class: 'btn', text: '✋ Raise hand to go next', onclick: () => act('mic_open') });
    else ctl = el('button', { class: 'btn', text: '🎙 Open mic', onclick: () => act('mic_open') });
    box.append(el('div', { class: 'microw' }, ctl));
  }
  if (mic.error) box.append(el('div', { class: 'sub bad', text: mic.error }));
  return box;
}

// ---------- The campfire scene (generated: forest, clearing, logs) ----------
// Where people sit in the forest picture (campfire-forest.jpg, 1536×1024).
// Each place round the fire has a seat (top of a log, the stump, the flat
// boulder bottom-left) for people drawn sitting with their legs down, and a
// patch of ground in front of it for people drawn sitting, kneeling or
// squatting on the ground. [[seat x, y], [ground x, y]], in picture pixels;
// read off a grid laid over the picture.
const SLOTS = [
  [[450, 622], [480, 718]],   // left log, fire end
  [[1090, 634], [1060, 722]], // right log, fire end
  [[1350, 650], [1355, 792]], // the stump / in front of it
  [[300, 625], [310, 714]],   // left log, far end
  [[1210, 632], [1200, 724]], // right log, by the stump
  [[200, 730], [200, 735]],   // the flat boulder bottom-left
];
// People further back look smaller: picture pixels per drawing unit.
const figureScale = (y) => 0.088 + (y - 620) * 0.0001;
// Where a figure goes: its seat point (seats.json) on the slot's seat or
// ground. Returns the drawing's box in picture pixels.
function placeFigure(art, slot, facesLeft) {
  const [bx, by, bw, bh] = art.box;
  const [ax, ay, kind] = art.seat || [bx + bw / 2, by + bh, 'g'];
  const [x, y] = slot[kind === 'b' ? 0 : 1];
  const k = figureScale(y);
  const sx = facesLeft ? 2 * bx + bw - ax : ax; // mirrored drawings mirror their seat too
  return { left: x - (sx - bx) * k, top: y - (ay - by) * k, width: bw * k, height: bh * k, x, y };
}
const FIRE_X = 770;

// One of the illustrated people (Open Peeps by Pablo Stanley, CC0; see
// figures.js), lit by the campfire: ink stays dark, skin and light clothes
// glow warm on the side facing the flames and fall into night on the other.
let figureIds = 0;
function figureArt(n, facesLeft, speaking) {
  const art = FIGURE_ART[(Math.max(1, Math.min(FIGURE_ART.length, n || 1))) - 1];
  const [x, y, w, h] = art.box;
  const id = 'fig' + (figureIds++);
  // The drawings face right; the fire is in front of them. Mirroring (for
  // the far side of the fire) mirrors the light with them, so in the
  // drawing's own space the light always comes from the right.
  const fireOnRight = true;
  const near = speaking ? '#ffe4bd' : '#f8d4a3', mid = '#e2b083', far = '#a87b5e';
  const flip = facesLeft ? ` transform="translate(${2 * x + w} 0) scale(-1 1)"` : '';
  const shapes = art.p.map(([dx, dy, kind, d]) =>
    `<path${dx || dy ? ` transform="translate(${dx} ${dy})"` : ''}${kind.endsWith('e') ? ' fill-rule="evenodd"' : ''} fill="${kind[0] === 'p' ? `url(#${id})` : '#160f0b'}" d="${d}"/>`).join('');
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', `${x} ${y} ${w} ${h}`);
  svg.setAttribute('class', 'figure');
  svg.setAttribute('aria-hidden', 'true');
  // Only our own bundled drawing goes in here, never anything received.
  svg.innerHTML = `<defs><linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="${x}" x2="${x + w}" y1="0" y2="0">` +
    `<stop offset="0" stop-color="${fireOnRight ? far : near}"/><stop offset=".35" stop-color="${mid}"/><stop offset="1" stop-color="${fireOnRight ? near : far}"/>` +
    `</linearGradient></defs><g${flip}>${shapes}</g>`;
  return svg;
}

function radioIcon(kind, inUse) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('class', 'radio-icon' + (inUse ? ' in-use' : ''));
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', kind + (inUse ? ' (in use)' : ''));
  const t = document.createElementNS(ns, 'title');
  t.textContent = kind + (inUse ? ' · in use' : ' · standby');
  const p = document.createElementNS(ns, 'path');
  p.setAttribute('d', RADIO_ICONS[kind] || 'M12 12h.01');
  svg.append(t, p);
  return svg;
}

function renderRoom(v) {
  const box = $('#voices');
  const floorId = v.floor && v.floor.id;
  const waiting = new Set(v.up_next.map((u) => u.id));
  // The campfire: a clearing in the forest at night, speakers sitting on
  // logs around the fire (their icon is their head). Whoever holds the
  // floor glows like an ember.
  const speakersAll = v.speakers;
  const seats = speakersAll.slice(0, SLOTS.length);
  const extra = speakersAll.length - seats.length;
  const people = seats.map((s, i) => {
    const x = SLOTS[i][0][0];
    const holding = s.id === floorId;
    const art = FIGURE_ART[(s.figure || 1) - 1] || FIGURE_ART[0];
    const at = placeFigure(art, SLOTS[i], x > FIRE_X);
    const short = String(s.name || '').split(' ~')[0].split(' ')[0] || s.name;
    // Neighbours on the same side take turns: one tag higher, the next lower.
    const sameSide = SLOTS.slice(0, seats.length).map(([[sx]]) => sx).filter((sx) => (sx > FIRE_X) === (x > FIRE_X)).sort((a, b) => a - b);
    const up = sameSide.indexOf(x) % 2 === 1;
    const node = el('div', { class: 'person' + (holding ? ' holding' : '') + (up ? ' up' : ''), title: s.name, tabindex: v.is_host && !s.host ? '0' : null,
      style: `left:${at.left / 15.36}%;top:${at.top / 10.24}%;width:${at.width / 15.36}%;height:${at.height / 10.24}%;z-index:${2 + Math.round(at.y / 10)}` },
      // Everyone faces the fire.
      figureArt(s.figure, x > FIRE_X, holding),
      el('div', { class: 'tag' },
        el('span', { class: 'who' }, avatar(s.name, s.id), el('strong', { text: s.me ? 'You' : short })),
        el('span', { class: 'role' + (holding ? ' live' : s.host ? ' host' : ''), text: holding ? 'Speaking' : (waiting.has(s.id) ? '✋ ' : '') + (s.host ? 'Host' : s.cohost ? 'Co-host' : 'Speaker') }),
        v.is_host && !s.host ? el('button', { class: 'btn small ghost', 'aria-label': `Move ${s.name} to the audience`, title: 'Move to the audience', text: 'To audience', onclick: () => act('audience', { who: s.id }) }) : null));
    return { node };
  });
  const n = v.listeners == null ? null : v.is_host ? v.listeners : Math.max(1, v.listeners);
  const scene = el('section', { class: 'campfire' + (floorId ? ' lit' : ''), 'aria-label': 'Speakers sitting around the fire' });
  // The forest picture is the scene (style.css); people are live elements on it.
  scene.append(...people.map((p) => p.node));
  scene.append(el('div', { class: 'around' },
    n == null ? 'Listening around the fire' : `${n} listening around the fire`,
    extra > 0 ? ` · ${extra} more on stage` : '',
    !floorId ? ' · the floor is open' : ''));
  const stage = scene;

  const parts = [
    el('div', { style: 'display:flex;align-items:center;gap:10px;flex-wrap:wrap' }, el('span', { class: 'live-tag', text: 'LIVE' }),
      el('span', { class: 'sub', text: v.is_host ? 'You are hosting' : `Listening · ${v.depth} hop(s) from the host` }),
      el('span', { style: 'margin-left:auto' }, v.is_host ? el('button', { class: 'btn maple', text: 'End Space', onclick: () => act('end') }) : el('button', { class: 'btn ghost', text: 'Leave', onclick: () => act('leave') }))),
    el('h2', { style: 'margin:0;font-family:var(--serif);font-size:26px', text: v.title || 'Live Space' }),
  ];
  if (v.over_bluetooth) parts.push(el('div', { class: 'sub', role: 'status', text: 'Listening over Bluetooth from someone right next to you. If the sound breaks up, getting onto the same Wi-Fi makes it smooth.' }));
  if (v.recording) parts.push(el('div', { class: 'banner', role: 'status' }, el('span', { class: 'dot' }),
    v.is_host
      ? el('span', {}, el('strong', { text: `Recording${v.recording_ms != null ? ' · ' + mmss(v.recording_ms) : ''}. ` }), 'When you end the Space it’s saved as a video in Videos/Treeline on this computer.')
      : el('span', {}, el('strong', { text: 'This Space is being recorded by the host. ' }), 'Everyone sees this before they speak.'),
    v.mic && v.mic.needs_ok ? el('button', { class: 'btn small outline', style: 'margin-left:auto', text: "I'm OK to speak", onclick: () => act('ack') }) : null));
  parts.push(stage);
  parts.push(floorBox(v));
  parts.push(el('div', { id: 'comments-slot' }));

  // Host: keep the recording clock moving.
  clearInterval(recTimer);
  if (v.is_host && v.recording) {
    recTimer = setInterval(async () => {
      const nv = await invoke('space_view').catch(() => null);
      const b = $('#voices .banner strong');
      if (!nv || !nv.recording || !b || nv.recording_ms == null) { clearInterval(recTimer); return; }
      b.textContent = `Recording · ${mmss(nv.recording_ms)}. `;
    }, 1000);
  }

  // While my mic is live, keep the level meter moving.
  clearInterval(micTimer);
  if (v.mic && v.mic.live) {
    micTimer = setInterval(async () => {
      const nv = await invoke('space_view').catch(() => null);
      const m = $('.floorbox .meter span');
      if (!nv || !nv.mic || !nv.mic.live || !m) { clearInterval(micTimer); return; }
      m.style.width = `${Math.max(2, nv.mic.level)}%`;
    }, 150);
  }

  if (v.is_host) {
    const reqs = el('div', { class: 'panel' },
      el('h2', {}, 'Requests to speak ', el('span', { style: 'color:var(--maple)', text: `· ${v.requests.length}` })),
      switchRow('Auto-approve', 'Bring raised hands up without asking', v.auto_approve, false, (on) => act('auto', { on })),
      switchRow('Vouched people only', 'Others still come to you for a yes', v.vouched_only, !v.auto_approve, (on) => act('vouched_only', { on })),
      switchRow('Record this Space', 'Saved as a video on this computer; everyone sees a banner', v.recording, false, (on) => act('record', { on })),
      switchRow('Audience comments', 'A public comment section while you’re live', v.comments_on, false, (on) => act('comments', { on })));
    for (const r of v.requests) {
      reqs.append(el('div', { class: 'req' }, avatar(r.name, r.id),
        el('div', { class: 'who' }, el('strong', { text: r.name }), el('small', { class: r.vouched ? '' : 'bad', text: `${r.vouched ? 'Vouched' : 'Unvouched'} · asked ${clock(r.asked_at)}` })),
        el('button', { class: 'btn small ghost', 'aria-label': `Decline ${r.name}`, text: '✕', onclick: () => act('decline', { who: r.id }) }),
        el('button', { class: r.vouched ? 'btn small' : 'btn small outline', text: 'Approve', onclick: () => act('approve', { who: r.id }) })));
    }
    if (!v.requests.length) reqs.append(el('div', { class: 'sub', text: 'No raised hands.' }));
    parts.push(reqs);
  } else if (!v.is_speaker) {
    parts.push(el('div', { style: 'display:flex;gap:8px' }, el('button', { class: 'btn', text: '✋ Raise hand', onclick: () => act('hand').then(() => toast('Hand raised. The host will see it.')) }),
      el('button', { class: 'btn ghost', text: 'Lower hand', onclick: () => act('lower') })));
  }
  const emojis = ['👏', '🌱', '🔥', '😂', '❤️', '🙏'];
  parts.push(el('div', { class: 'reactbar' }, ...emojis.map((e, i) => el('button', { 'aria-label': `React ${e}`, text: e, onclick: () => act('react', { emoji: i }) })),
    el('div', { class: 'floating', 'aria-label': 'Recent reactions' }, ...v.reactions.slice(-12).map((r) => el('span', { title: r.who, text: r.emoji })))));
  const typing = document.activeElement === CP.input;
  const sel = [CP.input.selectionStart, CP.input.selectionEnd];
  box.replaceChildren(el('div', { class: 'room' }, ...parts));
  renderComments(v);
  placeComments(typing, sel);
}

// Moves the (persistent) comments panel into the room, under the campfire,
// keeping the cursor in the box if you were typing.
function placeComments(typing, [a, b]) {
  const slot = $('#comments-slot');
  if (!slot) return;
  slot.append(CP.panel);
  if (typing) { CP.input.focus(); try { CP.input.setSelectionRange(a, b); } catch {} }
}

// ---------- people ----------

async function renderPeople() {
  const me = state.me || (state.me = await invoke('me'));
  if (!state.editingProfile) fillProfileEditor(me);
  const qr = $('#my-qr');
  qr.innerHTML = me.pair_qr; // generated locally by the back end's QR encoder
  $('#my-words').textContent = me.words.join(' · ');
  $('#my-code').textContent = me.pair_code;
  const people = await invoke('people');
  const list = $('#people-list');
  list.replaceChildren(el('h2', { class: 'sub', style: 'letter-spacing:.08em;margin:8px 0', text: 'PEOPLE YOU KNOW OF' }));
  if (!people.length) list.append(el('div', { class: 'sub', text: 'Nobody yet. People you pair with, and people your contacts vouch for, show up here.' }));
  for (const p of people) {
    list.append(el('div', { class: 'person' }, avatar(p.name, p.id),
      el('div', { class: 'grow' }, el('button', { class: 'name linkish strong', text: p.name, title: 'See profile', onclick: () => openProfile(p.id) }), badgeRow(p.badges), p.machine ? el('span', { class: 'ai', text: 'AI' }) : null,
        el('div', { class: 'sub', text: p.trust === 'Verified' ? 'Met in person' : p.trusted ? 'Vouched for by people you trust' : 'Not vouched for yet' })),
      el('button', { class: 'btn small ghost', text: 'Message', disabled: p.machine, onclick: () => { state.thread = { type: 'dm', id: p.id, name: p.name }; show('messages'); } })));
  }
  const hidden = await invoke('hidden_people');
  if (hidden.length) {
    list.append(el('h2', { class: 'sub', style: 'letter-spacing:.08em;margin:20px 0 8px', text: 'HIDDEN FROM YOUR TIMELINE' }));
    for (const h of hidden) {
      list.append(el('div', { class: 'person' }, avatar(h.name, h.id),
        el('div', { class: 'grow' }, el('strong', { text: h.name }), el('div', { class: 'sub', text: 'Their posts are not shown or passed along by this computer.' })),
        el('button', { class: 'btn small ghost', text: 'Unhide', onclick: async () => { await invoke('unhide_person', { id: h.id }); toast('Unhidden.'); renderPeople(); } })));
    }
  }
}

// ---------- your profile ----------

let pickedBadges = [];
let pickedPhoto = null; // hash of the picture badge to save, or null
function renderPhotoPick() {
  const box = $('#photo-preview');
  box.replaceChildren(pickedPhoto ? photoBadge(pickedPhoto, 'photo-preview-img') : el('span', { class: 'sub', text: 'None' }));
  $('#remove-photo').hidden = !pickedPhoto;
}
function fillProfileEditor(me) {
  pickedPhoto = me.photo || null;
  renderPhotoPick();
  $('#my-name').value = me.name || '';
  $('#my-place').value = me.place || '';
  $('#my-bio').value = me.bio || '';
  pickedBadges = (me.badges || []).filter((b) => BADGES[b]);
  renderBadgePicker();
  renderFigurePicker(me.figure);
  bioCount();
}

// Who sits for you around the fire in Voices: one of the illustrated people.
// Saved straight away and sent out with your profile.
function renderFigurePicker(current) {
  $('#figure-picker').replaceChildren(...FIGURE_ART.map((_, i) => {
    const n = i + 1, on = n === current;
    return el('button', {
      class: 'figure-pick' + (on ? ' on' : ''), type: 'button', role: 'radio', 'aria-checked': String(on), 'aria-label': `Person ${n}`,
      onclick: async () => {
        try {
          await invoke('set_figure', { n });
          if (state.me) state.me.figure = n;
          renderFigurePicker(n);
          toast('That’s you around the fire now. It goes out with your profile.');
        } catch (e) { toast(String(e)); }
      },
    }, figureArt(n, false, on));
  }));
}
function bioCount() { $('#bio-count').textContent = `${[...$('#my-bio').value].length} / 280`; }
function renderBadgePicker() {
  $('#badge-count').textContent = `${pickedBadges.length} of 3`;
  $('#badge-picker').replaceChildren(...Object.keys(BADGES).map((id) => {
    const on = pickedBadges.includes(id);
    return el('button', {
      class: 'badge-pick' + (on ? ' on' : ''), type: 'button', title: BADGES[id][0], 'aria-pressed': String(on),
      disabled: !on && pickedBadges.length >= 3,
      onclick: () => {
        state.editingProfile = true;
        pickedBadges = on ? pickedBadges.filter((b) => b !== id) : [...pickedBadges, id];
        renderBadgePicker();
      },
    }, badgeSvg(id, 20));
  }));
}
for (const f of ['#my-name', '#my-place', '#my-bio']) $(f).addEventListener('input', () => { state.editingProfile = true; bioCount(); });
$('#save-profile').addEventListener('click', async () => {
  try {
    state.me = await invoke('set_profile', { name: $('#my-name').value, badges: pickedBadges, bio: $('#my-bio').value, place: $('#my-place').value, photo: pickedPhoto });
    state.editingProfile = false;
    await loadPhotos();
    fillProfileEditor(state.me);
    toast('Profile saved. It goes out to everyone in range and travels on from there.');
    loadMe();
    renderFeed();
  } catch (e) { toast(String(e)); }
});
$('#choose-photo').addEventListener('click', async () => {
  try {
    const r = await invoke('set_badge_photo');
    if (!r) return;
    pickedPhoto = r.hash;
    state.editingProfile = true;
    renderPhotoPick();
    toast('Picture checked and ready. Save your profile to use it.');
  } catch (e) { toast(String(e)); }
});
$('#remove-photo').addEventListener('click', () => { pickedPhoto = null; state.editingProfile = true; renderPhotoPick(); });
$('#view-my-profile').addEventListener('click', () => state.me && openProfile(state.me.id));
$('#copy-code').addEventListener('click', async () => {
  try { await navigator.clipboard.writeText($('#my-code').textContent); toast('Code copied.'); } catch { toast('Select the code and copy it.'); }
});
$('#check-code').addEventListener('click', async () => {
  try {
    const p = await invoke('preview_pair', { code: $('#their-code').value });
    $('#their-words').textContent = p.words.join(' · ');
    $('#pair-step').hidden = false;
    $('#their-name').focus();
  } catch (e) { toast(String(e)); }
});
$('#cancel-pair').addEventListener('click', () => {
  $('#pair-step').hidden = true;
  $('#their-code').value = '';
  toast("Not paired. If the words don't match, someone may be pretending to be them.");
});
$('#confirm-pair').addEventListener('click', async () => {
  try {
    await invoke('confirm_pair', { code: $('#their-code').value, name: $('#their-name').value });
    $('#pair-step').hidden = true;
    $('#their-code').value = '';
    $('#their-name').value = '';
    toast('Paired and verified. You can message each other now.');
    renderPeople();
  } catch (e) { toast(String(e)); }
});

// ---------- right panel ----------

async function renderStatus() {
  const s = await invoke('status');
  $('#nb-count').textContent = s.neighbors;
  $('#carrying').textContent = s.carrying;
  const all = ['Bluetooth', 'Wi-Fi Direct', 'WLAN'];
  $('#transports').replaceChildren(...all.map((k) => {
    const t = s.transports.find((x) => x.kind === k);
    const label = t ? (t.on ? `on · ${t.links} link${t.links === 1 ? '' : 's'}` : 'off') : 'not available';
    return el('div', { class: 'trow' }, el('span', { text: k }), el('span', { class: t && t.on ? 'on' : 'off', text: label }));
  }));
  const notes = Object.values(s.radio_notes || {}).filter(Boolean);
  if (s.wifi_direct) notes.unshift('Wi-Fi Direct: ' + s.wifi_direct);
  // What you're connected to, as icons. No IP addresses are ever shown.
  const heard = s.wlan_heard_count || 0;
  $('#wlan-info').textContent = !s.wlan_on_network
    ? 'Not on a Wi-Fi or wired network.'
    : heard ? `On Wi-Fi · hearing ${heard} Treeline device${heard === 1 ? '' : 's'}.` : 'On Wi-Fi · not hearing other Treeline devices yet.';
  $('#connections').replaceChildren(...(s.connections || []).map((c, i) =>
    el('div', { class: 'conn', title: c.via.join(', then ') },
      el('span', { text: `Nearby device ${i + 1}` }),
      el('span', { class: 'conn-icons' }, ...c.via.map((k, j) => radioIcon(k, j === 0))))));
  // The network check: what discovery is doing (counts only).
  const d = s.wlan_diag || {};
  const check = [`Discovery: sent ${d.beacons_sent || 0} · heard ${d.beacons_heard || 0}`];
  if (d.listen_error) check.push("Can't listen for others: the discovery port is in use by another program.");
  if (d.send_error) check.push(`Can't send: ${d.send_error}`);
  if (d.dial_failures) check.push(`Connections that failed: ${d.dial_failures}${d.last_dial_error ? ` (${d.last_dial_error})` : ''}`);
  $('#wlan-check').replaceChildren(...check.map((t) => el('div', { text: t })));
  $('#radio-notes').replaceChildren(...notes.map((n) => el('div', { text: n })));
  $('#relays').textContent = s.relays.length ? 'Relays: ' + s.relays.join(', ') : '';
  const spaces = await invoke('spaces');
  const mine = await invoke('space_view').catch(() => null);
  if (mine && mine.in_space && mine.is_host) spaces.unshift({ title: mine.title + ' (yours)' });
  $('#live-mini').replaceChildren(...(spaces.length ? spaces.slice(0, 3).map((x) => el('div', { style: 'margin-bottom:8px' }, el('span', { class: 'live-tag', text: 'LIVE' }), ' ', x.title)) : ['No Spaces right now.']));
  badge('#voice-badge', spaces.length - (mine && mine.in_space && mine.is_host ? 1 : 0));
}

$('#add-relay').addEventListener('click', async () => {
  try { await invoke('add_relay', { addr: $('#relay-addr').value }); $('#relay-addr').value = ''; toast('Connecting to the relay…'); renderStatus(); } catch (e) { toast(String(e)); }
});

// Person id -> picture hash, for avatars.
async function loadPhotos() {
  const p = await invoke('photos').catch(() => null);
  if (p) state.photos = p;
}

async function loadMe() {
  const me = state.me || (state.me = await invoke('me'));
  applyTheme(me.theme);
  await loadPhotos();
  $('#whoami').replaceChildren(
    el('div', { class: 'who-row' }, avatar(me.name || 'You', me.id), el('div', {}, el('strong', { text: me.name || 'You' }), el('br'), `id ${me.short}`)),
    'Keys live on this computer only.');
}

// ---------- refresh & events ----------

let pending = null;
// While a mouse button or finger is down, hold off redrawing: replacing a
// button between press and release makes the browser drop the click.
let pressing = false;
document.addEventListener('pointerdown', () => { pressing = true; }, true);
const released = () => { if (pressing) { pressing = false; } };
document.addEventListener('pointerup', released, true);
document.addEventListener('pointercancel', released, true);
window.addEventListener('blur', released);

// ---------- market ----------

const ANDROID = { 21: '5', 23: '6', 24: '7', 26: '8', 28: '9', 29: '10', 30: '11', 31: '12', 33: '13', 34: '14', 35: '15', 36: '16' };
const androidName = (sdk) => { if (!sdk) return null; const k = Object.keys(ANDROID).map(Number).filter((x) => x <= sdk).pop(); return k ? `Android ${ANDROID[k]}+` : `API ${sdk}+`; };

// What an app is and may do, from Shield's reading of it (and the seller's reasons).
function appFacts(a) {
  return el('div', { class: 'appfacts' },
    el('div', { class: 'app-id' },
      el('span', { class: 'tag-app', text: 'ANDROID APP' }),
      el('strong', { text: a.label || a.package }),
      el('span', { class: 'sub', text: [a.package, a.version_name && `v${a.version_name}`, sizeText(a.size), androidName(a.min_sdk)].filter(Boolean).join(' · ') })),
    el('div', { class: 'sub', text: `Signed by certificate ${a.cert}…` }));
}

function permissionList(perms, editable) {
  if (!perms.length) return el('p', { class: 'sub', text: 'This app asks for no permissions.' });
  return el('ul', { class: 'perms' }, ...perms.map((p, i) => el('li', { class: 'perm' + (p.risk ? ' risky' : '') },
    el('div', { class: 'perm-head' },
      el('code', { text: p.short }),
      p.risk ? el('span', { class: 'perm-risk', text: `⚠ ${p.risk}` }) : null),
    editable
      ? el('input', { class: 'field', maxlength: 300, 'data-reason': i, required: true, placeholder: 'Why does the app need this? (required)', 'aria-label': `Why the app needs ${p.short}` })
      : el('div', { class: 'perm-why', text: p.why ? `“${p.why}”` : '' }))));
}

// A QR code drawn here from its squares (never from markup that came in).
function qrSvg(width, cells, label) {
  const ns = 'http://www.w3.org/2000/svg';
  const q = 2; // quiet zone, in squares
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', `0 0 ${width + q * 2} ${width + q * 2}`);
  svg.setAttribute('class', 'qr');
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', label);
  svg.setAttribute('shape-rendering', 'crispEdges');
  const bg = document.createElementNS(ns, 'rect');
  bg.setAttribute('width', width + q * 2); bg.setAttribute('height', width + q * 2); bg.setAttribute('fill', '#FFFFFF');
  let d = '';
  for (let y = 0; y < width; y++) for (let x = 0; x < width; x++) if (cells[y * width + x] === '1') d += `M${x + q} ${y + q}h1v1h-1z`;
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', d); path.setAttribute('fill', '#0F1311');
  svg.append(bg, path);
  return svg;
}

async function walletBlock(w, big, opts = {}) {
  let qr = null;
  try { const r = await invoke('wallet_qr', { address: w.address }); qr = qrSvg(r.width, r.cells, `QR code for the ${w.coin} address`); } catch (e) { /* shown as text only */ }
  const copy = el('button', { type: 'button', class: 'btn small ghost', text: 'Copy address', onclick: async () => {
    try { await navigator.clipboard.writeText(w.address); toast(opts.copied || 'Address copied. Check it against the seller’s before you pay.'); } catch (e) { toast('Couldn’t copy. Select the address and copy it by hand.'); }
  } });
  return el('div', { class: 'wallet' + (big ? ' big' : '') },
    qr,
    el('div', { class: 'wallet-text' },
      el('div', { class: 'wallet-coin', text: opts.title || `Pay with ${w.coin}` }),
      el('code', { class: 'wallet-addr', text: w.address }),
      copy,
      el('p', { class: 'sub', text: opts.note || 'Treeline never handles money. Check this address with the seller in a message before you pay: payments can’t be undone.' })));
}

function statusTag(l) {
  if (l.expired) return el('span', { class: 'tag expired', text: 'Ran out' });
  if (l.status === 'sold') return el('span', { class: 'tag sold', text: l.job ? 'Filled' : 'Sold' });
  return null;
}

const daysLeft = (t) => Math.max(0, Math.ceil((t - Date.now() / 1000) / 86400));

async function listingAction(l, action) {
  const say = l.job
    ? { sold: 'Marked filled. Everyone nearby will see it.', listed: 'You’re hiring again.', renew: 'Renewed for another 30 days.', remove: 'Taken down.' }
    : { sold: 'Marked sold. Everyone nearby will see it.', listed: 'It’s for sale again.', renew: 'Renewed for another 30 days.', remove: 'Taken down.' };
  try { await invoke('update_listing', { id: l.id, action }); toast(say[action]); } catch (e) { toast(String(e)); return false; }
  if (l.job) renderJobs(); else renderMarket();
  return true;
}

function ownerButtons(l, after) {
  const act = (a) => async () => { if (await listingAction(l, a) && after) after(); };
  return el('div', { class: 'owner-actions' },
    !l.expired && l.status === 'listed' ? el('button', { type: 'button', class: 'btn small', text: l.job ? 'Mark filled' : 'Mark sold', onclick: act('sold') }) : null,
    !l.expired && l.status === 'sold' ? el('button', { type: 'button', class: 'btn small ghost', text: l.job ? 'Still hiring' : 'Still for sale', onclick: act('listed') }) : null,
    el('button', { type: 'button', class: 'btn small ghost', text: l.expired ? 'Renew for 30 days' : 'Renew', onclick: act('renew') }),
    el('button', { type: 'button', class: 'btn small ghost danger', text: 'Take down', onclick: act('remove') }));
}

async function messageSeller(l, close) {
  try {
    const s = await invoke('message_seller', { id: l.id });
    if (close) close();
    state.drafts[s.id] = state.drafts[s.id] || (l.job ? `Hi! I’m interested in your job post “${l.title}”.` : `Hi! Is your ${l.title} still available?`);
    state.thread = { type: 'dm', id: s.id, name: s.name };
    show('messages');
  } catch (e) { toast(String(e)); }
}

// Someone's reputation from rated deals: 👍 good, 👎 bad (each person once).
function repChips(rep, compact) {
  if (!rep || (!rep.good && !rep.bad)) return compact ? null : el('span', { class: 'rep none', text: 'No rated deals yet' });
  const t = `${rep.good} good, ${rep.bad} bad from rated deals` + (rep.good_trusted || rep.bad_trusted ? ` (${rep.good_trusted + rep.bad_trusted} from people vouched for)` : '');
  return el('span', { class: 'rep', title: t, 'aria-label': t },
    rep.good ? el('span', { class: 'rep-good', text: `👍 ${rep.good}` }) : null,
    rep.bad ? el('span', { class: 'rep-bad', text: `👎 ${rep.bad}` }) : null);
}

function repBlock(rep, who) {
  const total = rep.good + rep.bad;
  const head = total
    ? `${rep.good} good · ${rep.bad} bad` + (rep.good_trusted + rep.bad_trusted ? ` · ${rep.good_trusted + rep.bad_trusted} from people vouched for` : ' · none yet from people vouched for')
    : 'No rated deals yet';
  return el('div', { class: 'repblock' + (rep.bad > rep.good ? ' warn' : '') },
    el('div', { class: 'rep-head' }, el('strong', { text: `${who}’s reputation` }), el('span', { class: 'sub', text: head })),
    ...rep.notes.map((n) => el('div', { class: 'rep-note' }, el('span', { text: n.good ? '👍' : '👎' }), el('span', { text: `“${n.note}”` }), el('span', { class: 'sub', text: `${n.by} · ${day(n.at) || 'today'}` }))),
    rep.bad > rep.good ? el('p', { class: 'warn-text', text: 'More people had a bad deal with them than a good one. Take extra care.' }) : null,
    total && !(rep.good_trusted + rep.bad_trusted) ? el('p', { class: 'sub', text: 'None of these are from people you’ve vouched for. Ratings from strangers are easy to fake with made-up accounts, so weigh them lightly.' }) : null);
}

const openTerms = () => $('#terms-modal').classList.add('on');
$('#market-terms-open').addEventListener('click', openTerms);
$('#terms-close').addEventListener('click', () => $('#terms-modal').classList.remove('on'));
$('#terms-modal').addEventListener('click', (e) => { if (e.target.id === 'terms-modal') e.currentTarget.classList.remove('on'); });

// "I understand all sales are final" (with a link to the terms).
function finalBox(id) {
  return el('label', { class: 'finalbox' }, el('input', { type: 'checkbox', id }),
    el('span', {}, 'I understand ', el('strong', { text: 'all sales are final' }), ': no refunds, returns or cancellations through Treeline. ',
      el('button', { type: 'button', class: 'linkbtn', text: 'Market terms', onclick: (e) => { e.preventDefault(); openTerms(); } })));
}

async function listingCard(l) {
  const photo = l.photos[0] ? await mediaEl(l.photos[0], l.photos_ready[0], 'it arrives over Wi-Fi.') : null;
  const card = el('article', { class: 'listing' + (l.status === 'sold' || l.expired ? ' dim' : '') },
    el('button', { type: 'button', class: 'listing-open', 'aria-label': `${l.title}, ${l.price}`, onclick: () => openListing(l) },
      el('div', { class: 'listing-photo' }, photo, statusTag(l), l.app ? el('span', { class: 'tag-app on-photo', text: 'APP' }) : null, l.photos.length > 1 ? el('span', { class: 'count-tag', text: `${l.photos.length} photos` }) : null),
      el('div', { class: 'listing-body' },
        el('div', { class: 'listing-price', text: l.price }),
        el('div', { class: 'listing-title', text: l.title }),
        el('div', { class: 'listing-meta' },
          el('span', { text: l.mine ? 'You' : l.seller_name }),
          l.trusted && !l.mine ? mapleBadge() : null,
          repChips(l.seller_rep, true),
          l.wallet ? el('span', { class: 'coin', text: l.wallet.coin }) : null),
        flagChip(l),
        l.mine && l.offers_waiting ? el('span', { class: 'offers-tag', text: `${l.offers_waiting} offer${l.offers_waiting === 1 ? '' : 's'} waiting` }) : null,
        !l.mine && l.my_offer && l.my_offer.status === 'pending' ? el('span', { class: 'offers-tag', text: 'Your offer is waiting' }) : null,
        !l.mine && l.my_offer && l.my_offer.status === 'agreed' ? el('span', { class: 'offers-tag good', text: 'You bought this' }) : null)),
    l.mine && state.marketTab === 'mine' ? el('div', { class: 'listing-foot' },
      el('span', { class: 'sub', text: l.expired ? 'Ran out: renew it to put it back up' : `${daysLeft(l.expires_at)} days left` }), ownerButtons(l)) : null);
  return card;
}

/** An agreed deal's receipt, in the same sheet listings open in. */
async function openReceipt(offer) {
  let r;
  try { r = await invoke('receipt', { offer }); } catch (e) { toast(String(e)); return; }
  const sheet = $('#listing-sheet');
  const close = () => $('#listing-modal').classList.remove('on');
  const person = (name, id) => el('div', {}, name ? el('div', { text: name }) : null, el('div', { class: 'mono sub', text: `ID ${id}` }));
  const row = (k, v) => el('tr', {}, el('th', { scope: 'row', text: k }), el('td', {}, v));
  const rows = [
    row('Item', el('span', { text: r.title })),
    r.app ? row('App', el('span', { class: 'mono', text: r.app })) : null,
    r.price ? row('Asking price', el('span', { text: r.price })) : null,
    row('Agreed terms', el('div', {}, el('div', { text: `“${r.terms}”` }), el('div', { class: 'sub', text: 'In the buyer’s words, as sent with the offer.' }))),
    row('Payment', el('span', { text: r.coin ? `${r.payment} The seller’s listing accepted ${r.coin}.` : r.payment })),
    row('Seller', person(r.seller_name, r.seller_id)),
    row('Buyer', person(r.buyer_name, r.buyer_id)),
    row('Offer made', el('span', { text: r.offered })),
    row('Agreed', el('span', { text: r.agreed })),
  ].filter(Boolean);
  sheet.replaceChildren(
    el('div', { class: 'lm-head' },
      el('div', { class: 'grow' }, el('h2', { id: 'lm-title', class: 'lm-title', text: 'Receipt' }), el('div', { class: 'sub', text: `A sale agreed in Treeline Market · No. ${r.number}` })),
      el('button', { type: 'button', class: 'iconbtn', 'aria-label': 'Close', text: '✕', onclick: close })),
    el('p', { class: r.verified ? 'receipt-ok' : 'caution', text: r.verified
      ? '✓ Signed by both: the buyer signed the offer and the seller signed their acceptance.'
      : '✗ The signatures on this deal didn’t check out. Don’t rely on this receipt.' }),
    el('table', { class: 'receipt' }, el('tbody', {}, ...rows)),
    el('p', { class: 'mono sub small fp', text: `Deal fingerprint: ${r.fingerprint}` }),
    el('p', { class: 'sub small', text: r.notice }),
    el('div', { class: 'row-end' },
      el('button', { type: 'button', class: 'btn', text: 'Save receipt', onclick: async () => {
        try { if (await invoke('save_receipt', { offer })) toast('Receipt saved. Open it in a browser to print or keep it.'); } catch (e) { toast(String(e)); }
      } })));
  $('#listing-modal').classList.add('on');
}

async function openListing(l) {
  const sheet = $('#listing-sheet');
  const close = () => $('#listing-modal').classList.remove('on');
  const photos = await Promise.all(l.photos.map((m, i) => mediaEl(m, l.photos_ready[i], 'it arrives over Wi-Fi.')));
  const seller = avatar(l.seller_name, l.seller);
  const listed = `Listed ${when(l.listed_at)}${l.changed_at ? ` · updated ${when(l.changed_at)}` : ''} · ${l.expired ? 'ran out' : `${daysLeft(l.expires_at)} days left`}`;
  const trail = l.mine ? null : l.hops === 0 ? 'Straight from them' : `Walked here through ${l.hops} ${l.hops === 1 ? 'person' : 'people'}`;
  // Parts that don't apply are null: leave them out (replaceChildren would print "null").
  sheet.replaceChildren(...[
    el('div', { class: 'lm-photos' + (photos.length === 1 ? ' one' : '') }, ...photos),
    el('div', { class: 'lm-head' },
      el('div', { class: 'grow' },
        el('div', { class: 'listing-price big', text: l.price }),
        el('h2', { id: 'lm-title', text: l.title })),
      statusTag(l)),
    flagBlock(l),
    l.text ? el('p', { class: 'lm-text', text: l.text }) : null,
    l.app ? el('section', { class: 'appbox' },
      appFacts(l.app),
      el('h3', { class: 'sell-sub', text: `What it may do (${l.app.permissions.length}), and why` }),
      permissionList(l.app.permissions, false),
      el('details', { class: 'howto' }, el('summary', { text: 'How to install and use it' }), el('p', { class: 'lm-text small', text: l.app.instructions })),
      el('p', { class: 'sub', text: 'You get the app when the seller accepts your offer: it unlocks on your device and Shield checks it’s exactly this app, from the same signer, asking for the same permissions. Android checks it again when you install it.' })) : null,
    el('div', { class: 'lm-seller' }, seller,
      el('div', { class: 'grow' },
        el('div', { class: 'pv-name' }, nameButton(l.mine ? 'You' : l.seller_name, l.seller), badgeRow(l.badges), l.trusted && !l.mine ? mapleBadge() : null),
        el('div', { class: 'sub', text: [listed, trail].filter(Boolean).join(' · ') }))),
    l.mine ? null : repBlock(l.seller_rep, l.seller_name),
    l.wallet ? await walletBlock(l.wallet, true) : null,
    l.mine || l.status !== 'listed' ? null : el('p', { class: 'caution', text: 'Message the seller to check it’s still available before you travel or pay. Meet somewhere public and see the item first.' }),
    l.mine ? null : buyBox(l, close),
    el('div', { class: 'lm-actions' },
      l.mine ? ownerButtons(l, close) : el('button', { type: 'button', class: 'btn ghost', text: 'Message the seller', disabled: !l.can_message, title: l.can_message ? null : 'Their chat keys haven’t reached this computer yet.', onclick: () => messageSeller(l, close) }),
      l.mine ? null : flagButton(l),
      el('button', { type: 'button', class: 'btn ghost', text: 'Close', onclick: close })),
    !l.mine && !l.can_message ? el('p', { class: 'sub', text: 'You can’t message this seller yet: their chat keys haven’t reached this computer. They come with the listing when it’s renewed, or when the seller is nearby.' }) : null,
  ].filter(Boolean));
  $('#listing-modal').classList.add('on');
  sheet.querySelector('#lm-title').focus?.();
}
$('#listing-modal').addEventListener('click', (e) => { if (e.target.id === 'listing-modal') e.currentTarget.classList.remove('on'); });
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') { ['#listing-modal', '#terms-modal', '#job-terms-modal', '#flag-modal', '#lock-modal'].forEach((m) => $(m).classList.remove('on')); } });

// The buyer's side of agreeing: write the terms, say all sales are final, send.
function buyBox(l, close) {
  const o = l.my_offer;
  if (o && o.status === 'pending') {
    return el('div', { class: 'buybox' },
      el('div', {}, el('strong', { text: 'Your offer is waiting for the seller' }), el('div', { class: 'sub', text: `“${o.terms}”` })),
      el('button', { type: 'button', class: 'btn small ghost', text: 'Take it back', onclick: async () => {
        try { await invoke('withdraw_offer', { offer: o.id }); toast('Offer taken back.'); close(); renderMarket(); } catch (e) { toast(String(e)); }
      } }));
  }
  if (o && o.status === 'agreed') return el('div', { class: 'buybox good' }, el('strong', { text: 'You bought this.' }), el('span', { class: 'sub', text: ` Agreed: “${o.terms}”. Rate the deal in Deals once it’s done.` }));
  if (l.status !== 'listed' || l.expired) return null;
  const form = el('form', { class: 'buybox' });
  const terms = el('textarea', { class: 'field area small', maxlength: 200, id: 'buy-terms', 'aria-label': 'What you agree to', placeholder: `e.g. ${l.price}, cash, pick up Saturday 10 am` });
  const btn = el('button', { type: 'submit', class: 'btn', text: 'Send offer', disabled: !l.can_message });
  form.append(
    el('div', {}, el('strong', { text: 'Agree to buy' }), el('div', { class: 'sub', text: 'Write what you’ve agreed with the seller: the price, when and where. They accept or decline.' })),
    terms, finalBox('buy-final'),
    el('div', { class: 'buybar' }, !l.can_message ? el('span', { class: 'sub', text: 'Can’t reach the seller privately yet.' }) : null, btn));
  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    if (!$('#buy-final').checked) { toast('Tick “all sales are final” first.'); return; }
    btn.disabled = true;
    try {
      await invoke('offer_to_buy', { listing: l.id, terms: terms.value, finalOk: true });
      toast('Offer sent. You’ll hear when the seller answers.');
      close(); renderMarket();
    } catch (err) { toast(String(err)); btn.disabled = false; }
  });
  return form;
}

const DEAL_STATUS = { pending: 'Waiting for an answer', agreed: 'Agreed · final', declined: 'Declined', withdrawn: 'Taken back' };

function rateBox(d) {
  const note = el('input', { class: 'field', id: `note-${d.id.slice(0, 12)}`, maxlength: 140, placeholder: 'A few words (optional)', 'aria-label': 'Note' });
  if (d.my_rating) note.value = d.my_rating.note;
  const send = async (good) => {
    try { await invoke('rate_deal', { offer: d.id, good, note: note.value }); toast('Thanks. Your rating travels to people nearby.'); renderMarket(); } catch (e) { toast(String(e)); }
  };
  const mine = d.my_rating;
  return el('div', { class: 'ratebox' },
    el('div', { class: 'sub', text: mine ? `You said: ${mine.good ? '👍 good' : '👎 bad'}${mine.note ? ` · “${mine.note}”` : ''} (you can change it)` : `How did it go with ${d.other_name}?` }),
    el('div', { class: 'ratebar' }, note,
      el('button', { type: 'button', class: 'btn small', text: '👍 Good', onclick: () => send(true) }),
      el('button', { type: 'button', class: 'btn small ghost', text: '👎 Bad', onclick: () => send(false) })),
    d.their_rating ? el('div', { class: 'sub', text: `${d.other_name} said: ${d.their_rating.good ? '👍 good' : '👎 bad'}${d.their_rating.note ? ` · “${d.their_rating.note}”` : ''}` }) : null);
}

function dealCard(d) {
  const who = d.status === 'agreed' ? (d.buying ? `Bought from ${d.other_name}` : `Sold to ${d.other_name}`)
    : d.status === 'pending' ? (d.buying ? `Buying from ${d.other_name}` : `${d.other_name} wants to buy`)
    : (d.buying ? `Your offer to ${d.other_name}` : `Offer from ${d.other_name}`);
  const card = el('article', { class: `deal ${d.status}` },
    el('div', { class: 'deal-head' },
      el('div', { class: 'grow' }, el('div', { class: 'deal-title', text: d.title }), el('div', { class: 'sub', text: `${who} · ${when(d.offered_at)}` })),
      el('span', { class: `deal-status ${d.status}`, text: DEAL_STATUS[d.status] || d.status })),
    el('div', { class: 'deal-terms' }, el('span', { class: 'sub', text: 'Terms: ' }), el('span', { text: d.terms })),
    el('div', { class: 'deal-rep' }, el('span', { class: 'sub', text: `${d.other_name}: ` }), repChips(d.other_rep, false)),
    d.why ? el('div', { class: 'sub', text: `“${d.why}”` }) : null);
  if (!d.buying && d.status === 'pending') {
    const fid = `final-${d.id.slice(0, 12)}`;
    const why = el('input', { class: 'field', id: `why-${d.id.slice(0, 12)}`, maxlength: 140, placeholder: 'Reason, if you decline (optional)', 'aria-label': 'Reason for declining' });
    card.append(
      el('p', { class: 'caution', text: 'Accepting marks it SOLD for everyone and turns down any other offers. Make sure you’ve agreed these terms with them.' }),
      finalBox(fid),
      el('div', { class: 'ratebar' }, why,
        el('button', { type: 'button', class: 'btn small ghost', text: 'Decline', onclick: async () => {
          try { await invoke('answer_offer', { offer: d.id, accept: false, finalOk: false, why: why.value }); toast('Declined. They’ll hear it’s still yours.'); renderMarket(); } catch (e) { toast(String(e)); }
        } }),
        el('button', { type: 'button', class: 'btn small', text: 'Accept: sold', onclick: async () => {
          if (!document.getElementById(fid).checked) { toast('Tick “all sales are final” first.'); return; }
          try { await invoke('answer_offer', { offer: d.id, accept: true, finalOk: true, why: '' }); toast('Agreed. It’s marked SOLD for everyone.'); renderMarket(); } catch (e) { toast(String(e)); }
        } })));
  }
  if (d.buying && d.status === 'pending') {
    card.append(el('div', { class: 'ratebar' }, el('span', { class: 'sub grow', text: 'The seller hasn’t answered yet.' }),
      el('button', { type: 'button', class: 'btn small ghost', text: 'Take it back', onclick: async () => {
        try { await invoke('withdraw_offer', { offer: d.id }); toast('Offer taken back.'); renderMarket(); } catch (e) { toast(String(e)); }
      } })));
  }
  if (d.app && d.buying && d.status === 'agreed') {
    const a = d.app;
    if (a.state === 'ready') {
      card.append(el('div', { class: 'appready' },
        el('div', {}, el('strong', { text: '✓ Your app is here, checked by Shield' }), el('div', { class: 'sub', text: `${a.package} ${a.version_name ? 'v' + a.version_name : ''} · ${sizeText(a.size)}` })),
        el('button', { type: 'button', class: 'btn small', text: 'Save the app (APK)', onclick: async () => {
          try { if (await invoke('save_app', { offer: d.id })) toast('Saved. Copy it to your phone and open it there to install.'); } catch (e) { toast(String(e)); }
        } })),
        el('details', { class: 'howto', id: `howto-${d.id.slice(0, 12)}` }, el('summary', { text: 'How to install and use it' }), el('p', { class: 'lm-text small', text: a.instructions })));
    } else if (a.state === 'problem') {
      card.append(el('p', { class: 'caution', text: `The app arrived but Shield refused it: ${a.problem}. Don’t install anything the seller sends another way; message them, and rate the deal.` }));
    } else {
      card.append(el('p', { class: 'sub', text: a.state === 'no_key' ? 'Waiting for the seller’s key to unlock the app…' : 'Getting the app from the seller: it comes over Wi-Fi when you’re near them, or near someone who has it.' }));
    }
  }
  if (d.app && !d.buying && d.status === 'agreed') card.append(el('p', { class: 'sub', text: 'The key to your app went to them with your yes. It unlocks on their device when the app reaches them over Wi-Fi, so stay in range a while if you can.' }));
  if (d.status === 'agreed') card.append(rateBox(d));
  card.append(el('div', { class: 'deal-foot' }, ...[
    d.receipt ? el('button', { type: 'button', class: 'btn small ghost', text: `Receipt ${d.receipt}`, 'aria-label': `View receipt ${d.receipt}`, onclick: () => openReceipt(d.id) }) : null,
    el('button', { type: 'button', class: 'linkbtn', text: `Message ${d.other_name}`, onclick: () => {
      state.thread = { type: 'dm', id: d.other, name: d.other_name }; show('messages');
    } })].filter(Boolean)));
  return card;
}

async function renderDeals() {
  let deals;
  try { deals = await invoke('deals'); } catch (e) { return; }
  const box = $('#market');
  if (!deals.length) {
    box.replaceChildren(el('div', { class: 'empty' }, el('strong', { text: 'No deals yet' }), 'When you agree to buy something, or someone agrees to buy from you, it shows here. Once a deal is agreed you can each rate how it went.'));
    return;
  }
  box.replaceChildren(el('div', { class: 'deals' }, ...deals.map(dealCard)));
}

async function updateDealsBadge() {
  try {
    const deals = await invoke('deals');
    const n = deals.filter((d) => !d.buying && d.status === 'pending').length;
    const b = $('#deals-waiting');
    b.textContent = n; b.hidden = n === 0;
  } catch (e) { /* not yet */ }
}

/** What someone is in the middle of in the Market (a ticked box, a half-typed
 * note, an open section), kept across the redraws new activity causes. */
function marketFormState() {
  const box = $('#market');
  const saved = [...box.querySelectorAll('input[id], textarea[id], details[id]')].map((e) => [e.id, { value: e.value, checked: e.checked, open: e.open }]);
  const f = document.activeElement;
  const focus = f && f.id && box.contains(f) ? { id: f.id, start: f.selectionStart, end: f.selectionEnd } : null;
  return () => {
    for (const [id, v] of saved) {
      const e = document.getElementById(id);
      if (!e || !box.contains(e)) continue;
      if (e.tagName === 'DETAILS') e.open = v.open;
      else if (e.type === 'checkbox') e.checked = v.checked;
      else e.value = v.value;
    }
    if (focus) {
      const e = document.getElementById(focus.id);
      if (e) { e.focus(); try { e.setSelectionRange(focus.start, focus.end); } catch (_) { /* not a text field */ } }
    }
  };
}

async function renderMarket() {
  const restore = marketFormState();
  try { await drawMarket(); } finally { restore(); }
}

async function drawMarket() {
  updateDealsBadge();
  $('#market-notice').hidden = state.marketTab === 'mine';
  if (state.marketTab === 'deals') { await renderDeals(); return; }
  let items;
  try {
    items = state.marketTab === 'mine' ? (await invoke('my_listings')).filter((l) => !l.job) : await invoke('market', { includeUnvouched: !$('#market-only-met').checked });
  } catch (e) { return; }
  const box = $('#market');
  if (!items.length) {
    box.replaceChildren(el('div', { class: 'empty' },
      el('strong', { text: state.marketTab === 'mine' ? 'Nothing up for sale yet' : 'Nothing for sale nearby yet' }),
      state.marketTab === 'mine' ? 'Put something up: a photo, a price and a few words. It travels to people nearby like a post.' : 'Listings show up as people’s phones and computers come into range.'));
    return;
  }
  const cards = await Promise.all(items.map(listingCard));
  box.replaceChildren(el('div', { class: 'market-grid' }, ...cards));
}

$$('[data-market-tab]').forEach((b) => b.addEventListener('click', () => {
  state.marketTab = b.dataset.marketTab;
  $$('[data-market-tab]').forEach((x) => x.classList.toggle('on', x === b));
  renderMarket();
}));
$('#market-only-met').addEventListener('change', renderMarket);

// The sell form.
async function renderSellPhotos() {
  const box = $('#sell-photos');
  const tiles = await Promise.all(state.sellPhotos.map(async (m, i) => el('div', { class: 'sellphoto' },
    await mediaEl(m, true),
    el('button', { type: 'button', class: 'remove', 'aria-label': 'Remove this photo', text: '×', onclick: () => { state.sellPhotos.splice(i, 1); renderSellPhotos(); } }))));
  const add = state.sellPhotos.length < 4 ? el('button', { type: 'button', class: 'sellphoto add', onclick: addSellPhoto },
    el('span', { class: 'big', text: '+' }), el('span', { text: state.sellPhotos.length ? 'Add another' : 'Add a photo' }), el('span', { class: 'sub', text: `${state.sellPhotos.length} of 4` })) : null;
  box.replaceChildren(...tiles, add);
}

async function addSellPhoto() {
  try {
    const m = await invoke('attach_listing_photo');
    if (!m) return;
    if (state.sellPhotos.some((x) => x.hash === m.hash)) { toast('That photo is already there.'); return; }
    state.sellPhotos.push(m);
    renderSellPhotos();
  } catch (e) { toast(String(e)); }
}

function openSell(on) {
  state.selling = on;
  $('#sell-form').hidden = !on;
  $('#sell-open').hidden = on;
  $('#sell-app-open').hidden = on;
  if (on) { renderSellPhotos(); $('#sell-title').focus(); }
}
$('#sell-open').addEventListener('click', () => { state.sellApp = null; renderSellApp(); openSell(true); });
$('#sell-app-open').addEventListener('click', async () => {
  let info;
  try { info = await invoke('pick_apk'); } catch (e) { toast(String(e)); return; }
  if (!info) return;
  state.sellApp = info;
  renderSellApp();
  openSell(true);
  toast('Shield checked the app. Give a reason for every permission it asks for.');
});

function renderSellApp() {
  const a = state.sellApp;
  $('#sell-heading').textContent = a ? 'Sell an app' : 'Sell something';
  $('#sell-title').placeholder = a ? 'e.g. Trail Maps' : 'e.g. Cedar strip canoe';
  const box = $('#sell-app');
  box.hidden = !a;
  if (!a) { box.replaceChildren(); return; }
  if (!$('#sell-title').value && a.label) $('#sell-title').value = a.label;
  box.replaceChildren(
    appFacts(a),
    el('h3', { class: 'sell-sub', text: `What it may do (${a.permissions.length})` }),
    el('p', { class: 'sub', text: 'Read from the app itself by Shield. Buyers see each one with your reason, and risky ones are flagged. The app can’t be listed without a reason for every one.' }),
    permissionList(a.permissions, true),
    el('label', { class: 'sell-field' }, el('span', { text: 'How to install and use it (required)' }),
      el('textarea', { class: 'field area', id: 'sell-instructions', maxlength: 3000, placeholder: 'e.g. Save the APK, open it, allow installing from Files, then open the app and sign in with…' })),
    el('p', { class: 'sub', text: 'Add 1 to 4 screenshots below. The app itself travels locked: nobody can open it until you accept a buyer’s offer, then it unlocks on their device and Shield checks it again.' }));
}
$('#sell-cancel').addEventListener('click', () => { state.sellApp = null; renderSellApp(); openSell(false); });
$('#sell-text').addEventListener('input', () => { $('#sell-count').textContent = `${$('#sell-text').value.length} / 1000`; });

let qrTimer = null;
$('#sell-address').addEventListener('input', () => {
  clearTimeout(qrTimer);
  qrTimer = setTimeout(async () => {
    const a = $('#sell-address').value.trim();
    const box = $('#sell-qr');
    if (!a) { box.replaceChildren(); return; }
    try { const r = await invoke('wallet_qr', { address: a }); box.replaceChildren(qrSvg(r.width, r.cells, 'QR code buyers will see'), el('span', { class: 'sub', text: 'This is what buyers will scan. Check it with your own wallet app.' })); }
    catch (e) { box.replaceChildren(el('span', { class: 'warn-text', text: String(e) })); }
  }, 250);
});

$('#sell-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!state.sellPhotos.length) { toast(state.sellApp ? 'Add at least one screenshot.' : 'Add at least one photo.'); return; }
  const btn = $('#sell-post');
  btn.disabled = true;
  btn.textContent = 'Putting it up…';
  try {
    const common = {
      title: $('#sell-title').value, text: $('#sell-text').value, price: $('#sell-price').value,
      photos: state.sellPhotos.map((m) => m.hash),
      coin: $('#sell-coin').value || null, address: $('#sell-address').value || null,
    };
    if (state.sellApp) {
      const reasons = [...$$('#sell-app [data-reason]')].sort((a, b) => a.dataset.reason - b.dataset.reason).map((x) => x.value);
      await invoke('publish_app_listing', { ...common, reasons, instructions: $('#sell-instructions').value });
      state.sellApp = null;
      renderSellApp();
    } else {
      await invoke('publish_listing', common);
    }
    toast('It’s up for sale. It reaches people as they come into range.');
    state.sellPhotos = [];
    for (const id of ['#sell-title', '#sell-price', '#sell-text', '#sell-coin', '#sell-address']) $(id).value = '';
    $('#sell-qr').replaceChildren();
    $('#sell-count').textContent = '0 / 1000';
    $('#sell-wallet').open = false;
    openSell(false);
    state.marketTab = 'mine';
    $$('[data-market-tab]').forEach((x) => x.classList.toggle('on', x.dataset.marketTab === 'mine'));
    renderMarket();
  } catch (err) { toast(String(err)); }
  btn.disabled = false;
  btn.textContent = 'Put it up';
});

function refresh() {
  if (pending) return;
  pending = setTimeout(async () => {
    pending = null;
    if (pressing) { refresh(); return; } // try again in a moment
    try {
      await loadPhotos();
      if (state.view === 'home') await renderFeed();
      if (state.view === 'messages') await renderMessages();
      if (state.view === 'voices') await renderVoices();
      if (state.view === 'market') await renderMarket();
      if (state.view === 'jobs') await renderJobs();
      if (state.view === 'people') await renderPeople();
      await loadAlerts();
      await renderStatus();
    } catch (e) { console.error(e); }
  }, 120);
}

invoke('set_utc_offset', { seconds: -new Date().getTimezoneOffset() * 60 }).catch(() => {});
T.event.listen('treeline', ({ payload: e }) => {
  switch (e.type) {
    case 'private_media':
      if (state.view === 'messages' && state.thread) renderThread();
      return;
    case 'dm':
      if (state.view !== 'messages') { state.unreadDm += 1; badge('#dm-badge', state.unreadDm); }
      toast(`New message from ${e.name}`);
      break;
    case 'alert':
      if (e.alert && e.alert.loud && e.new) toast(`⚠️ ${e.alert.kind_name} · ${e.alert.area}: ${e.alert.text}`);
      break;
    case 'group_changed':
      if (state.view === 'messages') renderMessages();
      if ($('#ginfo-modal').classList.contains('on') && state.thread && state.thread.id === e.group) openGroupInfo(e.group);
      break;
    case 'group_invite':
      toast(`${e.from} added you to the group “${e.name}”. Join or decline it in Messages.`);
      if (state.view === 'messages') renderMessages();
      break;
    case 'hand': toast(`✋ ${e.name} wants to speak${e.vouched ? '' : ' (not vouched for yet)'}`); break;
    case 'space_found': toast(`Live nearby: ${e.title}`); break;
    case 'listing': break; // the refresh below redraws the market
    case 'app_ready': toast(`Your app “${e.title}” is here and passed Shield. Save it from Market › Deals.`); break;
    case 'app_problem': toast(`Shield refused the app for “${e.title}”: ${e.message}`); break;
    case 'deal': {
      const say = { offer: `${e.name} agrees to buy “${e.title}”. Answer in Market › Deals.`, accepted: `${e.name} accepted your offer for “${e.title}”. It’s agreed: all sales are final. Your receipt is in Market › Deals.`, declined: `${e.name} declined your offer for “${e.title}”.`, withdrawn: `${e.name} took back their offer for “${e.title}”.` };
      toast(say[e.what] || 'Deal news in Market › Deals.');
      updateDealsBadge();
      break;
    }
    case 'space_joined': toast(`You're in the Space (${e.depth} hop${e.depth === 1 ? '' : 's'} from the host).`); break;
    case 'space_changed':
      if (e.became_speaker) toast("You're on stage. Open your mic when you want to speak.");
      if (e.recording_started) toast('The host started recording.');
      break;
    case 'space_ended': toast('The Space has ended.'); break;
    case 'recording':
      if (e.state === 'making') state.recordingNote = `Making the video of “${e.title}”… ${e.pct}%`;
      else if (e.state === 'saved') { state.recordingNote = `Recording saved: ${e.file}, in ${e.folder}`; toast('Your Space recording is saved in Videos/Treeline.'); }
      else if (e.state === 'failed') { state.recordingNote = `The recording couldn’t be made. ${e.message}`; toast(state.recordingNote); }
      if (state.view === 'voices') { const n = $('#voices > .banner.recnote span:last-child'); if (n) n.textContent = state.recordingNote; else renderVoices(); }
      return;
    case 'mic':
      if (e.state === 'live') toast('🎙 Your turn: you’re live.');
      else if (e.state === 'closed') toast('Your mic is closed.');
      else if (e.state === 'needs_ok') toast('The host started recording. Your mic is closed until you say you’re OK.');
      else if (e.state === 'error') toast(e.message);
      break;
    case 'note_full': toast('That’s 3 minutes, the most a voice note can hold.'); break;
    case 'video_progress':
      if (state.chatVideo) { state.chatVideo.pct = e.pct; const p = $('#thread .chattray .meter > span'); if (p) p.style.width = `${e.pct}%`; else if (state.thread) renderThread(); return; }
      if (state.video) { state.video.pct = e.pct; renderAttachments(); }
      return;
    case 'video_ready':
      if (e.private) {
        const id = state.chatVideo ? state.chatVideo.thread : state.thread && state.thread.id;
        state.chatVideo = null;
        if (id) chatAtt(id).push(e.media);
        toast(`Video ready (${e.size}). Checked by Shield.`);
        if (state.thread) renderThread();
        return;
      }
      state.video = null;
      state.attachments.push(e.media);
      renderAttachments();
      notice('good', `Video ready (${e.size}). ${(e.notes || []).join('. ')}. Checked by Shield.`);
      return;
    case 'video_failed':
      if (e.private) {
        state.chatVideo = null;
        if (e.message !== 'Cancelled.') toast(`Video not attached. ${e.message}`);
        if (state.thread) renderThread();
        return;
      }
      state.video = null;
      renderAttachments();
      if (e.message !== 'Cancelled.') notice('bad', `Video not attached. ${e.message}`);
      return;
    case 'playback_ended': state.playing = null; clearInterval(playTimer); refreshPlayers(); return;
    case 'media_blocked': toast(`Shield blocked a file: ${e.message}`); break;
  }
  refresh();
});

function applyTheme(theme) {
  const t = ['autumn', 'winter', 'northern'].includes(theme) ? theme : 'autumn';
  document.documentElement.dataset.theme = t;
  // A copy on this computer, so the lock screen at start-up (before the
  // PIN opens your settings) already wears your theme. Only the theme's
  // name is kept here.
  try { localStorage.setItem('treeline-theme', t); } catch (_) {}
  $$('[data-theme-pick]').forEach((b) => b.setAttribute('aria-pressed', String(b.dataset.themePick === t)));
}
$$('[data-theme-pick]').forEach((b) => b.addEventListener('click', async () => {
  applyTheme(b.dataset.themePick);
  await invoke('set_theme', { theme: b.dataset.themePick }).catch((e) => toast(String(e)));
}));

loadMe();
refresh();
setInterval(refresh, 5000);

// ---------- Scam flags (jobs and listings) ----------

let FLAG_REASONS = [];
invoke('flag_reasons').then((r) => { FLAG_REASONS = r; }).catch(() => {});

/** A small warning on a card when people have flagged it. */
function flagChip(l) {
  const f = l.flags;
  if (!f || !f.people) return null;
  return el('span', { class: 'flag-chip', title: 'People nearby flagged this as a possible scam. Open it to see why.',
    text: `⚠ Flagged by ${f.people}${f.trusted ? ` (${f.trusted} you trust)` : ''}` });
}

/** The full warning, with the reasons and notes, in a job or listing. */
function flagBlock(l) {
  const f = l.flags;
  if (!f || !f.people) return null;
  return el('section', { class: 'flag-block', role: 'note' },
    el('strong', { text: `⚠ Flagged as a possible scam by ${f.people} ${f.people === 1 ? 'person' : 'people'}${f.trusted ? `, ${f.trusted} of them people you trust` : ''}` }),
    el('ul', {}, ...f.reasons.map((r) => el('li', { text: `${r.reason}${f.people > 1 ? ` (${r.count})` : ''}` }))),
    ...f.notes.map((n) => el('p', { class: 'flag-note', text: `“${n.note}”${n.trusted ? ' · someone you trust' : ''}` })),
    el('p', { class: 'sub', text: f.trusted ? 'Flags are people’s opinions; Treeline doesn’t check them. Be very careful.' : 'Flags are people’s opinions; Treeline doesn’t check them, and none of these are from people you’ve vouched for. Be careful, and judge for yourself.' }));
}

function flagButton(l) {
  const mine = l.flags && l.flags.mine;
  return el('button', { type: 'button', class: 'btn ghost danger', text: mine ? 'Your flag ✓' : 'Flag as scam', title: 'Warn people nearby that this looks like a scam', onclick: () => openFlag(l) });
}

function openFlag(l) {
  const mine = (l.flags && l.flags.mine) || null;
  $('#flag-what').textContent = `“${l.title}” from ${l.seller_name}`;
  const box = $('#flag-reasons');
  box.replaceChildren(el('legend', { text: 'What’s wrong? Pick all that fit.' }),
    ...FLAG_REASONS.map((r, i) => el('label', { class: 'flag-reason' },
      el('input', { type: 'checkbox', value: String(i), checked: mine ? !!(mine.reasons >> i & 1) : false }), el('span', { text: r }))));
  $('#flag-note').value = mine ? mine.note : '';
  $('#flag-unflag').hidden = !mine;
  $('#flag-send').textContent = mine ? 'Update my flag' : 'Flag it';
  state.flagging = l;
  $('#flag-modal').classList.add('on');
}

async function sendFlag(reasons) {
  const l = state.flagging;
  if (!l) return;
  try {
    await invoke('flag_listing', { id: l.id, reasons, note: reasons ? $('#flag-note').value : '' });
    $('#flag-modal').classList.remove('on');
    $('#listing-modal').classList.remove('on');
    toast(reasons ? 'Flagged. Your warning travels to people nearby with your reasons.' : 'Your flag is taken back.');
    refresh();
  } catch (e) { toast(String(e)); }
}

$('#flag-sheet').addEventListener('submit', (e) => {
  e.preventDefault();
  const bits = $$('#flag-reasons input:checked').reduce((acc, c) => acc | (1 << Number(c.value)), 0);
  if (!bits) { toast('Pick at least one reason.'); return; }
  sendFlag(bits);
});
$('#flag-unflag').addEventListener('click', () => sendFlag(0));
$('#flag-cancel').addEventListener('click', () => $('#flag-modal').classList.remove('on'));
$('#flag-modal').addEventListener('click', (e) => { if (e.target.id === 'flag-modal') e.currentTarget.classList.remove('on'); });

// ---------- Jobs ----------

state.jobsTab = 'all';
state.jobPhotos = [];

const openJobTerms = () => $('#job-terms-modal').classList.add('on');
$('#job-terms-open').addEventListener('click', openJobTerms);
$('#job-terms-open2').addEventListener('click', (e) => { e.preventDefault(); openJobTerms(); });
$('#job-terms-close').addEventListener('click', () => $('#job-terms-modal').classList.remove('on'));
$('#job-terms-modal').addEventListener('click', (e) => { if (e.target.id === 'job-terms-modal') e.currentTarget.classList.remove('on'); });

const peopleText = (n) => `${n} ${n === 1 ? 'person' : 'people'} needed`;

function jobCard(j) {
  const job = j.job;
  return el('article', { class: 'job' + (j.status === 'sold' || j.expired ? ' dim' : '') },
    el('button', { type: 'button', class: 'listing-open job-open', 'aria-label': `${j.title}, ${job.pay}`, onclick: () => openJob(j) },
      el('div', { class: 'job-top' },
        el('span', { class: 'job-cat', text: job.category }),
        statusTag(j),
        flagChip(j)),
      el('div', { class: 'job-title', text: j.title }),
      el('div', { class: 'job-pay', text: job.pay }),
      el('div', { class: 'listing-meta' },
        el('span', { text: peopleText(job.people) }),
        job.place ? el('span', { text: `· ${job.place}` }) : null,
        job.when ? el('span', { text: `· ${job.when}` }) : null),
      el('div', { class: 'listing-meta' },
        el('span', { text: j.mine ? 'You' : j.seller_name }),
        j.trusted && !j.mine ? mapleBadge() : null,
        repChips(j.seller_rep, true),
        el('span', { class: 'sub', text: `· ${when(j.listed_at)}` }))),
    j.mine && state.jobsTab === 'mine' ? el('div', { class: 'listing-foot' },
      el('span', { class: 'sub', text: j.expired ? 'Ran out: renew it to put it back up' : `${daysLeft(j.expires_at)} days left` }), ownerButtons(j)) : null);
}

async function openJob(j) {
  const sheet = $('#listing-sheet');
  const close = () => $('#listing-modal').classList.remove('on');
  const job = j.job;
  const photos = await Promise.all(j.photos.map((m, i) => mediaEl(m, j.photos_ready[i], 'it arrives over Wi-Fi.')));
  const listed = `Posted ${when(j.listed_at)}${j.changed_at ? ` · updated ${when(j.changed_at)}` : ''} · ${j.expired ? 'ran out' : `${daysLeft(j.expires_at)} days left`}`;
  const trail = j.mine ? null : j.hops === 0 ? 'Straight from them' : `Walked here through ${j.hops} ${j.hops === 1 ? 'person' : 'people'}`;
  const fact = (k, v) => v ? el('tr', {}, el('th', { scope: 'row', text: k }), el('td', { text: v })) : null;
  const email = job.email ? el('div', { class: 'job-email' },
    el('span', { class: 'mono', text: job.email }),
    el('button', { type: 'button', class: 'btn small ghost', text: 'Copy', onclick: async () => {
      try { await navigator.clipboard.writeText(job.email); toast('Email address copied.'); } catch (_) { toast(job.email); }
    } })) : null;
  sheet.replaceChildren(...[
    photos.length ? el('div', { class: 'lm-photos' + (photos.length === 1 ? ' one' : '') }, ...photos) : null,
    el('div', { class: 'lm-head' },
      el('div', { class: 'grow' },
        el('span', { class: 'job-cat', text: job.category }),
        el('h2', { id: 'lm-title', text: j.title }),
        el('div', { class: 'listing-price big', text: job.pay })),
      statusTag(j)),
    flagBlock(j),
    el('table', { class: 'receipt job-facts' }, el('tbody', {}, ...[
      fact('People needed', String(job.people)),
      fact('Where', job.place),
      fact('When', job.when),
    ].filter(Boolean))),
    j.text ? el('p', { class: 'lm-text', text: j.text }) : null,
    el('div', { class: 'lm-seller' }, avatar(j.seller_name, j.seller),
      el('div', { class: 'grow' },
        el('div', { class: 'pv-name' }, nameButton(j.mine ? 'You' : j.seller_name, j.seller), badgeRow(j.badges), j.trusted && !j.mine ? mapleBadge() : null),
        el('div', { class: 'sub', text: [listed, trail].filter(Boolean).join(' · ') }))),
    j.mine ? null : repBlock(j.seller_rep, j.seller_name),
    j.mine || j.status !== 'listed' || j.expired ? null : el('section', { class: 'buybox' },
      el('strong', { text: 'How to apply' }),
      el('div', { class: 'sub', text: job.email ? 'Email them, or send a private message. No resumes or documents travel through Treeline.' : 'Send them a private message. No resumes or documents travel through Treeline.' }),
      email),
    j.mine ? null : el('p', { class: 'caution', text: 'Never pay to get a job, and don’t send your government ID number, bank details or ID documents until you’ve met them and have a real offer. Treeline keeps no record of anything you agree.' }),
    el('div', { class: 'lm-actions' },
      j.mine ? ownerButtons(j, close) : el('button', { type: 'button', class: 'btn ghost', text: 'Message them', disabled: !j.can_message, title: j.can_message ? null : 'Their chat keys haven’t reached this computer yet.', onclick: () => messageSeller(j, close) }),
      j.mine ? null : flagButton(j),
      el('button', { type: 'button', class: 'btn ghost', text: 'Close', onclick: close })),
    el('p', { class: 'sub small' }, 'Treeline isn’t part of any job and holds no record of what you agree. ', el('button', { type: 'button', class: 'linkbtn', text: 'Job post terms', onclick: openJobTerms })),
  ].filter(Boolean));
  $('#listing-modal').classList.add('on');
}

async function renderJobs() {
  const restore = jobsFormState();
  try { await drawJobs(); } finally { restore(); }
}

function jobsFormState() {
  // Nothing in the jobs list takes typing today; keep the hook so redraws stay harmless.
  return () => {};
}

async function drawJobs() {
  let items;
  try {
    items = state.jobsTab === 'mine' ? (await invoke('my_listings')).filter((l) => l.job) : await invoke('jobs', { includeUnvouched: !$('#jobs-only-met').checked });
  } catch (e) { return; }
  // Kinds of work people nearby used, to pick from when posting.
  const cats = [...new Set(items.map((j) => j.job.category))].sort().slice(0, 50);
  $('#job-categories').replaceChildren(...cats.map((c) => el('option', { value: c })));
  const box = $('#jobs');
  if (!items.length) {
    box.replaceChildren(el('div', { class: 'empty' },
      el('strong', { text: state.jobsTab === 'mine' ? 'No job posts yet' : 'No jobs nearby yet' }),
      state.jobsTab === 'mine' ? 'Post a job: what the work is, how many people, and what it pays. It travels to people nearby like a post.' : 'Job posts show up as people’s phones and computers come into range.'));
    return;
  }
  box.replaceChildren(el('div', { class: 'job-list' }, ...items.map(jobCard)));
}

$$('[data-jobs-tab]').forEach((b) => b.addEventListener('click', () => {
  state.jobsTab = b.dataset.jobsTab;
  $$('[data-jobs-tab]').forEach((x) => x.classList.toggle('on', x === b));
  renderJobs();
}));
$('#jobs-only-met').addEventListener('change', renderJobs);

async function renderJobPhotos() {
  const box = $('#job-photos');
  const tiles = await Promise.all(state.jobPhotos.map(async (m, i) => el('div', { class: 'sellphoto' },
    await mediaEl(m, true),
    el('button', { type: 'button', class: 'remove', 'aria-label': 'Remove this photo', text: '×', onclick: () => { state.jobPhotos.splice(i, 1); renderJobPhotos(); } }))));
  const add = state.jobPhotos.length < 4 ? el('button', { type: 'button', class: 'sellphoto add', onclick: async () => {
    try {
      const m = await invoke('attach_listing_photo');
      if (!m) return;
      if (state.jobPhotos.some((x) => x.hash === m.hash)) { toast('That photo is already there.'); return; }
      state.jobPhotos.push(m); renderJobPhotos();
    } catch (e) { toast(String(e)); }
  } }, el('span', { class: 'big', text: '+' }), el('span', { text: 'Add a photo' }), el('span', { class: 'sub', text: `${state.jobPhotos.length} of 4` })) : null;
  box.replaceChildren(...tiles, add);
}

function openJobForm(on) {
  $('#job-form').hidden = !on;
  $('#job-open').hidden = on;
  if (on) { renderJobPhotos(); $('#job-title').focus(); }
}
$('#job-open').addEventListener('click', () => openJobForm(true));
$('#job-cancel').addEventListener('click', () => openJobForm(false));
$('#job-text').addEventListener('input', () => { $('#job-count').textContent = `${$('#job-text').value.length} / 1000`; });
$('#job-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!$('#job-rules').checked) { toast('Tick the box to confirm the job is real, legal and fair.'); return; }
  const btn = $('#job-post');
  btn.disabled = true;
  const v = (id) => $(id).value.trim();
  try {
    await invoke('publish_job', {
      title: v('#job-title'), text: v('#job-text'), category: v('#job-category'), people: Number($('#job-people').value) || 0,
      pay: v('#job-pay'), place: v('#job-place') || null, when: v('#job-when') || null, email: v('#job-email') || null,
      photos: state.jobPhotos.map((m) => m.hash),
    });
    toast('Job posted. It travels to people nearby.');
    ['#job-title', '#job-text', '#job-category', '#job-pay', '#job-place', '#job-when', '#job-email'].forEach((id) => { $(id).value = ''; });
    $('#job-people').value = '1';
    $('#job-rules').checked = false;
    state.jobPhotos = [];
    openJobForm(false);
    state.jobsTab = 'mine';
    $$('[data-jobs-tab]').forEach((x) => x.classList.toggle('on', x.dataset.jobsTab === 'mine'));
    renderJobs();
  } catch (err) { toast(String(err)); }
  btn.disabled = false;
});

// ---------- App lock ----------
// A PIN over the screens only: the background loop, events and Spaces keep
// running while it's locked.

state.locked = false;
state.lockInfo = { on: false, idle_minutes: 0, wait: 0, started: true };
let lastUse = Date.now();

function showLock(on) {
  state.locked = on;
  $('#lock-screen').hidden = !on;
  const app = document.querySelector('.app');
  if (app) { app.toggleAttribute('inert', on); app.setAttribute('aria-hidden', on ? 'true' : 'false'); }
  if (on) {
    // The forest and the "Made in Canada" line come from the sidebar, so
    // the lock screen always matches it (and the theme).
    const forest = $('#lock-forest');
    if (forest && !forest.firstChild) {
      const t = document.querySelector('.nav svg.treeline');
      if (t) forest.appendChild(t.cloneNode(true));
    }
    const foot = $('#lock-foot');
    if (foot && !foot.firstChild) {
      const m = document.querySelector('.nav .maker');
      if (m) foot.appendChild(m.cloneNode(true));
    }
    ['#listing-modal', '#flag-modal', '#lock-modal', '#terms-modal', '#job-terms-modal'].forEach((m) => $(m).classList.remove('on'));
    $('#lock-entry').value = '';
    $('#lock-msg').textContent = '';
    $('#lock-sub').textContent = state.lockInfo.started ? 'Still running underneath: messages and posts keep arriving.' : 'Your keys are locked. Treeline joins the mesh once you unlock it.';
    setTimeout(() => $('#lock-entry').focus(), 50);
  }
}

async function loadLock() {
  try { state.lockInfo = await invoke('lock_status'); } catch (_) { return; }
  $('#lock-now').hidden = !state.lockInfo.on;
  $('#lock-open').textContent = state.lockInfo.on ? 'App lock: on' : 'App lock';
}

$('#lock-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const pin = $('#lock-entry').value;
  if (!pin) return;
  $('#lock-go').disabled = true;
  $('#lock-msg').textContent = 'Checking…';
  try {
    const r = await invoke('lock_check', { pin });
    // Started just now with the keys unsealed: load everything afresh.
    if (r && r.started) { location.reload(); return; }
    showLock(false);
    lastUse = Date.now();
    refresh();
  } catch (err) {
    $('#lock-msg').textContent = String(err);
    $('#lock-entry').select();
  }
  $('#lock-go').disabled = false;
});

$('#lock-now').addEventListener('click', () => { if (state.lockInfo.on) showLock(true); });

['mousemove', 'mousedown', 'keydown', 'wheel', 'touchstart'].forEach((t) => document.addEventListener(t, () => { if (!state.locked) lastUse = Date.now(); }, { passive: true }));
setInterval(() => {
  const m = state.lockInfo.on && state.lockInfo.idle_minutes;
  if (m && !state.locked && Date.now() - lastUse > m * 60_000) showLock(true);
}, 10_000);

function openLockSettings() {
  const on = state.lockInfo.on;
  $('#lock-old-row').hidden = !on;
  $('#lock-pin-label').textContent = on ? 'New PIN or passphrase (leave blank to keep it)' : 'New PIN or passphrase (6 or more characters)';
  ['#lock-old', '#lock-pin', '#lock-pin2'].forEach((id) => { $(id).value = ''; });
  $('#lock-idle').value = String(on ? state.lockInfo.idle_minutes : 5);
  $('#lock-off').hidden = !on;
  $('#lock-save').textContent = on ? 'Save' : 'Turn on';
  $('#lock-modal').classList.add('on');
  (on ? $('#lock-old') : $('#lock-pin')).focus();
}
$('#lock-open').addEventListener('click', openLockSettings);
$('#lock-cancel').addEventListener('click', () => $('#lock-modal').classList.remove('on'));
$('#lock-sheet').addEventListener('submit', async (e) => {
  e.preventDefault();
  const on = state.lockInfo.on;
  const pin = $('#lock-pin').value, pin2 = $('#lock-pin2').value, old = $('#lock-old').value;
  const idle = Number($('#lock-idle').value);
  if (pin !== pin2) { toast('The two PINs don’t match.'); return; }
  $('#lock-save').disabled = true;
  try {
    $('#lock-save').textContent = 'Sealing your keys…';
    await invoke('lock_set', { old: on ? old : null, pin: pin || null, idleMinutes: idle });
    $('#lock-modal').classList.remove('on');
    toast(on ? 'App lock saved.' : 'App lock is on. Treeline asks for your PIN when it starts, and after time away.');
    await loadLock();
  } catch (err) { toast(String(err)); }
  $('#lock-save').disabled = false;
  $('#lock-save').textContent = state.lockInfo.on ? 'Save' : 'Turn on';
});
$('#lock-off').addEventListener('click', async () => {
  try {
    await invoke('lock_clear', { pin: $('#lock-old').value });
    $('#lock-modal').classList.remove('on');
    toast('App lock is off.');
    await loadLock();
  } catch (err) { toast(String(err)); }
});

// Locked from the start if the lock is on.
// (The screens stay hidden until we know, so nothing flashes up first.)
loadLock().then(() => { if (state.lockInfo.on && !state.lockInfo.just_unlocked) showLock(true); }).finally(() => document.body.classList.add('ready'));


// ---------- Your wallet, for getting paid ----------

const ICON_WALLET = '<rect x="3" y="6" width="18" height="13" rx="2"/><path d="M3 10h18"/><path d="M16 14.5h2"/><path d="M6 6l9-3 1.5 3"/>';

async function sendMyWallet(t) {
  let w = null;
  try { w = await invoke('my_wallet'); } catch (_) { /* none */ }
  if (!w) { toast('Add your wallet first: People › Your wallet, for getting paid.'); show('people'); return; }
  if (!(await askConfirm(`Send your ${w.coin} wallet to ${t.name}? They’ll see the address and a QR code so they can pay you.`, 'Send'))) return;
  try { await invoke('send_wallet', { to: t.id }); toast('Wallet sent.'); } catch (e) { toast(String(e)); }
  renderThread();
}

async function renderMyWallet() {
  let w = null;
  try { w = await invoke('my_wallet'); } catch (_) { return; }
  $('#mw-coin').value = w ? w.coin : '';
  $('#mw-address').value = w ? w.address : '';
  $('#mw-preview').replaceChildren(w ? await walletBlock(w, false, { title: `Your ${w.coin} wallet`, note: 'Kept on this computer only. Send it from a conversation when someone needs to pay you.', copied: 'Address copied.' }) : el('span', { class: 'sub', text: 'No wallet saved.' }));
}
$('#mw-save').addEventListener('click', async () => {
  try {
    await invoke('set_my_wallet', { coin: $('#mw-coin').value, address: $('#mw-address').value });
    toast($('#mw-address').value.trim() ? 'Wallet saved on this computer.' : 'Wallet removed.');
    renderMyWallet();
  } catch (e) { toast(String(e)); }
});
