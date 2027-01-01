//! PowerPoint-Dateien (.pptx, .pptm, .ppsx): je Folie Texte, Tabellen und Bilder für die Vorschau. Beim Speichern wird
//! nur der Text geänderter Absätze neu geschrieben; Layout, Formate, Animationen und alles übrige bleiben erhalten.
use crate::docx::{self, attr, child, escape, is};
use crate::{limit, msg, preview, xlsx_edit};
use base64::{engine::general_purpose::STANDARD, Engine};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use zip::ZipArchive;

const MAX_SLIDES: u64 = 500;
/// Grenze für das XML aller Folien zusammen (entpackt).
const MAX_TOTAL: u64 = 64 * 1024 * 1024;
/// Grenze für alle eingebetteten Bilder zusammen.
const MAX_IMAGES: u64 = 30 * 1024 * 1024;
/// Tiefer verschachtelte Gruppen werden ausgelassen, sonst läuft der Stapel über.
const MAX_DEPTH: usize = 32;

#[derive(Debug, Serialize)]
pub struct Opened {
    /// Je Folie ihre Inhalte in der Reihenfolge der Datei.
    pub slides: Vec<Vec<Shape>>,
    pub mtime: f64,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Shape {
    Text { title: bool, paras: Vec<Para> },
    Table { rows: Vec<Vec<TableCell>> },
    Image { src: String },
}

#[derive(Debug, Serialize)]
pub struct TableCell {
    pub cols: u32,
    pub rows: u32,
    pub paras: Vec<Para>,
}

#[derive(Debug, Serialize)]
pub struct Para {
    /// Nummer des Absatzes auf seiner Folie.
    pub id: usize,
    /// Zeilenumbruch als \n.
    pub text: String,
    /// Einrückungsebene.
    pub level: u8,
    /// Enthält Felder (Foliennummer, Datum), Formeln o. Ä.: nur ansehen.
    pub locked: bool,
}

#[derive(Debug, Deserialize)]
pub struct Change {
    /// Ab 0 gezählt.
    pub slide: usize,
    pub id: usize,
    pub text: String,
}

fn invalid() -> String {
    msg("err.not_pptx", &[])
}

fn too_big() -> String {
    msg("err.pptx_too_big", &[])
}

/// Die Hilfen aus docx.rs und xlsx_edit.rs melden Word- und Excel-Fehler; hier heißen sie anders.
fn powerpoint(error: String) -> String {
    match error.as_str() {
        "err.not_docx" | "err.not_xlsx" => invalid(),
        "err.docx_too_big" => too_big(),
        _ => error,
    }
}

fn required(zip: &mut ZipArchive<File>, name: &str) -> Result<String, String> {
    docx::xml(zip, name).map_err(powerpoint)?.ok_or_else(invalid)
}

fn parse(source: &str) -> Result<roxmltree::Document<'_>, String> {
    docx::parse(source).map_err(powerpoint)
}

/// Ziel einer Beziehung als Name im Archiv; `folder` ist der Ordner des verweisenden Teils.
fn resolve(folder: &str, target: &str) -> String {
    let (base, target) = target.strip_prefix('/').map_or((folder, target), |t| ("", t));
    let mut out: Vec<&str> = Vec::new();
    for step in base.split('/').chain(target.split('/')) {
        match step {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            _ => out.push(step),
        }
    }
    out.join("/")
}

/// Beziehungskennung → Teil im Archiv. Verweise nach außen werden nicht geladen.
fn relations(source: &str, folder: &str) -> Result<HashMap<String, String>, String> {
    let doc = parse(source)?;
    let entry = |r: Node| {
        if attr(r, "TargetMode") == Some("External") {
            return None;
        }
        Some((attr(r, "Id")?.to_owned(), resolve(folder, attr(r, "Target")?)))
    };
    Ok(doc.root_element().children().filter_map(entry).collect())
}

/// Die Beziehungskennung (r:id, r:embed) trägt einen Namensraum, die Folienkennung `id` nicht.
fn reference<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name() == name && a.namespace().is_some()).map(|a| a.value())
}

