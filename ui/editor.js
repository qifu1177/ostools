'use strict';
// Texteditor der Vorschau auf CodeMirror (ui/codemirror.js). Dargestellt wird nur der sichtbare Ausschnitt,
// deshalb bleibt er auch bei großen Dateien flüssig. Zeilenenden sind immer \n.
window.createEditor = () => {
  const { EditorState, StateEffect, StateField, EditorView, Decoration, keymap, history, defaultKeymap, historyKeymap } = window.CM;
  const listeners = [];
  const setHits = StateEffect.define();
  const HIT = Decoration.mark({ tagName: 'mark', class: 'find-hit' });
  const CURRENT = Decoration.mark({ tagName: 'mark', class: 'find-hit current' });
  const hits = StateField.define({
    create: () => Decoration.none,
    update(marks, tr) {
      const effect = tr.effects.find((e) => e.is(setHits));
      if (!effect) return marks.map(tr.changes);
      const { ranges, current } = effect.value;
      return Decoration.set(ranges.map((r, i) => (i === current ? CURRENT : HIT).range(r.from, r.to)));
    },
    provide: (field) => EditorView.decorations.from(field),
  });
  const extensions = [
    history(),
    keymap.of([...defaultKeymap, ...historyKeymap]),
    hits,
    // Abgelegte Dateien bringen hier nur Pfade mit (ui/dnd.js); CodeMirror würde sie als Dateiinhalt lesen wollen.
    EditorView.domEventHandlers({ drop: (e) => e.dataTransfer.types.includes('Files') }),
    EditorView.lineWrapping,
    EditorState.tabSize.of(8),
    EditorView.contentAttributes.of({ 'data-i18n-aria': 'preview.editor' }),
    EditorView.updateListener.of((update) => { if (update.docChanged) listeners.forEach((run) => run()); }),
  ];
  const create = (text) => EditorState.create({ doc: text, extensions });
  const view = new EditorView({ state: create('') });

  return {
    el: view.dom,
    // CodeMirror merkt sich die Scrollposition auch ausgehängt und über load() hinweg und würde beim Fokussieren
    // dorthin zurückspringen. Das Scroll-Ereignis gleicht den gemerkten Wert an den tatsächlichen an.
    mount(parent) { parent.replaceChildren(view.dom); view.scrollDOM.dispatchEvent(new Event('scroll')); },
    get value() { return view.state.doc.toString(); },
    get length() { return view.state.doc.length; },
    // Neuer Inhalt ohne Verlauf: Rückgängig führt nicht in die vorige Datei.
    load(text) { view.setState(create(text)); },
    // Stand zum späteren Vergleich; billiger als der ganze Text.
    snapshot: () => view.state.doc,
    same: (snapshot) => view.state.doc.eq(snapshot),
    onChange(run) { listeners.push(run); },
    // Eine Änderung oder eine Liste; zusammen ein Schritt für Rückgängig.
    replace(changes) { view.dispatch({ changes, userEvent: 'input.replace' }); },
    mark(ranges, current) { view.dispatch({ effects: setHits.of({ ranges, current }) }); },
    reveal(pos) { view.dispatch({ effects: EditorView.scrollIntoView(pos, { y: 'center' }) }); },
  };
};
