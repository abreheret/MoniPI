// MoniPI web page. Plain JavaScript, no build step. Charts: Apache ECharts (window.echarts).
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

  const S = {
    meta: null,
    now: { ts: 0, values: {} },
    range: 21600,
    charts: [], // { chart, onSample?, reload? } of the current page
    hooks: [], // functions(sample) of the current page
    renderId: 0,
  };
  // Address parameters (for links and screenshots): ?range=<seconds> and ?theme=light|dark.
  const URLP = new URLSearchParams(location.search);
  if (['light', 'dark'].includes(URLP.get('theme'))) document.documentElement.dataset.theme = URLP.get('theme');
  try { const v = URLP.get('range') ?? localStorage.getItem('monipi.range'); const r = Number(v); if (v !== null && v !== '' && RANGES.some((x) => x.s === r)) S.range = r; } catch (_) { /* private mode */ }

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
  // Slots are given in a fixed order per chart and never past 8.
  const color = (i) => (isDark() ? SERIES.dark : SERIES.light)[Math.min(i, 7)];
  const nowSec = () => Math.floor(Date.now() / 1000);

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
      case 'hours': return v < 48 ? nf(1).format(v) + ' h' : nf(0).format(v / 24) + ' j';
      default: return nf(2).format(v);
    }
  }
  const DT = {
    full: new Intl.DateTimeFormat('fr-FR', { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }),
    day: new Intl.DateTimeFormat('fr-FR', { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' }),
    time: new Intl.DateTimeFormat('fr-FR', { hour: '2-digit', minute: '2-digit', second: '2-digit' }),
  };
  const fmtTs = (ts, step) => (step >= 86400 ? DT.day : DT.full).format(new Date(ts * 1000));
  function duration(s) {
    if (s == null || s < 0) return '–';
    const d = Math.floor(s / 86400); const hh = Math.floor((s % 86400) / 3600); const m = Math.floor((s % 3600) / 60);
    if (d) return `${d} j ${hh} h`;
    if (hh) return `${hh} h ${m} min`;
    return `${m} min`;
  }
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
    };
    if (p[0] === 'sys' && /^cpu\d+$/.test(last)) return 'Cœur ' + (Number(last.slice(3)) + 1);
    return L[last] || key;
  }
  const STATE_FR = { active: 'en marche', inactive: 'arrêté', failed: 'en échec', activating: 'en démarrage', deactivating: "en cours d'arrêt", reloading: 'rechargement' };
  const KIND_FR = { boot: 'Démarrage', service: 'Service', restart: 'Relance', container: 'Conteneur', disk: 'Disque', monipi: 'MoniPI', action: 'Action', vpn: 'VPN', plex: 'Plex' };
  const VERB_FR = { start: 'démarrage', stop: 'arrêt', restart: 'redémarrage' };
  function eventText(e) {
    const d = e.detail;
    let m = /^(\w+) -> (\w+) \((\S+)\)$/.exec(d);
    if (m) return `${STATE_FR[m[1]] || m[1]} → ${STATE_FR[m[2]] || m[2]}`;
    if ((m = /^restarted by systemd \((\d+) in all\)$/.exec(d))) return `relancé par systemd (${m[1]} au total)`;
    if ((m = /^mounted \((.+)\)$/.exec(d))) return `monté (${m[1]})`;
    if ((m = /^started \(version (.+)\)$/.exec(d))) return `démarré (version ${m[1]})`;
    if (e.kind === 'plex') {
      const f = d.split(' · ');
      const how = { transcode: 'transcodage', 'direct stream': 'flux direct', 'direct play': 'lecture directe' }[f[4]] || f[4];
      if (f[0] === 'start') return `lecture : ${f[1]} (${f[2]}, ${f[3]}, ${how})`;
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
  function statusIcon(kind) {
    const c = kind === 'off' ? cssVar('--muted') : cssVar('--' + kind);
    const el = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    el.setAttribute('width', '12'); el.setAttribute('height', '12'); el.setAttribute('viewBox', '0 0 12 12');
    el.setAttribute('aria-hidden', 'true');
    el.innerHTML = ICON[kind]; // fixed markup, no data
    el.setAttribute('fill', c); el.setAttribute('stroke', c);
    return el;
  }
  const status = (kind, text) => h('span', { class: 'status' }, statusIcon(kind), text);
  function svcStatus(svc, up) {
    if (up == null) return status('off', 'inconnu');
    if (up >= 0.5) return status(svc.on_demand ? 'good' : 'good', svc.on_demand ? 'en cours' : 'en marche');
    return svc.on_demand ? status('off', 'en attente') : status('critical', 'arrêté');
  }

  // ---------------------------------------------------------------- API
  async function getJSON(url) {
    const r = await fetch(url, { cache: 'no-store' });
    if (!r.ok) throw new Error(`${r.status} ${await r.text()}`);
    return r.json();
  }
  function bounds() {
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

  // ---------------------------------------------------------------- charts
  function chartTheme() {
    return {
      ink: cssVar('--ink'), ink2: cssVar('--ink-2'), muted: cssVar('--muted'), grid: cssVar('--grid'),
      axis: cssVar('--axis'), surface: cssVar('--surface'), ring: cssVar('--ring'),
    };
  }
  function newChart(el) {
    const chart = echarts.init(el, null, { renderer: 'canvas' });
    S.charts.push({ chart });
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
        axisLabel: { ...lab, formatter: (v) => (unit === 'bool' ? (v >= 1 ? 'oui' : v <= 0 ? 'non' : '') : fmt(unit, v)) },
        splitLine: { lineStyle: { color: t.grid, width: 1 } },
      },
    };
  }

  /**
   * A card with one time chart. lines: [{key, label}] (at most 8, fixed slots). Options: unit (else from the
   * first key), band (min-max wash around a single line), area, step, yMax, height class, sub.
   */
  function timeCard(title, lines, opts = {}) {
    const unit = opts.unit || unitOf(lines[0].key);
    const chartEl = h('div', { class: 'chart' + (opts.size ? ' ' + opts.size : '') });
    const nowEl = h('span', { class: 'now' });
    const stateEl = h('div', { class: 'state' }, 'Chargement…');
    const values = h('details', { class: 'values' }, h('summary', null, 'Valeurs'));
    const card = h('section', { class: 'card loading' + (opts.full ? ' full' : '') },
      h('div', { class: 'card-head' }, h('h3', null, title), nowEl),
      opts.sub ? h('div', { class: 'sub' }, opts.sub) : null,
      chartEl, stateEl, values);
    chartEl.style.display = 'none';
    let chart = null;
    let data = null;
    let win = null;

    const showNow = () => {
      if (lines.length === 1) nowEl.textContent = fmt(unit, S.now.values[lines[0].key]);
    };

    function option() {
      const t = chartTheme();
      const ts = data.ts.map((x) => x * 1000);
      const single = lines.length === 1;
      const series = [];
      lines.forEach((l, i) => {
        const s = lineOf(data, l.key);
        const c = color(l.slot ?? i);
        if (single && opts.band !== false) {
          // min-max wash: an invisible low line, then (high - low) stacked on it.
          series.push({ name: '_lo', type: 'line', stack: 'band', symbol: 'none', silent: true, lineStyle: { opacity: 0 },
            data: ts.map((x, j) => [x, s.lo[j]]), tooltip: { show: false } });
          series.push({ name: '_band', type: 'line', stack: 'band', symbol: 'none', silent: true, lineStyle: { opacity: 0 },
            areaStyle: { color: c, opacity: 0.12 }, data: ts.map((x, j) => [x, s.hi[j] == null || s.lo[j] == null ? null : s.hi[j] - s.lo[j]]) });
        }
        series.push({
          name: l.label, type: 'line', symbol: 'none', showSymbol: false, connectNulls: false, step: opts.step ? 'end' : false,
          lineStyle: { width: 2, color: c, cap: 'round', join: 'round' }, itemStyle: { color: c },
          areaStyle: opts.area || (single && opts.band === false) ? { color: c, opacity: 0.1 } : undefined,
          emphasis: { disabled: true }, data: ts.map((x, j) => [x, s.mean[j]]),
        });
      });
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
              return { color: color(l.slot ?? i), value: fmt(unit, s.mean[j]), label: l.label, extra: range };
            });
            return tipRows(fmtTs(data.ts[j], data.step), rows);
          },
        },
        series,
      };
    }

    function fillTable() {
      const scroll = h('div', { class: 'scroll' });
      const rows = [];
      for (let j = data.ts.length - 1; j >= 0 && rows.length < 200; j--) {
        const vals = lines.map((l) => lineOf(data, l.key).mean[j]);
        if (vals.every((v) => v == null)) continue;
        rows.push(h('tr', null, h('td', null, fmtTs(data.ts[j], data.step)), vals.map((v) => h('td', { class: 'num' }, fmt(unit, v)))));
      }
      scroll.append(h('table', null, h('thead', null, h('tr', null, h('th', null, 'Date'), lines.map((l) => h('th', { class: 'num' }, l.label)))), h('tbody', null, rows)));
      values.querySelector('.scroll')?.remove();
      values.append(scroll);
    }
    values.addEventListener('toggle', () => { if (values.open && data) fillTable(); });

    async function load() {
      card.classList.add('loading');
      try {
        win = opts.window ? opts.window() : bounds();
        data = await fetchSeries(lines.map((l) => l.key), { ...win, step: opts.stepSecs });
        const any = data.series.some((s) => s.mean.some((v) => v != null));
        stateEl.style.display = any ? 'none' : '';
        stateEl.textContent = 'Pas encore de données sur cette période.';
        chartEl.style.display = any ? '' : 'none';
        if (any) {
          if (!chart) chart = newChart(chartEl);
          chart.setOption(option(), true);
          chart.resize();
        }
        if (values.open) fillTable();
      } catch (e) {
        stateEl.style.display = '';
        stateEl.textContent = 'Erreur : ' + e.message;
      }
      card.classList.remove('loading');
      showNow();
    }

    // Live: in raw resolution, each sample is appended and the window slides.
    function onSample(sample) {
      showNow();
      if (!data || !chart || data.step !== S.meta.interval || opts.window) return;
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
    return card;
  }

  /**
   * One metric of every service, stacked, on top of the total it is part of (the CPU, the used memory, the
   * disks' reads or writes): the total height is the Pi's. The first 7 services of the configuration keep their
   * own color in every chart, whatever the period (color follows the service, never its rank); the others and
   * what no service owns (kernel, other programs) are grouped in gray, detailed in the tooltip.
   */
  function byServiceCard({ title, sub, metric, unit, totalKeys, scale = (v) => v }) {
    const top = S.meta.services.slice(0, 7);
    const rest = S.meta.services.slice(7);
    const svcKey = (s) => `svc.${s.name}.${metric}`;
    const keys = [...totalKeys, ...S.meta.services.map(svcKey)];
    const chartEl = h('div', { class: 'chart tall' });
    const stateEl = h('div', { class: 'state' }, 'Chargement…');
    const values = h('details', { class: 'values' }, h('summary', null, 'Valeurs'));
    const card = h('section', { class: 'card full loading' },
      h('div', { class: 'card-head' }, h('h3', null, title)),
      h('div', { class: 'sub' }, `${sub} En gris : ${rest.map((s) => s.label).join(', ')}${rest.length ? ', ' : ''}le noyau et les programmes hors services.`),
      chartEl, stateEl, values);
    chartEl.style.display = 'none';
    let chart = null; let data = null; let win = null; let layers = null; let total = null; let grays = null;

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
      layers = [...top.map((s, i) => ({ label: s.label, color: color(i), vals: per[i] })),
        { label: 'Autres', color: cssVar('--muted'), vals: other }];
    }

    function option() {
      const t = chartTheme();
      const ts = data.ts.map((x) => x * 1000);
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
        series: layers.map((l) => ({
          name: l.label, type: 'line', stack: 'total', symbol: 'none', showSymbol: false, connectNulls: false,
          lineStyle: { width: 1.5, color: l.color }, itemStyle: { color: l.color },
          areaStyle: { color: l.color, opacity: 0.28 }, emphasis: { disabled: true },
          data: ts.map((x, j) => [x, l.vals[j]]),
        })),
      };
    }

    function fillTable() {
      const scroll = h('div', { class: 'scroll' });
      const rows = [];
      for (let j = data.ts.length - 1; j >= 0 && rows.length < 200; j--) {
        if (total[j] == null) continue;
        rows.push(h('tr', null, h('td', null, fmtTs(data.ts[j], data.step)), h('td', { class: 'num' }, fmt(unit, total[j])),
          layers.map((l) => h('td', { class: 'num' }, fmt(unit, l.vals[j])))));
      }
      scroll.append(h('table', null, h('thead', null, h('tr', null, h('th', null, 'Date'), h('th', { class: 'num' }, 'Total'),
        layers.map((l) => h('th', { class: 'num' }, l.label)))), h('tbody', null, rows)));
      values.querySelector('.scroll')?.remove();
      values.append(scroll);
    }
    values.addEventListener('toggle', () => { if (values.open && data) fillTable(); });

    async function load() {
      card.classList.add('loading');
      try {
        win = bounds();
        data = await fetchSeries(keys, { ...win, points: 400 });
        compute();
        const any = total.some((v) => v != null);
        stateEl.style.display = any ? 'none' : '';
        stateEl.textContent = 'Pas encore de données sur cette période.';
        chartEl.style.display = any ? '' : 'none';
        if (any) {
          if (!chart) chart = newChart(chartEl);
          chart.setOption(option(), true);
          chart.resize();
        }
        if (values.open) fillTable();
      } catch (e) {
        stateEl.style.display = '';
        stateEl.textContent = 'Erreur : ' + e.message;
      }
      card.classList.remove('loading');
    }
    S.charts.push({ reload: load });
    load();
    return card;
  }

  function sparkline(el, ts, vals, unit, slot = 0) {
    const chart = newChart(el);
    const c = color(slot);
    const t = chartTheme();
    chart.setOption({
      animation: false,
      grid: { left: 0, right: 0, top: 2, bottom: 2 },
      xAxis: { type: 'time', show: false }, yAxis: { type: 'value', show: false, min: 0 },
      tooltip: { ...tooltipBase(t), formatter: (ps) => tipRows(fmtTs(ts[ps[0].dataIndex], 60), [{ color: c, value: fmt(unit, vals[ps[0].dataIndex]), label: '' }]) },
      series: [{ type: 'line', symbol: 'none', lineStyle: { width: 2, color: c }, areaStyle: { color: c, opacity: 0.1 }, emphasis: { disabled: true },
        data: ts.map((x, j) => [x * 1000, vals[j]]) }],
    });
    return chart;
  }

  // Ranked bars, one color (identity is the label, not the hue).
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
        tooltip: { ...tooltipBase(t), trigger: 'item', formatter: (p) => tipRows(DT.day.format(new Date(p.value[0] + 'T12:00:00Z')), [{ color: color(0), value: fmt(unit, p.value[1]), label: how === 'max' ? 'maximum' : 'moyenne' }]) },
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

  // ---------------------------------------------------------------- login and actions (phase 3)
  S.session = { control: false, logged_in: false };
  async function postJSON(url, body) {
    const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-MoniPI': '1' }, body: JSON.stringify(body || {}) });
    const text = await r.text();
    if (!r.ok) throw new Error(text || r.status);
    return text ? JSON.parse(text) : {};
  }
  function drawSession() {
    const box = $('#session');
    if (!S.session.control) { box.replaceChildren(); return; }
    if (S.session.logged_in) {
      box.replaceChildren(h('button', { type: 'button', class: 'link-btn', onclick: async () => {
        await postJSON('/api/logout'); S.session.logged_in = false; drawSession(); render();
      } }, 'Se déconnecter'));
      return;
    }
    const pw = h('input', { type: 'password', autocomplete: 'current-password', placeholder: 'Mot de passe', 'aria-label': 'Mot de passe' });
    const msg = h('span', { class: 'sub' });
    const form = h('form', { class: 'login', onsubmit: async (ev) => {
      ev.preventDefault();
      msg.textContent = 'Vérification…';
      try {
        await postJSON('/api/login', { password: pw.value });
        S.session.logged_in = true; drawSession(); render();
      } catch (e) { msg.textContent = /wrong/.test(e.message) ? 'Mot de passe incorrect' : e.message; pw.select(); }
    } }, pw, h('button', { type: 'submit' }, 'Entrer'), msg);
    box.replaceChildren(h('button', { type: 'button', class: 'link-btn', onclick: () => { box.replaceChildren(form); pw.focus(); } }, 'Se connecter'));
  }
  // Buttons of one service: start when stopped, restart and stop when running. Stop and restart ask first.
  function controls(svc) {
    const box = h('span', { class: 'controls' });
    if (!S.session.control || !S.session.logged_in || !svc.control) return box;
    const msg = h('span', { class: 'sub' });
    const run = async (action) => {
      msg.textContent = 'Demande envoyée…';
      try { await postJSON('/api/action', { service: svc.name, action }); msg.textContent = `${VERB_FR[action]} demandé`; }
      catch (e) { msg.textContent = 'Refusé : ' + e.message; }
      setTimeout(draw, 4000);
    };
    const ask = (action, label) => box.replaceChildren(
      h('span', { class: 'sub' }, `${label} ${svc.label} ?`),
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

  // ---------------------------------------------------------------- pages
  function svcKeys(svc) {
    const k = ['up', 'cpu', 'mem', 'read', 'write'].map((m) => `svc.${svc.name}.${m}`);
    if (S.now.values[`svc.${svc.name}.rx`] != null) k.push(`svc.${svc.name}.rx`, `svc.${svc.name}.tx`);
    return k;
  }
  function alerts() {
    const v = S.now.values;
    const out = [];
    if (v['sys.undervolt'] >= 0.5) out.push(['critical', "Sous-tension : l'alimentation de la Pi ne suffit pas"]);
    for (const d of S.meta.disks) {
      if (v[`disk.${d.name}.mounted`] === 0) out.push(['critical', `${d.label} : non monté`]);
      const used = v[`disk.${d.name}.used`]; const free = v[`disk.${d.name}.free`];
      if (used != null && free != null && free / (used + free) < 0.1) out.push(['warning', `${d.label} : moins de 10 % de place libre`]);
    }
    for (const s of S.meta.services) {
      if (!s.on_demand && v[`svc.${s.name}.up`] === 0) out.push(['critical', `${s.label} : arrêté`]);
    }
    for (const [k, val] of Object.entries(v)) {
      let m = /^probe\.(.+)\.up$/.exec(k);
      if (m && val === 0) out.push(['critical', `${svcOf(m[1])?.label || m[1]} ne répond pas`]);
      m = /^svc\.(.+)\.tunnel$/.exec(k);
      if (m && val === 0) out.push(['critical', `${svcOf(m[1])?.label || m[1]} : tunnel coupé`]);
      m = /^file\.(.+)\.age$/.exec(k);
      if (m && val > 30) out.push(['warning', `${svcOf(m[1])?.label || m[1]} : dernière réussite il y a ${fmt('hours', val)}`]);
    }
    if (v['sys.temp'] >= 80) out.push(['serious', `Température : ${fmt('temp', v['sys.temp'])}, la Pi ralentit vers 80-85 °C`]);
    else if (v['sys.temp'] >= 75) out.push(['warning', `Température élevée : ${fmt('temp', v['sys.temp'])}`]);
    return out;
  }

  async function pageOverview(main) {
    const v = () => S.now.values;
    const m = S.meta;
    // Tiles
    const tile = (lab, valueEl, metaEl, spark) => h('section', { class: 'card tile' }, h('div', { class: 'label' }, lab), valueEl, metaEl, spark);
    const cpuV = h('div', { class: 'value' }); const cpuM = h('div', { class: 'meta' });
    const memV = h('div', { class: 'value' }); const memM = h('div', { class: 'meta' }); const memBar = h('div', { class: 'meter' }, h('span'));
    const tmpV = h('div', { class: 'value' }); const tmpM = h('div', { class: 'meta' });
    const netV = h('div', { class: 'value' }); const netM = h('div', { class: 'meta' });
    const upV = h('div', { class: 'value' }); const upM = h('div', { class: 'meta' });
    const cpuS = h('div', { class: 'spark' }); const tmpS = h('div', { class: 'spark' }); const netS = h('div', { class: 'spark' });
    const iface = m.interfaces[0];
    main.append(h('div', { class: 'tiles' },
      tile('Processeur', cpuV, cpuM, cpuS),
      tile('Mémoire', memV, memM, memBar),
      tile('Température', tmpV, tmpM, tmpS),
      iface ? tile(`Réseau (${iface})`, netV, netM, netS) : null,
      tile('Allumée depuis', upV, upM)));
    const alertBox = h('div', { class: 'alerts' });
    main.append(h('h2', null, 'État'), alertBox);
    const disksBox = h('div', { class: 'grid' });
    main.append(h('h2', null, 'Disques'), disksBox);
    const svcBox = h('div', { class: 'grid' });
    main.append(h('h2', null, 'Services'), svcBox);
    const evBox = h('section', { class: 'card' });
    main.append(h('h2', null, 'Derniers événements'), evBox);

    const svcCards = m.services.map((s) => {
      const st = h('span'); const cpu = h('b'); const mem = h('b'); const spark = h('div', { class: 'spark' }); const extra = h('div', { class: 'sub' });
      const card = h('a', { class: 'card svc', href: `#/service/${encodeURIComponent(s.name)}` },
        h('div', { class: 'row' }, h('span', { class: 'name' }, s.label), st),
        h('div', { class: 'figures' }, h('span', null, 'CPU ', cpu), h('span', null, 'RAM ', mem)), extra, spark);
      svcBox.append(card);
      return { s, st, cpu, mem, spark, extra };
    });
    const diskCards = m.disks.map((d) => {
      const st = h('span'); const bar = h('div', { class: 'meter' }, h('span')); const txt = h('div', { class: 'sub' });
      disksBox.append(h('a', { class: 'card svc', href: '#/disks' }, h('div', { class: 'row' }, h('span', { class: 'name' }, d.label), st), bar, txt));
      return { d, st, bar, txt };
    });

    function paint() {
      const x = v();
      cpuV.textContent = fmt('pct', x['sys.cpu']);
      cpuM.textContent = `charge ${fmt('num', x['sys.load1'])} · ${m.cores} cœurs`;
      const used = x['sys.mem'];
      memV.replaceChildren(fmt('bytes', used), h('small', null, ` / ${fmt('bytes', m.mem_total)}`));
      memM.textContent = `cache ${fmt('bytes', x['sys.cache'])} · swap ${fmt('bytes', x['sys.swap'])}`;
      memBar.firstChild.style.width = used != null && m.mem_total ? `${Math.min(100, (used / m.mem_total) * 100)}%` : '0';
      tmpV.textContent = fmt('temp', x['sys.temp']);
      tmpM.textContent = `fréquence ${fmt('mhz', x['sys.freq'])}` + (x['sys.undervolt'] >= 0.5 ? ' · sous-tension !' : '');
      if (iface) {
        netV.replaceChildren(`↓ ${fmt('rate', x[`net.${iface}.rx`])}`);
        netM.textContent = `↑ ${fmt('rate', x[`net.${iface}.tx`])} envoyés`;
      }
      upV.textContent = duration(m.boot ? nowSec() - m.boot : null);
      upM.textContent = `MoniPI depuis ${duration(nowSec() - m.started)}`;
      const al = alerts();
      alertBox.replaceChildren(...(al.length ? al.map(([k, t]) => h('div', { class: 'card alert' }, status(k, t)))
        : [h('div', { class: 'card alert' }, status('good', 'Tout fonctionne : services en marche, disques montés, température normale'))]));
      for (const c of svcCards) {
        c.st.replaceChildren(svcStatus(c.s, x[`svc.${c.s.name}.up`]));
        c.cpu.textContent = fmt('pct', x[`svc.${c.s.name}.cpu`]);
        c.mem.textContent = fmt('bytes', x[`svc.${c.s.name}.mem`]);
        const extra = [];
        if (x[`probe.${c.s.name}.ms`] != null) extra.push(`répond en ${fmt('ms', x[`probe.${c.s.name}.ms`])}`);
        if (x[`app.${c.s.name}.dl`] != null) extra.push(`↓ ${fmt('rate', x[`app.${c.s.name}.dl`])} ↑ ${fmt('rate', x[`app.${c.s.name}.ul`])}`);
        const n = x[`app.${c.s.name}.streams`];
        if (n != null) extra.push(n ? `${nf(0).format(n)} lecture(s)${x[`app.${c.s.name}.transcodes`] ? `, dont ${nf(0).format(x[`app.${c.s.name}.transcodes`])} transcodée(s)` : ''}` : 'aucune lecture');
        if (x[`svc.${c.s.name}.tunnel`] != null && S.now.info?.['vpn.place']) extra.push(`sortie : ${S.now.info['vpn.place'].split(',')[0]} (${S.now.info['vpn.ip']})`);
        if (x[`app.${c.s.name}.on`] != null) extra.push(x[`app.${c.s.name}.on`] >= 0.5 ? 'tourne' : "à l'arrêt");
        if (x[`file.${c.s.name}.age`] != null) extra.push(`dernière réussite il y a ${fmt('hours', x[`file.${c.s.name}.age`])}`);
        c.extra.textContent = extra.join(' · ');
      }
      for (const c of diskCards) {
        const k = `disk.${c.d.name}`;
        const mounted = x[`${k}.mounted`];
        const u = x[`${k}.used`]; const f = x[`${k}.free`];
        c.st.replaceChildren(mounted === 0 ? status('critical', 'non monté') : status('good', 'monté'));
        const pct = u != null && f != null ? (u / (u + f)) * 100 : null;
        c.bar.className = 'meter' + (pct >= 90 ? ' warning' : '');
        c.bar.firstChild.style.width = pct != null ? `${pct}%` : '0';
        c.txt.textContent = pct != null ? `${fmt('bytes', u)} utilisés sur ${fmt('bytes', u + f)} (${nf(0).format(pct)} %) · ${fmt('bytes', f)} libres` : 'pas de mesure';
      }
    }
    paint();
    S.hooks.push(paint);

    // Sparklines of the last hour.
    const keys = ['sys.cpu', 'sys.temp', ...(iface ? [`net.${iface}.rx`] : []), ...m.services.map((s) => `svc.${s.name}.cpu`)];
    const hour = { from: nowSec() - 3600, to: nowSec(), points: 120 };
    fetchSeries(keys, hour).then((d) => {
      const sp = (el, key, unit) => { const s = lineOf(d, key); if (s) sparkline(el, d.ts, s.mean, unit); };
      sp(cpuS, 'sys.cpu', 'pct'); sp(tmpS, 'sys.temp', 'temp'); if (iface) sp(netS, `net.${iface}.rx`, 'rate');
      for (const c of svcCards) sp(c.spark, `svc.${c.s.name}.cpu`, 'pct');
    }).catch(() => {});

    const evs = await getJSON('/api/events?limit=10');
    evBox.replaceChildren(eventsTable(evs, false));
    S.hooks.push((sample) => {
      if (!sample.events?.length) return;
      getJSON('/api/events?limit=10').then((e) => evBox.replaceChildren(eventsTable(e, false))).catch(() => {});
    });
  }

  function eventsTable(evs, full) {
    if (!evs.length) return h('div', { class: 'state' }, 'Aucun événement sur cette période.');
    return h('table', { class: 'events' },
      full ? h('thead', null, h('tr', null, h('th', null, 'Date'), h('th', null, 'Type'), h('th', null, 'Sujet'), h('th', null, 'Ce qui s\'est passé'))) : null,
      h('tbody', null, evs.map((e) => h('tr', null,
        h('td', null, DT.full.format(new Date(e.ts * 1000))),
        h('td', null, h('span', { class: 'kind' }, KIND_FR[e.kind] || e.kind)),
        h('td', null, subjectText(e)),
        h('td', null, eventText(e))))));
  }

  function pageSystem(main) {
    const cores = Array.from({ length: Math.min(8, S.meta.cores) }, (_, i) => ({ key: `sys.cpu${i}`, label: `Cœur ${i + 1}` }));
    main.append(h('h2', null, 'Processeur'), h('div', { class: 'grid wide' },
      byServiceCard({ title: 'Processeur par service', metric: 'cpu', unit: 'pct', totalKeys: ['sys.cpu'], scale: (v) => v / (S.meta.cores || 1),
        sub: `Part de tout le processeur (${S.meta.cores} cœurs) ; la hauteur totale est l'occupation de la Pi.` }),
      timeCard('Processeur', [{ key: 'sys.cpu', label: 'Processeur' }], { yMax: 100, sub: 'Moyenne des cœurs, avec le minimum et le maximum de chaque intervalle' }),
      timeCard('Par cœur', cores, { yMax: 100 }),
      timeCard('Charge', [{ key: 'sys.load1', label: 'Charge (1 min)' }], { sub: `Processus prêts ou en attente ; ${S.meta.cores} = tous les cœurs occupés` }),
      timeCard('Attente disque', [{ key: 'sys.iowait', label: 'Attente disque' }], { sub: 'Temps où le processeur attend les disques' })));
    main.append(h('h2', null, 'Mémoire'), h('div', { class: 'grid wide' },
      byServiceCard({ title: 'Mémoire par service', metric: 'mem', unit: 'bytes', totalKeys: ['sys.mem'],
        sub: `Mémoire utilisée (sans le cache) sur ${fmt('bytes', S.meta.mem_total)} ; chaque service compte ce qu'il occupe sans pouvoir le rendre.` }),
      timeCard('Mémoire', [{ key: 'sys.mem', label: 'Utilisée' }, { key: 'sys.cache', label: 'Cache' }], { yMax: S.meta.mem_total || undefined, sub: `${fmt('bytes', S.meta.mem_total)} au total ; le cache se libère à la demande` }),
      timeCard('Swap', [{ key: 'sys.swap', label: 'Swap' }], { yMax: S.meta.swap_total || undefined, sub: `${fmt('bytes', S.meta.swap_total)} au total (zram, en mémoire compressée)` })));
    main.append(h('h2', null, 'Température et alimentation'), h('div', { class: 'grid wide' },
      timeCard('Température', [{ key: 'sys.temp', label: 'Température' }], { yMin: 30, sub: 'La Pi 4 ralentit vers 80-85 °C' }),
      timeCard('Fréquence du processeur', [{ key: 'sys.freq', label: 'Fréquence' }], { sub: 'Elle baisse quand la Pi chauffe ou manque de courant' }),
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
      byServiceCard({ title: 'Lectures par service', metric: 'read', unit: 'rate', totalKeys: all('read'),
        sub: `Lectures de tous les disques ensemble.${note}` }),
      byServiceCard({ title: 'Écritures par service', metric: 'write', unit: 'rate', totalKeys: all('write'),
        sub: `Écritures de tous les disques ensemble (sur la carte SD, elles l'usent).${note}` })));
    for (const d of S.meta.disks) {
      const k = `disk.${d.name}`;
      const v = S.now.values;
      const total = (v[`${k}.used`] ?? 0) + (v[`${k}.free`] ?? 0);
      const proj = h('div', { class: 'sub' });
      main.append(h('div', { class: 'head-line' }, h('h1', { style: 'font-size:17px' }, d.label),
        v[`${k}.mounted`] === 0 ? status('critical', 'non monté') : status('good', 'monté'), h('span', { class: 'facts' }, d.mount)));
      main.append(proj);
      main.append(h('div', { class: 'grid wide', style: 'margin-top:12px' },
        timeCard('Espace utilisé', [{ key: `${k}.used`, label: 'Utilisé' }], { yMax: total || undefined, band: false, sub: total ? `sur ${fmt('bytes', total)}` : '' }),
        timeCard('Lectures et écritures', [{ key: `${k}.read`, label: 'Lecture' }, { key: `${k}.write`, label: 'Écriture' }]),
        timeCard('Temps occupé', [{ key: `${k}.busy`, label: 'Occupé' }], { yMax: 100, sub: 'Part du temps avec des lectures ou écritures en cours' }),
        timeCard('Monté', [{ key: `${k}.mounted`, label: 'Monté' }], { step: true, yMax: 1, band: false, size: 'short', full: true })));
      diskProjection(d, proj);
    }
  }

  function volumeCard(title, rx, tx) {
    const range = bounds();
    const span = range.to - range.from;
    const step = span <= 2 * 86400 ? 3600 : span <= 400 * 86400 ? 86400 : 604800;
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

  function pageNetwork(main) {
    for (const i of S.meta.interfaces) {
      main.append(h('h2', null, `Interface ${i}`), h('div', { class: 'grid wide' },
        timeCard('Débit', [{ key: `net.${i}.rx`, label: 'Reçu' }, { key: `net.${i}.tx`, label: 'Envoyé' }]),
        volumeCard('Volume', `net.${i}.rx`, `net.${i}.tx`)));
    }
    if (S.now.values['app.qbittorrent.dl'] != null) {
      main.append(h('h2', null, 'Torrents'), h('div', { class: 'grid wide' },
        timeCard('Débits de qBittorrent', [{ key: 'app.qbittorrent.dl', label: 'Téléchargement' }, { key: 'app.qbittorrent.ul', label: 'Envoi' }], { sub: 'Selon qBittorrent lui-même (charge utile, sans le surcoût du VPN)' })));
    }
    for (const s of S.meta.services) {
      if (S.now.values[`svc.${s.name}.rx`] == null) continue;
      main.append(h('h2', null, s.label), h('div', { class: 'grid wide' },
        timeCard('Débit dans son réseau', [{ key: `svc.${s.name}.rx`, label: 'Reçu' }, { key: `svc.${s.name}.tx`, label: 'Envoyé' }],
          { sub: S.now.values[`svc.${s.name}.tunnel`] != null && S.now.info?.['vpn.ip'] ? `Trafic du tunnel ; sortie ${S.now.info['vpn.ip']} (${S.now.info['vpn.place']})` : 'Pour un VPN : le trafic du tunnel' }),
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
    const table = h('table', null,
      h('thead', null, h('tr', null, h('th', null, 'Service'), h('th', null, 'État'), h('th', { class: 'num' }, 'CPU moyen'), h('th', { class: 'num hide-sm' }, 'CPU max'),
        h('th', { class: 'num' }, 'RAM moyenne'), h('th', { class: 'num hide-sm' }, 'RAM max'), h('th', { class: 'num hide-sm' }, 'En marche'), h('th', { class: 'hide-sm' }, 'CPU sur la période'))),
      h('tbody', null, rows.map((r) => {
        const sp = h('div', { class: 'spark' });
        sparks.push([sp, r.spark]);
        return h('tr', { class: 'link', onclick: () => { location.hash = `#/service/${encodeURIComponent(r.s.name)}`; } },
          h('td', null, h('a', { href: `#/service/${encodeURIComponent(r.s.name)}` }, r.s.label)),
          h('td', null, svcStatus(r.s, S.now.values[`svc.${r.s.name}.up`])),
          h('td', { class: 'num' }, fmt('pct', r.cpu)), h('td', { class: 'num hide-sm' }, fmt('pct', r.cpuMax)),
          h('td', { class: 'num' }, fmt('bytes', r.mem)), h('td', { class: 'num hide-sm' }, fmt('bytes', r.memMax)),
          h('td', { class: 'num hide-sm' }, r.up == null ? '–' : nf(0).format(r.up * 100) + ' %'),
          h('td', { class: 'hide-sm' }, sp));
      })));
    box.replaceChildren(
      h('div', { class: 'grid wide' },
        barsCard('Processeur', 'Moyenne sur la période, en % d\'un cœur', rows.map((r) => ({ label: r.s.label, value: r.cpu })), 'pct'),
        barsCard('Mémoire', 'Moyenne sur la période', rows.map((r) => ({ label: r.s.label, value: r.mem })), 'bytes')),
      h('h2', null, 'Tous les services'), h('section', { class: 'card' }, table));
    requestAnimationFrame(() => { for (const [el, vals] of sparks) sparkline(el, data.ts, vals, 'pct'); });
  }

  async function pageService(main, name) {
    const s = svcOf(name);
    if (!s) { main.append(h('div', { class: 'state' }, 'Service inconnu.')); return; }
    const k = (x) => `svc.${s.name}.${x}`;
    const st = h('span');
    const paint = () => st.replaceChildren(svcStatus(s, S.now.values[k('up')]));
    paint(); S.hooks.push(paint);
    main.append(h('a', { class: 'back', href: '#/services' }, '← Tous les services'),
      h('div', { class: 'head-line' }, h('h1', null, s.label), st,
        h('span', { class: 'facts' }, [s.unit, ...(s.containers.length ? [`conteneurs : ${s.containers.join(', ')}`] : [])].join(' · ')),
        controls(s)));
    const cards = [
      timeCard('En marche', [{ key: k('up'), label: 'En marche' }], { step: true, yMax: 1, band: false, size: 'short', full: true }),
      timeCard('Processeur', [{ key: k('cpu'), label: 'Processeur' }], { sub: "En % d'un cœur (100 % = un cœur entier)" }),
      timeCard('Mémoire', [{ key: k('mem'), label: 'Mémoire' }], { sub: 'Mémoire que le service occupe sans pouvoir la rendre (sans le cache de fichiers)' }),
      timeCard('Disque', [{ key: k('read'), label: 'Lecture' }, { key: k('write'), label: 'Écriture' }], { sub: 'Lectures et écritures faites par le service lui-même' }),
    ];
    // One chart per unit: never two scales on one axis.
    const extra = (prefix, title, sub) => {
      const ks = Object.keys(S.now.values).filter((x) => x.startsWith(prefix) && !x.endsWith('.up')).sort();
      const units = [...new Set(ks.map(unitOf))];
      for (const u of units) {
        const group = ks.filter((x) => unitOf(x) === u);
        const yesNo = u === 'bool';
        cards.push(timeCard(units.length > 1 ? `${title} (${group.map((x) => label(x).toLowerCase()).join(', ')})` : title,
          group.map((x) => ({ key: x, label: label(x) })),
          yesNo ? { sub, step: true, yMax: 1, band: false, size: 'short', full: true } : { sub, yMin: 0 }));
      }
    };
    if (S.now.values[k('tunnel')] != null) {
      const ip = S.now.info?.['vpn.ip'];
      cards.push(timeCard('Tunnel VPN', [{ key: k('tunnel'), label: 'Tunnel VPN' }], { step: true, yMax: 1, band: false, size: 'short', full: true,
        sub: ip ? `Adresse publique ${ip} · ${S.now.info['vpn.place']}` : 'Interface du tunnel présente dans le réseau du conteneur' }));
    }
    extra(`app.${s.name}.`, 'Ce que dit le programme', 'Lu dans son API locale');
    extra(`probe.${s.name}.`, 'Temps de réponse', 'Vérifié une fois par minute');
    extra(`file.${s.name}.`, 'Âge de la dernière réussite', 'Heures depuis la dernière écriture du fichier témoin');
    if (S.now.values[k('rx')] != null) cards.push(timeCard('Réseau', [{ key: k('rx'), label: 'Reçu' }, { key: k('tx'), label: 'Envoyé' }], { sub: 'Trafic de son propre réseau (tunnel VPN)' }));
    main.append(h('div', { class: 'grid wide', style: 'margin-top:16px' }, cards));
    const evBox = h('section', { class: 'card' });
    main.append(h('h2', null, 'Événements'), evBox);
    const { from, to } = bounds();
    const q = new URLSearchParams({ from, to: to + 60, subjects: [s.name, ...s.containers].join(','), limit: 200 });
    evBox.replaceChildren(eventsTable(await getJSON('/api/events?' + q), true));
  }

  async function pageEvents(main) {
    const { from, to } = bounds();
    const all = await getJSON('/api/events?' + new URLSearchParams({ from, to: to + 60, limit: 2000 }));
    const kinds = [...new Set(all.map((e) => e.kind))];
    const box = h('section', { class: 'card' });
    const select = h('select', { 'aria-label': 'Type', onchange: () => draw() },
      h('option', { value: '' }, 'Tous les types'), kinds.map((k) => h('option', { value: k }, KIND_FR[k] || k)));
    const draw = () => box.replaceChildren(eventsTable(select.value ? all.filter((e) => e.kind === select.value) : all, true));
    main.append(h('div', { class: 'toolbar' }, select, h('span', { class: 'sub' }, `${all.length} événement(s) sur la période`)), box);
    draw();
  }

  // ---------------------------------------------------------------- router
  const PAGES = {
    overview: { fn: pageOverview, ranges: false },
    system: { fn: pageSystem, ranges: true },
    disks: { fn: pageDisks, ranges: true },
    network: { fn: pageNetwork, ranges: true },
    services: { fn: pageServices, ranges: true },
    service: { fn: pageService, ranges: true },
    events: { fn: pageEvents, ranges: true },
  };
  function disposeCharts() {
    for (const c of S.charts) c.chart?.dispose();
    S.charts = []; S.hooks = [];
  }
  async function render() {
    const id = ++S.renderId;
    const [, page = '', arg] = /^#\/?([^/]*)\/?(.*)$/.exec(location.hash) || [];
    const name = PAGES[page] ? page : 'overview';
    for (const a of document.querySelectorAll('#nav a')) {
      if ((a.dataset.page === name) || (name === 'service' && a.dataset.page === 'services')) a.setAttribute('aria-current', 'page'); else a.removeAttribute('aria-current');
    }
    $('#ranges').style.visibility = PAGES[name].ranges ? 'visible' : 'hidden';
    disposeCharts();
    const main = $('#main');
    main.replaceChildren();
    try {
      await PAGES[name].fn(main, decodeURIComponent(arg || ''));
    } catch (e) {
      if (id === S.renderId) main.append(h('div', { class: 'state' }, 'Erreur : ' + e.message));
    }
  }
  function drawRanges() {
    $('#ranges').replaceChildren(...RANGES.map((r) => h('button', {
      type: 'button', 'aria-pressed': String(r.s === S.range),
      onclick: () => {
        S.range = r.s;
        try { localStorage.setItem('monipi.range', String(r.s)); } catch (_) { /* private mode */ }
        drawRanges(); render();
      },
    }, r.label)));
  }

  // ---------------------------------------------------------------- live
  function connect() {
    const conn = $('#conn');
    const es = new EventSource('/api/live');
    es.onopen = () => conn.replaceChildren(status('good', 'En direct'));
    es.onerror = () => conn.replaceChildren(status('warning', 'Reconnexion…'));
    es.addEventListener('sample', (ev) => {
      let sample;
      try { sample = JSON.parse(ev.data); } catch (_) { return; }
      S.now = { ts: sample.ts, values: sample.values, info: sample.info || {} };
      $('#updated').textContent = 'Mesure de ' + DT.time.format(new Date(sample.ts * 1000));
      for (const f of S.hooks) { try { f(sample); } catch (e) { console.error(e); } }
    });
  }

  async function start() {
    [S.meta, S.now, S.session] = await Promise.all([getJSON('/api/meta'), getJSON('/api/now'), getJSON('/api/session')]);
    drawSession();
    $('#host').textContent = S.meta.host;
    $('#version').textContent = S.meta.version;
    document.title = `MoniPI · ${S.meta.host}`;
    if (S.now.ts) $('#updated').textContent = 'Mesure de ' + DT.time.format(new Date(S.now.ts * 1000));
    drawRanges();
    window.addEventListener('hashchange', render);
    let rt;
    window.addEventListener('resize', () => { clearTimeout(rt); rt = setTimeout(() => S.charts.forEach((c) => c.chart?.resize()), 100); });
    matchMedia('(prefers-color-scheme: dark)').addEventListener('change', render);
    // Charts coarser than the samples are reloaded every minute (live ones follow each sample).
    setInterval(() => { if (!document.hidden) S.charts.forEach((c) => c.reload?.()); }, 60000);
    connect();
    render();
  }
  start().catch((e) => { $('#main').replaceChildren(h('div', { class: 'state' }, 'MoniPI ne répond pas : ' + e.message)); });
})();
