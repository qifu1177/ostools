//! Excel-Dateien speichern: Nur die geänderten Zellen werden neu geschrieben, alles übrige bleibt erhalten.
//! Formeln rechnet diese App nicht aus; die Datei wird so markiert, dass Excel sie beim Öffnen neu berechnet.
use crate::docx::{self, attr, child, escape, is};
use crate::xlsx::{self, cells, invalid, parse, reference, required, rows, Book, Format};
use crate::{msg, preview};
use regex::Regex;
use roxmltree::Node;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Cursor, Write};
use std::ops::Range;
use std::sync::LazyLock;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

/// Längster Zellinhalt, den Excel annimmt.
const MAX_CHARS: usize = 32_767;
const MAX_CHANGES: usize = 20_000;
const CALC_CHAIN: &str = "xl/calcChain.xml";

/// Führende Nullen ("007") bleiben Text; Komma und Punkt sind beide Dezimaltrenner.
static NUMBER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^-?(0|[1-9][0-9]*)([.,][0-9]+)?([eE][+-]?[0-9]+)?$").ok());

#[derive(Debug, Deserialize)]
pub struct Change {
    pub sheet: usize,
    /// Ab 0 gezählt.
    pub row: u32,
    pub col: u32,
    /// Wie eingegeben: Zahl, Text, "=Formel" oder leer.
    pub value: String,
}

/// Neue Werte eines Blatts: Zeile → Spalte → Eingabe.
type Edits<'a> = BTreeMap<u32, BTreeMap<u32, &'a str>>;

fn number(text: &str) -> Option<f64> {
    let found = NUMBER.as_ref()?.is_match(text);
    // Lange Ziffernfolgen (Konto-, Kartennummern) verlören als Zahl ihre letzten Stellen.
    let digits = text.split(['e', 'E']).next()?.chars().filter(char::is_ascii_digit).count();
    (found && digits <= 15).then(|| text.replace(',', ".").parse().ok()).flatten().filter(|n: &f64| n.is_finite())
}

fn text_content(text: &str) -> String {
    let mut out = String::new();
    // Andere Steuerzeichen sind in XML nicht erlaubt.
    let clean: String = text.chars().filter(|c| matches!(c, '\t' | '\n') || (*c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))).collect();
    escape(&clean, &mut out);
    out
}

/// Das XML einer Zelle; `style` ist die bisherige Formatierung, `p` der Namensraum-Vorsatz.
fn cell_xml(p: &str, at: &str, style: Option<&str>, format: Format, value: &str, date1904: bool) -> String {
    let mut s = String::new();
    if let Some(style) = style {
        s.push_str(" s=\"");
        escape(style, &mut s);
        s.push('"');
    }
    let head = format!("<{p}c r=\"{at}\"{s}");
    let stored = |kind: &str, v: String| format!("{head}{kind}><{p}v>{v}</{p}v></{p}c>");
    let string = |t: &str| format!("{head} t=\"inlineStr\"><{p}is><{p}t xml:space=\"preserve\">{}</{p}t></{p}is></{p}c>", text_content(t));
    if value.is_empty() {
        return format!("{head}/>");
    }
    // Wie in Excel erzwingt ein Hochkomma Text.
    if let Some(rest) = value.strip_prefix('\'') {
        return string(rest);
    }
    if format == Format::Text {
        return string(value);
    }
    if let Some(formula) = value.strip_prefix('=').filter(|f| !f.is_empty()) {
        return format!("{head}><{p}f>{}</{p}f></{p}c>", text_content(formula));
    }
    let trimmed = value.trim();
    if format == Format::Date {
        if let Some(n) = xlsx::date_value(trimmed, date1904) {
            return stored("", n.to_string());
        }
    }
    if format == Format::Percent {
        if let Some(n) = number(trimmed.strip_suffix('%').unwrap_or(trimmed).trim_end()) {
            return stored("", (n / 100.0).to_string());
        }
    }
    if let Some(n) = number(trimmed) {
        return stored("", n.to_string());
    }
    match trimmed {
        "TRUE" => stored(" t=\"b\"", "1".into()),
        "FALSE" => stored(" t=\"b\"", "0".into()),
        _ => string(value),
    }
}