/// Öffnet die Datei und liefert die Teile der Folien in ihrer Reihenfolge.
fn open_zip(path: &str) -> Result<(ZipArchive<File>, Vec<String>), String> {
    let file = File::open(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?;
    let mut zip = ZipArchive::new(file).map_err(|_| invalid())?;
    let presentation = required(&mut zip, "ppt/presentation.xml")?;
    let rels = relations(&required(&mut zip, "ppt/_rels/presentation.xml.rels")?, "ppt")?;
    let doc = parse(&presentation)?;
    let list = child(doc.root_element(), "sldIdLst");
    let slides: Vec<String> = list.into_iter().flat_map(|n| n.children()).filter(|n| is(*n, "sldId")).map(|n| reference(n, "id").and_then(|id| rels.get(id)).cloned().ok_or_else(invalid)).collect::<Result<_, _>>()?;
    if slides.len() as u64 > limit(MAX_SLIDES) {
        return Err(too_big());
    }
    Ok((zip, slides))
}

/// Läuft über eine Folie. Öffnen und Speichern nutzen denselben Weg, damit die Absatznummern übereinstimmen.
struct Walker<'a, 'i, 'f> {
    paras: Vec<Node<'a, 'i>>,
    image: &'f mut dyn FnMut(&str) -> Option<String>,
}

