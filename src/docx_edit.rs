//! Bearbeiten von Word-Dateien: Text, fett/kursiv/unterstrichen, Absätze, Überschriften und Listen.
//! Nur geänderte Absätze werden neu geschrieben, alles andere bleibt, wie es war. Absätze mit Inhalten,
//! die dabei verloren gingen (Bilder, Links, Felder, Kommentare, Änderungsverfolgung), sind gesperrt.
use crate::docx::{attr, child, escape, invalid, is, list_of, on, parse, val, xml, Writer, MAX_XML};
use crate::{msg, preview};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Write};
use std::ops::Range;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const DOCUMENT: &str = "word/document.xml";
const STYLES: &str = "word/styles.xml";
const NUMBERING: &str = "word/numbering.xml";
const RELS: &str = "word/_rels/document.xml.rels";
const TYPES: &str = "[Content_Types].xml";
const NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const MAX_DEPTH: usize = 64;

/// Vorgeschriebene Reihenfolge der Eigenschaften eines Textstücks; Unbekanntes kommt ans Ende.
const RUN_ORDER: [&str; 37] = [
    "rStyle", "rFonts", "b", "bCs", "i", "iCs", "caps", "smallCaps", "strike", "dstrike", "outline", "shadow", "emboss", "imprint", "noProof", "snapToGrid", "vanish", "webHidden", "color", "spacing", "w", "kern", "position", "sz", "szCs", "highlight", "u",
    "effect", "bdr", "shd", "fitText", "vertAlign", "rtl", "cs", "em", "lang", "eastAsianLayout",
];
/// Diese Absatzeigenschaften stehen vor der Listenangabe.
const BEFORE_NUMBERING: [&str; 6] = ["pStyle", "keepNext", "keepLines", "pageBreakBefore", "framePr", "widowControl"];

#[derive(Debug, Serialize)]
pub struct Opened {
    pub html: String,
    pub mtime: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Run {
    /// Textstück der Datei, dessen übrige Eigenschaften (Schrift, Farbe, …) gelten.
    pub r: Option<usize>,
    /// Tab als \t, Zeilenumbruch als \n.
    pub text: String,
    #[serde(default)]
    pub b: bool,
    #[serde(default)]
    pub i: bool,
    #[serde(default)]
    pub u: bool,
}

/// Ein bearbeitbarer Absatz, wie ihn die Oberfläche zurückschickt.
#[derive(Debug, Deserialize)]
pub struct Block {
    /// Absatz der Datei; None bei neuen.
    pub id: Option<usize>,
    /// Bei neuen: Absatz, dessen Eigenschaften übernommen werden.
    pub from: Option<usize>,
    /// "p", "h1" bis "h6", "ul" oder "ol".
    pub kind: String,
    pub runs: Vec<Run>,
}

/// Eigenschaften als (Name, XML), damit einzelne ersetzt werden können.
type Props = Vec<(String, String)>;

/// Anfang oder Ende eines Lesezeichens, `at` Zeichen nach dem Absatzanfang.
struct Mark {
    at: usize,
    end: bool,
    xml: String,
}

struct Para {
    range: Range<usize>,
    start_tag: String,
    ppr: Props,
    /// Formatierung der Absatzmarke; gilt für Text in bisher leeren Absätzen.
    mark: Props,
    kind: String,
    level: usize,
    /// Nummer der Liste, zu der der Absatz gehört.
    num: Option<String>,
    /// Die Formatvorlage macht den Absatz zur Überschrift oder Liste.
    styled: bool,
    runs: Vec<Run>,
    marks: Vec<Mark>,
    /// Lässt sich mit dem vorigen Absatz verbinden, also auch entfernen.
    removable: bool,
}

struct RunSource {
    rpr: Props,
    b: bool,
    i: bool,
    u: bool,
}

struct Scan<'x> {
    writer: Writer,
    source: &'x str,
    paras: Vec<Para>,
    runs: Vec<RunSource>,
    html: String,
}

fn props(node: Option<Node>, source: &str) -> Props {
    node.map_or_else(Vec::new, |n| n.children().filter(Node::is_element).map(|c| {
        let xml = &source[c.range()];
        // Erweiterungen wie w14:shadow heißen wie Elemente aus w:, gehören aber ans Ende.
        let name = if xml.starts_with("<w:") { c.tag_name().name() } else { "" };
        (name.to_owned(), xml.to_owned())
    }).collect())
}

