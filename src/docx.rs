//! Vorschau für Word-Dateien (.docx): wandelt Text, Listen, Tabellen und Bilder in HTML, zum Lesen. Bearbeitet wird in docx_edit.rs.
use crate::{limit, msg, node_limit};
use base64::{engine::general_purpose::STANDARD, Engine};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use zip::result::ZipError;
use zip::ZipArchive;

/// Grenze je XML-Teil (entpackt); mehr würde die Oberfläche ausbremsen.
pub const MAX_XML: u64 = 32 * 1024 * 1024;
/// Grenze für alle eingebetteten Bilder zusammen.
const MAX_IMAGES: u64 = 30 * 1024 * 1024;
const MAX_NODES: u32 = 3_000_000;
/// Tiefer verschachtelte Inhalte werden ausgelassen, sonst läuft der Stapel über.
const MAX_DEPTH: usize = 64;

pub(crate) fn invalid() -> String {
    msg("err.not_docx", &[])
}

/// Liest einen Teil des Archivs; None, wenn es ihn nicht gibt. Die Grenze gilt für die entpackten Daten.
pub(crate) fn part(zip: &mut ZipArchive<File>, name: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
    let entry = match zip.by_name(name) {
        Ok(entry) => entry,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(_) => return Err(invalid()),
    };
    let mut out = Vec::new();
    entry.take(max.saturating_add(1)).read_to_end(&mut out).map_err(|_| invalid())?;
    if out.len() as u64 > max {
        return Err(msg("err.docx_too_big", &[]));
    }
    Ok(Some(out))
}

pub(crate) fn xml(zip: &mut ZipArchive<File>, name: &str) -> Result<Option<String>, String> {
    part(zip, name, limit(MAX_XML))?.map(|bytes| String::from_utf8(bytes).map_err(|_| invalid())).transpose()
}

pub(crate) fn parse(source: &str) -> Result<Document<'_>, String> {
    let options = ParsingOptions { nodes_limit: node_limit(MAX_NODES), ..ParsingOptions::default() };
    Document::parse_with_options(source, options).map_err(|e| if matches!(e, roxmltree::Error::NodesLimitReached) { msg("err.docx_too_big", &[]) } else { invalid() })
}

// Word schreibt Elemente und Attribute mit Namensraum; hier genügt der Name dahinter.
pub(crate) fn is(node: Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

pub(crate) fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name() == name).map(|a| a.value())
}

pub(crate) fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| is(*c, name))
}

pub(crate) fn val<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(node, name).and_then(|c| attr(c, "val"))
}

/// Schalter wie <w:b/> gelten, außer sie sind ausdrücklich abgeschaltet.
pub(crate) fn on(props: Node, name: &str) -> bool {
    child(props, name).is_some_and(|c| !matches!(attr(c, "val"), Some("0" | "false" | "none")))
}

pub(crate) fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct Style {
    pub(crate) heading: Option<u8>,
    pub(crate) list: Option<(String, usize)>,
}

