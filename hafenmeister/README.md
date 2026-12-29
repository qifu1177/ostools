# Hafenmeister

Desktop-Tool für Windows, macOS und Linux: Ports überwachen und Dateien in zwei Fenstern verwalten.

## Starten aus dem Quellcode

Voraussetzung: Node.js 22 oder neuer.

    npm install
    npm start

## Tests und Pakete

    npm test
    npm run build:win      # ebenso build:mac, build:linux; Ergebnis in dist/

## Tasten im Bereich Dateien

| Taste | Wirkung |
|---|---|
| F5 / F6 | Auswahl ins andere Fenster kopieren / verschieben |
| F7 / F2 / Entf | Neuer Ordner / Umbenennen / In den Papierkorb |
| Strg+T / Strg+W / Strg+Tab | Tab öffnen / schließen / wechseln |
| Tab | Anderes Fenster |
| Strg+L / Strg+F | Pfad eingeben / filtern |
| Strg+C, X, V | Kopieren, Ausschneiden, Einfügen (innerhalb der App) |
| Strg+H | Punktdateien zeigen oder ausblenden |
| Beim Ablegen Strg / Umschalt | Direkt kopieren / verschieben, ohne Rückfrage |

## Aufbau

- `main.js`, `preload.js`: Fenster und Brücke zur Oberfläche
- `lib/net.js`: Ports lesen (netstat/lsof), scannen, Prozesse beenden
- `lib/files.js`: Ordner lesen, kopieren, verschieben
- `ui/`: Oberfläche. Schrift: Archivo (SIL Open Font License)