fn has(node: Option<Node>, names: &[&str]) -> bool {
    node.is_some_and(|n| n.descendants().any(|d| names.iter().any(|name| is(d, name))))
}

/// Nur was sich beim Neuschreiben vollständig wiederherstellen lässt.
fn editable(p: Node, source: &str) -> bool {
    let simple_run = |run: Node| {
        !has(child(run, "rPr"), &["rPrChange", "ins", "del"])
            && run.children().filter(Node::is_element).all(|c| match c.tag_name().name() {
                "rPr" | "t" | "tab" | "cr" | "lastRenderedPageBreak" => true,
                "br" => matches!(attr(c, "type"), None | Some("textWrapping")) && attr(c, "clear").is_none(),
                _ => false,
            })
    };
    source[p.range()].starts_with("<w:p")
        && !has(child(p, "pPr"), &["sectPr", "pPrChange", "rPrChange", "ins", "del"])
        && p.children().filter(Node::is_element).all(|c| match c.tag_name().name() {
            "pPr" | "bookmarkStart" | "bookmarkEnd" | "proofErr" => true,
            "r" => simple_run(c),
            _ => false,
        })
}

/// Fasst gleich formatierte Stücke zusammen und entfernt leere.
fn normalize(runs: &[Run]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for run in runs {
        let text = run.text.replace('\r', "");
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if (last.r, last.b, last.i, last.u) == (run.r, run.b, run.i, run.u) => last.text.push_str(&text),
            _ => out.push(Run { text, ..run.clone() }),
        }
    }
    out
}

impl Scan<'_> {
    /// `plain`: Behälter, deren Absätze bearbeitet werden dürfen (nicht Inhaltssteuerelemente u. Ä.).
    fn blocks(&mut self, parent: Node, depth: usize, plain: bool) {
        if depth > MAX_DEPTH {
            return;
        }
        // Folgt der Absatz direkt auf einen bearbeitbaren?
        let mut follows = false;
        for node in parent.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "p" if plain && editable(node, self.source) => {
                    self.paragraph(node, follows);
                    follows = true;
                    continue;
                }
                "p" => self.locked(node, depth),
                "tbl" => self.table(node, depth + 1, plain),
                "sdt" | "sdtContent" | "customXml" | "ins" | "moveTo" => self.blocks(node, depth + 1, false),
                "bookmarkStart" | "bookmarkEnd" | "proofErr" => continue,
                _ => {}
            }
            follows = false;
        }
    }

    fn table(&mut self, table: Node, depth: usize, plain: bool) {
        self.html.push_str("<table>");
        for row in table.children().filter(|n| is(*n, "tr")) {
            self.html.push_str("<tr>");
            for cell in row.children().filter(|n| is(*n, "tc")) {
                let span = child(cell, "tcPr").and_then(|x| val(x, "gridSpan")).and_then(|v| v.parse::<u16>().ok()).unwrap_or(1);
                self.html.push_str(&format!("<td colspan=\"{span}\">"));
                self.blocks(cell, depth + 1, plain);
                self.html.push_str("</td>");
            }
            self.html.push_str("</tr>");
        }
        self.html.push_str("</table>");
    }

    fn locked(&mut self, p: Node, depth: usize) {
        let mut text = String::new();
        self.writer.inline(p, depth + 1, &mut text);
        if !text.is_empty() {
            self.html.push_str(&format!("<div class=\"docx-p locked\">{text}</div>"));
        }
    }

    fn paragraph(&mut self, p: Node, follows: bool) {
        let ppr = child(p, "pPr");
        let style = ppr.and_then(|x| val(x, "pStyle")).and_then(|id| self.writer.styles.get(id)).cloned().unwrap_or_default();
        let list = ppr.and_then(list_of).or(style.list.clone()).filter(|(id, _)| id != "0");
        let level = list.as_ref().map_or(0, |(_, level)| *level);
        let kind = match (style.heading, &list) {
            (Some(n), _) => format!("h{n}"),
            (None, Some(key)) if self.writer.numbering.get(key) == Some(&true) => "ol".into(),
            (None, Some(_)) => "ul".into(),
            (None, None) => "p".into(),
        };
        let id = self.paras.len();
        let join = if follows { " data-join" } else { "" };
        self.html.push_str(&format!("<div class=\"docx-p\" contenteditable=\"true\" data-id=\"{id}\" data-kind=\"{kind}\" data-level=\"{level}\"{join}>"));
        let mut runs = Vec::new();
        for run in p.children().filter(|n| is(*n, "r")) {
            self.run(run, &mut runs);
        }
        self.html.push_str("</div>");
        let slice = &self.source[p.range()];
        let head = &slice[..slice.find('>').map_or(slice.len(), |at| at + 1)];
        let start_tag = head.strip_suffix("/>").map_or_else(|| head.to_owned(), |h| format!("{h}>"));
        self.paras.push(Para {
            range: p.range(),
            start_tag,
            ppr: props(ppr, self.source),
            mark: props(ppr.and_then(|x| child(x, "rPr")), self.source),
            kind,
            level,
            num: list.map(|(id, _)| id),
            styled: style.heading.is_some() || style.list.is_some(),
            runs: normalize(&runs),
            marks: marks(p, self.source),
            removable: follows,
        });
    }

    fn run(&mut self, run: Node, runs: &mut Vec<Run>) {
        let mut text = String::new();
        for node in run.children().filter(Node::is_element) {
            match node.tag_name().name() {
                "t" => text.push_str(node.text().unwrap_or("")),
                "tab" => text.push('\t'),
                "br" | "cr" => text.push('\n'),
                _ => {}
            }
        }
        if text.is_empty() {
            return;
        }
        let rpr = child(run, "rPr");
        let set = |name| rpr.is_some_and(|x| on(x, name));
        let (b, i, u) = (set("b"), set("i"), set("u"));
        let class = match rpr.and_then(|x| val(x, "vertAlign")) {
            Some("superscript") => "sup",
            Some("subscript") => "sub",
            _ if set("strike") => "strike",
            _ => "",
        };
        let r = self.runs.len();
        let flags: String = [(b, 'b'), (i, 'i'), (u, 'u')].iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect();
        self.html.push_str(&format!("<span data-r=\"{r}\" data-f=\"{flags}\" class=\"{class}\">"));
        escape(&text, &mut self.html);
        self.html.push_str("</span>");
        self.runs.push(RunSource { rpr: props(rpr, self.source), b, i, u });
        runs.push(Run { r: Some(r), text, b, i, u });
    }
}