impl<'a, 'i> Walker<'a, 'i, '_> {
    fn shapes(&mut self, parent: Node<'a, 'i>, depth: usize, out: &mut Vec<Shape>) {
        if depth > MAX_DEPTH {
            return;
        }
        for node in parent.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "sp" => {
                    let Some(body) = child(node, "txBody") else { continue };
                    let kind = child(node, "nvSpPr").and_then(|n| child(n, "nvPr")).and_then(|n| child(n, "ph")).and_then(|n| attr(n, "type"));
                    let paras = self.paragraphs(body);
                    out.push(Shape::Text { title: matches!(kind, Some("title" | "ctrTitle")), paras });
                }
                "graphicFrame" => {
                    // Diagramme und SmartArt haben hier keine Tabelle und fehlen in der Ansicht.
                    if let Some(table) = node.descendants().find(|n| is(*n, "tbl")) {
                        let rows = table.children().filter(|n| is(*n, "tr")).map(|row| self.row(row)).collect();
                        out.push(Shape::Table { rows });
                    }
                }
                "pic" => {
                    let id = node.descendants().find(|n| is(*n, "blip")).and_then(|n| reference(n, "embed"));
                    if let Some(src) = id.and_then(|id| (self.image)(id)) {
                        out.push(Shape::Image { src });
                    }
                }
                "grpSp" => self.shapes(node, depth + 1, out),
                // Fallback wiederholt den Inhalt für ältere Programme.
                "AlternateContent" => {
                    if let Some(choice) = child(node, "Choice") {
                        self.shapes(choice, depth + 1, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn row(&mut self, row: Node<'a, 'i>) -> Vec<TableCell> {
        let span = |cell: Node, name| attr(cell, name).and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, 1000);
        row.children()
            // Von verbundenen Zellen überdeckte fehlen.
            .filter(|c| is(*c, "tc") && !["hMerge", "vMerge"].iter().any(|m| matches!(attr(*c, m), Some("1" | "true"))))
            .map(|cell| {
                let paras = child(cell, "txBody").map_or_else(Vec::new, |body| self.paragraphs(body));
                TableCell { cols: span(cell, "gridSpan"), rows: span(cell, "rowSpan"), paras }
            })
            .collect()
    }

    fn paragraphs(&mut self, body: Node<'a, 'i>) -> Vec<Para> {
        body.children()
            .filter(|n| is(*n, "p"))
            .map(|p| {
                let id = self.paras.len();
                self.paras.push(p);
                let level = child(p, "pPr").and_then(|x| attr(x, "lvl")).and_then(|v| v.parse().ok()).unwrap_or(0).min(8);
                Para { id, text: text_of(p), level, locked: !editable(p) }
            })
            .collect()
    }
}

fn text_of(p: Node) -> String {
    let mut out = String::new();
    for node in p.children().filter(Node::is_element) {
        match node.tag_name().name() {
            "pPr" | "endParaRPr" => {}
            "br" => out.push('\n'),
            _ => node.descendants().filter(|n| is(*n, "t")).filter_map(|n| n.text()).for_each(|t| out.push_str(t)),
        }
    }
    out.replace('\r', "")
}

/// Nur was sich beim Neuschreiben vollständig wiederherstellen lässt.
fn editable(p: Node) -> bool {
    p.children().filter(Node::is_element).all(|c| match c.tag_name().name() {
        "pPr" | "br" | "endParaRPr" => true,
        "r" => c.children().filter(Node::is_element).all(|x| matches!(x.tag_name().name(), "rPr" | "t")),
        _ => false,
    })
}

fn tree<'a, 'i>(doc: &'a roxmltree::Document<'i>) -> Result<Node<'a, 'i>, String> {
    child(doc.root_element(), "cSld").and_then(|n| child(n, "spTree")).ok_or_else(invalid)
}

pub fn open(path: &str) -> Result<Opened, String> {
    let mtime = preview::mtime(&std::fs::metadata(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?);
    let (mut zip, names) = open_zip(path)?;
    let (mut total, mut budget) = (0, MAX_IMAGES);
    let mut slides = Vec::new();
    for name in &names {
        let source = required(&mut zip, name)?;
        total += source.len() as u64;
        if total > limit(MAX_TOTAL) {
            return Err(too_big());
        }
        let (folder, file) = name.rsplit_once('/').ok_or_else(invalid)?;
        let rels = match docx::xml(&mut zip, &format!("{folder}/_rels/{file}.rels")).map_err(powerpoint)? {
            Some(x) => relations(&x, folder)?,
            None => HashMap::new(),
        };
        // Bilder, die der Webview nicht kennt (etwa EMF) oder die zu groß sind, werden ausgelassen.
        let mut image = |id: &str| {
            let bytes = docx::part(&mut zip, rels.get(id)?, budget).ok()??;
            let mime = match bytes.as_slice() {
                [0x89, b'P', b'N', b'G', ..] => "image/png",
                [0xff, 0xd8, 0xff, ..] => "image/jpeg",
                [b'G', b'I', b'F', b'8', ..] => "image/gif",
                _ => return None,
            };
            budget -= bytes.len() as u64;
            Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
        };
        let doc = parse(&source)?;
        let mut shapes = Vec::new();
        Walker { paras: Vec::new(), image: &mut image }.shapes(tree(&doc)?, 0, &mut shapes);
        slides.push(shapes);
    }
    Ok(Opened { slides, mtime })
}

/// `<a:rPr …>` und `<a:endParaRPr …>` haben denselben Inhalt; nur der Name ist ein anderer.
fn rename(xml: &str, p: &str, from: &str, to: &str) -> String {
    let mut out = xml.replacen(&format!("<{p}{from}"), &format!("<{p}{to}"), 1);
    if let Some(at) = out.rfind(&format!("</{p}{from}>")) {
        out.replace_range(at.., &format!("</{p}{to}>"));
    }
    out
}

/// Textstück (mit seinen Eigenschaften) oder Zeilenumbruch eines Absatzes.
struct Segment<'x> {
    line_break: bool,
    /// Bei Textstücken die Eigenschaften, bei Umbrüchen das ganze Element.
    xml: &'x str,
}

/// Der Absatz mit neuem Text. Unveränderter Anfang und Schluss behalten ihr Format; der geänderte Teil
/// bekommt das Format, mit dem er beginnt.
fn paragraph(source: &str, node: Node, text: &str) -> String {
    let all = &source[node.range()];
    let name = &all[1..all.find(|c: char| c.is_whitespace() || c == '/' || c == '>').unwrap_or(all.len())];
    let p = name.strip_suffix('p').unwrap_or_default();
    let part = |n: Option<Node>| n.map_or("", |n| &source[n.range()]);

    let mut segments = Vec::new();
    let mut old: Vec<(char, usize)> = Vec::new();
    for c in node.children().filter(Node::is_element) {
        let at = segments.len();
        match c.tag_name().name() {
            "r" => {
                old.extend(c.children().filter(|n| is(*n, "t")).filter_map(|n| n.text()).flat_map(str::chars).filter(|ch| *ch != '\r').map(|ch| (ch, at)));
                segments.push(Segment { line_break: false, xml: part(child(c, "rPr")) });
            }
            "br" => {
                old.push(('\n', at));
                segments.push(Segment { line_break: true, xml: &source[c.range()] });
            }
            _ => {}
        }
    }
    let new: Vec<char> = text.chars().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a.0 == **b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a.0 == **b).count();
    // Das Textstück an der geänderten Stelle; beim bloßen Einfügen das davor.
    let replaced = head < old.len() - tail;
    let at = if replaced || head == 0 { head } else { head - 1 };
    let is_run = |i: &usize| !segments[*i].line_break;
    let start = old.get(at).map_or(0, |(_, i)| *i);
    let owner = (0..=start).rev().chain(start + 1..segments.len()).find(|i| *i < segments.len() && is_run(i));

    let end_props = part(child(node, "endParaRPr"));
    // Text ohne bisheriges Textstück übernimmt das Format der Absatzmarke.
    let mark = rename(end_props, p, "endParaRPr", "rPr");
    let chars = old[..head].iter().map(|(c, i)| (*c, Some(*i))).chain(new[head..new.len() - tail].iter().map(|c| (*c, owner))).chain(old[old.len() - tail..].iter().map(|(c, i)| (*c, Some(*i))));
    let mut groups: Vec<(Option<usize>, String)> = Vec::new();
    for (c, i) in chars {
        match groups.last_mut() {
            Some((last, s)) if *last == i => s.push(c),
            _ => groups.push((i, c.to_string())),
        }
    }

    let mut out = format!("<{name}>{}", part(child(node, "pPr")));
    for (index, s) in &groups {
        let segment = index.map(|i| &segments[i]);
        if let Some(br) = segment.filter(|x| x.line_break) {
            out.push_str(br.xml);
            continue;
        }
        let rpr = segment.map_or(mark.as_str(), |x| x.xml);
        for (line, t) in s.split('\n').enumerate() {
            if line > 0 {
                out.push_str(&format!("<{p}br>{rpr}</{p}br>"));
            }
            if !t.is_empty() {
                out.push_str(&format!("<{p}r>{rpr}<{p}t>"));
                escape(t, &mut out);
                out.push_str(&format!("</{p}t></{p}r>"));
            }
        }
    }
    // Ein geleerter Absatz behält sein Format für neuen Text.
    match segments.iter().find(|x| !x.line_break && !x.xml.is_empty()) {
        Some(run) if end_props.is_empty() && new.is_empty() => out.push_str(&rename(run.xml, p, "rPr", "endParaRPr")),
        _ => out.push_str(end_props),
    }
    out.push_str(&format!("</{name}>"));
    out
}

/// Neues XML einer Folie; `edits` ist Absatznummer → Text. None, wenn sich nichts ändert.
fn rewrite(source: &str, edits: &BTreeMap<usize, String>) -> Result<Option<String>, String> {
    let doc = parse(source)?;
    let mut image = |_: &str| None;
    let mut walker = Walker { paras: Vec::new(), image: &mut image };
    walker.shapes(tree(&doc)?, 0, &mut Vec::new());
    let mut out = String::with_capacity(source.len());
    let mut done = 0;
    for (id, text) in edits {
        let node = *walker.paras.get(*id).ok_or_else(invalid)?;
        if !editable(node) {
            return Err(invalid());
        }
        if *text == text_of(node) {
            continue;
        }
        out.push_str(&source[done..node.range().start]);
        out.push_str(&paragraph(source, node, text));
        done = node.range().end;
    }
    if done == 0 {
        return Ok(None);
    }
    out.push_str(&source[done..]);
    // Lieber nicht speichern als eine Datei, die sich nicht mehr öffnen lässt.
    parse(&out)?;
    Ok(Some(out))
}

/// `expected` ist der Änderungszeitpunkt beim Öffnen; die Absatznummern gelten nur für diesen Stand.
pub fn save(path: &str, changes: &[Change], expected: f64) -> Result<preview::Saved, String> {
    let changed_meanwhile = || msg("err.docx_changed", &[]);
    let meta = std::fs::metadata(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?;
    if (preview::mtime(&meta) - expected).abs() > 0.001 {
        return Err(changed_meanwhile());
    }
    let (mut zip, names) = open_zip(path)?;
    let mut slides: BTreeMap<usize, BTreeMap<usize, String>> = BTreeMap::new();
    for c in changes {
        // Andere Steuerzeichen sind in XML nicht erlaubt.
        let text = c.text.chars().filter(|x| matches!(x, '\t' | '\n') || (*x >= ' ' && !matches!(x, '\u{fffe}' | '\u{ffff}'))).collect();
        slides.entry(c.slide).or_default().insert(c.id, text);
    }
    let mut parts = HashMap::new();
    for (index, edits) in &slides {
        let name = names.get(*index).ok_or_else(invalid)?;
        let source = required(&mut zip, name)?;
        if let Some(text) = rewrite(&source, edits)? {
            if text.len() as u64 > limit(docx::MAX_XML) {
                return Err(too_big());
            }
            parts.insert(name.clone(), Some(text));
        }
    }
    if parts.is_empty() {
        return Ok(preview::Saved { mtime: expected, size: meta.len() });
    }
    let bytes = xlsx_edit::pack(&mut zip, &parts).map_err(powerpoint)?;
    preview::replace(path, &bytes, Some(expected)).map_err(|e| if e == "err.changed_on_disk" { changed_meanwhile() } else { e })
}