/// Name des Elements samt Vorsatz, so wie er in der Datei steht.
fn tag<'x>(source: &'x str, node: Node) -> &'x str {
    let rest = &source[node.range().start + 1..];
    &rest[..rest.find(|c: char| c.is_whitespace() || c == '/' || c == '>').unwrap_or(rest.len())]
}

/// Das öffnende Tag ohne "/" am Ende.
fn start_tag(source: &str, node: Node) -> String {
    let xml = &source[node.range()];
    let mut quote = None;
    let end = xml.char_indices().find(|&(_, c)| match quote {
        Some(q) => {
            if c == q {
                quote = None;
            }
            false
        }
        None => {
            if c == '"' || c == '\'' {
                quote = Some(c);
            }
            c == '>'
        }
    });
    let head = &xml[..end.map_or(xml.len(), |(i, _)| i)];
    head.strip_suffix('/').unwrap_or(head).to_owned()
}

struct Writer<'a, 'x> {
    book: &'a Book,
    source: &'x str,
    /// Vorsatz des Namensraums, meist leer.
    p: &'x str,
    /// Eine Formel wurde ersetzt; die Rechenreihenfolge stimmt nicht mehr.
    dropped_formula: bool,
}

impl Writer<'_, '_> {
    fn new_cell(&self, row: u32, col: u32, value: &str) -> String {
        if value.is_empty() {
            return String::new();
        }
        cell_xml(self.p, &reference(row, col), None, Format::General, value, self.book.date1904)
    }

    fn new_row(&self, row: u32, values: &BTreeMap<u32, &str>) -> String {
        let inner: String = values.iter().map(|(col, v)| self.new_cell(row, *col, v)).collect();
        if inner.is_empty() {
            return inner;
        }
        format!("<{0}row r=\"{1}\">{inner}</{0}row>", self.p, row + 1)
    }

    /// Eine vorhandene Zeile mit ihren Änderungen.
    fn row(&mut self, node: Node, row: u32, values: &BTreeMap<u32, &str>) -> Result<String, String> {
        let mut left = values.clone();
        let mut inner = String::new();
        for (col, cell) in cells(node) {
            let later = left.split_off(&col);
            inner.extend(left.iter().map(|(c, v)| self.new_cell(row, *c, v)));
            left = later;
            let Some(value) = left.remove(&col) else {
                inner.push_str(&self.source[cell.range()]);
                continue;
            };
            if let Some(f) = child(cell, "f") {
                if attr(f, "ref").is_some() {
                    return Err(msg("err.xlsx_locked", &[]));
                }
                self.dropped_formula = true;
            }
            inner.push_str(&cell_xml(self.p, &reference(row, col), attr(cell, "s"), self.book.format(cell), value, self.book.date1904));
        }
        inner.extend(left.iter().map(|(c, v)| self.new_cell(row, *c, v)));
        // "spans" ist nur ein Hinweis und stimmt nach dem Anfügen nicht mehr.
        let mut head = start_tag(self.source, node);
        if let Some(spans) = node.attribute_node("spans") {
            let from = spans.range().start - node.range().start;
            let to = spans.range().end - node.range().start;
            head.replace_range(from..to, "");
        }
        Ok(format!("{head}>{inner}</{}>", tag(self.source, node)))
    }
}

/// Ersetzt Bereiche des Textes; sie dürfen sich nicht überschneiden.
fn splice(source: &str, mut parts: Vec<(Range<usize>, String)>) -> String {
    parts.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = String::with_capacity(source.len());
    let mut done = 0;
    for (range, text) in parts {
        out.push_str(&source[done..range.start]);
        out.push_str(&text);
        done = range.end;
    }
    out.push_str(&source[done..]);
    out
}