fn marks(p: Node, source: &str) -> Vec<Mark> {
    let mut at = 0;
    let mut out = Vec::new();
    for node in p.children().filter(Node::is_element) {
        match node.tag_name().name() {
            "r" => {
                for part in node.children().filter(Node::is_element) {
                    at += match part.tag_name().name() {
                        "t" => part.text().map_or(0, |t| t.chars().filter(|c| *c != '\r').count()),
                        "tab" | "br" | "cr" => 1,
                        _ => 0,
                    };
                }
            }
            name @ ("bookmarkStart" | "bookmarkEnd") => out.push(Mark { at, end: name == "bookmarkEnd", xml: source[node.range()].to_owned() }),
            _ => {}
        }
    }
    out
}

/// Neue Position eines Lesezeichens: vor und hinter der geänderten Stelle wandert es mit dem Text.
fn shift(mark: &Mark, old: &[char], new: &[char]) -> usize {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    if mark.end && mark.at == old.len() {
        new.len()
    } else if mark.at <= head {
        mark.at
    } else if mark.at >= old.len() - tail {
        mark.at + new.len() - old.len()
    } else if mark.end {
        new.len() - tail
    } else {
        head
    }
}

fn chars(runs: &[Run]) -> Vec<char> {
    runs.iter().flat_map(|r| r.text.chars()).filter(|c| *c != '\r').collect()
}

fn scan<'x>(writer: Writer, source: &'x str) -> Result<Scan<'x>, String> {
    let doc = parse(source)?;
    let body = child(doc.root_element(), "body").ok_or_else(invalid)?;
    let mut scan = Scan { writer, source, paras: Vec::new(), runs: Vec::new(), html: String::new() };
    scan.blocks(body, 0, true);
    Ok(scan)
}

