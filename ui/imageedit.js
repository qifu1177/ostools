'use strict';
// Bildbearbeitung in der Vorschau: Das Original bleibt im Speicher, jede Änderung ist ein Schritt in einer Liste.
(() => {
  const MAX_SIDE = 16384;
  const MAX_PIXELS = 64e6; // Größere Zeichenflächen verweigern manche Webviews.
  const JPEG_QUALITY = 0.92;
  const MIN_DRAG = 4; // Kürzeres Ziehen zählt nicht als Ausschnitt oder Form.
  const TOOLS = ['pen', 'arrow', 'rect', 'text', 'crop'];
  const STROKES = { thin: 2, medium: 5, thick: 10 };

  function canvas(width, height) {
    const c = document.createElement('canvas');
    c.width = width; c.height = height;
    return c;
  }

  // Neue Fläche mit dem verschobenen, gedrehten oder skalierten Inhalt der alten.
  function redraw(source, width, height, paint) {
    const c = canvas(width, height);
    const g = c.getContext('2d');
    g.imageSmoothingQuality = 'high';
    paint(g, source);
    return c;
  }

  const GEOMETRY = {
    rotate: (src, { turn }) => redraw(src, src.height, src.width, (g) => {
      g.translate(src.height / 2, src.width / 2); g.rotate(turn * Math.PI / 2);
      g.drawImage(src, -src.width / 2, -src.height / 2);
    }),
    flip: (src, { axis }) => redraw(src, src.width, src.height, (g) => {
      g.translate(axis === 'x' ? src.width : 0, axis === 'y' ? src.height : 0);
      g.scale(axis === 'x' ? -1 : 1, axis === 'y' ? -1 : 1);
      g.drawImage(src, 0, 0);
    }),
    crop: (src, { x, y, w, h }) => redraw(src, w, h, (g) => g.drawImage(src, -x, -y)),
    resize: (src, { w, h }) => redraw(src, w, h, (g) => g.drawImage(src, 0, 0, w, h)),
  };

  function line(g, points) {
    g.beginPath();
    g.moveTo(...points[0]);
    for (const p of points.slice(1)) g.lineTo(...p);
    g.stroke();
  }

  const DRAWING = {
    pen: (g, { points }) => line(g, points.length > 1 ? points : [points[0], points[0]]),
    rect: (g, { from, to }) => g.strokeRect(from[0], from[1], to[0] - from[0], to[1] - from[1]),
    arrow: (g, { from, to, width }) => {
      const angle = Math.atan2(to[1] - from[1], to[0] - from[0]);
      const head = width * 4;
      const wing = (side) => [to[0] - head * Math.cos(angle + side), to[1] - head * Math.sin(angle + side)];
      line(g, [from, to]);
      line(g, [wing(0.5), to, wing(-0.5)]);
    },
    text: (g, { at, text, width }) => {
      g.font = `600 ${width * 6}px Archivo, sans-serif`;
      g.textBaseline = 'middle';
      g.fillText(text, ...at);
    },
  };

  // Zeichnet in die übergebene Fläche oder liefert bei Formänderungen eine neue.
  function apply(target, op) {
    if (GEOMETRY[op.type]) return GEOMETRY[op.type](target, op);
    const g = target.getContext('2d');
    g.save();
    g.strokeStyle = g.fillStyle = op.color;
    g.lineWidth = op.width;
    g.lineCap = g.lineJoin = 'round';
    DRAWING[op.type](g, op);
    g.restore();
    return target;
  }

  function area([x1, y1], [x2, y2]) {
    const x = Math.round(Math.min(x1, x2));
    const y = Math.round(Math.min(y1, y2));
    return { x, y, w: Math.round(Math.max(x1, x2)) - x, h: Math.round(Math.max(y1, y2)) - y };
  }

  // Außerhalb des Ausschnitts abdunkeln.
  function shade(g, { x, y, w, h }) {
    const { width, height } = g.canvas;
    g.fillStyle = 'rgba(0, 0, 0, 0.5)';
    g.beginPath();
    g.rect(0, 0, width, height);
    g.rect(x, y, w, h);
    g.fill('evenodd');
  }

  // Liefert den Editor für die Bilddaten; onChange läuft nach jeder Änderung, onIdle nach jeder Eingabe.
  window.createImageEditor = async (bytes, type, onChange, onIdle) => {
    const bitmap = await createImageBitmap(new Blob([bytes], { type }), { imageOrientation: 'from-image' }).catch(() => { throw new Error('err.not_image'); });
    if (bitmap.width > MAX_SIDE || bitmap.height > MAX_SIDE || bitmap.width * bitmap.height > MAX_PIXELS) throw new Error('err.image_too_big');
    const original = () => redraw(bitmap, bitmap.width, bitmap.height, (g) => g.drawImage(bitmap, 0, 0));

    let ops = [];
    let undone = []; // Zurückgenommene Schritte, der nächste steht am Ende
    let stored = ops; // Stand der Datei
    let current = original();
    let tool = 'pen';
    let drag = null;
    let asking = false; // Dialog des Editors offen

    const view = h('canvas', { tabindex: '0', 'data-i18n-aria': 'img.canvas' });
    const color = h('input', { type: 'color', value: '#e0115f', 'data-i18n-title': 'img.color', 'data-i18n-aria': 'img.color' });
    const stroke = h('select', { 'data-i18n-title': 'img.width', 'data-i18n-aria': 'img.width' },
      Object.keys(STROKES).map((k) => h('option', { value: k, 'data-i18n': `img.${k}` })));
    stroke.value = 'medium';
    const size = h('span', { class: 'imageedit-size' });

    // Strichstärken wachsen mit dem Bild, damit sie auf großen Fotos sichtbar bleiben.
    const widthNow = () => STROKES[stroke.value] * Math.max(1, Math.round(Math.max(current.width, current.height) / 1000));

    function show() {
      if (view.width !== current.width || view.height !== current.height) { view.width = current.width; view.height = current.height; }
      const g = view.getContext('2d');
      g.clearRect(0, 0, view.width, view.height);
      g.drawImage(current, 0, 0);
      if (drag?.op) apply(view, drag.op);
      if (drag?.crop) shade(g, drag.crop);
      size.textContent = `${current.width} × ${current.height}`;
    }

    function changed() {
      undoButton.disabled = !ops.length;
      redoButton.disabled = !undone.length;
      show();
      onChange();
    }
    function push(op) { ops = [...ops, op]; current = apply(current, op); changed(); }
    function add(op) { undone = []; push(op); }
    function undo() {
      if (!ops.length || drag) return;
      undone = [...undone, ops.at(-1)];
      ops = ops.slice(0, -1);
      current = ops.reduce(apply, original());
      changed();
    }

    function redo() {
      if (!undone.length || drag) return;
      const op = undone.at(-1);
      undone = undone.slice(0, -1);
      push(op);
    }

    async function prompt(title, input) {
      asking = true;
      const answer = await ask({ title, input, buttons: [{ label: tr('img.apply'), value: 'ok', kind: 'primary' }] });
      asking = false;
      return answer;
    }

    async function resize() {
      const answer = await prompt(tr('img.widthAsk'), String(current.width));
      if (answer === null) { onIdle(); return; }
      const w = Number(answer.trim());
      const height = Math.max(1, Math.round(current.height * w / current.width));
      if (!Number.isInteger(w) || w < 1 || w > MAX_SIDE || height > MAX_SIDE || w * height > MAX_PIXELS) { toast(tr('img.badSize')); onIdle(); return; }
      if (w !== current.width) add({ type: 'resize', w, h: height });
      onIdle();
    }

    async function write(at) {
      const style = { color: color.value, width: widthNow() };
      const answer = await prompt(tr('img.textAsk'), '');
      if (answer?.trim()) add({ type: 'text', at, text: answer, ...style });
      onIdle();
    }

    function point(e) {
      const box = view.getBoundingClientRect();
      const clamp = (v, max) => Math.min(max, Math.max(0, v));
      return [clamp((e.clientX - box.left) * view.width / box.width, view.width), clamp((e.clientY - box.top) * view.height / box.height, view.height)];
    }

    function begin(e) {
      if (e.button !== 0 || drag) return;
      e.preventDefault();
      view.focus();
      const from = point(e);
      if (tool === 'text') { write(from); return; }
      view.setPointerCapture(e.pointerId);
      const style = { color: color.value, width: widthNow() };
      drag = { from, to: from, op: tool === 'crop' ? null : { type: tool, from, to: from, points: [from], ...style } };
      show();
    }
    function move(e) {
      if (!drag) return;
      const to = point(e);
      const op = drag.op && { ...drag.op, to, points: [...drag.op.points, to] };
      drag = { ...drag, to, op, crop: drag.op ? null : area(drag.from, to) };
      show();
    }
    function end() {
      if (!drag) return;
      const { from, to, op } = drag;
      drag = null;
      const short = Math.hypot(to[0] - from[0], to[1] - from[1]) < MIN_DRAG;
      const crop = area(from, to);
      if (op && (op.type === 'pen' || !short)) add(op);
      else if (!op && crop.w >= MIN_DRAG && crop.h >= MIN_DRAG) add({ type: 'crop', ...crop });
      else show();
      onIdle();
    }
    view.addEventListener('pointerdown', begin);
    view.addEventListener('pointermove', move);
    view.addEventListener('pointerup', end);
    view.addEventListener('pointercancel', () => { drag = null; show(); onIdle(); });

    const toolButtons = TOOLS.map((name) => iconBtn(name, `img.${name}`, () => pick(name), 'ib'));
    function pick(name) {
      tool = name;
      toolButtons.forEach((b, i) => b.setAttribute('aria-pressed', String(TOOLS[i] === name)));
    }
    pick(tool);
    const step = (icon, op) => iconBtn(icon, `img.${icon}`, () => add(op), 'ib');
    const undoButton = iconBtn('undo', 'img.undo', () => undo(), 'ib');
    const redoButton = iconBtn('redo', 'img.redo', () => redo(), 'ib');
    undoButton.disabled = redoButton.disabled = true;
    const bar = h('div', { class: 'imageedit-bar', role: 'toolbar' },
      toolButtons, color, stroke,
      step('rotateLeft', { type: 'rotate', turn: -1 }), step('rotateRight', { type: 'rotate', turn: 1 }),
      step('flipH', { type: 'flip', axis: 'x' }), step('flipV', { type: 'flip', axis: 'y' }),
      iconBtn('resize', 'img.resize', () => resize(), 'ib'), undoButton, redoButton, size);
    const el = h('div', { class: 'imageedit' }, bar, h('div', { class: 'imageedit-stage' }, view));
    translate(el);
    show();

    return {
      el,
      undo,
      redo,
      busy: () => drag !== null || asking,
      dirty: () => ops.length !== stored.length || ops.some((op, i) => op !== stored[i]),
      // Liefert die Bilddaten und eine Funktion, die genau diesen Stand als gespeichert merkt.
      async encode() {
        const state = ops;
        const blob = await new Promise((done) => current.toBlob(done, type, JPEG_QUALITY));
        if (!blob || blob.type !== type) throw new Error('err.image_encode');
        return { bytes: new Uint8Array(await blob.arrayBuffer()), commit: () => { stored = state; } };
      },
    };
  };
})();
