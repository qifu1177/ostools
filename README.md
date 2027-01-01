# Harbormaster (Rust)

Desktop-Tool für Windows, macOS und Linux: Ports überwachen, Dateien in zwei Fenstern verwalten, mit Git arbeiten, HTTP-APIs testen, SQL-Skripte auf PostgreSQL ausführen und Passwörter verwalten.
Neubau der Electron-App aus `../hafenmeister` mit Rust und [Tauri 2](https://tauri.app/).

## Starten aus dem Quellcode

Voraussetzung: Rust 1.92 oder neuer. Unter Windows wird WebView2 gebraucht, unter Linux
die [Tauri-Systempakete](https://tauri.app/start/prerequisites/) (WebKitGTK). Node.js ist nicht nötig.

    cargo run --release

## Tests und Prüfung

    cargo test
    cargo clippy --all-targets -- -D warnings

## Installationsdateien erstellen

Die Installationsdateien baut die Tauri-CLI. Jede Plattform wird auf ihrem eigenen System gebaut: die für macOS auf
einem Mac, die für Windows auf einem Windows-Rechner. Die CLI wird je Rechner einmal installiert:

    cargo install tauri-cli --version '^2' --locked

Die Versionsnummer im Dateinamen stammt aus `version` in `tauri.conf.json`. Wer nur das Programm ohne Installer
braucht, baut es mit `cargo build --release` (liegt dann unter `target/release/`).

### macOS (.app und .dmg)

Voraussetzung: Rust 1.92 oder neuer und die Xcode Command Line Tools (`xcode-select --install`).
Im Projektordner:

    cargo tauri build

Ergebnis (auf einem Mac mit Apple-Chip):

- `target/release/bundle/macos/Harbormaster.app`
- `target/release/bundle/dmg/Harbormaster_1.0.0_aarch64.dmg`

Zum Installieren die `.dmg` öffnen und Harbormaster in den Ordner „Programme“ ziehen.

Dieser Build läuft nur auf der Prozessorart des Baurechners. Eine Datei für Apple-Chip und Intel zugleich entsteht so
(noch nicht erprobt); sie liegt unter `target/universal-apple-darwin/release/bundle/`:

    rustup target add x86_64-apple-darwin aarch64-apple-darwin
    cargo tauri build --target universal-apple-darwin

### Windows (.msi und Setup-.exe)

Dieser Weg ist noch nicht erprobt. Voraussetzungen:

- Rust 1.92 oder neuer mit der MSVC-Toolchain
- [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) mit
  „Desktopentwicklung mit C++“
- WebView2 (bei Windows 11 und aktuellem Windows 10 vorhanden)
- für die `.msi` das optionale Windows-Feature VBSCRIPT, falls es abgeschaltet ist

Im Projektordner (PowerShell):

    cargo tauri build

Die Werkzeuge für die Installer (WiX und NSIS) lädt die CLI beim ersten Mal selbst herunter. Ergebnis (64-Bit-PC):

- `target\release\bundle\msi\Harbormaster_1.0.0_x64_en-US.msi`
- `target\release\bundle\nsis\Harbormaster_1.0.0_x64-setup.exe`

Zum Installieren eine der beiden Dateien ausführen. Nur eine Art baut `cargo tauri build --bundles msi` bzw.
`--bundles nsis`.

### Signierung

Das Projekt richtet keine Signierung mit einem Herausgeberzertifikat ein, deshalb warnen die Systeme auf anderen
Rechnern:

- **macOS:** Den Start unter „Systemeinstellungen → Datenschutz & Sicherheit“ mit „Dennoch öffnen“ erlauben. Meldet
  macOS, die App sei beschädigt, hilft `xattr -cr /Applications/Harbormaster.app` (nur bei Dateien aus sicherer Quelle).
- **Windows:** Im SmartScreen-Hinweis „Weitere Informationen → Trotzdem ausführen“ wählen.

Zur Weitergabe ohne Warnungen braucht es ein Zertifikat, siehe die Tauri-Anleitungen für
[macOS](https://tauri.app/distribute/sign/macos/) und [Windows](https://tauri.app/distribute/sign/windows/).

## Einstellungen

Die Ansicht „Einstellungen“ ist links in **System**, **Passwortverwaltung** (Master-Passwort und Sperrzeit) und
**Favoriten** gegliedert. Unter „System“ stehen die Sprache (wie System, Deutsch, English, 简体中文) und das Farbschema
(wie System, Hell, Dunkel). Die Wahl wirkt sofort und bleibt nach einem Neustart erhalten, ebenso der zuletzt
geöffnete Bereich der Einstellungen. Die Breite der Navigation lässt sich an ihrem rechten Rand ziehen (Doppelklick
stellt den Standard wieder her) und bleibt ebenfalls erhalten. Spricht das System keine der drei Sprachen, gilt Englisch.

## Favoriten

Der Stern in der Pfadleiste merkt den geöffneten Ordner als Favoriten, der Eintrag im Kontextmenü auch ausgewählte
Dateien und Ordner. Die Favoriten stehen in der Auswahl „Orte“ beider Fenster; ein Ordner wird geöffnet, eine Datei in
ihrem Ordner markiert. Unter „Einstellungen“ lassen sich Name und Pfad ändern, Einträge von Hand anlegen, sortieren und
entfernen. Wird ein Ziel umbenannt oder verschoben, bleibt der alte Pfad stehen.

## Tasten im Bereich Dateien

Die Breite der beiden Fenster lässt sich durch Ziehen an der mittleren Spalte ändern; ein Doppelklick dort
stellt wieder gleiche Breiten ein.

Der Knopf rechts in der Tab-Leiste schaltet jedes Fenster einzeln zwischen Liste und Raster um; die Wahl bleibt
nach einem Neustart erhalten. Im Raster bewegen die Pfeiltasten die Auswahl in alle vier Richtungen.

| Taste | Wirkung |
|---|---|
| F5 / F6 | Auswahl ins andere Fenster kopieren / verschieben |
| F3 | Vorschau anstelle des anderen Fensters ein- oder ausblenden |
| Strg+S | In der Vorschau speichern |
| Strg+F (in der Vorschau) | In der Datei suchen; Enter / Umschalt+Enter springt zum nächsten / vorherigen Treffer |
| Esc (in der Vorschau) | Suche schließen, dann Vollbild beenden |
| F7 / F2 / Entf | Neuer Ordner / Umbenennen / In den Papierkorb |
| Umschalt+F4 | Neue leere Datei |
| Strg+T / Strg+W / Strg+Tab | Tab öffnen / schließen / wechseln |
| Tab | Anderes Fenster |
| Strg+L / Strg+F | Pfad eingeben / filtern |
| Strg+Umschalt+F | In Unterordnern suchen |
| Strg+C, X, V | Kopieren, Ausschneiden, Einfügen (innerhalb der App) |
| Strg+H | Punktdateien zeigen oder ausblenden |
| Beim Ablegen Strg / Umschalt | Direkt kopieren / verschieben, ohne Rückfrage |

## Drag & Drop in andere Programme

Dateien und Ordner lassen sich aus der Liste in den Finder, Explorer oder in andere Programme ziehen. Sobald der
Zeiger das Fenster verlässt, übernimmt das Ziehen des Systems. Dabei wird kopiert; wer beim Verlassen des Fensters
die Umschalt-Taste hält, verschiebt. Manche Programme nehmen nur das Kopieren an.

## Zip

Die beiden Knöpfe unter „Verschieben“ in der mittleren Spalte (auch im Kontextmenü) arbeiten wie Kopieren vom aktiven ins
andere Fenster: Der eine packt die Auswahl in eine neue Zip-Datei, der andere entpackt ausgewählte Zip-Dateien.
Vorhandenes wird nie überschrieben, bei belegtem Namen wird eine Nummer angehängt. Liegt im Archiv alles in einem
Ordner, entsteht genau dieser, sonst ein Ordner mit dem Namen der Zip-Datei.

Verknüpfungen innerhalb gepackter Ordner und in Archiven werden ausgelassen. Passwortgeschützte Archive und andere
Verfahren als Stored und Deflate werden nicht unterstützt.

## Suche

Das Feld „Filtern“ wirkt auf den geöffneten Ordner und versteht dieselben Platzhalter und regulären Ausdrücke wie die Suche. Mit dem Lupen-Knopf daneben (oder Strg+Umschalt+F) sucht es
Dateien und Ordner nach Namen auch in allen Unterordnern. Ein Teil des Namens genügt. Mit Platzhaltern muss das
Muster auf den ganzen Namen passen: `*` steht für beliebig viele Zeichen, `?` für genau eines (`*.txt`, `bild?.png`).
Ist der Knopf „.*“ neben dem Feld gedrückt, ist die Eingabe ein regulärer Ausdruck (`^img_\d+\.(jpg|png)$`). Er gilt ohne Beachtung der
Groß-/Kleinschreibung für den Namen, nicht für den Pfad; ohne `^` und `$` genügt ein Teil des Namens.
Gezeigt werden höchstens 1000 Treffer mit ihrem Pfad ab
dem geöffneten Ordner; verknüpften Ordnern folgt die Suche nicht. „Im Ordner zeigen“ im Kontextmenü springt zum
Fundort, Esc im Suchfeld beendet die Suche. Treffer erscheinen schon während der Suche und sortieren sich in die
Liste ein.

Der Knopf mit den Textzeilen daneben sucht statt in den Namen im Inhalt der Dateien, ebenfalls mit allen
Unterordnern. Gezeigt wird je Datei die erste passende Zeile mit ihrer Nummer. Ein Ausdruck gilt Zeile für Zeile;
ohne „.*“ wird die Eingabe wörtlich gesucht, auch `*` und `?`. Übergangen werden Binärdateien und Dateien über 10 MB.
Text wird als UTF-8 gelesen: PDFs, Office-Dokumente und UTF-16-Dateien werden nicht durchsucht.

## Terminal

Der Knopf „Terminal“ in der mittleren Spalte oder `>_` in der Tab-Leiste des rechten Fensters öffnet rechts einen
Terminal-Tab mit der Shell des Benutzers im Ordner des linken Fensters. Eine offene Vorschau wird dabei geschlossen. Im Terminal gehören die Tasten der Shell. Für Tabs gelten unter macOS Cmd+T und Cmd+W, unter Windows
und Linux Strg+Umschalt+T und Strg+Umschalt+W (dort auch Strg+Umschalt+C und V zum Kopieren und Einfügen);
Strg+Tab wechselt den Tab. `exit` schließt den Tab. Ein Terminal-Tab wird nicht gespeichert, und solange er rechts
vorn liegt, ist das Übertragen ins rechte Fenster gesperrt. Die Oberfläche nutzt [xterm.js](https://xtermjs.org/)
(MIT, `ui/xterm-LICENSE.txt`), die Shell läuft über `portable-pty`.

## Git

Der Git-Knopf in der mittleren Spalte oder in der Tab-Leiste des rechten Fensters öffnet rechts einen Git-Tab für das
Repository, in dem der Ordner des linken Fensters liegt. Aufbau und Bedienung folgen
[Git Extensions](https://github.com/gitextensions/gitextensions). Git muss installiert und im Suchpfad sein.

- Verlauf mit Revisionsgraph und Marken für Zweige, Gegenstellen und Tags; Arbeitsverzeichnis und Index stehen als
  eigene Zeilen obenan (höchstens 1000 Commits)
- Suche im Verlauf nach Betreff, Autor, Commit-ID (ab 4 Zeichen), Zweig und Tag (Strg/Cmd+F; Enter und Umschalt+Enter
  springen zum nächsten bzw. vorherigen Treffer, Esc leert). Durchsucht werden nur die gezeigten Commits.
- Seitenleiste mit Zweigen, Gegenstellen, Tags und Stashes (Doppelklick: auschecken bzw. Stash anwenden). Ihre Breite lässt sich
  am rechten Rand ziehen (Doppelklick auf den Rand: Standardbreite).
- Unter dem Verlauf Commit-Angaben, geänderte Dateien und Diff
- Commit-Ansicht: Dateien vormerken und zurücknehmen (Doppelklick oder Enter), committen, amend, committen und pushen
  (Strg/Cmd+Enter committet)
- Ignorieren: Rechtsklick auf neue (unversionierte) Dateien unter „Nicht vorgemerkt“ trägt sie in die `.gitignore` im
  Wurzelordner des Repositorys ein, auch bei Mehrfachauswahl. „Ordner ignorieren“ trägt stattdessen einen der
  übergeordneten Ordner der angeklickten Datei ein.
- Einzelne Zeilen: In der Commit-Ansicht geänderte Zeilen im Diff anklicken (Umschalt-Klick für einen Bereich) und
  über den Knopf darüber vormerken oder zurücknehmen. Nicht vorgemerkte Zeilen lassen sich nach einer Rückfrage auch
  verwerfen; das ändert die Datei und lässt sich nicht rückgängig machen.
- Pull (nur vorspulen), Push, Fetch, Stash, Zweig anlegen und löschen über Knöpfe und Kontextmenüs
- Löschen entfernt nach einer Rückfrage auch nicht zusammengeführte Zweige (`git branch -D`). Der Knopf neben
  „Zweige“ löscht alle lokalen Zweige außer dem ausgecheckten.
- Merge und Rebase über das Kontextmenü eines Zweigs, Tags oder Commits, Cherry-Pick über das eines Commits (bei
  Merge-Commits gegenüber dem ersten Elternteil). Bleibt ein Vorgang offen, zeigt eine Leiste Fortsetzen, Auslassen und
  Abbrechen. Konflikte werden in einem Editor bereinigt und dann in der Commit-Ansicht vorgemerkt.
- Revert und Reset (Soft, Mixed, Hard) über das Kontextmenü eines Commits. Revert legt einen neuen Commit an (bei
  Merge-Commits gegenüber dem ersten Elternteil) und lässt sich bei Konflikten wie oben fortsetzen. Reset Hard
  verwirft nicht committete Änderungen unwiderruflich.
- Dateiverlauf und Blame über das Kontextmenü einer Datei (Doppelklick oder Enter in der Liste unter dem Verlauf öffnet
  den Dateiverlauf). Der Verlauf folgt Umbenennungen und zeigt je Commit den Diff; ein Klick auf die Commit-ID im Blame
  springt zu diesem Commit. Esc führt zurück. Hat die Datei
  offene Änderungen, steht oben der Eintrag „Nicht committet“ mit Diff gegen HEAD und Blame des Arbeitsstands
  (unversionierte Dateien erst nach dem Vormerken). Höchstens 1000 Commits bzw. 10 000 Zeilen.

F5 liest neu; das geschieht auch beim Zurückwechseln zum Tab oder zur App. Git fragt nicht nach Passwörtern:
Für Gegenstellen braucht es einen SSH-Schlüssel oder einen Credential Helper. Interaktives Rebase bleibt dem
Terminal überlassen. Ein Git-Tab wird nicht gespeichert, und solange er rechts vorn liegt, ist das Übertragen
ins rechte Fenster gesperrt.

## API testen

Der Menüpunkt „API testen“ sendet HTTP-Anfragen mit Methode, URL, Parametern, Headern und Body und zeigt Status, Dauer,
Größe, Header und Inhalt der Antwort.

Der Import liest Swagger 2.0 und OpenAPI 3.x als JSON oder YAML, von einer Adresse oder aus einer Datei. Als Adresse geht
die Beschreibung selbst (etwa `…/openapi.json` oder `…/v3/api-docs`) oder die Swagger-UI-Seite (etwa
`…/swagger-ui/index.html` oder `…/docs`). Bietet die Seite mehrere Beschreibungen an, gilt die erste; eine andere wählt
man mit `?urls.primaryName=Name` in der Adresse. Seiten hinter einer Anmeldung und Seiten, die die Adresse erst zur
Laufzeit zusammensetzen, werden nicht erkannt; dann die Adresse der Beschreibung angeben. Jede Operation wird zu
einer Anfrage mit Beispiel-Body, gruppiert nach Tags. Platzhalter wie `{id}` in der URL sind vor dem Senden zu ersetzen.
Ein erneuter Import mit gleichem Titel ersetzt die Sammlung nach einer Rückfrage.

Umgebungen halten Variablen: `{{name}}` in URL, Parametern, Headern und Body wird beim Senden durch den Wert ersetzt.
Fehlt ein Wert, wird nicht gesendet. Jede API (Sammlung) hat ihre eigenen Umgebungen, etwa „Lokal“ und „Staging“, und
merkt sich die gewählte; die Auswahl steht im Baum direkt unter dem Namen der API und zeigt nur die passenden. Unter „Gilt für“ lässt sich eine Umgebung beim Bearbeiten
einer anderen API zuordnen oder für alle APIs freigeben. Umgebungen aus älteren Ständen, die sich keiner Sammlung
eindeutig zuordnen lassen, gelten für alle. Der Import legt eine Umgebung mit dem Titel der Beschreibung an:
`{{baseUrl}}` ist mit der Serveradresse vorbelegt, Kopfzeilen zur Anmeldung verweisen auf Variablen wie `{{token}}`,
deren Wert einzutragen ist. Bereits eingetragene Werte bleiben beim erneuten Import erhalten.
Beim Import über die Swagger-UI-Seite stammen Schema, Host und Port von `{{baseUrl}}` aus dem Link, der Pfad aus der
Beschreibung (`http://localhost:8080/swagger-ui/` ergibt `http://localhost:8080`); liegt die Beschreibung auf einem
anderen Server, gilt deren Angabe. Ein erneuter Import über einen Link aktualisiert `{{baseUrl}}` in der Umgebung, die
den Titel der Beschreibung trägt; andere Umgebungen bleiben unverändert.

Für Datei-Uploads steht der Body auf „Formular mit Dateien (multipart)“: Jede Zeile ist ein Textfeld oder eine oder
mehrere Dateien, zusammen höchstens 20 MB. Der Import stellt das bei Upload-Operationen selbst ein. Gewählte Dateien
werden nicht gespeichert und sind nach einem Neustart erneut zu wählen.

Grenzen: kein OAuth-Ablauf, Verweise nur innerhalb
der Datei. Antworten werden nach 2 MB gekürzt, Anfragen nach 30 Sekunden abgebrochen.
Anfragen und Variablen liegen in `zustand.json` im App-Datenordner. Die Werte der Variablen sowie der Header, Parameter und Formularfelder,
deren Name `authorization`, `cookie`, `token`, `key`, `secret` oder `password` enthält, sind dort mit AES-256-GCM verschlüsselt;
der Schlüssel liegt im System-Schlüsselbund (macOS Schlüsselbund, Windows-Anmeldeinformationen, unter Linux Secret Service). Header, Parameter und Formularfelder, die nur
auf Variablen verweisen (`Bearer {{token}}`), bleiben lesbar. Ohne Zugriff auf den Schlüsselbund werden neue geheime
Werte nicht gespeichert. Tokens, die direkt in der URL oder im Body stehen oder in Headern, Parametern und Formularfeldern mit anderen Namen, bleiben
unverschlüsselt, ebenso alles andere in der Datei.

## PostgreSQL

Der Menüpunkt **PostgreSQL** in der Titelleiste führt SQL-Skripte auf einem PostgreSQL-Server aus.

- Verbindung angeben (Server, Port, Datenbank, Benutzer, Passwort); ohne Datenbank gilt der Benutzername. Die Angaben außer dem Passwort werden gespeichert.
- Jede geglückte Verbindung (Verbinden oder ausgeführtes Skript) kommt in den Verlauf (höchstens 20). Der Uhr-Knopf zeigt ihn: Ein Eintrag mit gemerktem Passwort verbindet sofort, sonst werden die Felder ausgefüllt und das Passwort ist einzugeben. Dort lässt sich die aktuelle Verbindung auch entfernen.
- **Passwort merken** (anfangs aus) speichert das Passwort mit der nächsten geglückten Verbindung, verschlüsselt mit einem Schlüssel im System-Schlüsselbund; das Master-Passwort schützt es nicht. Ohne Haken wird es sofort vergessen.
- **Verbinden** (oder Enter in einem Verbindungsfeld) zeigt links die Struktur: Schemas, Tabellen und Views mit Spalten, Typ, Primärschlüssel (PK) und NOT NULL. Systemschemas und einzelne Partitionen fehlen. Nach jedem Skript wird die Struktur neu gelesen; jedes Lesen und Ausführen nutzt eine eigene Verbindung.
- Das Play-Symbol neben einer Tabelle oder View im Baum schreibt ein `SELECT * … LIMIT 100` in den Editor und führt es aus; für mehr Zeilen das `LIMIT` ändern oder entfernen.
- Skript eingeben oder eine `.sql`-Datei laden (UTF-8, höchstens 5 MB), dann ausführen (auch Strg/Cmd+Enter). Das Ausführen lässt sich abbrechen.
- Jede Anweisung hat ihr eigenes Ergebnis; angezeigt werden höchstens 1000 Zeilen je Ergebnis und 100 Ergebnisse.
- Gelesen wird ohne Rückfrage, in einer Nur-Lesen-Transaktion. Würde das Skript etwas ändern, fragt die App vorher nach. Ohne Rückfrage laufen nur Anweisungen, die mit `SELECT`, `WITH`, `VALUES`, `TABLE`, `SHOW`, `EXPLAIN`, `SET` oder `RESET` beginnen; auch bei `BEGIN` … `COMMIT` wird also gefragt. Funktionen mit Wirkung außerhalb der Daten (etwa `pg_terminate_backend`) erkennt die Prüfung nicht.
- Ergebnisse lassen sich wie bei SQLite-Datenbanken (siehe „Vorschau“) markieren und kopieren. Auch die INSERT-, UPDATE- und DELETE-Skripte gibt es; sie landen im Editor und werden nicht ausgeführt. Nach einem ändernden Skript stehen sie erst nach erneutem Lesen zur Verfügung.
- Der CSV-Knopf führt das Skript im Editor erneut aus (nur lesend) und speichert das ganze Ergebnis der letzten Anweisung mit Spalten im Download-Ordner, ohne etwas zu überschreiben.
- Nach Bestätigung einer Änderung: Ohne `BEGIN`/`COMMIT` läuft das ganze Skript als eine Transaktion: Bei einem Fehler bleibt nichts davon bestehen. Ein `BEGIN` ohne `COMMIT` wird verworfen.
- Verschlüsselung: „Wenn möglich“ prüft das Zertifikat **nicht**. Für Server außerhalb des eigenen Rechners oder Netzes „Mit Zertifikatsprüfung“ wählen.
- Nicht unterstützt: psql-Befehle wie `\dt` oder `\i` und `COPY` über STDIN/STDOUT. Dumps also mit `pg_dump --inserts` erzeugen.

## Web-Browser

Der Menüpunkt „Web-Browser“ (Weltkugel) zeigt Webseiten in der App, mit Tabs, Adresszeile, Zurück, Vor, Neu laden und
Lesezeichen. Eine Eingabe ohne Schema gilt als Rechnername (`example.com` wird zu `https://`, `localhost:3000` zu
`http://`), alles andere wird bei DuckDuckGo gesucht.

- **Tabs:** „+“ oder Cmd/Strg+T öffnet einen Tab, „×“, Mittelklick oder Cmd/Strg+W schließt ihn, Strg+Tab wechselt.
  Links, die ein neues Fenster verlangen, öffnen sich als neuer Tab. Höchstens 20 Tabs.
  Die Tasten wirken nicht, solange die Seite selbst den Tastaturfokus hat.
- **Lesezeichen:** Der Stern neben der Adresse merkt sich die Seite oder entfernt sie wieder. Ein Klick in der Leiste
  öffnet sie im aktuellen Tab, Mittelklick oder Cmd/Strg-Klick in einem neuen; per Rechtsklick lässt sie sich entfernen.

Tabs und Lesezeichen (Adressen und Seitentitel) stehen im Klartext in `zustand.json`; die Tabs werden beim nächsten
Start wieder geöffnet, jeder erst, wenn du ihn anwählst.

Die Seiten laufen in eigenen Webviews ohne Zugriff auf die Befehle der App; Kamera, Mikrofon und Standort werden
abgelehnt. Es gibt keine Downloadverwaltung. Cookies verwaltet der Webview des Systems.

## Passwörter

Der Menüpunkt „Passwörter“ (Schlüssel-Symbol) speichert Einträge mit Titel, Benutzername, Passwort, Adresse und Notiz,
mit Suche über Titel, Benutzername und Adresse sowie Knöpfen zum Kopieren.

Ohne Master-Passwort liegen die Einträge in `zustand.json` im App-Datenordner. Verschlüsselt (AES-256-GCM, Schlüssel im
System-Schlüsselbund) ist dann **nur das Passwort**; Titel, Benutzername, Adresse und Notiz stehen im Klartext in der
Datei. Ohne Zugriff auf den Schlüsselbund werden neue Passwörter nicht gespeichert. Jeder, der die App unter deinem Konto
öffnet, sieht die Passwörter.

Unter „Einstellungen“ lässt sich ein **Master-Passwort** festlegen, ändern und entfernen (zum Ändern und Entfernen ist das
bisherige nötig). Damit liegen die Einträge **vollständig** verschlüsselt in `tresor.json` (AES-256-GCM, Schlüssel mit
Argon2id aus dem Master-Passwort abgeleitet). Gespeichert werden weder Passwort noch Schlüssel. Die Ansicht „Passwörter“
fragt danach, solange der Tresor gesperrt ist. Beim Wechsel in eine andere Ansicht bleibt er offen; gesperrt wird
von Hand mit dem Schloss-Knopf neben „Neuer Eintrag“, beim Beenden der App sowie nach einiger Zeit ohne Eingabe in der App
(Maus oder Tastatur; in den Einstellungen 1 bis 60 Minuten wählbar, voreingestellt 5). Beim Minimieren wird nicht sofort gesperrt. **Ein vergessenes Master-Passwort lässt sich nicht zurücksetzen, die Einträge sind dann verloren.** Beim
Entfernen werden sie wieder wie oben mit dem Schlüsselbund verschlüsselt. Eine Zugangssperre aus einer früheren Version
(`zugang.hash`) wird beim ersten Entsperren in den Tresor umgewandelt.

Ein kopiertes Passwort bleibt in der Zwischenablage, bis etwas anderes kopiert wird.

## Vorschau

F3 oder der Knopf „Vorschau“ in der Mitte zeigt die im aktiven Fenster ausgewählte Datei anstelle des anderen Fensters:
Bild, Video, PDF, Word (.docx), Excel (.xlsx, .xlsm), PowerPoint (.pptx, .pptm, .ppsx), SQLite-Datenbanken (.db, .sqlite, .sqlite3, .db3), Markdown, HTML oder Text. Ist im aktiven Fenster ein Terminal- oder Git-Tab offen, ersetzt die Vorschau
dieses Fenster und zeigt die Auswahl des anderen. Der Vorschau-Knopf in der Aktionsleiste eines Fensters erscheint,
sobald dort genau eine Datei ausgewählt ist, und zeigt sie immer anstelle des linken Fensters.
Ist eine Datei für die Vorschau zu groß (Text, Markdown, HTML über 20 MB, Word, Excel und PowerPoint über den unten genannten Grenzen,
Bilder beim Bearbeiten über 50 MB), fragt die Vorschau, ob sie trotzdem angezeigt werden soll. Nach „Trotzdem anzeigen“
gelten diese Grenzen auch beim Bearbeiten und Speichern nicht, bis eine andere Datei gezeigt wird. Sehr große Dateien können
viel Speicher belegen und die App ausbremsen oder zum Absturz bringen. Die 64 Megapixel für die Bildbearbeitung und die
Kürzungen der Excel-Ansicht (Zellen je Blatt) sowie die 30 MB für Word-Bilder bleiben bestehen.

Text, Markdown und HTML (UTF-8, bis 20 MB ohne Rückfrage) lassen sich bearbeiten und speichern, ebenso PNG- und JPEG-Bilder (bis 50 MB
und 64 Megapixel): drehen, spiegeln, zuschneiden, Größe ändern, Freihand, Pfeil, Rechteck und Text, mit Rückgängig
(Strg/Cmd+Z) und Wiederholen (Strg/Cmd+Umschalt+Z oder Strg/Cmd+Y). Speichern überschreibt das Original und fragt nach, wenn die Datei inzwischen geändert wurde. Dabei
gehen Aufnahmedaten (EXIF, etwa Datum und GPS), Farbprofil und 16-Bit-Farbtiefe verloren; JPEG wird neu komprimiert. Animierte PNG sowie andere
Bildformate werden nur angezeigt. Bei jedem Bild kopiert ein Knopf in der Kopfzeile den vollständigen Pfad. Solange die Vorschau offen ist,
ist das Übertragen ins andere Fenster gesperrt. Welche Bild- und Videoformate laufen, hängt vom Webview des
Systems ab; unter Linux zeigt WebKitGTK keine PDFs an.

Word-Dateien (.docx) werden angezeigt und lassen sich mit „Bearbeiten“ ändern. Die Ansicht zeigt Überschriften, Absätze,
Listen, Tabellen, einfache Zeichenformate und Bilder (PNG, JPEG, GIF); die Lupe sucht dort wie in der Markdown-Ansicht.
Der Editor kann Text ändern, fett, kursiv und unterstrichen setzen, Absätze anlegen und löschen (auch in Tabellenzellen)
sowie Text, Überschrift 1–3, Aufzählung und Nummerierung wählen, mit Rückgängig und Wiederholen. Eingefügt wird nur
reiner Text. Die Lupe (Strg+F) sucht auch im Editor, einschließlich gesperrter Absätze, mit höchstens 2000 Treffern und
wahlweise mit regulärem Ausdruck; Treffer über Formatierungsgrenzen hinweg werden gefunden, über Absatzgrenzen nicht.
Esc schließt die Suche und setzt den Cursor an den angesprungenen Treffer (nicht in gesperrten Absätzen). Im Editor
lässt sich der markierte Treffer oder alles auf einmal ersetzen (ein Schritt für Rückgängig, Regeln für reguläre
Ausdrücke wie beim Text, siehe unten). Der neue Text bekommt das Format, mit dem der Treffer beginnt; gesperrte Absätze
bleiben unverändert. Auf älteren Webviews ohne CSS Custom Highlight API (etwa Safari vor 17.2) springt die Suche zum
Treffer, hebt ihn aber nicht hervor.

Beim Speichern werden nur geänderte Absätze neu geschrieben; Seitenlayout, Kopf- und Fußzeilen, Schriften, Farben und
das übrige Dokument bleiben erhalten. Absätze mit Bildern, Links, Feldern, Fußnoten, Kommentaren, Änderungsverfolgung
oder Abschnittswechseln sind gesperrt (grauer Balken), ebenso Inhaltssteuerelemente wie manche Inhaltsverzeichnisse.
Wurde die Datei inzwischen geändert, wird nicht gespeichert. Das ältere Format `.doc` wird nicht unterstützt.
Der Text des Dokuments darf entpackt bis zu 32 MB XML umfassen. Bei sehr langen Dokumenten (zehntausende Absätze)
reagiert der Editor spürbar verzögert, und Rückgängig reicht weniger weit zurück (ab 5000 Absätzen weniger als 100
Schritte, mindestens 10). Eingebettete Bilder werden bis zusammen 30 MB angezeigt.

Excel-Dateien (.xlsx, .xlsm) werden als Tabelle mit einem Reiter je Blatt angezeigt; „Bearbeiten“ macht die Zellen
änderbar. Enter springt zur Zelle darunter, Umschalt+Enter nach oben, Esc nimmt die Änderung der Zelle zurück.
Eingaben werden wie folgt gespeichert: Zahlen (Komma oder Punkt als Dezimaltrenner, ohne Tausendertrennzeichen),
Datum (`31.12.2027` oder `2027-12-31`) in Datumszellen, `30` oder `30%` in Prozentzellen, `=A1*2` als Formel (englische
Funktionsnamen und Komma als Trenner, wie in der Datei), alles andere als Text. Ein vorangestelltes `'` erzwingt Text.
Formeln rechnet die App nicht aus: Sie zeigt die zuletzt gespeicherten Ergebnisse, Excel berechnet beim Öffnen neu.

Beim Speichern werden nur geänderte Zellen neu geschrieben; Formate, Diagramme, Makros und das übrige bleiben erhalten.
Gesperrt sind geschützte Blätter, Kopfzeilen von Tabellen, Matrixformeln und die Ursprungszelle gemeinsamer Formeln.
Blätter und Zeilen lassen sich nicht anlegen oder löschen; hinter den Daten steht etwas Platz für neue Einträge.
Große Blätter werden seitenweise gezeigt (bis zu 100 Spalten und 1000 Zeilen je Seite, bei vielen Spalten weniger
Zeilen); unter der Tabelle lässt sich blättern oder ein Zeilen- bzw. Spaltenbereich wählen. Je Blatt reichen die Daten bis
500 000 gefüllte Zellen. Farben, Schriften und Spaltenbreiten
werden nicht dargestellt, Zahlenformate nur für Datum und Prozent. Das ältere Format `.xls` wird nicht unterstützt.
Entpackt darf ein Blatt bis zu 32 MB XML umfassen, alle Blätter zusammen bis zu 64 MB.

Die Lupe (Strg+F) durchsucht alle Blätter zeilenweise und springt zu Blatt und Seite des Treffers, mit höchstens 2000
Treffern und wie im Text wahlweise mit regulärem Ausdruck. Gesucht wird im angezeigten bzw. geänderten Zellinhalt, bei
Formeln also im Ergebnis. Ersetzen gibt es in Excel-Dateien nicht.

PowerPoint-Dateien (.pptx, .pptm, .ppsx) werden Folie für Folie untereinander im Originallayout angezeigt,
maßstäblich zur Fensterbreite: Texte, Tabellen, Bilder und Linien an ihrer Position, mit Hintergründen, Füllfarben,
Schriften, Ausrichtung und Aufzählungszeichen, auch soweit sie aus Folienlayout, Master und Design stammen. Die
Ansicht ist eine Annäherung. Balken-, Säulen-, Linien-, Flächen-, Kreis-, Ring- und Punktdiagramme werden aus den in
der Datei gespeicherten Werten neu gezeichnet, andere Diagrammarten erscheinen als Platzhalter. SmartArt zeigt die von
PowerPoint mitgespeicherte Zeichnung; fehlt sie, bleibt ein Platzhalter. Diagramme und SmartArt sind nicht änderbar.
Andere Formen erscheinen als Rechteck, Ellipse
oder abgerundetes Rechteck; Animationen, Schatten, Notizen und die meisten Tabellenvorlagen fehlen. Nicht installierte
Schriften werden ersetzt, dadurch kann der Umbruch abweichen.
Inhalte aus Folienlayout und Master lassen sich nicht bearbeiten.
„Bearbeiten“ macht den Text der Absätze
änderbar; Enter fügt einen Zeilenumbruch ein. Folien, Absätze und Formen lassen sich nicht anlegen oder löschen.
Beim Speichern werden nur geänderte Absätze neu geschrieben. Der unveränderte Anfang und Schluss eines Absatzes
behalten ihr Format, der geänderte Teil dazwischen bekommt das Format der Stelle, an der er beginnt. Absätze mit
Feldern (Foliennummer, Datum) oder Formeln sind gesperrt. Die Lupe sucht in allen Folien; Ersetzen gibt es nicht.
Das ältere Format `.ppt` wird nicht unterstützt. Höchstens 500 Folien und zusammen 64 MB XML (beides nach Rückfrage
aufhebbar), je Folie 32 MB; Bilder werden bis zusammen 30 MB angezeigt.

SQLite-Datenbanken: Die Auswahlliste zeigt Tabellen und Sichten; die Wahl einer Tabelle zeigt ihre Spalten und
die ersten 100 Zeilen (`LIMIT 100` im SQL-Feld, änderbar). Im Feld darunter lässt sich beliebiges SQL eingeben und mit dem Knopf oder Strg/Cmd+Enter ausführen, auch
mehrere Anweisungen mit `;` getrennt; gezeigt wird das Ergebnis der letzten, die Spalten liefert. Gelesen wird ohne
Rückfrage. Würde eine Anweisung die Datenbank ändern, fragt die Vorschau vorher nach. Änderungen wirken sofort und
lassen sich nicht rückgängig machen; ohne `BEGIN` … `COMMIT` bleiben bei einem Fehler die früheren Anweisungen
wirksam. Laufende Abfragen lassen sich abbrechen. Angezeigt werden höchstens 1000 Zeilen, 50 000 Felder bzw. rund
5 MB Text, je Feld bis 10 000 Zeichen; Binärdaten erscheinen nur mit ihrer Größe. Verschlüsselte Datenbanken werden
nicht unterstützt.
Im Ergebnis markiert Ziehen oder Umschalt+Klick einen Bereich, die Zeilennummer eine Zeile, der Spaltenkopf eine
Spalte und die Ecke (oder Strg/Cmd+A) alles. Strg/Cmd+C kopiert die Werte tabulatorgetrennt, zum Einfügen in
Tabellenprogramme; das Rechtsklick-Menü und der Kopieren-Knopf nehmen auf Wunsch die Spaltennamen mit (der Knopf
ohne Auswahl das ganze angezeigte Ergebnis). NULL wird leer kopiert.
Der Knopf „SQL-Skript erzeugen“ und das Rechtsklick-Menü schreiben je markierter Zeile (ohne Markierung: je Zeile des
angezeigten Ergebnisses) eine INSERT-, UPDATE- oder DELETE-Anweisung ins SQL-Feld; ausgeführt wird sie erst mit
„Ausführen“. Das Ergebnis muss aus einer einzigen Tabelle stammen, für UPDATE und DELETE mit vollständigem
Primärschlüssel. Berechnete Spalten fehlen im Skript. Die Werte werden neu und ungekürzt gelesen; passen sie nicht
mehr zur Anzeige, wird kein Skript erzeugt. Ein UPDATE setzt alle übrigen Spalten des Ergebnisses auf die bisherigen
Werte, zum Anpassen vor dem Ausführen.
Der Knopf „Ergebnis als CSV speichern“ führt das SQL aus dem Feld nur lesend erneut aus und legt das vollständige
Ergebnis (ohne die Grenzen der Anzeige) als neue Datei neben der Datenbank an, z. B. `daten.csv` oder `daten (2).csv`.
Format: UTF-8 mit BOM, Komma als Trennzeichen, NULL bleibt leer, Blobs stehen hexadezimal.

HTML wird als Seite gezeigt, „Bearbeiten“ wechselt zum Quelltext. JavaScript läuft, auch aus dem Internet geladenes;
die Seite kommt dabei weder an die App noch kann sie den Inhalt von Dateien per `fetch` lesen. Deshalb stehen
`localStorage`, Cookies, `fetch` auf Nachbardateien und ES-Module (`type="module"`) nicht zur Verfügung. Formulare werden
nicht abgeschickt. Skripte, Stile und Bilder werden aus dem Ordner der Datei und seinen Unterordnern geladen.
Hat die Seite den Fokus, wirken die Tastenkürzel nicht.

In Text und Markdown (bei HTML im Quelltext) sucht die Lupe (Strg+F) ohne Beachtung der Groß-/Kleinschreibung, höchstens 2000 Treffer.
Ist der Knopf „.*“ gedrückt, ist die Eingabe ein regulärer Ausdruck (`\d+`); `^` und `$` gelten je Zeile. Im
Ersetzungstext stehen dann `$1` oder `$<name>` für eine Gruppe, `$&` für den ganzen Treffer und `$$` für ein
Dollarzeichen, `\n` für einen Zeilenumbruch, `\t` für einen Tab und `\\` für einen Backslash. Ohne den Knopf wird der Ersetzungstext wörtlich eingesetzt.
Im Editor lässt sich der markierte Treffer (Enter im Ersetzen-Feld) oder alles auf einmal ersetzen; Strg+Z im Text
macht das rückgängig. Bei Dateien über 1 MB (rund eine Million Zeichen) sucht die Lupe beim Tippen erst nach einer kurzen Pause neu.
Der Editor ([CodeMirror 6](https://codemirror.net/), MIT, `ui/codemirror-LICENSE.txt`) stellt nur den sichtbaren Ausschnitt dar und
bleibt dadurch auch bei großen Dateien flüssig.
In der Markdown-Ansicht werden Treffer nicht gefunden, die über eine Formatierungsgrenze reichen. Der
Vollbild-Knopf vergrößert die Vorschau auf das ganze App-Fenster; hat ein PDF den Fokus, beendet nur der Knopf
die Ansicht, nicht Esc.

## Aufbau

- `src/main.rs`: Fenster und Tauri-Commands
- `src/net.rs`: Ports lesen (netstat/lsof), scannen, Prozesse beenden
- `src/files.rs`: Ordner lesen, kopieren, verschieben
- `src/archive.rs`: Ordner als Zip packen und entpacken
- `ui/passwords.js`: Passwortverwaltung (Verschlüsselung in `src/secrets.rs`)
- `src/preview.rs`: Text und Bilder lesen und speichern, Markdown in HTML wandeln (Bildeditor: `ui/imageedit.js`)
- `src/sqlite.rs`: SQLite-Datenbanken lesen und SQL ausführen (Oberfläche: `ui/sqliteview.js`)
- `src/postgres.rs`: SQL-Skripte auf PostgreSQL ausführen (Oberfläche: `ui/pgsql.js`)
- `ui/resultgrid.js`: Markieren und Kopieren in den Ergebnissen von SQLite und PostgreSQL
- `src/docx.rs`: Word-Dateien für die Vorschau in HTML wandeln
- `src/docx_edit.rs`: Word-Dateien bearbeiten und speichern (Editor: `ui/docxedit.js`)
- `src/xlsx.rs`: Excel-Dateien für die Vorschau lesen (Oberfläche: `ui/xlsxedit.js`)
- `src/xlsx_edit.rs`: geänderte Zellen in Excel-Dateien speichern
- `src/pptx.rs`: PowerPoint-Dateien lesen und geänderte Absätze speichern (Oberfläche: `ui/pptxview.js`)
- `src/pptx_style.rs`: Farben, Lage der Formen und Textformate der Folien
- `src/pptx_chart.rs`: Diagrammwerte der Folien lesen (gezeichnet in `ui/pptxchart.js`)
- `src/api.rs`: HTTP-Anfragen senden, Swagger/OpenAPI einlesen (Oberfläche: `ui/apitest.js`)
- `src/browser.rs`: Adresszeile und erlaubte Adressen des Web-Browsers (Oberfläche: `ui/browser.js`)
- `src/term.rs`: Shell im Pseudoterminal (Oberfläche: `ui/terminal.js`)
- `src/git.rs`: Git-Befehle aufrufen und auswerten (Oberfläche: `ui/git.js`)
- `tests/core.rs`: Tests für `net`, `files`, `archive`, `preview`, `docx`, `xlsx`, `pptx`, `sqlite`, `postgres` (mit Server nur, wenn `HM_PG_PORT` gesetzt ist: Benutzer `postgres`, Passwort `test`, auf 127.0.0.1), `term`, `git` und `api`
- `ui/editor.js`: Texteditor der Vorschau auf CodeMirror (`ui/codemirror.js`, fertig gebündelt), Suche in `ui/find.js`
- `ui/i18n.js`: alle Texte in drei Sprachen. Das Backend schickt nur Schlüssel (`msg()` in `src/lib.rs`).
- `ui/`: Oberfläche. `bridge.js` stellt `window.api` bereit, `dnd.js` übernimmt Ziehen und Ablegen.
  Schrift: Archivo (SIL Open Font License)