fn modified(path: &str) -> Result<(f64, u64), String> {
    let meta = std::fs::metadata(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?;
    Ok((preview::mtime(&meta), meta.len()))
}

pub fn open(path: &str) -> Result<Opened, String> {
    let (mtime, _) = modified(path)?;
    let (writer, source) = Writer::open(path)?;
    Ok(Opened { html: scan(writer, &source)?.html, mtime })
}

/// Zusätze zu Formatvorlagen und Listen, die erst beim Speichern nötig werden.
struct Parts {
    zip: ZipArchive<File>,
    changed: HashMap<&'static str, String>,
}

impl Parts {
    fn get(&mut self, name: &'static str) -> Result<Option<String>, String> {
        match self.changed.get(name) {
            Some(text) => Ok(Some(text.clone())),
            None => xml(&mut self.zip, name),
        }
    }

    /// Fügt `addition` vor dem schließenden Element `end` ein.
    fn append(&mut self, name: &'static str, end: &str, addition: &str) -> Result<(), String> {
        let mut text = self.get(name)?.ok_or_else(invalid)?;
        let at = text.rfind(end).ok_or_else(invalid)?;
        text.insert_str(at, addition);
        self.changed.insert(name, text);
        Ok(())
    }

    /// Legt styles.xml oder numbering.xml samt Verweisen an, falls der Teil fehlt.
    fn ensure(&mut self, name: &'static str, kind: &str) -> Result<(), String> {
        if self.get(name)?.is_some() {
            return Ok(());
        }
        self.changed.insert(name, format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:{kind} xmlns:w=\"{NS}\"></w:{kind}>"));
        self.append(TYPES, "</Types>", &format!("<Override PartName=\"/{name}\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml\"/>"))?;
        self.append(RELS, "</Relationships>", &format!("<Relationship Id=\"rIdHm{kind}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}\" Target=\"{kind}.xml\"/>"))
    }

    /// Kennung der Formatvorlage für Überschriften der Ebene; fehlt sie, wird sie angelegt.
    fn heading(&mut self, level: u8) -> Result<String, String> {
        self.ensure(STYLES, "styles")?;
        let text = self.get(STYLES)?.ok_or_else(invalid)?;
        let wanted = format!("heading {level}");
        let found = parse(&text)?.root_element().children().find(|s| is(*s, "style") && val(*s, "name").is_some_and(|n| n.eq_ignore_ascii_case(&wanted))).and_then(|s| attr(s, "styleId").map(str::to_owned));
        if let Some(id) = found {
            return Ok(id);
        }
        let id = format!("HmHeading{level}");
        let (size, outline) = (36 - 4 * u32::from(level), level - 1);
        self.append(STYLES, "</w:styles>", &format!("<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{wanted}\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"240\" w:after=\"120\"/><w:outlineLvl w:val=\"{outline}\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"{size}\"/></w:rPr></w:style>"))?;
        Ok(id)
    }

    /// Nummer einer Liste der gewünschten Art. Aufzählungen nutzen eine vorhandene, Nummerierungen beginnen neu.
    fn list(&mut self, ordered: bool, level: usize) -> Result<String, String> {
        self.ensure(NUMBERING, "numbering")?;
        let mut text = self.get(NUMBERING)?.ok_or_else(invalid)?;
        let (abstract_id, num_id, first_num) = {
            let doc = parse(&text)?;
            let root = doc.root_element();
            if !ordered {
                if let Some(id) = bullet_list(root, level) {
                    return Ok(id.to_string());
                }
            }
            let next = |element, name| root.children().filter(|n| is(*n, element)).filter_map(|n| attr(n, name)?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
            (next("abstractNum", "abstractNumId"), next("num", "numId"), root.children().find(|n| is(*n, "num")).map(|n| n.range().start))
        };
        let format = if ordered { "decimal" } else { "bullet" };
        // Alle neun Ebenen, damit auch eingerückte Punkte ihre Art behalten.
        let levels: String = (0..9)
            .map(|i| {
                let label = if ordered { format!("%{}.", i + 1) } else { "•".to_owned() };
                format!("<w:lvl w:ilvl=\"{i}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{label}\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>", 720 * (i + 1))
            })
            .collect();
        let definition = format!("<w:abstractNum w:abstractNumId=\"{abstract_id}\">{levels}</w:abstractNum>");
        // Alle abstractNum stehen vor dem ersten num.
        match first_num {
            Some(at) => {
                text.insert_str(at, &definition);
                self.changed.insert(NUMBERING, text);
            }
            None => self.append(NUMBERING, numbering_end(&text), &definition)?,
        }
        let end = numbering_end(&self.get(NUMBERING)?.ok_or_else(invalid)?);
        self.append(NUMBERING, end, &format!("<w:num w:numId=\"{num_id}\"><w:abstractNumId w:val=\"{abstract_id}\"/></w:num>"))?;
        Ok(num_id.to_string())
    }
}

/// Vor diesem Element ist in numbering.xml noch Platz für Listen.
fn numbering_end(text: &str) -> &'static str {
    if text.contains("<w:numIdMacAtCleanup") {
        "<w:numIdMacAtCleanup"
    } else {
        "</w:numbering>"
    }
}

