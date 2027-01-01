'use strict';
// Diagramme der Folienansicht als SVG. Daten in der Form von pptx_chart::Chart; gerechnet wird in Punkt.
window.createPptxChart = (chart, frame) => {
  const W = frame ? frame.w / 12700 : 480;
  const H = frame ? frame.h / 12700 : 270;
  const size = Math.max(6, Math.min(12, H / 18));
  const el = (name, attrs = {}, text) => {
    const node = document.createElementNS('http://www.w3.org/2000/svg', name);
    for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
    if (text != null) node.textContent = text;
    return node;
  };
  const svg = el('svg', { viewBox: `0 0 ${W} ${H}`, 'font-size': size, fill: chart.color ?? '#000' });
  const add = (...args) => svg.appendChild(el(...args));
  const textWidth = (text, s = size) => text.length * s * 0.55;
  const fit = (text, width) => {
    const max = Math.max(1, Math.floor(width / (size * 0.55)));
    return text.length > max ? `${text.slice(0, max - 1)}…` : text;
  };
  const number = (v) => v.toLocaleString(undefined, { maximumSignificantDigits: 6 });
  const category = (i) => {
    const raw = chart.categories[i] ?? String(i + 1);
    if (!chart.dates || !Number.isFinite(Number(raw))) return raw;
    return new Date(Date.UTC(1899, 11, 30) + Number(raw) * 86400000).toLocaleDateString(undefined, { timeZone: 'UTC' });
  };

  const pie = chart.series.find((s) => s.kind === 'pie');
  const count = Math.max(chart.categories.length, ...chart.series.map((s) => s.values.length));
  let top = 4;
  let bottom = H - 4;
  if (chart.title) {
    add('text', { x: W / 2, y: top + size * 1.2, 'text-anchor': 'middle', 'font-size': size * 1.3, 'font-weight': 700 },
      fit(chart.title, W * 0.75));
    top += size * 2.1;
  }

  if (chart.legend) {
    const entries = pie
      ? pie.values.map((_, i) => ({ name: category(i), color: pie.colors[i] ?? pie.color }))
      : chart.series.map((s) => ({ name: s.name, color: s.color }));
    const rows = [];
    let used = Infinity;
    for (const entry of entries) {
      entry.name = fit(entry.name, W * 0.6);
      entry.width = textWidth(entry.name) + size * 2.2;
      if (used + entry.width > W) { rows.push([]); used = 0; }
      rows[rows.length - 1].push(entry);
      used += entry.width;
    }
    // Höchstens ein Drittel der Höhe für die Legende.
    const shown = rows.slice(0, Math.max(1, Math.floor(H / 3 / (size * 1.4))));
    bottom -= shown.length * size * 1.4;
    shown.forEach((row, r) => {
      let x = (W - row.reduce((sum, e) => sum + e.width, 0)) / 2;
      const y = bottom + r * size * 1.4 + size * 0.4;
      for (const e of row) {
        add('rect', { x, y, width: size * 0.8, height: size * 0.8, fill: e.color });
        add('text', { x: x + size * 1.2, y: y + size * 0.75 }, e.name);
        x += e.width;
      }
    });
  }

  function drawPie() {
    const cx = W / 2;
    const cy = (top + bottom) / 2;
    const radius = Math.max(0, Math.min(W - 8, bottom - top - 8) / 2);
    const inner = radius * chart.hole;
    const values = pie.values.map((v) => Math.max(0, v ?? 0));
    const total = values.reduce((a, b) => a + b, 0);
    if (!total) return;
    const at = (angle, r) => `${cx + r * Math.sin(angle)} ${cy - r * Math.cos(angle)}`;
    let start = 0;
    values.forEach((v, i) => {
      if (!v) return;
      // Ein voller Kreis lässt sich nicht als ein Bogen zeichnen.
      const end = start + Math.min(v / total, 0.99999) * 2 * Math.PI;
      const large = end - start > Math.PI ? 1 : 0;
      const back = inner
        ? `L ${at(end, inner)} A ${inner} ${inner} 0 ${large} 0 ${at(start, inner)}`
        : `L ${cx} ${cy}`;
      add('path', {
        d: `M ${at(start, radius)} A ${radius} ${radius} 0 ${large} 1 ${at(end, radius)} ${back} Z`,
        fill: pie.colors[i] ?? pie.color, stroke: '#fff', 'stroke-width': 0.75,
      });
      start = end;
    });
  }

  // Runde Schritte für eine Achse, die den Bereich einschließt.
  function scale(min, max) {
    if (min === max) max = min + 1;
    const rough = (max - min) / 5;
    const power = 10 ** Math.floor(Math.log10(rough));
    const step = [1, 2, 5, 10].find((f) => f * power >= rough) * power;
    const low = Math.floor(min / step);
    const high = Math.ceil(max / step);
    return { min: low * step, max: high * step, ticks: Array.from({ length: high - low + 1 }, (_, i) => (low + i) * step) };
  }

  function drawAxes() {
    const percent = chart.grouping === 'percentStacked';
    const stacked = percent || chart.grouping === 'stacked';
    const scatter = chart.series.every((s) => s.kind === 'scatter');
    const totals = (kind, i) => chart.series.filter((s) => s.kind === kind)
      .reduce((sum, s) => sum + Math.abs(s.values[i] ?? 0), 0);
    // Je Reihe und Punkt: von wo bis wo, gestapelt je Diagrammart.
    const sums = {};
    const spans = chart.series.map((s) => s.values.map((v, i) => {
      let value = v ?? 0;
      if (percent) value = (value / (totals(s.kind, i) || 1)) * 100;
      if (!stacked || s.kind === 'scatter') return { from: 0, to: value, empty: v == null };
      const key = `${s.kind},${i},${value < 0}`;
      const from = sums[key] ?? 0;
      sums[key] = from + value;
      return { from, to: from + value, empty: v == null };
    }));
    const all = spans.flat().flatMap((p) => [p.from, p.to]);
    const axis = scale(all.reduce((a, b) => Math.min(a, b), 0), all.reduce((a, b) => Math.max(a, b), 0));
    const label = (v) => (percent ? `${number(v)} %` : number(v));
    const horizontal = chart.horizontal && !scatter;

    const xs = chart.series.map((s) => s.values.map((_, i) => (s.x.length ? s.x[i] : i + 1)));
    const known = xs.flat().filter((v) => v != null);
    const xAxis = scatter ? scale(known.reduce((a, b) => Math.min(a, b), 0), known.reduce((a, b) => Math.max(a, b), 0)) : null;

    const widest = horizontal
      ? Math.min(W * 0.3, Math.max(...Array.from({ length: count }, (_, i) => textWidth(category(i)))))
      : Math.max(...axis.ticks.map((v) => textWidth(label(v))));
    const left = widest + 10;
    const right = W - 10;
    const high = top + size * 0.6;
    const low = bottom - size * 1.8;
    if (right <= left || low <= high) return;

    const valueAt = (v) => {
      const part = (v - axis.min) / (axis.max - axis.min);
      return horizontal ? left + part * (right - left) : low - part * (low - high);
    };
    const step = (horizontal ? low - high : right - left) / (count || 1);
    // t läuft in Rubriken; bei liegenden Balken steht die erste unten.
    const along = (t) => {
      const d = (chart.reversed ? count - t : t) * step;
      return horizontal ? low - d : left + d;
    };
    const point = (t, v) => (horizontal ? [valueAt(v), along(t)] : [along(t), valueAt(v)]);
    const xAt = (v) => left + ((v - xAxis.min) / (xAxis.max - xAxis.min)) * (right - left);
    const line = (x1, y1, x2, y2, opacity) => add('line', { x1, y1, x2, y2, stroke: 'currentColor', 'stroke-opacity': opacity, 'stroke-width': 0.75 });

    for (const v of axis.ticks) {
      const p = valueAt(v);
      if (horizontal) {
        line(p, high, p, low, v === 0 ? 0.5 : 0.15);
        add('text', { x: p, y: low + size * 1.3, 'text-anchor': 'middle' }, label(v));
      } else {
        line(left, p, right, p, v === 0 ? 0.5 : 0.15);
        add('text', { x: left - 4, y: p + size * 0.35, 'text-anchor': 'end' }, label(v));
      }
    }
    if (scatter) {
      for (const v of xAxis.ticks) add('text', { x: xAt(v), y: low + size * 1.3, 'text-anchor': 'middle' }, number(v));
    } else {
      // Bei engem Platz nur jede soundsovielte Rubrik beschriften.
      const every = Math.max(1, Math.ceil((horizontal ? size * 1.2 : size * 4) / step));
      for (let i = 0; i < count; i += every) {
        const p = along(i + 0.5);
        if (horizontal) add('text', { x: left - 4, y: p + size * 0.35, 'text-anchor': 'end' }, fit(category(i), widest));
        else add('text', { x: p, y: low + size * 1.3, 'text-anchor': 'middle' }, fit(category(i), step * every - 2));
      }
    }

    const bars = chart.series.filter((s) => s.kind === 'bar');
    const width = (step * 0.7) / (stacked ? 1 : bars.length || 1);
    // Flächen zuerst, Linien zuletzt, damit nichts verdeckt wird.
    for (const kind of ['area', 'bar', 'line', 'scatter']) {
      chart.series.forEach((s, n) => {
        if (s.kind !== kind) return;
        const values = spans[n];
        if (kind === 'bar') {
          const slot = stacked ? 0 : bars.indexOf(s);
          values.forEach((v, i) => {
            if (v.empty) return;
            const t = i + 0.15 + (slot * width) / step;
            const [x1, y1] = point(t, v.from);
            const [x2, y2] = point(t + width / step, v.to);
            add('rect', { x: Math.min(x1, x2), y: Math.min(y1, y2), width: Math.abs(x2 - x1), height: Math.abs(y2 - y1), fill: s.colors[i] ?? s.color });
          });
        } else if (kind === 'area') {
          const upper = values.map((v, i) => point(i + 0.5, v.to));
          const lower = values.map((v, i) => point(i + 0.5, v.from)).reverse();
          add('polygon', { points: [...upper, ...lower].join(' '), fill: s.color, 'fill-opacity': stacked ? 1 : 0.75 });
        } else {
          const points = values.map((v, i) => {
            if (v.empty || (scatter && xs[n][i] == null)) return null;
            return scatter ? [xAt(xs[n][i]), valueAt(v.to)] : point(i + 0.5, v.to);
          });
          if (kind === 'line') {
            // Fehlende Werte unterbrechen die Linie.
            let pen = 'M';
            const d = points.map((p) => {
              if (!p) { pen = 'M'; return ''; }
              const part = `${pen} ${p.join(' ')}`;
              pen = 'L';
              return part;
            }).join(' ');
            add('path', { d, fill: 'none', stroke: s.color, 'stroke-width': 2 });
          }
          for (const [i, p] of points.entries()) if (p) add('circle', { cx: p[0], cy: p[1], r: 2.5, fill: s.colors[i] ?? s.color });
        }
      });
    }
  }

  if (pie) drawPie(); else if (count) drawAxes();
  return svg;
};