/// Liefert das neue XML des Blatts und ob dabei eine Formel wegfiel.
fn rewrite(book: &Book, source: &str, edits: &Edits) -> Result<(String, bool), String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    if child(root, "sheetProtection").and_then(|n| attr(n, "sheet")).is_some_and(|v| matches!(v, "1" | "true")) {
        return Err(msg("err.xlsx_locked", &[]));
    }
    let data = child(root, "sheetData").ok_or_else(invalid)?;
    let name = tag(source, data);
    let p = name.strip_suffix("sheetData").ok_or_else(invalid)?;
    let mut writer = Writer { book, source, p, dropped_formula: false };
    let mut left = edits.clone();
    let mut parts = Vec::new();
    // Neue Zeilen vor der nächsten vorhandenen, der Rest am Ende.
    for (row, node) in rows(data) {
        let later = left.split_off(&row);
        let before: String = left.iter().map(|(r, v)| writer.new_row(*r, v)).collect();
        left = later;
        if !before.is_empty() {
            parts.push((node.range().start..node.range().start, before));
        }
        if let Some(values) = left.remove(&row) {
            parts.push((node.range(), writer.row(node, row, &values)?));
        }
    }
    let rest: String = left.iter().map(|(r, v)| writer.new_row(*r, v)).collect();
    if !rest.is_empty() {
        let xml = &source[data.range()];
        if xml.ends_with("/>") {
            parts.push((data.range(), format!("{}>{rest}</{name}>", start_tag(source, data))));
        } else {
            let at = data.range().start + xml.rfind("</").ok_or_else(invalid)?;
            parts.push((at..at, rest));
        }
    }
    // Der angegebene Datenbereich ist freiwillig; lieber weglassen als falsch.
    if let Some(dimension) = child(root, "dimension") {
        parts.push((dimension.range(), String::new()));
    }
    let dropped = writer.dropped_formula;
    let out = splice(source, parts);
    // Lieber nicht speichern als eine Datei, die sich nicht mehr öffnen lässt.
    parse(&out)?;
    Ok((out, dropped))
}

/// Bittet Excel, beim Öffnen alle Formeln neu zu berechnen.
fn recalculate(source: &str) -> Result<String, String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let prefix = tag(source, root).strip_suffix("workbook").ok_or_else(invalid)?;
    let part = match child(root, "calcPr") {
        Some(calc) => {
            let mut head = start_tag(source, calc);
            if let Some(old) = calc.attribute_node("fullCalcOnLoad") {
                let base = calc.range().start;
                head.replace_range(old.range().start - base..old.range().end - base, "");
            }
            let xml = &source[calc.range()];
            let tail = if xml.ends_with("/>") { "/>".to_owned() } else { format!(">{}", &xml[xml.find('>').map_or(xml.len(), |i| i + 1)..]) };
            (calc.range(), format!("{head} fullCalcOnLoad=\"1\"{tail}"))
        }
        None => {
            // Die Reihenfolge im Dokument ist vorgeschrieben.
            let after = root.children().rfind(|n| ["sheets", "functionGroups", "externalReferences", "definedNames"].iter().any(|name| is(*n, name)));
            let at = after.ok_or_else(invalid)?.range().end;
            (at..at, format!("<{prefix}calcPr fullCalcOnLoad=\"1\"/>"))
        }
    };
    Ok(splice(source, vec![part]))
}

/// Entfernt die Elemente, deren Attribut `name` auf `ending` endet.
fn without(source: &str, name: &str, ending: &str) -> Result<String, String> {
    let doc = parse(source)?;
    let parts = doc.root_element().children().filter(|n| attr(*n, name).is_some_and(|v| v.ends_with(ending))).map(|n| (n.range(), String::new())).collect();
    Ok(splice(source, parts))
}