/// Vorhandene Liste, die auf dieser Ebene Aufzählungszeichen setzt.
fn bullet_list(root: Node, level: usize) -> Option<u32> {
    let level = level.to_string();
    let bullet = |id: &str| {
        root.children()
            .filter(|a| is(*a, "abstractNum") && attr(*a, "abstractNumId") == Some(id))
            .flat_map(|a| a.children())
            .any(|l| is(l, "lvl") && attr(l, "ilvl") == Some(level.as_str()) && val(l, "numFmt") == Some("bullet"))
    };
    root.children()
        .filter(|n| is(*n, "num") && val(*n, "abstractNumId").is_some_and(bullet))
        .filter_map(|n| attr(n, "numId")?.parse().ok())
        .min()
}

/// Baut die neuen Absätze.
struct Builder<'a> {
    parts: Parts,
    runs: &'a [RunSource],
    /// Zuletzt vergebene Liste, damit aufeinanderfolgende Punkte zusammengehören.
    list: Option<(String, String)>,
}

impl Builder<'_> {
    fn paragraph_props(&mut self, from: &Para, kind: &str) -> Result<String, String> {
        let mut ppr = from.ppr.clone();
        if kind != from.kind {
            let listed = matches!(from.kind.as_str(), "ul" | "ol");
            let heading = kind.strip_prefix('h').and_then(|n| n.parse::<u8>().ok());
            ppr.retain(|(name, _)| match name.as_str() {
                "numPr" | "outlineLvl" => false,
                "pStyle" => heading.is_none() && !from.styled,
                "ind" => !listed,
                _ => true,
            });
            if let Some(level) = heading {
                if !(1..=3).contains(&level) {
                    return Err(invalid());
                }
                let id = self.parts.heading(level)?;
                let mut style = String::new();
                escape(&id, &mut style);
                ppr.insert(0, ("pStyle".into(), format!("<w:pStyle w:val=\"{style}\"/>")));
            } else if kind == "ul" || kind == "ol" {
                let num = match &self.list {
                    Some((last, num)) if last == kind => num.clone(),
                    _ => self.parts.list(kind == "ol", from.level)?,
                };
                self.list = Some((kind.to_owned(), num.clone()));
                let at = ppr.iter().rposition(|(name, _)| BEFORE_NUMBERING.contains(&name.as_str())).map_or(0, |i| i + 1);
                ppr.insert(at, ("numPr".into(), format!("<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{num}\"/></w:numPr>", from.level)));
            } else if kind != "p" {
                return Err(invalid());
            }
        }
        Ok(wrap("w:pPr", &ppr))
    }

    /// Merkt sich die Liste des letzten Absatzes, damit ein folgender Punkt sie fortsetzt.
    fn follow(&mut self, from: &Para, kind: &str) {
        if kind == from.kind {
            self.list = from.num.clone().map(|num| (kind.to_owned(), num));
        } else if kind != "ul" && kind != "ol" {
            self.list = None;
        }
    }

    fn run(&self, run: &Run, mark: &Props) -> Result<String, String> {
        let source = run.r.map(|r| self.runs.get(r).ok_or_else(invalid)).transpose()?;
        let mut rpr = source.map_or_else(|| mark.clone(), |s| s.rpr.clone());
        let before = |name: &str| rpr.iter().any(|(n, x)| n == name && !["=\"0\"", "=\"false\"", "=\"none\""].iter().any(|off| x.contains(&format!("w:val{off}"))));
        let had = source.map_or_else(|| (before("b"), before("i"), before("u")), |s| (s.b, s.i, s.u));
        for (names, want, was, set, unset) in [
            (&["b", "bCs"][..], run.b, had.0, "<w:b/><w:bCs/>", "<w:b w:val=\"0\"/><w:bCs w:val=\"0\"/>"),
            (&["i", "iCs"][..], run.i, had.1, "<w:i/><w:iCs/>", "<w:i w:val=\"0\"/><w:iCs w:val=\"0\"/>"),
            (&["u"][..], run.u, had.2, "<w:u w:val=\"single\"/>", "<w:u w:val=\"none\"/>"),
        ] {
            if want != was {
                rpr.retain(|(name, _)| !names.contains(&name.as_str()));
                rpr.push((names[0].into(), if want { set } else { unset }.into()));
            }
        }
        rpr.sort_by_key(|(name, _)| RUN_ORDER.iter().position(|o| o == name).unwrap_or(RUN_ORDER.len()));
        let mut out = format!("<w:r>{}", wrap("w:rPr", &rpr));
        let mut text = String::new();
        let flush = |text: &mut String, out: &mut String| {
            if !text.is_empty() {
                out.push_str("<w:t xml:space=\"preserve\">");
                escape(text, out);
                out.push_str("</w:t>");
                text.clear();
            }
        };
        for c in run.text.chars() {
            match c {
                '\t' | '\n' => {
                    flush(&mut text, &mut out);
                    out.push_str(if c == '\t' { "<w:tab/>" } else { "<w:br/>" });
                }
                // Andere Steuerzeichen sind in XML nicht erlaubt.
                c if c < ' ' || c == '\u{fffe}' || c == '\u{ffff}' => {}
                c => text.push(c),
            }
        }
        flush(&mut text, &mut out);
        out.push_str("</w:r>");
        Ok(out)
    }

    fn paragraph(&mut self, from: &Para, block: &Block, start_tag: &str, marks: &[Mark]) -> Result<String, String> {
        let mut out = format!("{start_tag}{}", self.paragraph_props(from, &block.kind)?);
        let runs = normalize(&block.runs);
        let (old, new) = (chars(&from.runs), chars(&runs));
        let mut places: Vec<(usize, &str)> = marks.iter().map(|m| (shift(m, &old, &new), m.xml.as_str())).collect();
        places.sort_by_key(|(at, _)| *at);
        let mut places = places.into_iter().peekable();
        let mut at = 0;
        for run in runs {
            // Ein Lesezeichen mitten im Textstück teilt es.
            let mut rest = run.text.as_str();
            while !rest.is_empty() {
                while let Some((_, xml)) = places.next_if(|(place, _)| *place <= at) {
                    out.push_str(xml);
                }
                let room = places.peek().map_or(usize::MAX, |(place, _)| place - at);
                let cut = rest.char_indices().nth(room).map_or(rest.len(), |(i, _)| i);
                let (part, tail) = rest.split_at(cut);
                out.push_str(&self.run(&Run { text: part.to_owned(), ..run.clone() }, &from.mark)?);
                at += part.chars().count();
                rest = tail;
            }
        }
        out.extend(places.map(|(_, xml)| xml));
        out.push_str("</w:p>");
        Ok(out)
    }
}

