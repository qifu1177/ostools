//! Excel-Dateien (.xlsx, .xlsm) lesen: Blätter mit Zellen für die Vorschau. Gespeichert wird in xlsx_edit.rs.
use crate::docx::{self, attr, child, is};
use crate::{msg, preview};
use chrono::{Duration, NaiveDate, NaiveTime, Timelike};
use roxmltree::{Document, Node, ParsingOptions};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use zip::ZipArchive;

/// Gefüllte Zellen je Blatt; mehr würde die Übergabe an die Oberfläche ausbremsen. Die Zeilen zeigt sie seitenweise.
pub const MAX_CELLS: usize = 500_000;
const MAX_COLS: u32 = 100;
const MAX_MERGES: usize = 20_000;
/// Leere Zeilen und Spalten hinter den Daten, damit sich etwas anfügen lässt.
const SPARE_ROWS: u32 = 20;
const SPARE_COLS: u32 = 3;
const MAX_SHEETS: usize = 100;
const MAX_NODES: u32 = 5_000_000;
/// Grenzen des Dateiformats.
pub(crate) const LAST_ROW: u32 = 1_048_576;
pub(crate) const LAST_COL: u32 = 16_384;

#[derive(Debug, Serialize)]
pub struct Opened {
    pub sheets: Vec<Sheet>,
    pub mtime: f64,
}

#[derive(Debug, Serialize)]
pub struct Sheet {
    pub name: String,
    /// Größe des gezeigten Rasters.
    pub rows: u32,
    pub cols: u32,
    pub cells: Vec<Cell>,
    /// Verbundene Zellen: Zeile, Spalte, Höhe, Breite.
    pub merges: Vec<[u32; 4]>,
    /// Blattschutz: nur ansehen.
    pub protected: bool,
    /// Nicht alles passt ins Raster.
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct Cell {
    /// Ab 0 gezählt.
    pub row: u32,
    pub col: u32,
    pub text: String,
    /// Inhalt beim Bearbeiten, wenn er vom Angezeigten abweicht (Formel).
    pub input: Option<String>,
    pub number: bool,
    pub formula: bool,
    /// Ursprung einer gemeinsamen oder Matrixformel: Ändern würde andere Zellen zerstören.
    pub locked: bool,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) enum Format {
    #[default]
    General,
    Date,
    Percent,
    Text,
}

/// Die Hilfen aus docx.rs melden Word-Fehler; hier heißen sie anders.
pub(crate) fn excel(error: String) -> String {
    match error.as_str() {
        "err.not_docx" => invalid(),
        "err.docx_too_big" => too_big(),
        _ => error,
    }
}

pub(crate) fn invalid() -> String {
    msg("err.not_xlsx", &[])
}

pub(crate) fn too_big() -> String {
    msg("err.xlsx_too_big", &[])
}

pub(crate) fn parse(source: &str) -> Result<Document<'_>, String> {
    let options = ParsingOptions { nodes_limit: MAX_NODES, ..ParsingOptions::default() };
    Document::parse_with_options(source, options).map_err(|e| if matches!(e, roxmltree::Error::NodesLimitReached) { too_big() } else { invalid() })
}

pub(crate) fn required(zip: &mut ZipArchive<File>, name: &str) -> Result<String, String> {
    docx::xml(zip, name).map_err(excel)?.ok_or_else(invalid)
}

/// Text eines Eintrags: <t> direkt oder in Stücken <r>; Lautschrift (rPh) zählt nicht.
fn rich_text(node: Node) -> String {
    node.children()
        .flat_map(|c| if is(c, "r") { child(c, "t") } else { Some(c).filter(|c| is(*c, "t")) })
        .filter_map(|t| t.text())
        .collect()
}

