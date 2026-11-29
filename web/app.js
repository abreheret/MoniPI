// MoniPI web page. Plain JavaScript, no build step. Charts: Apache ECharts (window.echarts).
//
// Reading order of the page, from what matters most: is everything fine (banner), what happens now, who uses
// what, then the history. Colors: blue is the Pi itself, the first 7 services of the configuration have one
// hue each, the same everywhere (cards, charts, shares); the other services and "the rest" are gray.
'use strict';
(() => {
  // ---------------------------------------------------------------- palette (validated, both modes chosen)
  const SERIES = {
    light: ['#2a78d6', '#eb6834', '#1baf7a', '#eda100', '#e87ba4', '#008300', '#6250d6', '#e34948'],
    dark: ['#3987e5', '#d95926', '#199e70', '#c98500', '#d55181', '#0ca30c', '#9085e9', '#e66767'],
  };
  const SEQUENTIAL = {
    light: ['#cde2fb', '#86b6ef', '#3987e5', '#1c5cab', '#0d366b'],
    dark: ['#0d366b', '#184f95', '#2a78d6', '#6da7ec', '#cde2fb'],
  };
  const RANGES = [
    { s: 3600, label: '1 h' }, { s: 21600, label: '6 h' }, { s: 86400, label: '24 h' }, { s: 604800, label: '7 j' },
    { s: 2592000, label: '30 j' }, { s: 31536000, label: '1 an' }, { s: 0, label: 'Tout' },
  ];
  const COLORED = 7; // services with a hue of their own

  const S = {
    meta: null,
    now: { ts: 0, values: {}, info: {} },
    range: 21600,
    custom: null, // { from, to } after a drag on a chart
    charts: [], // { chart } and { reload } of the current page
    hooks: [], // functions(sample) of the current page
    links: [], // time charts sharing a crosshair
    eventsP: null, // events of the current period (markers on the charts)
    session: { control: false, logged_in: false },
    renderId: 0,
  };

  // Address parameters (for links and screenshots): ?range=<seconds> and ?theme=light|dark.
  const URLP = new URLSearchParams(location.search);
  const store = {
    get: (k) => { try { return localStorage.getItem(k); } catch (_) { return null; } },
    set: (k, v) => { try { localStorage.setItem(k, v); } catch (_) { /* private mode */ } },
  };
  {
    const v = URLP.get('range') ?? store.get('monipi.range');
    const r = Number(v);
    if (v !== null && v !== '' && RANGES.some((x) => x.s === r)) S.range = r;
  }
  let theme = ['light', 'dark'].includes(URLP.get('theme')) ? URLP.get('theme') : store.get('monipi.theme') || 'auto';
  const applyTheme = () => {
    if (theme === 'auto') delete document.documentElement.dataset.theme;
    else document.documentElement.dataset.theme = theme;
  };
  applyTheme();

  // ---------------------------------------------------------------- small helpers
  const $ = (sel, el = document) => el.querySelector(sel);
  function h(tag, attrs, ...kids) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v == null || v === false) continue;
      if (k === 'class') el.className = v;
      else if (k === 'style') el.style.cssText = v;
      else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
      else el.setAttribute(k, v === true ? '' : v);
    }
    for (const c of kids.flat(Infinity)) {
      if (c == null || c === false) continue;
      el.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    return el;
  }
  const isDark = () => {
    const t = document.documentElement.dataset.theme;
    return t ? t === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
  };
  const cssVar = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
  // Slots in a fixed order, never past 8.
  const color = (i) => (isDark() ? SERIES.dark : SERIES.light)[Math.min(i, 7)];
  const nowSec = () => Math.floor(Date.now() / 1000);
  const svcIndex = (name) => S.meta.services.findIndex((s) => s.name === name);
  /** The service's hue (slots 2 to 8: slot 1, blue, is the Pi), or gray past the first 7. */
  const svcColor = (name) => { const i = svcIndex(name); return i >= 0 && i < COLORED ? color(i + 1) : cssVar('--muted'); };
  const swatch = (c) => h('span', { class: 'swatch', style: `background:${c}`, 'aria-hidden': 'true' });
  const svcHref = (name) => `#/service/${encodeURIComponent(name)}`;

  // ---------------------------------------------------------------- formatting
  const NF = {};
  const nf = (d) => (NF[d] ||= new Intl.NumberFormat('fr-FR', { maximumFractionDigits: d }));
  function bytes(v) {
    const u = ['o', 'Ko', 'Mo', 'Go', 'To'];
    let x = Math.abs(v); let i = 0;
    while (x >= 1024 && i < u.length - 1) { x /= 1024; i++; }
    return nf(i === 0 || x >= 100 ? 0 : 1).format(Math.sign(v) * x) + ' ' + u[i];
  }
  function unitOf(key) {
    const last = key.split('.').pop();
    if (['mem', 'cache', 'swap', 'used', 'free'].includes(last)) return 'bytes';
    if (['rx', 'tx', 'read', 'write', 'dl', 'ul'].includes(last)) return 'rate';
    if (last === 'ms') return 'ms';
    if (last === 'streams' || last === 'transcodes') return 'count';
    if (last === 'age') return 'hours';
    if (last === 'temp') return 'temp';
    if (last === 'freq') return 'mhz';
    if (['up', 'mounted', 'undervolt', 'tunnel', 'on'].includes(last)) return 'bool';
    if (last.startsWith('cpu') || last === 'iowait' || last === 'busy') return 'pct';
    // LLM of the Discord bot (NoeilPI): left-<model> = requests left in the rolling 24 h quota, the others = per hour.
    if (last.startsWith('left-')) return 'req';
    if (last.startsWith('calls-') || last === 'limited' || last === 'failed') return 'perhour';
    return 'num';
  }
  function fmt(unit, v) {
    if (v == null || Number.isNaN(v)) return '–';
    switch (unit) {
      case 'bytes': return bytes(v);
      case 'rate': return bytes(v) + '/s';
      case 'pct': return nf(Math.abs(v) < 10 ? 1 : 0).format(v) + ' %';
      case 'temp': return nf(1).format(v) + ' °C';
      case 'mhz': return nf(0).format(v) + ' MHz';
      case 'bool': return v >= 0.5 ? 'oui' : 'non';
      case 'volume': return bytes(v);
      case 'ms': return nf(0).format(v) + ' ms';
      case 'count': return nf(1).format(v);
      case 'req': return nf(0).format(v) + ' req.';
      case 'perhour': return nf(0).format(v) + ' /h';
      case 'hours': return v < 48 ? nf(1).format(v) + ' h' : nf(0).format(v / 24) + ' j';
      default: return nf(2).format(v);
    }
  }
  const DT = {
    full: new Intl.DateTimeFormat('fr-FR', { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }),
    day: new Intl.DateTimeFormat('fr-FR', { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' }),
    dayShort: new Intl.DateTimeFormat('fr-FR', { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' }),
    time: new Intl.DateTimeFormat('fr-FR', { hour: '2-digit', minute: '2-digit', second: '2-digit' }),
    hm: new Intl.DateTimeFormat('fr-FR', { hour: '2-digit', minute: '2-digit' }),
  };
  const fmtTs = (ts, step) => (step >= 86400 ? DT.dayShort : DT.full).format(new Date(ts * 1000));
  function duration(s) {
    if (s == null || s < 0) return '–';
    const d = Math.floor(s / 86400); const hh = Math.floor((s % 86400) / 3600); const m = Math.floor((s % 3600) / 60);
    if (d) return `${d} j ${hh} h`;
    if (hh) return `${hh} h ${m} min`;
    return `${m} min`;
  }
  function ago(ts) {
    const s = nowSec() - ts;
    if (s < 60) return "à l'instant";
    if (s < 3600) return `il y a ${Math.floor(s / 60)} min`;
    if (s < 86400) return `il y a ${Math.floor(s / 3600)} h`;
    return DT.full.format(new Date(ts * 1000));
  }
  const sameDay = (a, b) => new Date(a * 1000).toDateString() === new Date(b * 1000).toDateString();
  function dayLabel(ts) {
    const now = nowSec();
    if (sameDay(ts, now)) return "Aujourd'hui";
    if (sameDay(ts, now - 86400)) return 'Hier';
    const t = DT.day.format(new Date(ts * 1000));
    return t.charAt(0).toUpperCase() + t.slice(1);
  }
  const span = (c) => `${DT.full.format(new Date(c.from * 1000))} → ${(sameDay(c.from, c.to) ? DT.hm : DT.full).format(new Date(c.to * 1000))}`;
  const localDay = (ts) => { const d = new Date(ts * 1000); return `${d.getUTCFullYear()}-${String(d.getUTCMonth() + 1).padStart(2, '0')}-${String(d.getUTCDate()).padStart(2, '0')}`; };

  const svcOf = (name) => S.meta.services.find((s) => s.name === name);
  const diskOf = (name) => S.meta.disks.find((d) => d.name === name);
  function label(key) {
    const p = key.split('.');
    const last = p[p.length - 1];
    const L = {
      cpu: 'Processeur', iowait: 'Attente disque', load1: 'Charge (1 min)', mem: 'Mémoire', cache: 'Cache',
      swap: 'Swap', temp: 'Température', freq: 'Fréquence', undervolt: 'Sous-tension', rx: 'Reçu', tx: 'Envoyé',
      used: 'Utilisé', free: 'Libre', read: 'Lecture', write: 'Écriture', busy: 'Occupé', up: 'En marche', mounted: 'Monté',
      dl: 'Téléchargement', ul: 'Envoi', ms: 'Temps de réponse', age: 'Âge',
      streams: 'Lectures', transcodes: 'Transcodages', tunnel: 'Tunnel VPN', on: 'En marche (décision)',
      'calls-mod': 'Modération', 'calls-chat': 'Chat', 'calls-tr': 'Traduction',
      limited: 'Quota atteint (modèle suivant)', failed: 'Sans réponse',
    };
    if (p[0] === 'sys' && /^cpu\d+$/.test(last)) return 'Cœur ' + (Number(last.slice(3)) + 1);
    if (last.startsWith('left-')) return last.slice(5);
    return L[last] || key;
  }
  const STATE_FR = { active: 'en marche', inactive: 'arrêté', failed: 'en échec', activating: 'en démarrage', deactivating: "en cours d'arrêt", reloading: 'rechargement' };
  const KIND_FR = { boot: 'Démarrage', service: 'Service', restart: 'Relance', container: 'Conteneur', disk: 'Disque', monipi: 'MoniPI', action: 'Action', vpn: 'VPN', plex: 'Plex' };
  const VERB_FR = { start: 'démarrage', stop: 'arrêt', restart: 'redémarrage' };
  const DEC_FR = { transcode: 'transcodage', 'direct stream': 'flux direct', 'direct play': 'lecture directe' };
  function eventText(e) {
    const d = e.detail;
    let m = /^(\w+) -> (\w+) \((\S+)\)$/.exec(d);
    if (m) return `${STATE_FR[m[1]] || m[1]} → ${STATE_FR[m[2]] || m[2]}`;
    if ((m = /^restarted by systemd \((\d+) in all\)$/.exec(d))) return `relancé par systemd (${m[1]} au total)`;
    if ((m = /^mounted \((.+)\)$/.exec(d))) return `monté (${m[1]})`;
    if ((m = /^started \(version (.+)\)$/.exec(d))) return `démarré (version ${m[1]})`;
    if (e.kind === 'plex') {
      const f = d.split(' · ');
      if (f[0] === 'start') return `lecture : ${f[1]} (${f[2]}, ${f[3]}, ${DEC_FR[f[4]] || f[4]})`;
      if (f[0] === 'stop') return `fin : ${f[1]} (${f[2]}, ${f[3]})`;
    }
    if (e.kind === 'vpn') {
      if (d === 'connected') return 'tunnel connecté';
      if (d === 'restarting (unhealthy)') return 'tunnel relancé (ne répondait plus)';
      if ((m = /^public address (\S+) \((.*)\)$/.exec(d))) return `nouvelle adresse publique ${m[1]} (${m[2]})`;
    }
    if ((m = /^(start|stop|restart) asked from (.+)$/.exec(d))) return `${VERB_FR[m[1]]} demandé depuis ${m[2]}`;
    if ((m = /^(start|stop|restart) refused \((.*)\)$/.exec(d))) return `${VERB_FR[m[1]]} refusé : ${m[2]}`;
    return { started: 'lancé', stopped: 'arrêté', recreated: 'recréé (mise à jour ou redémarrage)', 'not mounted': 'non monté', 'system started': 'la Pi a démarré' }[d] || d;
  }
  function subjectText(e) {
    if (e.kind === 'boot') return S.meta.host || 'Pi';
    return svcOf(e.subject)?.label || diskOf(e.subject)?.label || e.subject;
  }

  // ---------------------------------------------------------------- status (icon + label, never color alone)
  const ICON = {
    good: '<circle cx="6" cy="6" r="5"/>',
    warning: '<path d="M6 1 11 10H1Z"/>',
    serious: '<path d="M6 .5 11.5 6 6 11.5.5 6Z"/>',
    critical: '<path d="M3.5 1h5L11 3.5v5L8.5 11h-5L1 8.5v-5Z"/>',
    off: '<circle cx="6" cy="6" r="4.5" fill="none" stroke-width="1.5"/>',
  };
  function statusIcon(kind, size = 12) {
    const c = kind === 'off' ? cssVar('--muted') : cssVar('--' + kind);
    const el = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    el.setAttribute('width', size); el.setAttribute('height', size); el.setAttribute('viewBox', '0 0 12 12');
    el.setAttribute('aria-hidden', 'true');
    el.innerHTML = ICON[kind]; // fixed markup, no data
    el.setAttribute('fill', c); el.setAttribute('stroke', c);
    return el;
  }
  const status = (kind, text) => h('span', { class: 'status' }, statusIcon(kind), text);
  function svcStatus(svc, up) {
    if (up == null) return status('off', 'inconnu');
    if (up >= 0.5) return status('good', svc.on_demand ? 'en cours' : 'en marche');
    return svc.on_demand ? status('off', 'en attente') : status('critical', 'arrêté');
  }

  // ---------------------------------------------------------------- API
  async function getJSON(url) {
    const r = await fetch(url, { cache: 'no-store' });
    if (!r.ok) throw new Error(`${r.status} ${await r.text()}`);
    return r.json();
  }
  async function postJSON(url, body) {
    const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-MoniPI': '1' }, body: JSON.stringify(body || {}) });
    const text = await r.text();
    if (!r.ok) throw new Error(text || r.status);
    return text ? JSON.parse(text) : {};
  }
  function bounds() {
    if (S.custom) return { ...S.custom };
    const to = nowSec();
    const from = S.range ? to - S.range : Math.min(S.meta.first ?? to - 3600, to - 3600);
    return { from, to };
  }
  function fetchSeries(keys, { from, to, points = 800, step } = bounds()) {
    const q = new URLSearchParams({ keys: keys.join(','), from, to });
    if (step) q.set('step', step); else q.set('points', points);
    return getJSON('/api/series?' + q);
  }
  const lineOf = (data, key) => data.series.find((s) => s.key === key);
  function mean(arr) { let s = 0; let n = 0; for (const v of arr) if (v != null) { s += v; n++; } return n ? s / n : null; }
  function max(arr) { let m = null; for (const v of arr) if (v != null && (m == null || v > m)) m = v; return m; }
  /** Events of the period, fetched once per page (vertical markers on the charts). */
  function periodEvents() {
    if (!S.eventsP) {
      const { from, to } = bounds();
      S.eventsP = getJSON('/api/events?' + new URLSearchParams({ from, to: to + 60, limit: 1000 })).catch(() => []);
    }
    return S.eventsP;
  }
  /** System-wide markers: boots, actions from this page, restarts by systemd, recreated containers, disks. */
  const SYSTEM_MARKS = (e) => ['boot', 'action', 'restart', 'disk'].includes(e.kind) || (e.kind === 'container' && e.detail === 'recreated');

  // ---------------------------------------------------------------- charts: common parts
  function chartTheme() {
    return {
      ink: cssVar('--ink'), ink2: cssVar('--ink-2'), muted: cssVar('--muted'), grid: cssVar('--grid'),
      axis: cssVar('--axis'), surface: cssVar('--surface'), ring: cssVar('--ring'),
    };
  }
  function newChart(el, linked = false) {
    const chart = echarts.init(el, null, { renderer: 'canvas' });
    S.charts.push({ chart });
    if (linked) linkTime(chart, el);
    return chart;
  }
  function tooltipBase(t) {
    return {
      trigger: 'axis',
      axisPointer: { type: 'line', lineStyle: { color: t.axis, width: 1 } },
      backgroundColor: t.surface, borderColor: t.ring, borderWidth: 1, padding: [8, 10],
      textStyle: { color: t.ink, fontFamily: cssVar('--font'), fontSize: 12 },
      extraCssText: 'box-shadow: 0 4px 16px rgba(0,0,0,.12); border-radius: 8px;',
    };
  }
  // Tooltip rows: a short line key, the value first (strong), the label after (secondary).
  function tipRows(title, rows) {
    return h('div', null,
      h('div', { style: `color:${cssVar('--ink-2')};margin-bottom:4px` }, title),
      rows.map((r) => h('div', { style: 'display:flex;align-items:center;gap:8px;line-height:1.6' },
        h('span', { style: `display:inline-block;width:12px;height:2px;border-radius:1px;background:${r.color}` }),
        h('b', { style: 'font-weight:600' }, r.value),
        h('span', { style: `color:${cssVar('--ink-2')}` }, r.label),
        r.extra ? h('span', { style: `color:${cssVar('--muted')}` }, r.extra) : null)));
  }
  function axes(t, unit, { yMax, yMin = 0, xMin, xMax } = {}) {
    const lab = { color: t.muted, fontSize: 11 };
    return {
      xAxis: {
        type: 'time', min: xMin, max: xMax,
        axisLine: { lineStyle: { color: t.axis } }, axisTick: { show: false },
        axisLabel: { ...lab, hideOverlap: true }, splitLine: { show: false },
      },
      yAxis: {
        // A capacity as maximum (memory, a disk) gets 4 equal steps, so that its label never collides with
        // a rounded one just below.
        type: 'value', min: yMin, max: yMax, splitNumber: 4,
        interval: unit === 'bool' ? 1 : yMax && (unit === 'bytes' || unit === 'rate') ? (yMax - (yMin || 0)) / 4 : undefined,
        // Whole numbers (requests): never a step of 0.25, whose rounded labels would repeat.
        minInterval: unit === 'req' || unit === 'perhour' ? 1 : undefined,
        axisLabel: { ...lab, formatter: (v) => (unit === 'bool' ? (v >= 1 ? 'oui' : v <= 0 ? 'non' : '') : fmt(unit, v)) },
        splitLine: { lineStyle: { color: t.grid, width: 1 } },
      },
    };
  }
  /** Events as thin vertical lines; their text shows when the pointer is on the line. */
  function markLine(events, t) {
    if (!events || !events.length) return undefined;
    return {
      symbol: ['none', 'none'], animation: false,
      lineStyle: { color: t.muted, width: 1, type: 'solid', opacity: 0.6 },
      label: { show: false },
      emphasis: { lineStyle: { width: 2, opacity: 1 }, label: { show: true, position: 'insideEndTop', color: t.ink2, fontSize: 11, formatter: (p) => p.name } },
      data: events.map((e) => ({ xAxis: e.ts * 1000, name: `${DT.hm.format(new Date(e.ts * 1000))} · ${subjectText(e)} : ${eventText(e)}` })),
    };
  }

  // ---------------------------------------------------------------- charts: shared crosshair, drag to zoom
  const isMouse = (ev) => ev && !(typeof TouchEvent !== 'undefined' && ev instanceof TouchEvent) && ev.pointerType !== 'touch';
  function hideCross() { for (const l of S.links) l.line.style.display = 'none'; }
  function showCross(tMs, src) {
    for (const l of S.links) {
      if (l === src) { l.line.style.display = 'none'; continue; }
      let x = null;
      try { x = l.chart.convertToPixel({ xAxisIndex: 0 }, tMs); } catch (_) { /* chart not drawn yet */ }
      if (x == null || Number.isNaN(x) || x < 0 || x > l.el.clientWidth) { l.line.style.display = 'none'; continue; }
      l.line.style.left = `${Math.round(x)}px`;
      l.line.style.display = 'block';
    }
  }
  /** Hovering one time chart draws the same instant on the others; dragging across one zooms the page. */
  function linkTime(chart, el) {
    const line = h('div', { class: 'xhair', 'aria-hidden': 'true' });
    const sel = h('div', { class: 'xsel', 'aria-hidden': 'true' });
    el.append(line, sel);
    const link = { chart, el, line };
    S.links.push(link);
    const zr = chart.getZr();
    const inGrid = (e) => { try { return chart.containPixel('grid', [e.offsetX, e.offsetY]); } catch (_) { return false; } };
    let drag = null;
    zr.on('mousemove', (e) => {
      if (drag != null) {
        sel.style.left = `${Math.min(drag, e.offsetX)}px`;
        sel.style.width = `${Math.abs(e.offsetX - drag)}px`;
      }
      if (!inGrid(e)) { hideCross(); return; }
      showCross(chart.convertFromPixel({ xAxisIndex: 0 }, e.offsetX), link);
    });
    zr.on('globalout', () => { hideCross(); drag = null; sel.style.display = 'none'; });
    zr.on('mousedown', (e) => {
      if (!isMouse(e.event) || (e.event && e.event.button !== 0) || !inGrid(e)) return;
      drag = e.offsetX;
      sel.style.left = `${drag}px`; sel.style.width = '0'; sel.style.display = 'block';
    });
    zr.on('mouseup', (e) => {
      if (drag == null) return;
      const x0 = Math.min(drag, e.offsetX); const x1 = Math.max(drag, e.offsetX);
      drag = null; sel.style.display = 'none';
      if (x1 - x0 < 8) return;
      const t0 = Math.floor(chart.convertFromPixel({ xAxisIndex: 0 }, x0) / 1000);
      const t1 = Math.ceil(chart.convertFromPixel({ xAxisIndex: 0 }, x1) / 1000);
      if (t1 - t0 >= 60) setCustom(t0, t1);
    });
  }
  function setCustom(from, to) {
    S.custom = { from, to };
    drawRanges();
    render(true);
  }
  function clearCustom() {
    if (!S.custom) return;
    S.custom = null;
    drawRanges();
    render(true);
  }

  // ---------------------------------------------------------------- charts: cards
  /** A card: title, current value, a "Tableau" switch (the chart's values as a table), the chart. */
  function cardShell({ title, sub, full, size }) {
    const nowEl = h('span', { class: 'now' });
    const tableBtn = h('button', { type: 'button', class: 'tbl-btn', 'aria-expanded': 'false', title: 'Voir les valeurs en tableau' }, 'Tableau');
    const chartEl = h('div', { class: 'chart' + (size ? ' ' + size : '') });
    const stateEl = h('div', { class: 'state' }, 'Chargement…');
    const tableBox = h('div', { class: 'scroll', hidden: true });
    const card = h('section', { class: 'card chart-card loading' + (full ? ' full' : '') },
      h('div', { class: 'card-head' }, h('h3', null, title), h('span', { class: 'head-right' }, nowEl, tableBtn)),
      sub ? h('div', { class: 'sub' }, sub) : null, chartEl, stateEl, tableBox);
    chartEl.style.display = 'none';
    let fill = null;
    tableBtn.addEventListener('click', () => {
      const open = tableBox.hidden;
      tableBox.hidden = !open;
      tableBtn.setAttribute('aria-expanded', String(open));
      tableBtn.classList.toggle('on', open);
      if (open && fill) fill();
    });
    return { card, chartEl, stateEl, tableBox, nowEl, setFill: (f) => { fill = f; }, refresh: () => { if (!tableBox.hidden && fill) fill(); } };
  }
  function valuesTable(box, data, heads, rowsOf) {
    const rows = [];
    for (let j = data.ts.length - 1; j >= 0 && rows.length < 300; j--) {
      const cells = rowsOf(j);
      if (!cells) continue;
      rows.push(h('tr', null, h('td', null, fmtTs(data.ts[j], data.step)), cells.map((c) => h('td', { class: 'num' }, c))));
    }
    box.replaceChildren(h('table', null, h('thead', null, h('tr', null, h('th', null, 'Date'), heads.map((x) => h('th', { class: 'num' }, x)))), h('tbody', null, rows)));
  }

  /**
   * One time chart. lines: [{key, label, color?}] (at most 8). Options: unit (else from the first key), band
   * (min-max wash around a single line, on by default), area, step, yMax, yMin, size, full, sub, marks (filter
   * of the page's events drawn as markers).
   */
  function timeCard(title, lines, opts = {}) {
    const unit = opts.unit || unitOf(lines[0].key);
    const c = cardShell({ title, sub: opts.sub, full: opts.full, size: opts.size });
    let chart = null; let data = null; let win = null; let marks = null;
    const colorOf = (l, i) => l.color || color(l.slot ?? i);
    const showNow = () => { if (lines.length === 1) c.nowEl.textContent = fmt(unit, S.now.values[lines[0].key]); };

    function option() {
      const t = chartTheme();
      const ts = data.ts.map((x) => x * 1000);
      const single = lines.length === 1;
      const series = [];
      lines.forEach((l, i) => {
        const s = lineOf(data, l.key);
        const col = colorOf(l, i);
        if (single && opts.band !== false) {
          // min-max wash: an invisible low line, then (high - low) stacked on it.
          series.push({ name: '_lo', type: 'line', stack: 'band', symbol: 'none', silent: true, lineStyle: { opacity: 0 },
            data: ts.map((x, j) => [x, s.lo[j]]), tooltip: { show: false } });
          series.push({ name: '_band', type: 'line', stack: 'band', symbol: 'none', silent: true, lineStyle: { opacity: 0 },
            areaStyle: { color: col, opacity: 0.12 }, data: ts.map((x, j) => [x, s.hi[j] == null || s.lo[j] == null ? null : s.hi[j] - s.lo[j]]) });
        }
        series.push({
          name: l.label, type: 'line', symbol: 'none', showSymbol: false, connectNulls: false, step: opts.step ? 'end' : false,
          lineStyle: { width: 2, color: col, cap: 'round', join: 'round' }, itemStyle: { color: col },
          areaStyle: opts.area || (single && opts.band === false) ? { color: col, opacity: 0.1 } : undefined,
          emphasis: { disabled: true }, data: ts.map((x, j) => [x, s.mean[j]]),
        });
      });
      series[series.length - 1].markLine = markLine(marks, t);
      return {
        animation: false,
        grid: { left: 8, right: 12, top: lines.length > 1 ? 34 : 14, bottom: 4, containLabel: true },
        legend: lines.length > 1 ? {
          top: 0, left: 0, icon: 'rect', itemWidth: 14, itemHeight: 2, itemGap: 16,
          textStyle: { color: t.ink2, fontSize: 12 }, data: lines.map((l) => l.label),
        } : undefined,
        ...axes(t, unit, { yMax: opts.yMax, yMin: opts.yMin, xMin: win.from * 1000, xMax: win.to * 1000 }),
        tooltip: {
          ...tooltipBase(t),
          formatter: (ps) => {
            const j = ps[0]?.dataIndex ?? 0;
            const rows = lines.map((l, i) => {
              const s = lineOf(data, l.key);
              const range = single && s.lo[j] != null && s.lo[j] !== s.hi[j] ? `(${fmt(unit, s.lo[j])} – ${fmt(unit, s.hi[j])})` : '';
              return { color: colorOf(l, i), value: fmt(unit, s.mean[j]), label: l.label, extra: range };
            });
            return tipRows(fmtTs(data.ts[j], data.step), rows);
          },
        },
        series,
      };
    }
    c.setFill(() => valuesTable(c.tableBox, data, lines.map((l) => l.label), (j) => {
      const vals = lines.map((l) => lineOf(data, l.key).mean[j]);
      return vals.every((v) => v == null) ? null : vals.map((v) => fmt(unit, v));
    }));

    async function load() {
      c.card.classList.add('loading');
      try {
        win = bounds();
        const [d, evs] = await Promise.all([fetchSeries(lines.map((l) => l.key), { ...win, step: opts.stepSecs }), opts.marks ? periodEvents() : null]);
        data = d;
        marks = evs ? evs.filter(opts.marks) : null;
        const any = data.series.some((s) => s.mean.some((v) => v != null));
        c.stateEl.style.display = any ? 'none' : '';
        c.stateEl.textContent = 'Pas de données sur cette période.';
        c.chartEl.style.display = any ? '' : 'none';
        if (any) {
          if (!chart) chart = newChart(c.chartEl, true);
          chart.setOption(option(), true);
          chart.resize();
        }
        c.refresh();
      } catch (e) {
        c.stateEl.style.display = '';
        c.stateEl.textContent = 'Erreur : ' + e.message;
      }
      c.card.classList.remove('loading');
      showNow();
    }

    // Live: in raw resolution, each sample is appended and the window slides (not on a zoomed period).
    function onSample(sample) {
      showNow();
      if (!data || !chart || S.custom || data.step !== S.meta.interval) return;
      const ts = sample.ts;
      if (ts <= data.ts[data.ts.length - 1]) return;
      data.ts.push(ts);
      for (const l of lines) {
        const s = lineOf(data, l.key);
        const v = sample.values[l.key] ?? null;
        s.mean.push(v); s.lo.push(v); s.hi.push(v);
      }
      win = { from: ts - (win.to - win.from), to: ts };
      while (data.ts.length && data.ts[0] < win.from) {
        data.ts.shift();
        for (const s of data.series) { s.mean.shift(); s.lo.shift(); s.hi.shift(); }
      }
      chart.setOption(option(), true);
    }
    S.hooks.push(onSample);
    S.charts.push({ reload: load });
    load();
    return c.card;
  }

  /**
   * One metric of every service, stacked, on top of the total it is part of (the CPU, the used memory, the
   * disks' reads or writes): the total height is the Pi's. The first 7 services keep their hue in every chart,
   * whatever the period (color follows the service, never its rank); the others and what no service owns (kernel,
   * other programs) are grouped in gray, detailed in the tooltip. Clicking a name in the legend hides it.
   */
  function byServiceCard({ title, sub, metric, unit, totalKeys, scale = (v) => v }) {
    const top = S.meta.services.slice(0, COLORED);
    const rest = S.meta.services.slice(COLORED);
    const svcKey = (s) => `svc.${s.name}.${metric}`;
    const keys = [...totalKeys, ...S.meta.services.map(svcKey)];
    const c = cardShell({ title, full: true, size: 'tall',
      sub: `${sub} En gris : ${rest.map((s) => s.label).join(', ')}${rest.length ? ', ' : ''}le noyau et les programmes hors services. Cliquez sur un nom pour le masquer.` });
    let chart = null; let data = null; let win = null; let layers = null; let total = null; let grays = null; let marks = null;

    function compute() {
      total = data.ts.map((_, j) => {
        let t = null;
        for (const k of totalKeys) { const v = lineOf(data, k).mean[j]; if (v != null) t = (t ?? 0) + v; }
        return t;
      });
      const val = (s) => lineOf(data, svcKey(s)).mean.map((v) => (v == null ? null : scale(v)));
      const per = top.map(val);
      grays = rest.map((s) => ({ label: s.label, vals: val(s) }));
      // Samples of the total and of the services are not taken at the very same instant: never below zero.
      const other = total.map((v, j) => (v == null ? null : Math.max(0, v - per.reduce((a, x) => a + (x[j] ?? 0), 0))));
      layers = [...top.map((s, i) => ({ label: s.label, color: color(i + 1), vals: per[i] })),
        { label: 'Autres', color: cssVar('--muted'), vals: other }];
    }
    function option() {
      const t = chartTheme();
      const ts = data.ts.map((x) => x * 1000);
      const series = layers.map((l) => ({
        name: l.label, type: 'line', stack: 'total', symbol: 'none', showSymbol: false, connectNulls: false,
        lineStyle: { width: 1.5, color: l.color }, itemStyle: { color: l.color },
        areaStyle: { color: l.color, opacity: 0.28 }, emphasis: { disabled: true },
        data: ts.map((x, j) => [x, l.vals[j]]),
      }));
      series[series.length - 1].markLine = markLine(marks, t);
      return {
        animation: false,
        grid: { left: 8, right: 12, top: 40, bottom: 4, containLabel: true },
        legend: { top: 0, left: 0, icon: 'rect', itemWidth: 14, itemHeight: 8, itemGap: 14, textStyle: { color: t.ink2, fontSize: 12 } },
        ...axes(t, unit, { xMin: win.from * 1000, xMax: win.to * 1000 }),
        tooltip: {
          ...tooltipBase(t),
          formatter: (ps) => {
            const j = ps[0]?.dataIndex ?? 0;
            const rows = [];
            for (const l of layers.filter((x) => x.vals[j] != null).sort((a, b) => b.vals[j] - a.vals[j])) {
              rows.push({ color: l.color, value: fmt(unit, l.vals[j]), label: l.label });
              if (l.label !== 'Autres') continue;
              for (const g of grays.filter((x) => x.vals[j] > 0).sort((a, b) => b.vals[j] - a.vals[j])) {
                rows.push({ color: 'transparent', value: fmt(unit, g.vals[j]), label: `dont ${g.label}` });
              }
            }
            return tipRows(`${fmtTs(data.ts[j], data.step)} · total ${fmt(unit, total[j])}`, rows);
          },
        },
        series,
      };
    }
    c.setFill(() => valuesTable(c.tableBox, data, ['Total', ...layers.map((l) => l.label)],
      (j) => (total[j] == null ? null : [fmt(unit, total[j]), ...layers.map((l) => fmt(unit, l.vals[j]))])));

    async function load() {
      c.card.classList.add('loading');
      try {
        win = bounds();
        const [d, evs] = await Promise.all([fetchSeries(keys, { ...win, points: 400 }), periodEvents()]);
        data = d;
        marks = evs.filter(SYSTEM_MARKS);
        compute();
        const any = total.some((v) => v != null);
        c.stateEl.style.display = any ? 'none' : '';
        c.stateEl.textContent = 'Pas de données sur cette période.';
        c.chartEl.style.display = any ? '' : 'none';
        if (any) {
          if (!chart) chart = newChart(c.chartEl, true);
          chart.setOption(option(), true);
          chart.resize();
        }
        c.refresh();
      } catch (e) {
        c.stateEl.style.display = '';
        c.stateEl.textContent = 'Erreur : ' + e.message;
      }
      c.card.classList.remove('loading');
    }
    S.charts.push({ reload: load });
    load();
    return c.card;
  }

  function sparkline(el, ts, vals, unit, col) {
    const chart = newChart(el);
    const t = chartTheme();
    chart.setOption({
      animation: false,
      grid: { left: 0, right: 0, top: 2, bottom: 2 },
      xAxis: { type: 'time', show: false }, yAxis: { type: 'value', show: false, min: 0 },
      tooltip: { ...tooltipBase(t), formatter: (ps) => tipRows(fmtTs(ts[ps[0].dataIndex], 60), [{ color: col, value: fmt(unit, vals[ps[0].dataIndex]), label: '' }]) },
      series: [{ type: 'line', symbol: 'none', lineStyle: { width: 2, color: col }, areaStyle: { color: col, opacity: 0.1 }, emphasis: { disabled: true },
        data: ts.map((x, j) => [x * 1000, vals[j]]) }],
    });
    return chart;
  }

  // Ranked bars, one hue (identity is the label, not the color).
  function barsCard(title, sub, items, unit) {
    const el = h('div', { class: 'chart', style: `height:${Math.max(120, items.length * 30 + 20)}px` });
    const card = h('section', { class: 'card' }, h('div', { class: 'card-head' }, h('h3', null, title)), h('div', { class: 'sub' }, sub), el);
    requestAnimationFrame(() => {
      const chart = newChart(el);
      const t = chartTheme();
      const sorted = [...items].sort((a, b) => (b.value ?? -1) - (a.value ?? -1));
      chart.setOption({
        animation: false,
        grid: { left: 8, right: 70, top: 4, bottom: 4, containLabel: true },
        xAxis: { type: 'value', show: false, min: 0 },
        yAxis: { type: 'category', inverse: true, data: sorted.map((x) => x.label), axisLine: { show: false }, axisTick: { show: false }, axisLabel: { color: t.ink2, fontSize: 12 } },
        tooltip: { ...tooltipBase(t), trigger: 'item', formatter: (p) => tipRows(sorted[p.dataIndex].label, [{ color: color(0), value: fmt(unit, sorted[p.dataIndex].value), label: 'en moyenne' }]) },
        series: [{ type: 'bar', barMaxWidth: 16, itemStyle: { color: color(0), borderRadius: [0, 4, 4, 0] }, emphasis: { itemStyle: { opacity: 0.85 } },
          label: { show: true, position: 'right', color: t.ink2, fontSize: 12, formatter: (p) => fmt(unit, sorted[p.dataIndex].value) },
          data: sorted.map((x) => x.value) }],
      });
      chart.on('click', (p) => { const s = S.meta.services.find((x) => x.label === sorted[p.dataIndex].label); if (s) location.hash = svcHref(s.name); });
    });
    return card;
  }

  // One cell per day over a year, one hue light -> dark.
  function calendarCard(title, sub, key, how, unit) {
    const el = h('div', { class: 'chart', style: 'height:170px' });
    const card = h('section', { class: 'card' }, h('div', { class: 'card-head' }, h('h3', null, title)), h('div', { class: 'sub' }, sub), el);
    const to = nowSec();
    const from = to - 365 * 86400;
    fetchSeries([key], { from, to, step: 86400 }).then((data) => {
      const s = data.series[0];
      const pts = data.ts.map((ts, j) => [localDay(ts), how === 'max' ? s.hi[j] : s.mean[j]]).filter((p) => p[1] != null);
      const t = chartTheme();
      const vmax = Math.max(1, ...pts.map((p) => p[1]));
      const chart = newChart(el);
      chart.setOption({
        animation: false,
        tooltip: { ...tooltipBase(t), trigger: 'item', formatter: (p) => tipRows(DT.dayShort.format(new Date(p.value[0] + 'T12:00:00Z')), [{ color: color(0), value: fmt(unit, p.value[1]), label: how === 'max' ? 'maximum' : 'moyenne' }]) },
        visualMap: { show: false, min: how === 'max' ? Math.min(...pts.map((p) => p[1]), vmax) : 0, max: vmax, inRange: { color: isDark() ? SEQUENTIAL.dark : SEQUENTIAL.light } },
        calendar: {
          range: [localDay(from + 86400), localDay(to)], top: 22, left: 30, right: 8, bottom: 4, cellSize: ['auto', 14],
          splitLine: { show: false }, itemStyle: { color: t.surface, borderColor: t.surface, borderWidth: 2 },
          yearLabel: { show: false },
          dayLabel: { firstDay: 1, color: t.muted, fontSize: 10, nameMap: ['D', 'L', 'M', 'M', 'J', 'V', 'S'] },
          monthLabel: { color: t.muted, fontSize: 10, nameMap: ['janv.', 'févr.', 'mars', 'avr.', 'mai', 'juin', 'juil.', 'août', 'sept.', 'oct.', 'nov.', 'déc.'] },
        },
        series: [{ type: 'heatmap', coordinateSystem: 'calendar', data: pts }],
      });
    }).catch((e) => el.replaceWith(h('div', { class: 'state' }, 'Erreur : ' + e.message)));
    return card;
  }

  function volumeCard(title, rx, tx) {
    const range = bounds();
    const sp = range.to - range.from;
    const step = sp <= 2 * 86400 ? 3600 : sp <= 400 * 86400 ? 86400 : 604800;
    const per = { 3600: 'heure', 86400: 'jour', 604800: 'semaine' }[step];
    const el = h('div', { class: 'chart' });
    const card = h('section', { class: 'card' }, h('div', { class: 'card-head' }, h('h3', null, `${title} par ${per}`)), h('div', { class: 'sub' }, 'Volume échangé (moyenne du débit × durée)'), el);
    fetchSeries([rx, tx], { ...range, step }).then((data) => {
      const t = chartTheme();
      const vol = (key) => lineOf(data, key).mean.map((x) => (x == null ? null : x * step));
      const a = vol(rx); const b = vol(tx);
      const chart = newChart(el);
      chart.setOption({
        animation: false,
        grid: { left: 8, right: 12, top: 34, bottom: 4, containLabel: true },
        legend: { top: 0, left: 0, icon: 'rect', itemWidth: 12, itemHeight: 12, textStyle: { color: t.ink2, fontSize: 12 } },
        ...axes(t, 'volume', {}),
        xAxis: { type: 'category', data: data.ts.map((x) => fmtTs(x, step)), axisLine: { lineStyle: { color: t.axis } }, axisTick: { show: false }, axisLabel: { color: t.muted, fontSize: 11, hideOverlap: true } },
        tooltip: { ...tooltipBase(t), axisPointer: { type: 'shadow', shadowStyle: { color: cssVar('--wash') } },
          formatter: (ps) => tipRows(fmtTs(data.ts[ps[0].dataIndex], step), [
            { color: color(0), value: fmt('volume', a[ps[0].dataIndex]), label: 'reçus' },
            { color: color(1), value: fmt('volume', b[ps[0].dataIndex]), label: 'envoyés' }]) },
        series: [
          { name: 'Reçus', type: 'bar', barMaxWidth: 12, barGap: '20%', itemStyle: { color: color(0), borderRadius: [4, 4, 0, 0] }, data: a },
          { name: 'Envoyés', type: 'bar', barMaxWidth: 12, itemStyle: { color: color(1), borderRadius: [4, 4, 0, 0] }, data: b },
        ],
      });
    }).catch((e) => el.replaceWith(h('div', { class: 'state' }, 'Erreur : ' + e.message)));
    return card;
  }

  // ---------------------------------------------------------------- login and actions
  function drawSession() {
    const box = $('#session');
    if (!S.session.control) { box.replaceChildren(); return; }
    if (S.session.logged_in) {
      box.replaceChildren(h('button', { type: 'button', class: 'link-btn', onclick: async () => {
        await postJSON('/api/logout'); S.session.logged_in = false; drawSession(); render(true);
      } }, 'Se déconnecter'));
      return;
    }
    box.replaceChildren(h('button', { type: 'button', class: 'link-btn', onclick: openLogin }, 'Se connecter'));
  }
  function openLogin() {
    const box = $('#session');
    const pw = h('input', { type: 'password', autocomplete: 'current-password', placeholder: 'Mot de passe', 'aria-label': 'Mot de passe' });
    const msg = h('span', { class: 'sub' });
    const form = h('form', { class: 'login', onsubmit: async (ev) => {
      ev.preventDefault();
      msg.textContent = 'Vérification…';
      try {
        await postJSON('/api/login', { password: pw.value });
        S.session.logged_in = true; drawSession(); render(true);
      } catch (e) { msg.textContent = /wrong/.test(e.message) ? 'Mot de passe incorrect' : e.message; pw.select(); }
    } }, pw, h('button', { type: 'submit' }, 'Entrer'), h('button', { type: 'button', class: 'link-btn', onclick: drawSession }, 'Annuler'), msg);
    box.replaceChildren(form);
    pw.focus();
  }
  // Buttons of one service: start when stopped, restart and stop when running. Stop and restart ask first.
  function controls(svc) {
    const box = h('span', { class: 'controls' });
    if (!S.session.control || !svc.control) return box;
    if (!S.session.logged_in) {
      box.append(h('button', { type: 'button', class: 'link-btn', onclick: openLogin }, 'Se connecter pour le démarrer ou l’arrêter'));
      return box;
    }
    const msg = h('span', { class: 'sub' });
    const run = async (action) => {
      msg.textContent = 'Demande envoyée…';
      try { await postJSON('/api/action', { service: svc.name, action }); msg.textContent = `${VERB_FR[action]} demandé`; }
      catch (e) { msg.textContent = 'Refusé : ' + e.message; }
      setTimeout(draw, 4000);
    };
    const ask = (action, verb) => box.replaceChildren(
      h('span', { class: 'sub' }, `${verb} ${svc.label} ?`),
      h('button', { type: 'button', class: 'danger', onclick: () => run(action) }, 'Confirmer'),
      h('button', { type: 'button', onclick: () => draw() }, 'Annuler'), msg);
    function draw() {
      const up = S.now.values[`svc.${svc.name}.up`] >= 0.5;
      const b = [];
      if (!up) b.push(h('button', { type: 'button', onclick: () => run('start') }, svc.on_demand ? 'Lancer maintenant' : 'Démarrer'));
      if (up && !svc.on_demand) b.push(h('button', { type: 'button', onclick: () => ask('restart', 'Redémarrer') }, 'Redémarrer'));
      if (up) b.push(h('button', { type: 'button', onclick: () => ask('stop', 'Arrêter') }, 'Arrêter'));
      box.replaceChildren(...b, msg);
    }
    draw();
    return box;
  }

  // ---------------------------------------------------------------- overview
  /** Problems right now: [status, text, link]. */
  function alerts() {
    const v = S.now.values;
    const out = [];
    if (v['sys.undervolt'] >= 0.5) out.push(['critical', "Sous-tension : l'alimentation de la Pi ne suffit pas", '#/system']);
    for (const d of S.meta.disks) {
      if (v[`disk.${d.name}.mounted`] === 0) out.push(['critical', `${d.label} : non monté`, '#/disks']);
      const used = v[`disk.${d.name}.used`]; const free = v[`disk.${d.name}.free`];
      if (used != null && free != null && free / (used + free) < 0.1) out.push(['warning', `${d.label} : moins de 10 % de place libre`, '#/disks']);
    }
    for (const s of S.meta.services) {
      if (!s.on_demand && v[`svc.${s.name}.up`] === 0) out.push(['critical', `${s.label} : arrêté`, svcHref(s.name)]);
    }
    for (const [k, val] of Object.entries(v)) {
      let m = /^probe\.(.+)\.up$/.exec(k);
      if (m && val === 0) out.push(['critical', `${svcOf(m[1])?.label || m[1]} ne répond pas`, svcHref(m[1])]);
      m = /^svc\.(.+)\.tunnel$/.exec(k);
      if (m && val === 0) out.push(['critical', `${svcOf(m[1])?.label || m[1]} : tunnel coupé`, svcHref(m[1])]);
      m = /^file\.(.+)\.age$/.exec(k);
      if (m && val > 30) out.push(['warning', `${svcOf(m[1])?.label || m[1]} : dernière réussite il y a ${fmt('hours', val)}`, svcHref(m[1])]);
    }
    if (v['sys.temp'] >= 80) out.push(['serious', `Température : ${fmt('temp', v['sys.temp'])}, la Pi ralentit vers 80-85 °C`, '#/system']);
    else if (v['sys.temp'] >= 75) out.push(['warning', `Température élevée : ${fmt('temp', v['sys.temp'])}`, '#/system']);
    return out;
  }

  function banner() {
    const box = h('section', { class: 'banner', role: 'status' });
    function paint() {
      const v = S.now.values;
      const al = alerts();
      const worst = ['critical', 'serious', 'warning'].find((k) => al.some((a) => a[0] === k)) || 'good';
      box.className = `banner ${worst}`;
      if (!al.length) {
        const always = S.meta.services.filter((s) => !s.on_demand);
        const up = always.filter((s) => v[`svc.${s.name}.up`] >= 0.5).length;
        const mounted = S.meta.disks.filter((d) => v[`disk.${d.name}.mounted`] === 1).length;
        box.replaceChildren(statusIcon('good', 28), h('div', null,
          h('div', { class: 'banner-title' }, 'Tout va bien'),
          h('div', { class: 'banner-sub' }, `${up} services sur ${always.length} en marche · ${mounted} disques montés sur ${S.meta.disks.length} · ${fmt('temp', v['sys.temp'])}`)));
      } else {
        box.replaceChildren(statusIcon(worst, 28), h('div', null,
          h('div', { class: 'banner-title' }, al.length === 1 ? 'Un problème' : `${al.length} problèmes`),
          h('ul', { class: 'banner-list' }, al.map(([k, t, href]) => h('li', null, h('a', { href }, status(k, t)))))));
      }
    }
    paint(); S.hooks.push(paint);
    return box;
  }

  function tilesRow() {
    const m = S.meta;
    const iface = m.interfaces[0];
    const mk = (lab, href) => {
      const value = h('div', { class: 'value' }); const meta = h('div', { class: 'meta' }); const spark = h('div', { class: 'spark' });
      const el = h('a', { class: 'card tile', href }, h('div', { class: 'label' }, lab), value, meta, spark);
      return { el, value, meta, spark };
    };
    const cpu = mk('Processeur', '#/system'); const mem = mk('Mémoire', '#/system'); const tmp = mk('Température', '#/system');
    const net = iface ? mk('Réseau', '#/network') : null; const up = mk('Allumée depuis', '#/events');
    const memBar = h('div', { class: 'meter' }, h('span'));
    mem.spark.replaceWith(memBar);
    up.spark.remove();
    function paint() {
      const x = S.now.values;
      cpu.value.textContent = fmt('pct', x['sys.cpu']);
      cpu.meta.textContent = `charge ${fmt('num', x['sys.load1'])} · ${m.cores} cœurs`;
      const used = x['sys.mem'];
      mem.value.replaceChildren(fmt('bytes', used), h('small', null, ` / ${fmt('bytes', m.mem_total)}`));
      mem.meta.textContent = `cache ${fmt('bytes', x['sys.cache'])} · swap ${fmt('bytes', x['sys.swap'])}`;
      memBar.firstChild.style.width = used != null && m.mem_total ? `${Math.min(100, (used / m.mem_total) * 100)}%` : '0';
      const t = x['sys.temp'];
      const tk = t >= 80 ? 'serious' : t >= 75 ? 'warning' : null;
      tmp.value.replaceChildren(...[fmt('temp', t), tk ? h('span', { class: 'value-icon' }, statusIcon(tk, 16)) : null].filter(Boolean));
      const fan = S.meta.services.find((s) => x[`app.${s.name}.on`] != null);
      tmp.meta.textContent = [fan ? `ventilateur ${x[`app.${fan.name}.on`] >= 0.5 ? 'en marche' : "à l'arrêt"}` : null,
        `${fmt('mhz', x['sys.freq'])}`, x['sys.undervolt'] >= 0.5 ? 'sous-tension !' : null].filter(Boolean).join(' · ');
      if (net) {
        net.value.textContent = `↓ ${fmt('rate', x[`net.${iface}.rx`])}`;
        net.meta.textContent = `↑ ${fmt('rate', x[`net.${iface}.tx`])} · ${iface}`;
      }
      up.value.textContent = duration(m.boot ? nowSec() - m.boot : null);
      up.meta.textContent = `MoniPI depuis ${duration(nowSec() - m.started)}`;
    }
    paint(); S.hooks.push(paint);
    // Trends of the last hour, in the de-emphasis gray: the number is the point, the line is context.
    const keys = ['sys.cpu', 'sys.temp', ...(iface ? [`net.${iface}.rx`] : [])];
    fetchSeries(keys, { from: nowSec() - 3600, to: nowSec(), points: 120 }).then((d) => {
      const g = cssVar('--muted');
      sparkline(cpu.spark, d.ts, lineOf(d, 'sys.cpu').mean, 'pct', g);
      sparkline(tmp.spark, d.ts, lineOf(d, 'sys.temp').mean, 'temp', g);
      if (net) sparkline(net.spark, d.ts, lineOf(d, `net.${iface}.rx`).mean, 'rate', g);
    }).catch(() => {});
    return h('div', { class: 'tiles' }, cpu.el, mem.el, tmp.el, net?.el, up.el);
  }

  /** What is happening now, in words: plays, torrents, the VPN, the backup, the fan. */
  function activityCard() {
    const list = h('div', { class: 'facts-list' });
    const card = h('section', { class: 'card' }, h('div', { class: 'card-head' }, h('h3', null, 'En ce moment')), list);
    function paint() {
      const v = S.now.values; const info = S.now.info || {};
      const rows = [];
      for (const s of S.meta.services) {
        const n = s.name;
        if (v[`app.${n}.streams`] != null) {
          const plays = (info['plex.playing'] || '').split('\n').filter(Boolean).map((l) => l.split('\t'));
          rows.push([s, plays.length ? plays.map(([what, user, player, dec]) => h('div', null, h('span', null, `▶ ${what}`),
            h('span', { class: 'muted' }, ` — ${user}, ${player}, ${DEC_FR[dec] || dec}`))) : h('span', { class: 'muted' }, 'rien en lecture')]);
        }
        if (v[`app.${n}.dl`] != null) rows.push([s, `↓ ${fmt('rate', v[`app.${n}.dl`])} · ↑ ${fmt('rate', v[`app.${n}.ul`])}`]);
        if (v[`svc.${n}.tunnel`] != null) {
          rows.push([s, v[`svc.${n}.tunnel`] >= 0.5
            ? `tunnel actif${info['vpn.place'] ? `, sortie ${info['vpn.place'].split(',')[0]} (${info['vpn.ip']})` : ''}`
            : status('critical', 'tunnel coupé')]);
        }
        if (v[`file.${n}.age`] != null) rows.push([s, v[`svc.${n}.up`] >= 0.5 ? 'en cours' : `dernière réussite il y a ${fmt('hours', v[`file.${n}.age`])}`]);
        else if (s.on_demand && v[`svc.${n}.up`] >= 0.5) rows.push([s, 'en cours']);
        if (v[`app.${n}.on`] != null) rows.push([s, v[`app.${n}.on`] >= 0.5 ? 'tourne' : `à l'arrêt (${fmt('temp', v['sys.temp'])})`]);
        // LLM: silent while all is well; says so when requests go unanswered or a quota runs low.
        const left = Object.keys(v).filter((key) => key.startsWith(`app.${n}.left-`)).map((key) => v[key]);
        if (v[`app.${n}.failed`] > 0) rows.push([s, status('critical', `LLM : ${fmt('perhour', v[`app.${n}.failed`])} demandes sans réponse`)]);
        else if (left.length && Math.min(...left) < 100) rows.push([s, status('warning', `quota LLM bas : ${fmt('req', Math.min(...left))} sur un modèle`)]);
      }
      list.replaceChildren(...(rows.length ? rows.map(([s, content]) => h('a', { class: 'fact', href: svcHref(s.name) },
        h('span', { class: 'fact-name' }, swatch(svcColor(s.name)), s.label), h('span', { class: 'fact-val' }, content)))
        : [h('div', { class: 'muted' }, 'Rien à signaler.')]));
    }
    paint(); S.hooks.push(paint);
    return card;
  }

  /** Who uses the CPU and the memory right now: a thin segmented bar and the figures, in the services' hues. */
  function shareCard() {
    const box = h('div', { class: 'share' });
    const card = h('section', { class: 'card' }, h('div', { class: 'card-head' }, h('h3', null, 'Qui consomme'), h('a', { class: 'more', href: '#/system' }, 'Historique →')), box);
    const top = () => S.meta.services.slice(0, COLORED);
    function block(title, totalText, total, parts, unit) {
      const shown = parts.filter((p) => p.v > 0);
      const sum = shown.reduce((a, p) => a + p.v, 0) || 1;
      const ranked = [...shown].sort((a, b) => (a.name === '_other') - (b.name === '_other') || b.v - a.v);
      return h('div', { class: 'share-block' },
        h('div', { class: 'share-head' }, h('b', null, title), h('span', { class: 'muted' }, totalText)),
        h('div', { class: 'segbar', role: 'img', 'aria-label': `${title} : ${ranked.map((p) => `${p.label} ${fmt(unit, p.v)}`).join(', ')}` },
          shown.map((p) => h('span', { style: `width:${(p.v / sum) * 100}%;background:${p.color}` }))),
        h('ul', { class: 'share-list' }, ranked.map((p) => h('li', null, swatch(p.color),
          p.name === '_other' ? h('span', null, p.label) : h('a', { href: svcHref(p.name) }, p.label),
          h('span', { class: 'num' }, fmt(unit, p.v))))));
    }
    function parts(metric, total, scale) {
      const v = S.now.values;
      const ps = top().map((s, i) => ({ name: s.name, label: s.label, color: color(i + 1), v: v[`svc.${s.name}.${metric}`] == null ? 0 : scale(v[`svc.${s.name}.${metric}`]) }));
      const used = ps.reduce((a, p) => a + p.v, 0);
      ps.push({ name: '_other', label: 'Autres et système', color: cssVar('--muted'), v: total == null ? 0 : Math.max(0, total - used) });
      return ps;
    }
    function paint() {
      const v = S.now.values; const cores = S.meta.cores || 1;
      const cpu = v['sys.cpu']; const mem = v['sys.mem'];
      box.replaceChildren(
        block('Processeur', `${fmt('pct', cpu)} de la Pi`, cpu, parts('cpu', cpu, (x) => x / cores), 'pct'),
        block('Mémoire', `${fmt('bytes', mem)} utilisés sur ${fmt('bytes', S.meta.mem_total)}`, mem, parts('mem', mem, (x) => x), 'bytes'));
    }
    paint(); S.hooks.push(paint);
    return card;
  }

  /** The disks as a meter list: name, bar, figures. */
  function disksCard() {
    const list = h('div', { class: 'meter-list' });
    const card = h('section', { class: 'card' }, h('div', { class: 'card-head' }, h('h3', null, 'Disques'), h('a', { class: 'more', href: '#/disks' }, 'Détail →')), list);
    function paint() {
      const x = S.now.values;
      list.replaceChildren(...S.meta.disks.map((d) => {
        const k = `disk.${d.name}`;
        const u = x[`${k}.used`]; const f = x[`${k}.free`];
        const pct = u != null && f != null ? (u / (u + f)) * 100 : null;
        const off = x[`${k}.mounted`] === 0;
        return h('div', { class: 'meter-row' },
          h('div', { class: 'meter-top' }, h('span', { class: 'meter-name' }, d.label), off ? status('critical', 'non monté') : h('span', { class: 'meter-fig' }, pct == null ? '–' : `${nf(0).format(pct)} %`)),
          h('div', { class: 'meter' + (pct >= 90 ? ' warning' : '') }, h('span', { style: `width:${off || pct == null ? 0 : pct}%` })),
          h('div', { class: 'meter-sub' }, off ? d.mount : `${fmt('bytes', u)} utilisés sur ${fmt('bytes', u + f)} · ${fmt('bytes', f)} libres`));
      }));
    }
    paint(); S.hooks.push(paint);
    return card;
  }

  function groupsOf(services) {
    const out = [];
    for (const s of services) {
      const g = s.group || 'Services';
      let e = out.find((x) => x.name === g);
      if (!e) out.push(e = { name: g, items: [] });
      e.items.push(s);
    }
    return out;
  }

  function serviceCards() {
    const wrap = h('div');
    const cards = [];
    for (const g of groupsOf(S.meta.services)) {
      const grid = h('div', { class: 'grid' });
      for (const s of g.items) {
        const st = h('span'); const cpu = h('b'); const mem = h('b'); const spark = h('div', { class: 'spark' }); const extra = h('div', { class: 'sub' });
        grid.append(h('a', { class: 'card svc', href: svcHref(s.name) },
          h('div', { class: 'row' }, h('span', { class: 'name' }, swatch(svcColor(s.name)), s.label), st),
          h('div', { class: 'figures' }, h('span', null, 'CPU ', cpu), h('span', null, 'RAM ', mem)), extra, spark));
        cards.push({ s, st, cpu, mem, spark, extra });
      }
      wrap.append(h('h3', { class: 'group-title' }, g.name), grid);
    }
    function paint() {
      const x = S.now.values;
      for (const c of cards) {
        const n = c.s.name;
        c.st.replaceChildren(svcStatus(c.s, x[`svc.${n}.up`]));
        c.cpu.textContent = fmt('pct', x[`svc.${n}.cpu`]);
        c.mem.textContent = fmt('bytes', x[`svc.${n}.mem`]);
        const extra = [];
        if (x[`probe.${n}.ms`] != null) extra.push(x[`probe.${n}.up`] === 0 ? 'ne répond pas' : `répond en ${fmt('ms', x[`probe.${n}.ms`])}`);
        const plays = x[`app.${n}.streams`];
        if (plays != null) extra.push(plays ? `${nf(0).format(plays)} lecture(s)` : 'aucune lecture');
        if (x[`app.${n}.dl`] != null) extra.push(`↓ ${fmt('rate', x[`app.${n}.dl`])}`);
        const left = Object.keys(x).filter((key) => key.startsWith(`app.${n}.left-`)).map((key) => x[key]);
        if (left.length) extra.push(`quota LLM ${fmt('req', left.reduce((a, b) => a + b, 0))}`);
        c.extra.textContent = extra.join(' · ');
      }
    }
    paint(); S.hooks.push(paint);
    // CPU of each service over the last hour, in its hue.
    fetchSeries(S.meta.services.map((s) => `svc.${s.name}.cpu`), { from: nowSec() - 3600, to: nowSec(), points: 120 }).then((d) => {
      for (const c of cards) { const l = lineOf(d, `svc.${c.s.name}.cpu`); if (l) sparkline(c.spark, d.ts, l.mean, 'pct', svcColor(c.s.name)); }
    }).catch(() => {});
    return wrap;
  }

  /** Events as a list grouped by day (newest first). */
  function eventsList(evs, { compact = false } = {}) {
    if (!evs.length) return h('div', { class: 'state' }, 'Aucun événement sur cette période.');
    const out = h('div', { class: 'events' });
    let day = null;
    for (const e of evs) {
      const d = dayLabel(e.ts);
      if (!compact && d !== day) { out.append(h('div', { class: 'day-head' }, d)); day = d; }
      const kind = KIND_FR[e.kind] || e.kind;
      const subject = subjectText(e);
      out.append(h('div', { class: 'event' + (e.kind === 'monipi' ? ' quiet' : '') },
        h('span', { class: 'ev-time', title: DT.full.format(new Date(e.ts * 1000)) }, compact ? ago(e.ts) : DT.hm.format(new Date(e.ts * 1000))),
        h('span', null, h('span', { class: 'kind' }, kind)),
        // The type already says it (MoniPI's own start and stop): the subject is not repeated.
        subject === kind ? h('span', { class: 'ev-subject' })
          : svcOf(e.subject) ? h('a', { class: 'ev-subject', href: svcHref(e.subject) }, subject) : h('span', { class: 'ev-subject' }, subject),
        h('span', { class: 'ev-text' }, eventText(e))));
    }
    return out;
  }

  async function pageOverview(main) {
    const evBox = h('section', { class: 'card' });
    main.append(
      banner(),
      tilesRow(),
      h('div', { class: 'grid two' }, activityCard(), shareCard()),
      h('div', { class: 'section-head' }, h('h2', null, 'Services'), h('a', { class: 'more', href: '#/services' }, 'Comparer sur une période →')),
      serviceCards(),
      h('div', { class: 'grid two' }, disksCard(),
        h('div', null, h('div', { class: 'card-head', style: 'margin:0 0 8px' }, h('h3', null, 'Derniers événements'), h('a', { class: 'more', href: '#/events' }, 'Tous →')), evBox)));
    const refresh = () => getJSON('/api/events?limit=8').then((e) => evBox.replaceChildren(eventsList(e, { compact: true }))).catch(() => {});
    await refresh();
    S.hooks.push((sample) => { if (sample.events?.length) refresh(); });
  }

  // ---------------------------------------------------------------- pages with charts
  function pageSystem(main) {
    const cores = Array.from({ length: Math.min(8, S.meta.cores) }, (_, i) => ({ key: `sys.cpu${i}`, label: `Cœur ${i + 1}` }));
    const mk = SYSTEM_MARKS;
    main.append(h('h2', null, 'Processeur'), h('div', { class: 'grid wide' },
      byServiceCard({ title: 'Processeur par service', metric: 'cpu', unit: 'pct', totalKeys: ['sys.cpu'], scale: (v) => v / (S.meta.cores || 1),
        sub: `Part de tout le processeur (${S.meta.cores} cœurs) ; la hauteur totale est l'occupation de la Pi.` }),
      timeCard('Processeur, total', [{ key: 'sys.cpu', label: 'Processeur' }], { yMax: 100, marks: mk, sub: 'Moyenne des cœurs, avec le minimum et le maximum de chaque intervalle' }),
      timeCard('Par cœur', cores, { yMax: 100, marks: mk }),
      timeCard('Charge', [{ key: 'sys.load1', label: 'Charge (1 min)' }], { marks: mk, sub: `Processus prêts ou en attente ; ${S.meta.cores} = tous les cœurs occupés` }),
      timeCard('Attente disque', [{ key: 'sys.iowait', label: 'Attente disque' }], { marks: mk, sub: 'Temps où le processeur attend les disques' })));
    main.append(h('h2', null, 'Mémoire'), h('div', { class: 'grid wide' },
      byServiceCard({ title: 'Mémoire par service', metric: 'mem', unit: 'bytes', totalKeys: ['sys.mem'],
        sub: `Mémoire utilisée (sans le cache) sur ${fmt('bytes', S.meta.mem_total)} ; chaque service compte ce qu'il occupe sans pouvoir le rendre.` }),
      timeCard('Mémoire, total', [{ key: 'sys.mem', label: 'Utilisée' }, { key: 'sys.cache', label: 'Cache' }], { yMax: S.meta.mem_total || undefined, marks: mk, sub: `${fmt('bytes', S.meta.mem_total)} au total ; le cache se libère à la demande` }),
      timeCard('Swap', [{ key: 'sys.swap', label: 'Swap' }], { yMax: S.meta.swap_total || undefined, marks: mk, sub: `${fmt('bytes', S.meta.swap_total)} au total (zram, en mémoire compressée)` })));
    main.append(h('h2', null, 'Température et alimentation'), h('div', { class: 'grid wide' },
      timeCard('Température', [{ key: 'sys.temp', label: 'Température' }], { yMin: 30, marks: mk, sub: 'La Pi 4 ralentit vers 80-85 °C' }),
      timeCard('Fréquence du processeur', [{ key: 'sys.freq', label: 'Fréquence' }], { marks: mk, sub: 'Elle baisse quand la Pi chauffe ou manque de courant' }),
      timeCard('Sous-tension', [{ key: 'sys.undervolt', label: 'Sous-tension' }], { step: true, yMax: 1, band: false, size: 'short', full: true, sub: 'oui = alimentation insuffisante' })));
    main.append(h('h2', null, "Sur l'année"), h('div', { class: 'grid wide' },
      calendarCard('Processeur, moyenne par jour', '12 derniers mois, plus foncé = plus occupé', 'sys.cpu', 'mean', 'pct'),
      calendarCard('Température, maximum par jour', '12 derniers mois, plus foncé = plus chaud', 'sys.temp', 'max', 'temp')));
  }

  async function diskProjection(d, el) {
    const k = `disk.${d.name}`;
    try {
      const to = nowSec();
      const data = await fetchSeries([`${k}.used`, `${k}.free`], { from: to - 30 * 86400, to, step: 3600 });
      const used = lineOf(data, `${k}.used`); const free = lineOf(data, `${k}.free`);
      const pts = data.ts.map((t, j) => [t, used.mean[j]]).filter((p) => p[1] != null);
      if (pts.length < 2 || pts[pts.length - 1][0] - pts[0][0] < 86400) { el.textContent = "Projection : il faut au moins 24 h d'historique."; return; }
      // Least squares slope, bytes per second.
      const n = pts.length; const mx = pts.reduce((a, p) => a + p[0], 0) / n; const my = pts.reduce((a, p) => a + p[1], 0) / n;
      let num = 0; let den = 0;
      for (const [x, y] of pts) { num += (x - mx) * (y - my); den += (x - mx) ** 2; }
      const perDay = den ? (num / den) * 86400 : 0;
      const lastFree = [...free.mean].reverse().find((v) => v != null);
      const days = Math.round((pts[pts.length - 1][0] - pts[0][0]) / 86400);
      if (perDay <= 1e6 || lastFree == null) { el.textContent = `Projection : pas de croissance sur ${days} j.`; return; }
      el.textContent = `Projection : +${fmt('bytes', perDay)} par jour sur ${days} j ; plein dans environ ${nf(0).format(lastFree / perDay)} jours à ce rythme.`;
    } catch (e) { el.textContent = 'Projection : ' + e.message; }
  }

  function pageDisks(main) {
    const all = (m) => S.meta.disks.map((d) => `disk.${d.name}.${m}`);
    const ntfs = S.meta.services.find((s) => s.unit.endsWith('.mount'));
    const note = ntfs ? ` Un disque NTFS est lu et écrit par son pilote : ce qu'il fait pour les autres services compte dans « ${ntfs.label} ».` : '';
    main.append(h('h2', null, 'Tous les disques, par service'), h('div', { class: 'grid wide' },
      byServiceCard({ title: 'Lectures par service', metric: 'read', unit: 'rate', totalKeys: all('read'), sub: `Lectures de tous les disques ensemble.${note}` }),
      byServiceCard({ title: 'Écritures par service', metric: 'write', unit: 'rate', totalKeys: all('write'), sub: `Écritures de tous les disques ensemble (sur la carte SD, elles l'usent).${note}` })));
    for (const d of S.meta.disks) {
      const k = `disk.${d.name}`;
      const v = S.now.values;
      const total = (v[`${k}.used`] ?? 0) + (v[`${k}.free`] ?? 0);
      const proj = h('div', { class: 'sub' });
      const mk = (e) => e.kind === 'disk' && e.subject === d.name;
      main.append(h('div', { class: 'head-line' }, h('h2', { style: 'margin:0' }, d.label),
        v[`${k}.mounted`] === 0 ? status('critical', 'non monté') : status('good', 'monté'), h('span', { class: 'facts' }, d.mount)));
      main.append(proj);
      main.append(h('div', { class: 'grid wide', style: 'margin-top:12px' },
        timeCard('Espace utilisé', [{ key: `${k}.used`, label: 'Utilisé' }], { yMax: total || undefined, band: false, marks: mk, sub: total ? `sur ${fmt('bytes', total)}` : '' }),
        timeCard('Lectures et écritures', [{ key: `${k}.read`, label: 'Lecture' }, { key: `${k}.write`, label: 'Écriture' }], { marks: mk }),
        timeCard('Temps occupé', [{ key: `${k}.busy`, label: 'Occupé' }], { yMax: 100, marks: mk, sub: 'Part du temps avec des lectures ou écritures en cours' }),
        timeCard('Monté', [{ key: `${k}.mounted`, label: 'Monté' }], { step: true, yMax: 1, band: false, size: 'short', full: true })));
      diskProjection(d, proj);
    }
  }

  function pageNetwork(main) {
    for (const i of S.meta.interfaces) {
      main.append(h('h2', null, `Carte réseau (${i})`), h('div', { class: 'grid wide' },
        timeCard('Débit', [{ key: `net.${i}.rx`, label: 'Reçu' }, { key: `net.${i}.tx`, label: 'Envoyé' }], { marks: SYSTEM_MARKS }),
        volumeCard('Volume', `net.${i}.rx`, `net.${i}.tx`)));
    }
    if (S.now.values['app.qbittorrent.dl'] != null) {
      main.append(h('h2', null, 'Torrents'), h('div', { class: 'grid wide' },
        timeCard('Débits de qBittorrent', [{ key: 'app.qbittorrent.dl', label: 'Téléchargement' }, { key: 'app.qbittorrent.ul', label: 'Envoi' }],
          { sub: 'Selon qBittorrent lui-même (charge utile, sans le surcoût du VPN)' })));
    }
    for (const s of S.meta.services) {
      if (S.now.values[`svc.${s.name}.rx`] == null) continue;
      const info = S.now.info || {};
      main.append(h('h2', null, s.label), h('div', { class: 'grid wide' },
        timeCard('Débit dans son réseau', [{ key: `svc.${s.name}.rx`, label: 'Reçu' }, { key: `svc.${s.name}.tx`, label: 'Envoyé' }],
          { marks: (e) => e.kind === 'vpn' || e.subject === s.name,
            sub: S.now.values[`svc.${s.name}.tunnel`] != null && info['vpn.ip'] ? `Trafic du tunnel ; sortie ${info['vpn.ip']} (${info['vpn.place']})` : 'Pour un VPN : le trafic du tunnel' }),
        volumeCard('Volume', `svc.${s.name}.rx`, `svc.${s.name}.tx`)));
    }
  }

  async function pageServices(main) {
    const m = S.meta;
    const keys = m.services.flatMap((s) => ['cpu', 'mem', 'up'].map((x) => `svc.${s.name}.${x}`));
    const box = h('div', null, h('div', { class: 'state' }, 'Chargement…'));
    main.append(box);
    const data = await fetchSeries(keys, { ...bounds(), points: 160 });
    const rows = m.services.map((s) => {
      const k = (x) => lineOf(data, `svc.${s.name}.${x}`);
      const cpu = k('cpu'); const mem = k('mem'); const up = k('up');
      return { s, cpu: mean(cpu.mean), cpuMax: max(cpu.hi), mem: mean(mem.mean), memMax: max(mem.hi), up: mean(up.mean), spark: cpu.mean };
    });
    const sparks = [];
    const head = h('thead', null, h('tr', null, h('th', null, 'Service'), h('th', null, 'État'), h('th', { class: 'num' }, 'CPU moyen'), h('th', { class: 'num hide-sm' }, 'CPU max'),
      h('th', { class: 'num' }, 'RAM moyenne'), h('th', { class: 'num hide-sm' }, 'RAM max'), h('th', { class: 'num hide-sm' }, 'En marche'), h('th', { class: 'hide-sm' }, 'CPU sur la période')));
    const bodies = groupsOf(m.services).map((g) => h('tbody', null,
      h('tr', { class: 'group-row' }, h('th', { colspan: '8' }, g.name)),
      rows.filter((r) => g.items.includes(r.s)).map((r) => {
        const sp = h('div', { class: 'spark' });
        sparks.push([sp, r.spark, svcColor(r.s.name)]);
        return h('tr', { class: 'link', onclick: () => { location.hash = svcHref(r.s.name); } },
          h('td', null, h('a', { class: 'svc-link', href: svcHref(r.s.name) }, swatch(svcColor(r.s.name)), r.s.label)),
          h('td', null, svcStatus(r.s, S.now.values[`svc.${r.s.name}.up`])),
          h('td', { class: 'num' }, fmt('pct', r.cpu)), h('td', { class: 'num hide-sm' }, fmt('pct', r.cpuMax)),
          h('td', { class: 'num' }, fmt('bytes', r.mem)), h('td', { class: 'num hide-sm' }, fmt('bytes', r.memMax)),
          h('td', { class: 'num hide-sm' }, r.up == null ? '–' : nf(0).format(r.up * 100) + ' %'),
          h('td', { class: 'hide-sm' }, sp));
      })));
    box.replaceChildren(
      h('div', { class: 'grid wide' },
        barsCard('Processeur', "Moyenne sur la période, en % d'un cœur", rows.map((r) => ({ label: r.s.label, value: r.cpu })), 'pct'),
        barsCard('Mémoire', 'Moyenne sur la période', rows.map((r) => ({ label: r.s.label, value: r.mem })), 'bytes')),
      h('h2', null, 'Tous les services'), h('section', { class: 'card' }, h('table', null, head, bodies)));
    requestAnimationFrame(() => { for (const [el, vals, col] of sparks) sparkline(el, data.ts, vals, 'pct', col); });
  }

  async function pageService(main, name) {
    const s = svcOf(name);
    if (!s) { main.append(h('div', { class: 'state' }, 'Service inconnu.')); return; }
    const k = (x) => `svc.${s.name}.${x}`;
    const idx = svcIndex(s.name);
    const own = idx >= 0 && idx < COLORED ? color(idx + 1) : undefined; // its hue on its own charts
    const st = h('span');
    const paint = () => st.replaceChildren(svcStatus(s, S.now.values[k('up')]));
    paint(); S.hooks.push(paint);
    main.append(h('a', { class: 'back', href: '#/services' }, '← Tous les services'),
      h('div', { class: 'head-line' }, h('h1', null, swatch(svcColor(s.name)), s.label), st,
        h('span', { class: 'facts' }, [s.group, s.unit, ...(s.containers.length ? [`conteneurs : ${s.containers.join(', ')}`] : [])].filter(Boolean).join(' · ')),
        controls(s)));
    const mk = (e) => e.subject === s.name || s.containers.includes(e.subject);
    const cards = [
      timeCard('En marche', [{ key: k('up'), label: 'En marche', color: own }], { step: true, yMax: 1, band: false, size: 'short', full: true, marks: mk }),
      timeCard('Processeur', [{ key: k('cpu'), label: 'Processeur', color: own }], { marks: mk, sub: "En % d'un cœur (100 % = un cœur entier)" }),
      timeCard('Mémoire', [{ key: k('mem'), label: 'Mémoire', color: own }], { marks: mk, sub: 'Mémoire que le service occupe sans pouvoir la rendre (sans le cache de fichiers)' }),
      timeCard('Disque', [{ key: k('read'), label: 'Lecture' }, { key: k('write'), label: 'Écriture' }], { marks: mk, sub: 'Lectures et écritures faites par le service lui-même' }),
    ];
    // One chart per unit: never two scales on one axis. Some units have their own title.
    const UNIT_TITLE = {
      req: ['Quota LLM restant', 'Requêtes restantes par modèle, sur 24 h glissantes (rechargées en continu)'],
      perhour: ['Appels LLM', 'Sur la dernière heure : réponses par usage, refus pour quota, demandes sans réponse'],
    };
    const extra = (prefix, title, sub) => {
      const ks = Object.keys(S.now.values).filter((x) => x.startsWith(prefix) && !x.endsWith('.up')).sort();
      const units = [...new Set(ks.map(unitOf))];
      for (const u of units) {
        const group = ks.filter((x) => unitOf(x) === u);
        const yesNo = u === 'bool';
        const [t, sb] = UNIT_TITLE[u] || [units.length > 1 ? `${title} (${group.map((x) => label(x).toLowerCase()).join(', ')})` : title, sub];
        cards.push(timeCard(t,
          group.map((x) => ({ key: x, label: label(x) })),
          yesNo ? { sub: sb, step: true, yMax: 1, band: false, size: 'short', full: true, marks: mk } : { sub: sb, yMin: 0, marks: mk }));
      }
    };
    if (S.now.values[k('tunnel')] != null) {
      const ip = S.now.info?.['vpn.ip'];
      cards.push(timeCard('Tunnel VPN', [{ key: k('tunnel'), label: 'Tunnel VPN' }], { step: true, yMax: 1, band: false, size: 'short', full: true, marks: mk,
        sub: ip ? `Adresse publique ${ip} · ${S.now.info['vpn.place']}` : 'Interface du tunnel présente dans le réseau du conteneur' }));
    }
    extra(`app.${s.name}.`, 'Ce que dit le programme', 'Lu dans son API locale');
    extra(`probe.${s.name}.`, 'Temps de réponse', 'Vérifié une fois par minute');
    extra(`file.${s.name}.`, 'Âge de la dernière réussite', 'Heures depuis la dernière écriture du fichier témoin');
    if (S.now.values[k('rx')] != null) cards.push(timeCard('Réseau', [{ key: k('rx'), label: 'Reçu' }, { key: k('tx'), label: 'Envoyé' }], { marks: mk, sub: 'Trafic de son propre réseau (tunnel VPN)' }));
    main.append(h('div', { class: 'grid wide', style: 'margin-top:16px' }, cards));
    const evBox = h('section', { class: 'card' });
    main.append(h('h2', null, 'Événements de la période'), evBox);
    const evs = (await periodEvents()).filter(mk);
    evBox.replaceChildren(eventsList(evs));
  }

  async function pageEventLog(main) {
    const all = await periodEvents();
    const kinds = [...new Set(all.map((e) => e.kind))];
    const box = h('section', { class: 'card' });
    const count = h('span', { class: 'sub' });
    const search = h('input', { type: 'search', placeholder: 'Rechercher (service, titre, action…)', 'aria-label': 'Rechercher', oninput: () => draw() });
    const select = h('select', { 'aria-label': 'Type', onchange: () => draw() },
      h('option', { value: '' }, 'Tous les types'), kinds.map((x) => h('option', { value: x }, KIND_FR[x] || x)));
    function draw() {
      const q = search.value.trim().toLowerCase();
      const list = all.filter((e) => (!select.value || e.kind === select.value)
        && (!q || `${KIND_FR[e.kind] || e.kind} ${subjectText(e)} ${eventText(e)}`.toLowerCase().includes(q)));
      count.textContent = `${list.length} événement(s)`;
      box.replaceChildren(eventsList(list));
    }
    main.append(h('div', { class: 'toolbar' }, search, select, count), box);
    draw();
  }

  // ---------------------------------------------------------------- router
  const PAGES = {
    overview: { fn: pageOverview, ranges: false },
    system: { fn: pageSystem, ranges: true, title: 'Système', intro: 'Le processeur, la mémoire, la température et l’alimentation de la Pi, et la part de chaque service.' },
    disks: { fn: pageDisks, ranges: true, title: 'Disques', intro: 'Ce que chaque service lit et écrit, puis la place, les lectures et les écritures de chaque disque.' },
    network: { fn: pageNetwork, ranges: true, title: 'Réseau', intro: 'Les débits et les volumes de la carte réseau, des torrents et du tunnel VPN.' },
    services: { fn: pageServices, ranges: true, title: 'Services', intro: 'Ce que chaque service a consommé sur la période. Cliquez sur un service pour le détail.' },
    service: { fn: pageService, ranges: true },
    events: { fn: pageEventLog, ranges: true, title: 'Événements', intro: 'Démarrages, arrêts, relances, conteneurs, disques, lectures Plex et connexions VPN, les plus récents en haut.' },
  };
  function disposeCharts() {
    for (const c of S.charts) c.chart?.dispose();
    S.charts = []; S.hooks = []; S.links = []; S.eventsP = null;
  }
  async function render(keepScroll = false) {
    const id = ++S.renderId;
    const y = keepScroll ? window.scrollY : 0;
    const [, page = '', arg] = /^#\/?([^/]*)\/?(.*)$/.exec(location.hash) || [];
    const name = PAGES[page] ? page : 'overview';
    const p = PAGES[name];
    for (const a of document.querySelectorAll('#nav a')) {
      if ((a.dataset.page === name) || (name === 'service' && a.dataset.page === 'services')) a.setAttribute('aria-current', 'page'); else a.removeAttribute('aria-current');
    }
    $('.bar').hidden = !p.ranges;
    disposeCharts();
    const main = $('#main');
    main.replaceChildren();
    if (p.title) main.append(h('div', { class: 'page-head' }, h('h1', null, p.title), h('p', { class: 'intro' }, p.intro)));
    const done = Promise.resolve(p.fn(main, decodeURIComponent(arg || ''))).catch((e) => {
      if (id === S.renderId) main.append(h('div', { class: 'state' }, 'Erreur : ' + e.message));
    });
    window.scrollTo(0, y);
    await done;
  }
  function drawRanges() {
    $('#ranges').replaceChildren(...RANGES.map((r) => h('button', {
      type: 'button', 'aria-pressed': String(!S.custom && r.s === S.range),
      onclick: () => {
        S.custom = null;
        S.range = r.s;
        store.set('monipi.range', String(r.s));
        drawRanges(); render();
      },
    }, r.label)));
    $('#custom').replaceChildren(S.custom
      ? h('span', { class: 'chip' }, `Zoom : ${span(S.custom)}`, h('button', { type: 'button', class: 'chip-x', title: 'Revenir à la période (Échap)', 'aria-label': 'Annuler le zoom', onclick: clearCustom }, '✕'))
      : h('span', { class: 'hint' }, 'Astuce : glissez sur un graphique pour zoomer'));
  }
  function drawTheme() {
    const L = { auto: 'Thème : auto', light: 'Thème : clair', dark: 'Thème : sombre' };
    const I = { auto: '◐', light: '☀', dark: '☾' };
    $('#theme').replaceChildren(h('button', { type: 'button', class: 'link-btn', title: 'Changer de thème', onclick: () => {
      theme = { auto: 'light', light: 'dark', dark: 'auto' }[theme];
      store.set('monipi.theme', theme);
      applyTheme(); drawTheme(); render(true);
    } }, h('span', { 'aria-hidden': 'true' }, I[theme]), ' ', L[theme]));
  }

  // ---------------------------------------------------------------- live
  function connect() {
    const conn = $('#conn');
    const es = new EventSource('/api/live');
    const paint = (kind, text) => conn.replaceChildren(status(kind, text));
    es.onopen = () => paint('good', 'En direct');
    es.onerror = () => paint('warning', 'Reconnexion…');
    es.addEventListener('sample', (ev) => {
      let sample;
      try { sample = JSON.parse(ev.data); } catch (_) { return; }
      S.now = { ts: sample.ts, values: sample.values, info: sample.info || {} };
      paint('good', `En direct · ${DT.time.format(new Date(sample.ts * 1000))}`);
      conn.title = 'Dernière mesure';
      for (const f of S.hooks) { try { f(sample); } catch (e) { console.error(e); } }
    });
  }

  async function start() {
    [S.meta, S.now, S.session] = await Promise.all([getJSON('/api/meta'), getJSON('/api/now'), getJSON('/api/session')]);
    S.now.info ||= {};
    $('#host').textContent = S.meta.host;
    $('#version').textContent = S.meta.version;
    document.title = `MoniPI · ${S.meta.host}`;
    drawSession(); drawRanges(); drawTheme();
    window.addEventListener('hashchange', () => render());
    window.addEventListener('keydown', (e) => { if (e.key === 'Escape') clearCustom(); });
    let rt;
    window.addEventListener('resize', () => { clearTimeout(rt); rt = setTimeout(() => S.charts.forEach((c) => c.chart?.resize()), 100); });
    matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => { if (theme === 'auto') render(true); });
    // Charts coarser than the samples are reloaded every minute (live ones follow each sample); not a zoom.
    setInterval(() => {
      if (document.hidden || S.custom) return;
      S.eventsP = null;
      S.charts.forEach((c) => c.reload?.());
    }, 60000);
    connect();
    render();
  }
  start().catch((e) => { $('#main').replaceChildren(h('div', { class: 'state' }, 'MoniPI ne répond pas : ' + e.message)); });
})();