/// Wandert der ganze Text in einen neuen Absatz (Enter am Anfang), gehen die Lesezeichen mit.
/// Liefert je Absatz der Datei den Block, der sie dann bekommt.
fn heirs(paras: &[Para], blocks: &[Block]) -> HashMap<usize, usize> {
    let empty = |b: &Block| normalize(&b.runs).is_empty();
    let mut out = HashMap::new();
    for (index, block) in blocks.iter().enumerate() {
        let Some(id) = block.id.filter(|id| empty(block) && paras.get(*id).is_some_and(|p| !p.runs.is_empty())) else {
            continue;
        };
        let mut added = blocks.iter().enumerate().skip(index + 1).take_while(|(_, b)| b.id.is_none());
        if let Some((heir, _)) = added.find(|(_, b)| b.from == Some(id) && !empty(b)) {
            out.insert(id, heir);
        }
    }
    out
}

fn wrap(tag: &str, props: &Props) -> String {
    if props.is_empty() {
        return String::new();
    }
    let inner: String = props.iter().map(|(_, x)| x.as_str()).collect();
    format!("<{tag}>{inner}</{tag}>")
}

/// Schreibt die Änderungen in die Datei. `expected` ist der Änderungszeitpunkt beim Öffnen; die Nummern
/// der Absätze gelten nur für diesen Stand, deshalb lässt sich eine geänderte Datei nicht überschreiben.
pub fn save(path: &str, blocks: &[Block], expected: f64) -> Result<preview::Saved, String> {
    let (mtime, size) = modified(path)?;
    if (mtime - expected).abs() > 0.001 {
        return Err(msg("err.docx_changed", &[]));
    }
    let (writer, source) = Writer::open(path)?;
    let Scan { writer, paras, runs, .. } = scan(writer, &source)?;
    let Writer { zip, .. } = writer;
    let mut builder = Builder { parts: Parts { zip, changed: HashMap::new() }, runs: &runs, list: None };

    // Je Absatz: neuer Inhalt (None: unverändert) und danach eingefügte Absätze.
    let mut kept: Vec<bool> = vec![false; paras.len()];
    let mut changed: Vec<Option<String>> = vec![None; paras.len()];
    let mut added: Vec<String> = vec![String::new(); paras.len()];
    let mut last: Option<usize> = None;
    let heirs = heirs(&paras, blocks);
    for (index, block) in blocks.iter().enumerate() {
        match block.id {
            Some(id) => {
                let para = paras.get(id).filter(|_| last.is_none_or(|l| id > l)).ok_or_else(invalid)?;
                if block.kind != para.kind || normalize(&block.runs) != para.runs {
                    let marks: &[Mark] = if heirs.contains_key(&id) { &[] } else { &para.marks };
                    changed[id] = Some(builder.paragraph(para, block, &para.start_tag, marks)?);
                }
                builder.follow(para, &block.kind);
                kept[id] = true;
                last = Some(id);
            }
            None => {
                let after = last.ok_or_else(invalid)?;
                let source = block.from.unwrap_or(after);
                let from = paras.get(source).ok_or_else(invalid)?;
                let marks: &[Mark] = if heirs.get(&source) == Some(&index) { &from.marks } else { &[] };
                let new = builder.paragraph(from, block, "<w:p>", marks)?;
                added[after].push_str(&new);
                builder.follow(from, &block.kind);
            }
        }
    }
    for (id, para) in paras.iter().enumerate().filter(|(id, _)| !kept[*id]) {
        if !para.removable {
            return Err(invalid());
        }
        changed[id] = Some(para.marks.iter().map(|m| m.xml.as_str()).collect());
    }
    if changed.iter().all(Option::is_none) && added.iter().all(String::is_empty) {
        return Ok(preview::Saved { mtime, size });
    }

    let mut body = String::with_capacity(source.len());
    let mut done = 0;
    for ((para, changed), added) in paras.iter().zip(changed).zip(added) {
        body.push_str(&source[done..para.range.start]);
        body.push_str(changed.as_deref().unwrap_or(&source[para.range.clone()]));
        body.push_str(&added);
        done = para.range.end;
    }
    body.push_str(&source[done..]);
    if body.len() as u64 > crate::limit(MAX_XML) {
        return Err(msg("err.docx_too_big", &[]));
    }
    // Lieber nicht speichern als eine Datei, die sich nicht mehr öffnen lässt.
    parse(&body)?;

    let mut parts = builder.parts;
    parts.changed.insert(DOCUMENT, body);
    let bytes = pack(parts)?;
    preview::replace(path, &bytes, Some(expected)).map_err(|e| if e == "err.changed_on_disk" { msg("err.docx_changed", &[]) } else { e })
}

/// Unveränderte Teile werden gepackt übernommen.
fn pack(mut parts: Parts) -> Result<Vec<u8>, String> {
    let fail = |e: String| msg("err.write_file", &[&e]);
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    let write = |out: &mut ZipWriter<Cursor<Vec<u8>>>, name: &str, text: &str| -> Result<(), String> {
        out.start_file(name, options).map_err(|e| fail(e.to_string()))?;
        out.write_all(text.as_bytes()).map_err(|e| fail(e.to_string()))
    };
    for index in 0..parts.zip.len() {
        let entry = parts.zip.by_index_raw(index).map_err(|_| invalid())?;
        let entry_name = entry.name().map_err(|_| invalid())?.into_owned();
        match parts.changed.remove_entry(entry_name.as_str()) {
            Some((name, text)) => write(&mut out, name, &text)?,
            None => out.raw_copy_file(entry).map_err(|e| fail(e.to_string()))?,
        }
    }
    for (name, text) in parts.changed {
        write(&mut out, name, &text)?;
    }
    Ok(out.finish().map_err(|e| fail(e.to_string()))?.into_inner())
}