pub(crate) fn list_of(props: Node) -> Option<(String, usize)> {
    let num = child(props, "numPr")?;
    let id = val(num, "numId")?;
    let level = val(num, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
    Some((id.to_owned(), level.min(8)))
}

/// Die Kennung einer Formatvorlage hängt von der Sprache ab, ihr Name ("heading 1") nicht.
pub(crate) fn styles(doc: &Document) -> HashMap<String, Style> {
    let entry = |style: Node| {
        let name = val(style, "name").unwrap_or("").to_ascii_lowercase();
        let heading = match name.as_str() {
            "title" => Some(1),
            _ => name.strip_prefix("heading ").and_then(|n| n.parse::<u8>().ok()).map(|n| n.clamp(1, 6)),
        };
        let list = child(style, "pPr").and_then(list_of);
        Some((attr(style, "styleId")?.to_owned(), Style { heading, list }))
    };
    doc.root_element().children().filter(|n| is(*n, "style")).filter_map(entry).collect()
}

/// (numId, Ebene) → nummeriert statt Aufzählungszeichen.
pub(crate) fn numbering(doc: &Document) -> HashMap<(String, usize), bool> {
    let root = doc.root_element();
    let abstracts: HashMap<&str, Node> = root.children().filter(|n| is(*n, "abstractNum")).filter_map(|n| Some((attr(n, "abstractNumId")?, n))).collect();
    let mut out = HashMap::new();
    for num in root.children().filter(|n| is(*n, "num")) {
        let Some((id, base)) = attr(num, "numId").zip(val(num, "abstractNumId").and_then(|a| abstracts.get(a))) else { continue };
        for level in base.children().filter(|n| is(*n, "lvl")) {
            let Some(at) = attr(level, "ilvl").and_then(|v| v.parse().ok()) else { continue };
            out.insert((id.to_owned(), at), !matches!(val(level, "numFmt"), Some("bullet" | "none")));
        }
    }
    out
}

/// Beziehungskennung → Teil im Archiv. Verweise nach außen (TargetMode) werden nicht geladen.
fn relations(doc: &Document) -> HashMap<String, String> {
    let entry = |r: Node| {
        if attr(r, "TargetMode") == Some("External") {
            return None;
        }
        let target = attr(r, "Target")?;
        let name = target.strip_prefix('/').map_or_else(|| format!("word/{target}"), str::to_owned);
        Some((attr(r, "Id")?.to_owned(), name))
    };
    doc.root_element().children().filter_map(entry).collect()
}

pub(crate) struct Writer {
    pub(crate) zip: ZipArchive<File>,
    pub(crate) styles: HashMap<String, Style>,
    pub(crate) numbering: HashMap<(String, usize), bool>,
    relations: HashMap<String, String>,
    image_budget: u64,
    /// Stand der Zählung je Liste und Ebene, damit sie nach Unterbrechungen weiterläuft.
    counters: HashMap<(String, usize), u32>,
}

/// Offene Listen, außen zuerst: true für <ol>.
type Open = Vec<bool>;

fn close_lists(open: &mut Open, keep: usize, out: &mut String) {
    while open.len() > keep {
        let ordered = open.pop().unwrap_or_default();
        out.push_str(if ordered { "</li></ol>" } else { "</li></ul>" });
    }
}

impl Writer {
    /// Absätze und Tabellen eines Behälters (Dokument, Zelle, Inhaltssteuerelement).
    fn blocks(&mut self, parent: Node, depth: usize, open: &mut Open, out: &mut String) {
        if depth > MAX_DEPTH {
            return;
        }
        for node in parent.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "p" => self.paragraph(node, depth, open, out),
                "tbl" => {
                    close_lists(open, 0, out);
                    self.table(node, depth + 1, out);
                }
                "sdt" | "sdtContent" | "customXml" | "ins" | "moveTo" => self.blocks(node, depth + 1, open, out),
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, p: Node, depth: usize, open: &mut Open, out: &mut String) {
        let props = child(p, "pPr");
        let style = props.and_then(|x| val(x, "pStyle")).and_then(|id| self.styles.get(id)).cloned().unwrap_or_default();
        let mut text = String::new();
        self.inline(p, depth + 1, &mut text);
        // Leere Absätze dienen in Word nur dem Abstand.
        if text.is_empty() {
            return;
        }
        // numId 0 hebt die Liste der Formatvorlage auf.
        let list = props.and_then(list_of).or(style.list).filter(|(id, _)| id != "0");
        if let Some(level) = style.heading {
            close_lists(open, 0, out);
            out.push_str(&format!("<h{level}>{text}</h{level}>"));
        } else if let Some(key) = list {
            self.item(key, &text, open, out);
        } else {
            close_lists(open, 0, out);
            out.push_str(&format!("<p>{text}</p>"));
        }
    }

    fn item(&mut self, key: (String, usize), text: &str, open: &mut Open, out: &mut String) {
        let ordered = self.numbering.get(&key).copied().unwrap_or(false);
        let level = key.1;
        close_lists(open, level + 1, out);
        if open.len() == level + 1 {
            if open[level] == ordered {
                out.push_str("</li>");
            } else {
                close_lists(open, level, out);
            }
        }
        // Eine neue Nummer beginnt die tieferen Ebenen von vorn.
        self.counters.retain(|(id, at), _| *id != key.0 || *at <= level);
        let count = self.counters.entry(key).or_insert(0);
        *count += 1;
        // Übersprungene Ebenen werden mit aufgefüllt.
        while open.len() <= level {
            out.push_str(&if ordered { format!("<ol start=\"{count}\">") } else { "<ul>".into() });
            open.push(ordered);
            if open.len() <= level {
                out.push_str("<li>");
            }
        }
        out.push_str("<li>");
        out.push_str(text);
    }

    fn table(&mut self, table: Node, depth: usize, out: &mut String) {
        out.push_str("<table>");
        for row in table.children().filter(|n| is(*n, "tr")) {
            out.push_str("<tr>");
            for cell in row.children().filter(|n| is(*n, "tc")) {
                let span = child(cell, "tcPr").and_then(|x| val(x, "gridSpan")).and_then(|v| v.parse::<u16>().ok()).filter(|n| *n > 1);
                out.push_str(&span.map_or_else(|| "<td>".into(), |n| format!("<td colspan=\"{n}\">")));
                let mut open = Open::new();
                self.blocks(cell, depth + 1, &mut open, out);
                close_lists(&mut open, 0, out);
                out.push_str("</td>");
            }
            out.push_str("</tr>");
        }
        out.push_str("</table>");
    }

    /// Inhalt eines Absatzes. Gelöschtes aus der Änderungsverfolgung fehlt.
    pub(crate) fn inline(&mut self, parent: Node, depth: usize, out: &mut String) {
        if depth > MAX_DEPTH {
            return;
        }
        for node in parent.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "r" => self.run(node, depth + 1, out),
                // Fallback wiederholt den Inhalt für ältere Programme.
                "pPr" | "rPr" | "del" | "moveFrom" | "Fallback" | "instrText" => {}
                "t" => escape(node.text().unwrap_or(""), out),
                "tab" => out.push('\u{2003}'),
                "br" | "cr" => out.push_str("<br>"),
                "blip" => self.image(attr(node, "embed"), out),
                "imagedata" => self.image(attr(node, "id"), out),
                // Absätze in Textfeldern stehen innerhalb eines Absatzes.
                "p" => {
                    self.inline(node, depth + 1, out);
                    out.push_str("<br>");
                }
                _ => self.inline(node, depth + 1, out),
            }
        }
    }

    fn run(&mut self, run: Node, depth: usize, out: &mut String) {
        let mut text = String::new();
        self.inline(run, depth, &mut text);
        if text.is_empty() {
            return;
        }
        let mut tags = Vec::new();
        if let Some(props) = child(run, "rPr") {
            for (name, tag) in [("b", "strong"), ("i", "em"), ("u", "u"), ("strike", "s")] {
                if on(props, name) {
                    tags.push(tag);
                }
            }
            match val(props, "vertAlign") {
                Some("superscript") => tags.push("sup"),
                Some("subscript") => tags.push("sub"),
                _ => {}
            }
        }
        tags.iter().for_each(|t| out.push_str(&format!("<{t}>")));
        out.push_str(&text);
        tags.iter().rev().for_each(|t| out.push_str(&format!("</{t}>")));
    }

    /// Bilder, die der Webview nicht kennt (etwa EMF) oder die zu groß sind, werden ausgelassen.
    fn image(&mut self, id: Option<&str>, out: &mut String) {
        let Some(name) = id.and_then(|id| self.relations.get(id)) else { return };
        let Ok(Some(bytes)) = part(&mut self.zip, name, self.image_budget) else { return };
        let mime = match bytes.as_slice() {
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [b'G', b'I', b'F', b'8', ..] => "image/gif",
            _ => return,
        };
        self.image_budget -= bytes.len() as u64;
        out.push_str(&format!("<img alt=\"\" src=\"data:{mime};base64,{}\">", STANDARD.encode(bytes)));
    }
}

