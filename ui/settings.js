'use strict';
(() => {
  const api = window.api;
  const THEMES = ['system', 'light', 'dark'];
  const systemDark = window.matchMedia('(prefers-color-scheme: dark)');
  let settings = { language: 'system', theme: 'system' };

  function paintTheme() {
    const dark = settings.theme === 'dark' || (settings.theme === 'system' && systemDark.matches);
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  }
  function paint() {
    setLanguage(settings.language);
    paintTheme();
    $('#set-language').value = settings.language;
    $$('#set-theme button').forEach((b) => b.setAttribute('aria-pressed', String(b.dataset.choice === settings.theme)));
  }
  // Menüleiste und Fensterrahmen gehören dem Backend.
  const native = () => api.setAppearance(lang, settings.theme).catch((e) => showError(tr('settings.nativeFailed'), e));
  function change(patch) {
    settings = { ...settings, ...patch };
    saved.settings = settings;
    save(); paint(); native();
  }

  // Gespeicherte Werte übernehmen; Unbekanntes fällt auf „wie System“ zurück.
  window.initSettings = (stored) => {
    settings = {
      language: LANGS.includes(stored?.language) ? stored.language : 'system',
      theme: THEMES.includes(stored?.theme) ? stored.theme : 'system',
    };
    saved.settings = settings;
    paint(); native();
  };

  $('#set-language').onchange = (e) => change({ language: e.target.value });
  $$('#set-theme button').forEach((b) => { b.onclick = () => change({ theme: b.dataset.choice }); });
  systemDark.addEventListener('change', paintTheme);
  paint();
})();
