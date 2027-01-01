'use strict';
(() => {
  const api = window.api;
  const THEMES = ['system', 'light', 'dark'];
  const IDLE_MINUTES = [1, 5, 10, 15, 30, 60];
  const SECTIONS = ['system', 'passwords', 'favorites', 'bookmarks'];
  const systemDark = window.matchMedia('(prefers-color-scheme: dark)');
  let settings = { language: 'system', theme: 'system', idle: 5, section: 'system', navWidth: null };

  function paintTheme() {
    const dark = settings.theme === 'dark' || (settings.theme === 'system' && systemDark.matches);
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  }
  // Navigation: immer genau ein Abschnitt sichtbar
  function paintSection() {
    $$('.settings-nav button').forEach((b) => {
      const active = b.dataset.section === settings.section;
      if (active) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current');
      $(`#settings-${b.dataset.section}`).hidden = !active;
    });
  }
  // Breite der Navigation; null = Standard aus dem Stylesheet
  function paintNavWidth() {
    const style = $('#view-settings').style;
    if (settings.navWidth) style.setProperty('--nav-side', `${settings.navWidth}px`); else style.removeProperty('--nav-side');
  }
  function paint() {
    paintSection();
    paintNavWidth();
    setLanguage(settings.language);
    paintTheme();
    $('#set-language').value = settings.language;
    $$('#set-theme button').forEach((b) => b.setAttribute('aria-pressed', String(b.dataset.choice === settings.theme)));
    $('#set-idle').replaceChildren(...IDLE_MINUTES.map((n) => h('option', { value: n }, tr('settings.minutes', n))));
    $('#set-idle').value = String(settings.idle);
  }
  // Menüleiste und Fensterrahmen gehören dem Backend.
  const native = () => api.setAppearance(lang, settings.theme).catch((e) => showError(tr('settings.nativeFailed'), e));
  function store(patch) {
    settings = { ...settings, ...patch };
    saved.settings = settings;
    save();
  }
  function change(patch) {
    store(patch); paint(); native();
  }

  // Gespeicherte Werte übernehmen; Unbekanntes fällt auf „wie System“ zurück.
  window.initSettings = (stored) => {
    settings = {
      language: LANGS.includes(stored?.language) ? stored.language : 'system',
      theme: THEMES.includes(stored?.theme) ? stored.theme : 'system',
      idle: IDLE_MINUTES.includes(stored?.idle) ? stored.idle : 5,
      section: SECTIONS.includes(stored?.section) ? stored.section : 'system',
      navWidth: Number.isFinite(stored?.navWidth) && stored.navWidth >= 180 ? stored.navWidth : null,
    };
    saved.settings = settings;
    paint(); native();
  };

  // Master-Passwort der Passwortverwaltung: festlegen, ändern oder entfernen
  const accessButton = $('#set-access');
  const removeButton = $('#remove-access');
  let hasAccess = false;
  function paintAccess() {
    accessButton.dataset.i18n = hasAccess ? 'access.change' : 'access.set';
    accessButton.textContent = tr(accessButton.dataset.i18n);
    removeButton.hidden = !hasAccess;
    $('#idle-setting').hidden = !hasAccess;
  }
  const refreshAccess = () => api.access.status().then((set) => { hasAccess = set; paintAccess(); });
  async function editAccess() {
    await refreshAccess();
    let error = null;
    for (;;) {
      const box = (autocomplete) => h('input', { type: 'password', autocomplete });
      const current = box('current-password'), next = box('new-password'), repeat = box('new-password');
      const field = (key, input) => h('label', { class: 'pw-field' }, tr(key), input);
      const answer = ask({
        title: tr(hasAccess ? 'access.change' : 'access.set'),
        body: [
          error && h('p', { role: 'alert' }, error),
          tr('access.forget'),
          hasAccess && field('access.current', current),
          field('access.new', next),
          field('access.repeat', repeat),
        ].filter(Boolean),
        buttons: [{ label: tr('access.save'), value: 'ok', kind: 'primary' }],
      });
      (hasAccess ? current : next).focus();
      if (await answer !== 'ok') return;
      if (next.value !== repeat.value) { error = tr('access.mismatch'); continue; }
      try {
        await api.access.set(current.value, next.value);
        document.dispatchEvent(new CustomEvent('access'));
      } catch (e) {
        error = tr(e.message);
        continue;
      }
      await refreshAccess();
      toast(tr('access.saved'));
      return;
    }
  }
  async function removeAccess() {
    let error = null;
    for (;;) {
      const current = h('input', { type: 'password', autocomplete: 'current-password' });
      const answer = ask({
        title: tr('access.remove'),
        body: [
          error && h('p', { role: 'alert' }, error),
          tr('access.removeHint'),
          h('label', { class: 'pw-field' }, tr('access.current'), current),
        ].filter(Boolean),
        buttons: [{ label: tr('access.remove'), value: 'ok', kind: 'danger' }],
      });
      current.focus();
      if (await answer !== 'ok') return;
      try {
        const items = await api.access.remove(current.value);
        document.dispatchEvent(new CustomEvent('access', { detail: items }));
      } catch (e) {
        error = tr(e.message);
        continue;
      }
      await refreshAccess();
      toast(tr('access.removed'));
      return;
    }
  }
  removeButton.onclick = () => removeAccess().catch((e) => showError(tr('access.label'), e));
  accessButton.onclick = () => editAccess().catch((e) => showError(tr('access.label'), e));
  paintAccess();
  refreshAccess().catch(() => {});

  $$('.settings-nav button').forEach((b) => {
    b.onclick = () => { store({ section: b.dataset.section }); paintSection(); };
  });

  // Ziehen ändert die Breite, Doppelklick stellt den Standard wieder her.
  const grip = $('#settings-grip');
  grip.addEventListener('pointerdown', (e) => { if (e.button === 0) grip.setPointerCapture(e.pointerId); });
  grip.addEventListener('pointermove', (e) => {
    if (!grip.hasPointerCapture(e.pointerId)) return;
    const all = $('#view-settings').getBoundingClientRect();
    settings = { ...settings, navWidth: Math.round(Math.max(180, Math.min(all.width * 0.6, e.clientX - all.left))) };
    paintNavWidth();
  });
  grip.addEventListener('lostpointercapture', () => store({}));
  grip.addEventListener('dblclick', () => { store({ navWidth: null }); paintNavWidth(); });

  $('#set-language').onchange = (e) => change({ language: e.target.value });
  $('#set-idle').onchange = (e) => change({ idle: Number(e.target.value) });
  $$('#set-theme button').forEach((b) => { b.onclick = () => change({ theme: b.dataset.choice }); });
  systemDark.addEventListener('change', paintTheme);
  paint();
})();