/// Unveränderte Teile werden gepackt übernommen; None entfernt einen Teil.
pub(crate) fn pack(zip: &mut ZipArchive<File>, changed: &HashMap<String, Option<String>>) -> Result<Vec<u8>, String> {
    let fail = |e: String| msg("err.write_file", &[&e]);
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(|_| invalid())?;
        let name = entry.name().map_err(|_| invalid())?.into_owned();
        match changed.get(&name) {
            Some(Some(text)) => {
                out.start_file(name.as_str(), SimpleFileOptions::default()).map_err(|e| fail(e.to_string()))?;
                out.write_all(text.as_bytes()).map_err(|e| fail(e.to_string()))?;
            }
            Some(None) => {}
            None => out.raw_copy_file(entry).map_err(|e| fail(e.to_string()))?,
        }
    }
    Ok(out.finish().map_err(|e| fail(e.to_string()))?.into_inner())
}

/// `expected` ist der Änderungszeitpunkt beim Öffnen; eine inzwischen geänderte Datei bleibt unberührt.
pub fn save(path: &str, changes: &[Change], expected: f64) -> Result<preview::Saved, String> {
    let changed_meanwhile = || msg("err.docx_changed", &[]);
    let meta = std::fs::metadata(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?;
    if (preview::mtime(&meta) - expected).abs() > 0.001 {
        return Err(changed_meanwhile());
    }
    if changes.is_empty() {
        return Ok(preview::Saved { mtime: expected, size: meta.len() });
    }
    if changes.len() > MAX_CHANGES {
        return Err(xlsx::too_big());
    }
    let mut book = Book::open(path)?;
    let mut sheets: BTreeMap<usize, Edits> = BTreeMap::new();
    for c in changes {
        let inside = c.row < xlsx::LAST_ROW && c.col < xlsx::LAST_COL && c.sheet < book.sheets.len();
        if !inside || c.value.chars().count() > MAX_CHARS {
            return Err(msg("err.xlsx_value", &[]));
        }
        let value = c.value.as_str();
        sheets.entry(c.sheet).or_default().entry(c.row).or_default().insert(c.col, value);
    }

    let mut parts: HashMap<String, Option<String>> = HashMap::new();
    let mut dropped = false;
    for (index, edits) in &sheets {
        let name = book.sheets[*index].1.clone();
        let source = required(&mut book.zip, &name)?;
        let fixed = xlsx::fixed(&mut book.zip, &name, parse(&source)?.root_element())?;
        if edits.iter().any(|(row, cols)| cols.keys().any(|col| xlsx::within(&fixed, *row, *col))) {
            return Err(msg("err.xlsx_locked", &[]));
        }
        let (text, lost) = rewrite(&book, &source, edits)?;
        if text.len() as u64 > crate::limit(docx::MAX_XML) {
            return Err(xlsx::too_big());
        }
        dropped |= lost;
        parts.insert(name, Some(text));
    }
    let workbook = required(&mut book.zip, "xl/workbook.xml")?;
    parts.insert("xl/workbook.xml".into(), Some(recalculate(&workbook)?));
    // Verweist die Rechenkette auf eine Zelle ohne Formel, meldet Excel einen Schaden; sie wird neu aufgebaut.
    if dropped && book.zip.index_for_name(CALC_CHAIN).is_some() {
        parts.insert(CALC_CHAIN.into(), None);
        for (part, name, ending) in [("[Content_Types].xml", "PartName", "calcChain.xml"), ("xl/_rels/workbook.xml.rels", "Target", "calcChain.xml")] {
            let source = required(&mut book.zip, part)?;
            parts.insert(part.into(), Some(without(&source, name, ending)?));
        }
    }
    let bytes = pack(&mut book.zip, &parts)?;
    preview::replace(path, &bytes, Some(expected)).map_err(|e| if e == "err.changed_on_disk" { changed_meanwhile() } else { e })
}
