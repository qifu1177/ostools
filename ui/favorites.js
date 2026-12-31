'use strict';
// Favoriten der Dateiansicht: Liste halten und in den Einstellungen bearbeiten.
(() => {
  let items = [];           // { name, path }

  // Trenner am Ende weg, außer bei der Wurzel ("/", "C:\").
  const clean = (path) => String(path).trim().replace(/(?<=[^\\/:])[\\/]+$/, '');
  const lastName = (path) => path.split(/[\\/]/).filter(Boolean).pop() || path;
  const has = (path) => items.some((f) => f.path === path);

  function changed() {
    saved.favorites = items;
    save();
    document.dispatchEvent(new CustomEvent('favorites'));
  }
  // Sind alle Pfade schon Favoriten, werden sie entfernt, sonst die fehlenden ergänzt.
  function toggle(paths) {
    if (paths.every(has)) items = items.filter((f) => !paths.includes(f.path));
    else items.push(...paths.filter((x) => !has(x)).map((path) => ({ name: lastName(path), path })));
    changed(); paint();
  }

  // ---------- Bearbeiten in den Einstellungen ----------
  function move(i, by) {
    const [f] = items.splice(i, 1); items.splice(i + by, 0, f);
    changed(); paint();
  }
  function field(f, key, label) {
    const input = h('input', { class: `fav-${key}`, spellcheck: 'false', 'aria-label': tr(label), placeholder: tr(label) });
    input.value = f[key];
    // Nicht neu zeichnen, sonst ginge beim Wechsel ins nächste Feld der Fokus verloren.
    input.onchange = () => { f[key] = key === 'path' ? clean(input.value) : input.value.trim(); input.value = f[key]; changed(); };
    return input;
  }
  function paint() {
    $('#favorite-list').replaceChildren(...items.map((f, i) => {
      const up = iconBtn('up', 'favorites.up', () => move(i, -1));
      const down = iconBtn('down', 'favorites.down', () => move(i, 1));
      up.disabled = i === 0; down.disabled = i === items.length - 1;
      return h('li', {}, field(f, 'name', 'favorites.name'), field(f, 'path', 'favorites.path'), up, down,
        iconBtn('trash', 'favorites.remove', () => { items.splice(i, 1); changed(); paint(); }));
    }));
    $('#favorite-empty').hidden = items.length > 0;
  }
  $('#favorite-add').onclick = () => {
    items.push({ name: '', path: '' });
    paint();
    $('#favorite-list li:last-child .fav-path').focus();
  };
  document.addEventListener('lang', paint);

  window.favorites = {
    // Gespeicherte Werte übernehmen; Einträge ohne Pfad fallen weg.
    init(stored) {
      items = (Array.isArray(stored) ? stored : [])
        .filter((f) => typeof f?.path === 'string' && f.path.trim())
        .map((f) => ({ name: typeof f.name === 'string' ? f.name : '', path: clean(f.path) }));
      saved.favorites = items;
      paint();
    },
    // Für die Auswahl in der Dateiansicht
    list: () => items.filter((f) => f.path).map((f) => ({ name: f.name || lastName(f.path), path: f.path })),
    has,
    toggle,
  };
})();