impl Writer {
    /// Öffnet die Datei und liefert dazu den Inhalt von word/document.xml.
    pub(crate) fn open(path: &str) -> Result<(Writer, String), String> {
        let file = File::open(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?;
        let mut zip = ZipArchive::new(file).map_err(|_| invalid())?;
        let body = xml(&mut zip, "word/document.xml")?.ok_or_else(invalid)?;
        let styles = match xml(&mut zip, "word/styles.xml")? {
            Some(x) => styles(&parse(&x)?),
            None => HashMap::new(),
        };
        let numbering = match xml(&mut zip, "word/numbering.xml")? {
            Some(x) => numbering(&parse(&x)?),
            None => HashMap::new(),
        };
        let relations = match xml(&mut zip, "word/_rels/document.xml.rels")? {
            Some(x) => relations(&parse(&x)?),
            None => HashMap::new(),
        };
        Ok((Writer { zip, styles, numbering, relations, image_budget: MAX_IMAGES, counters: HashMap::new() }, body))
    }
}

/// Der Inhalt der Datei als HTML. Jeder Text daraus ist maskiert.
pub fn to_html(path: &str) -> Result<String, String> {
    let (mut writer, body) = Writer::open(path)?;
    let body = parse(&body)?;
    let root = child(body.root_element(), "body").ok_or_else(invalid)?;
    let (mut open, mut out) = (Open::new(), String::new());
    writer.blocks(root, 0, &mut open, &mut out);
    close_lists(&mut open, 0, &mut out);
    Ok(out)
}