fn format_of_code(code: &str) -> Format {
    let (mut quoted, mut bracket, mut escaped) = (false, false, false);
    let mut bare = String::new();
    for c in code.chars() {
        match c {
            _ if escaped => escaped = false,
            '"' => quoted = !quoted,
            _ if quoted => {}
            '[' => bracket = true,
            ']' => bracket = false,
            '\\' | '_' | '*' => escaped = true,
            _ if !bracket => bare.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    if bare == "@" {
        Format::Text
    } else if bare.contains('%') {
        Format::Percent
    } else if bare != "general" && bare.contains(['y', 'm', 'd', 'h', 's']) {
        Format::Date
    } else {
        Format::General
    }
}

/// Zahlenformat je Zellformat (Attribut s).
fn formats(source: &str) -> Result<Vec<Format>, String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let custom: HashMap<&str, &str> = child(root, "numFmts")
        .into_iter()
        .flat_map(|n| n.children())
        .filter_map(|n| Some((attr(n, "numFmtId")?, attr(n, "formatCode")?)))
        .collect();
    let of = |xf: Node| {
        let id = attr(xf, "numFmtId").unwrap_or("0");
        custom.get(id).map_or_else(
            || match id.parse::<u32>().unwrap_or(0) {
                9 | 10 => Format::Percent,
                14..=22 | 27..=36 | 45..=47 | 50..=58 => Format::Date,
                49 => Format::Text,
                _ => Format::General,
            },
            |code| format_of_code(code),
        )
    };
    Ok(child(root, "cellXfs").into_iter().flat_map(|n| n.children()).filter(|n| is(*n, "xf")).map(of).collect())
}

/// Was alle Blätter gemeinsam nutzen.
pub(crate) struct Book {
    pub(crate) zip: ZipArchive<File>,
    /// Name und Teil im Archiv je Tabellenblatt.
    pub(crate) sheets: Vec<(String, String)>,
    strings: Vec<String>,
    formats: Vec<Format>,
    /// Datumswerte zählen ab 1904 statt ab 1900.
    pub(crate) date1904: bool,
}

impl Book {
    pub(crate) fn open(path: &str) -> Result<Book, String> {
        let file = File::open(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?;
        let mut zip = ZipArchive::new(file).map_err(|_| invalid())?;
        let workbook = required(&mut zip, "xl/workbook.xml")?;
        let relations = required(&mut zip, "xl/_rels/workbook.xml.rels")?;
        let (workbook, relations) = (parse(&workbook)?, parse(&relations)?);
        let targets: HashMap<&str, String> = relations
            .root_element()
            .children()
            .filter(|r| attr(*r, "Type").is_some_and(|t| t.ends_with("/worksheet")))
            .filter_map(|r| {
                let target = attr(r, "Target")?;
                Some((attr(r, "Id")?, target.strip_prefix('/').map_or_else(|| format!("xl/{target}"), str::to_owned)))
            })
            .collect();
        let root = workbook.root_element();
        // Nur Tabellenblätter; Diagrammblätter haben keine Zellen.
        let sheets: Vec<(String, String)> = child(root, "sheets")
            .into_iter()
            .flat_map(|n| n.children())
            .filter_map(|s| {
                let id = s.attributes().find(|a| a.name() == "id" && a.namespace().is_some())?.value();
                Some((attr(s, "name")?.to_owned(), targets.get(id)?.clone()))
            })
            .take(MAX_SHEETS)
            .collect();
        if sheets.is_empty() {
            return Err(invalid());
        }
        let date1904 = child(root, "workbookPr").and_then(|n| attr(n, "date1904")).is_some_and(|v| matches!(v, "1" | "true"));
        let strings = match docx::xml(&mut zip, "xl/sharedStrings.xml").map_err(excel)? {
            Some(x) => parse(&x)?.root_element().children().filter(|n| is(*n, "si")).map(rich_text).collect(),
            None => Vec::new(),
        };
        let formats = match docx::xml(&mut zip, "xl/styles.xml").map_err(excel)? {
            Some(x) => formats(&x)?,
            None => Vec::new(),
        };
        Ok(Book { zip, sheets, strings, formats, date1904 })
    }

    pub(crate) fn format(&self, cell: Node) -> Format {
        attr(cell, "s").and_then(|s| s.parse::<usize>().ok()).and_then(|s| self.formats.get(s)).copied().unwrap_or_default()
    }

    fn cell(&self, node: Node, row: u32, col: u32) -> Option<Cell> {
        let kind = attr(node, "t").unwrap_or("n");
        // Manche Programme schreiben bei Formeln ein leeres <v/>; als Text-Ergebnis (t="str") ist leer dagegen gültig.
        let value = child(node, "v").map(|v| v.text().unwrap_or("")).filter(|v| kind != "n" || !v.is_empty());
        let f = child(node, "f");
        let mut number = false;
        let text = match (kind, value) {
            ("s", Some(v)) => v.trim().parse::<usize>().ok().and_then(|i| self.strings.get(i)).cloned().unwrap_or_default(),
            ("inlineStr", _) => child(node, "is").map(rich_text).unwrap_or_default(),
            ("b", Some(v)) => if v.trim() == "1" { "TRUE" } else { "FALSE" }.to_owned(),
            ("n", Some(v)) => match v.trim().parse::<f64>() {
                Ok(n) => {
                    number = true;
                    show_number(n, self.format(node), self.date1904)
                }
                Err(_) => v.to_owned(),
            },
            (_, v) => v.unwrap_or("").to_owned(),
        };
        // Folgezellen einer gemeinsamen Formel haben keinen Formeltext.
        let input = f.and_then(|f| f.text()).map(|t| format!("={t}"));
        let text = match (&input, value) {
            (Some(formula), None) => formula.clone(),
            _ => text,
        };
        if text.is_empty() && f.is_none() {
            return None;
        }
        let locked = f.is_some_and(|f| attr(f, "ref").is_some());
        Some(Cell { row, col, text, input, number, formula: f.is_some(), locked })
    }
}

/// "B3" → (Zeile 2, Spalte 1).
pub(crate) fn position(reference: &str) -> Option<(u32, u32)> {
    let split = reference.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = reference.split_at(split);
    let col = letters.bytes().try_fold(0u32, |n, b| {
        b.is_ascii_uppercase().then(|| n.checked_mul(26)?.checked_add(u32::from(b - b'A') + 1)).flatten()
    })?;
    let row: u32 = digits.parse().ok()?;
    ((1..=LAST_COL).contains(&col) && (1..=LAST_ROW).contains(&row)).then(|| (row - 1, col - 1))
}

pub(crate) fn reference(row: u32, col: u32) -> String {
    let mut letters = Vec::new();
    let mut n = col + 1;
    while n > 0 {
        letters.push(b'A' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    letters.reverse();
    format!("{}{}", String::from_utf8_lossy(&letters), row + 1)
}

/// Zeilen bzw. Zellen mit ihrer Nummer; ohne Angabe folgt sie auf die vorige.
pub(crate) fn rows<'a, 'i>(data: Node<'a, 'i>) -> impl Iterator<Item = (u32, Node<'a, 'i>)> {
    data.children().filter(|n| is(*n, "row")).scan(0u32, |next, row| {
        let at = attr(row, "r").and_then(|r| r.parse::<u32>().ok()).map_or(*next, |r| r.saturating_sub(1));
        *next = at.saturating_add(1);
        Some((at, row))
    })
}

pub(crate) fn cells<'a, 'i>(row: Node<'a, 'i>) -> impl Iterator<Item = (u32, Node<'a, 'i>)> {
    row.children().filter(|n| is(*n, "c")).scan(0u32, |next, cell| {
        let at = attr(cell, "r").and_then(position).map_or(*next, |(_, col)| col);
        *next = at.saturating_add(1);
        Some((at, cell))
    })
}

/// Tag 0 der Zählung. Für 1900 gilt der 30.12.1899, richtig ab März 1900.
fn epoch(date1904: bool) -> Option<NaiveDate> {
    if date1904 {
        NaiveDate::from_ymd_opt(1904, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(1899, 12, 30)
    }
}

fn show_date(value: f64, date1904: bool) -> Option<String> {
    if !(0.0..2_958_466.0).contains(&value) {
        return None;
    }
    let seconds = (value * 86_400.0).round() as i64;
    let time = NaiveTime::from_num_seconds_from_midnight_opt((seconds % 86_400) as u32, 0)?;
    let clock = time.format(if time.second() == 0 { "%H:%M" } else { "%H:%M:%S" });
    if value < 1.0 {
        return Some(clock.to_string());
    }
    let date = epoch(date1904)?.checked_add_signed(Duration::days(seconds / 86_400))?;
    Some(if seconds % 86_400 == 0 { date.to_string() } else { format!("{date} {clock}") })
}

/// Datum (JJJJ-MM-TT oder TT.MM.JJJJ), Uhrzeit oder beides als Zahl.
pub(crate) fn date_value(text: &str, date1904: bool) -> Option<f64> {
    let time = |t: &str| NaiveTime::parse_from_str(t, "%H:%M:%S").or_else(|_| NaiveTime::parse_from_str(t, "%H:%M")).ok();
    let part = |t: NaiveTime| f64::from(t.num_seconds_from_midnight()) / 86_400.0;
    if let Some(t) = time(text) {
        return Some(part(t));
    }
    let (day, clock) = text.split_once(' ').map_or((text, None), |(d, c)| (d, Some(c)));
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").or_else(|_| NaiveDate::parse_from_str(day, "%d.%m.%Y")).ok()?;
    let days = date.signed_duration_since(epoch(date1904)?).num_days();
    let clock = match clock {
        Some(c) => part(time(c)?),
        None => 0.0,
    };
    (days > 0 && (0..10_000).contains(&chrono::Datelike::year(&date))).then_some(days as f64 + clock)
}

/// Wie Excel mit 15 gültigen Stellen, damit 0.1+0.2 nicht als 0.30000000000000004 erscheint.
fn plain(value: f64) -> String {
    format!("{value:.14e}").parse::<f64>().unwrap_or(value).to_string()
}

fn show_number(value: f64, format: Format, date1904: bool) -> String {
    match format {
        Format::Date => show_date(value, date1904).unwrap_or_else(|| plain(value)),
        Format::Percent => format!("{}%", plain(value * 100.0)),
        _ => plain(value),
    }
}

/// "A1:B3" oder "A1" → Zeile, Spalte, Höhe, Breite.
fn area(text: &str) -> Option<[u32; 4]> {
    let (from, to) = text.split_once(':').unwrap_or((text, text));
    let (a, b) = (position(from)?, position(to)?);
    (b.0 >= a.0 && b.1 >= a.1).then(|| [a.0, a.1, b.0 - a.0 + 1, b.1 - a.1 + 1])
}

pub(crate) fn within(areas: &[[u32; 4]], row: u32, col: u32) -> bool {
    areas.iter().any(|&[r, c, h, w]| (r..r + h).contains(&row) && (c..c + w).contains(&col))
}

/// Bereiche, deren Zellen sich nicht einzeln ändern lassen, ohne die Datei zu beschädigen:
/// Matrixformeln und die Kopfzeilen von Tabellen (die Spaltennamen stehen zusätzlich in der Tabelle).
pub(crate) fn fixed(zip: &mut ZipArchive<File>, part: &str, root: Node) -> Result<Vec<[u32; 4]>, String> {
    let mut out: Vec<[u32; 4]> = root
        .descendants()
        .filter(|n| is(*n, "f") && attr(*n, "t") == Some("array"))
        .filter_map(|f| area(attr(f, "ref")?))
        .collect();
    let (folder, file) = part.rsplit_once('/').ok_or_else(invalid)?;
    let Some(relations) = docx::xml(zip, &format!("{folder}/_rels/{file}.rels")).map_err(excel)? else { return Ok(out) };
    for relation in parse(&relations)?.root_element().children() {
        let Some(target) = attr(relation, "Target").filter(|_| attr(relation, "Type").is_some_and(|t| t.ends_with("/table"))) else { continue };
        let name = match (target.strip_prefix('/'), target.strip_prefix("../")) {
            (Some(absolute), _) => absolute.to_owned(),
            (None, Some(up)) => format!("xl/{up}"),
            _ => format!("{folder}/{target}"),
        };
        let source = required(zip, &name)?;
        let table = parse(&source)?;
        let table = table.root_element();
        if attr(table, "headerRowCount") != Some("0") {
            out.extend(attr(table, "ref").and_then(area).map(|[r, c, _, w]| [r, c, 1, w]));
        }
    }
    Ok(out)
}

fn merges(root: Node) -> Vec<[u32; 4]> {
    child(root, "mergeCells")
        .into_iter()
        .flat_map(|n| n.children())
        .filter_map(|m| area(attr(m, "ref")?))
        .collect()
}

fn sheet(book: &mut Book, name: String, part: &str, source: &str) -> Result<Sheet, String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let data = child(root, "sheetData").ok_or_else(invalid)?;
    let fixed = fixed(&mut book.zip, part, root)?;
    let mut found = Vec::new();
    let (mut used_rows, mut used_cols) = (0, 0);
    // Erste Zeile, die nicht mehr vollständig ankommt. Ab dort darf nichts erscheinen: Gefüllte Zellen sähen leer aus.
    let mut cut = LAST_ROW;
    for (row, node) in rows(data) {
        for (col, c) in cells(node) {
            let Some(mut cell) = book.cell(c, row, col) else { continue };
            cell.locked |= within(&fixed, row, col);
            used_rows = used_rows.max(row.saturating_add(1));
            used_cols = used_cols.max(col.saturating_add(1));
            if col >= MAX_COLS {
                continue;
            }
            if found.len() < MAX_CELLS {
                found.push(cell);
            } else {
                cut = cut.min(row);
            }
        }
    }
    let cols = used_cols.saturating_add(SPARE_COLS).min(MAX_COLS);
    let grid_rows = used_rows.saturating_add(SPARE_ROWS).min(cut);
    found.retain(|c| c.row < grid_rows);
    let mut seen = HashSet::new();
    found.retain(|c| seen.insert((c.row, c.col)));
    let merges = merges(root)
        .into_iter()
        .filter(|m| m[0] < grid_rows && m[1] < cols)
        .map(|[r, c, h, w]| [r, c, h.min(grid_rows - r), w.min(cols - c)])
        .take(MAX_MERGES)
        .collect();
    let protected = child(root, "sheetProtection").and_then(|n| attr(n, "sheet")).is_some_and(|v| matches!(v, "1" | "true"));
    let truncated = used_rows > grid_rows || used_cols > cols;
    Ok(Sheet { name, rows: grid_rows, cols, cells: found, merges, protected, truncated })
}

pub fn open(path: &str) -> Result<Opened, String> {
    let meta = std::fs::metadata(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?;
    let mtime = preview::mtime(&meta);
    let mut book = Book::open(path)?;
    let mut sheets = Vec::new();
    let mut total = 0;
    for (name, part) in book.sheets.clone() {
        let source = required(&mut book.zip, &part)?;
        // Alle Blätter gehen zusammen an die Oberfläche.
        total += source.len() as u64;
        if total > 2 * docx::MAX_XML {
            return Err(too_big());
        }
        sheets.push(sheet(&mut book, name, &part, &source)?);
    }
    Ok(Opened { sheets, mtime })
}
