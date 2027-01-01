//! PowerPoint-Dateien (.pptx, .pptm, .ppsx): je Folie Formen mit Lage und Format für die Vorschau. Beim Speichern wird
//! nur der Text geänderter Absätze neu geschrieben; Layout, Formate, Animationen und alles übrige bleiben erhalten.
use crate::docx::{self, attr, child, escape, is};
use crate::pptx_chart::{self, Chart};
use crate::pptx_style::{self as style, num, path as dig, Font, Frame, Paint, Theme, Transform, N};
use crate::{limit, msg, preview, xlsx_edit};
use base64::{engine::general_purpose::STANDARD, Engine};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::rc::Rc;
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
    /// Foliengröße in EMU.
    pub width: f64,
    pub height: f64,
    pub slides: Vec<Slide>,
    /// Bilder als Data-URL; Formen und Hintergründe verweisen mit der Nummer darauf.
    pub images: Vec<String>,
    pub mtime: f64,
}

#[derive(Debug, Serialize)]
pub struct Slide {
    /// CSS-Farbe oder -Verlauf.
    pub fill: Option<String>,
    pub image: Option<usize>,
    /// Von hinten nach vorn: Master, Layout, Folie.
    pub shapes: Vec<Item>,
}

#[derive(Debug, Serialize)]
pub struct Item {
    /// None, wenn die Datei keine Lage angibt.
    pub frame: Option<Frame>,
    /// Aus Layout oder Master: gehört nicht zur Folie und ist nicht änderbar.
    pub fixed: bool,
    #[serde(flatten)]
    pub shape: Shape,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Shape {
    Text {
        title: bool,
        paras: Vec<Para>,
        fill: Option<String>,
        image: Option<usize>,
        line: Option<Line>,
        /// Form nach DrawingML, etwa rect, ellipse, roundRect.
        geometry: String,
        /// t, ctr oder b.
        anchor: String,
        /// Innenabstand links, oben, rechts, unten in EMU.
        inset: [f64; 4],
        wrap: bool,
    },
    Table { widths: Vec<f64>, heights: Vec<f64>, rows: Vec<Vec<TableCell>> },
    /// `crop`: links, oben, rechts, unten abgeschnittener Anteil.
    Image { image: usize, crop: [f64; 4] },
    Connector { line: Line },
    Chart(Chart),
    /// Nicht darstellbare Diagrammart oder Grafik, etwa ein Bildformat, das der Webview nicht kennt.
    Missing,
}

#[derive(Debug, Serialize)]
pub struct Line {
    pub color: String,
    /// Breite in EMU.
    pub width: f64,
}

#[derive(Debug, Serialize)]
pub struct TableCell {
    pub cols: u32,
    pub rows: u32,
    pub fill: Option<String>,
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
    /// Der Text in Stücken gleichen Formats.
    pub runs: Vec<Run>,
    /// Format des Absatzes ohne Textstücke.
    pub font: Font,
    /// l, ctr, r oder just.
    pub align: String,
    pub bullet: Option<String>,
    /// Linker Rand und Erstzeileneinzug in EMU.
    pub margin: f64,
    pub indent: f64,
    /// Zeilenabstand als Vielfaches und Abstände davor und danach in Punkt.
    pub spacing: Option<f64>,
    pub before: f64,
    pub after: f64,
}

#[derive(Debug, Serialize)]
pub struct Run {
    pub text: String,
    #[serde(flatten)]
    pub font: Font,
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

/// Beziehungskennung → Teil im Archiv, dazu "type:<Art>" → Teil. Verweise nach außen werden nicht geladen.
fn relations(source: &str, folder: &str) -> Result<HashMap<String, String>, String> {
    let doc = parse(source)?;
    let mut out = HashMap::new();
    for r in doc.root_element().children() {
        if attr(r, "TargetMode") == Some("External") {
            continue;
        }
        let (Some(id), Some(target)) = (attr(r, "Id"), attr(r, "Target")) else { continue };
        let target = resolve(folder, target);
        if let Some(kind) = attr(r, "Type").and_then(|t| t.rsplit('/').next()) {
            out.insert(format!("type:{kind}"), target.clone());
        }
        out.insert(id.to_owned(), target);
    }
    Ok(out)
}

/// Die Beziehungskennung (r:id, r:embed) trägt einen Namensraum, die Folienkennung `id` nicht.
fn reference<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name() == name && a.namespace().is_some()).map(|a| a.value())
}

/// Öffnet die Datei und liefert die Teile der Folien in ihrer Reihenfolge sowie presentation.xml.
fn open_zip(path: &str) -> Result<(ZipArchive<File>, Vec<String>, String), String> {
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
    drop(doc);
    Ok((zip, slides, presentation))
}

/// Art und Nummer eines Platzhalters.
fn placeholder(shape: N<'_>) -> Option<(&str, Option<&str>)> {
    let props = shape.children().find(|n| n.tag_name().name().starts_with("nv"))?;
    let ph = dig(props, &["nvPr", "ph"])?;
    Some((attr(ph, "type").unwrap_or("obj"), attr(ph, "idx")))
}

/// Die Platzhalterarten, die sich auf dem Master denselben Rahmen teilen.
fn family(kind: &str) -> &str {
    match kind {
        "title" | "ctrTitle" => "title",
        "dt" | "ftr" | "sldNum" => kind,
        _ => "body",
    }
}

/// Der gleiche Platzhalter in Layout oder Master: im Layout nach Nummer, sonst nach Art.
fn matching<'a>(tree: Option<N<'a>>, (kind, idx): (&str, Option<&str>), by_index: bool) -> Option<N<'a>> {
    let find = |test: &dyn Fn(&str, Option<&str>) -> bool| tree?.descendants().find(|n| is(*n, "sp") && placeholder(*n).is_some_and(|(k, i)| test(k, i)));
    let indexed = if by_index && idx.is_some() { find(&|_, i| i == idx) } else { None };
    indexed.or_else(|| find(&|k, _| family(k) == family(kind)))
}

/// Läuft über eine Folie. Öffnen und Speichern nutzen denselben Weg, damit die Absatznummern übereinstimmen.
struct Walker<'a, 'f> {
    paras: Vec<N<'a>>,
    theme: &'f Theme,
    /// Beziehungen des Teils, über den gerade gelaufen wird.
    rels: &'f HashMap<String, String>,
    image: &'f mut dyn FnMut(&str) -> Option<usize>,
    layout: Option<N<'a>>,
    master: Option<N<'a>>,
    /// p:txStyles des Masters und p:defaultTextStyle der Präsentation.
    styles: Option<N<'a>>,
    defaults: Option<N<'a>>,
    /// Layout und Master: deren Platzhalter bleiben weg, alles übrige ist fest.
    fixed: bool,
    /// Diagramm- und SmartArt-Teile, auf die die Folie verweist.
    extras: Option<&'f HashMap<String, Rc<Part>>>,
}

/// Woher ein Textrahmen seine Formate erbt, das Wichtigste zuerst.
#[derive(Default)]
struct Inherit<'a> {
    lists: Vec<N<'a>>,
    bodies: Vec<N<'a>>,
    /// Zeichenformat vor den Listenformaten (Tabellenkopf) und Schriftfarbe der Formatvorlage.
    color: Option<String>,
    bold: bool,
}

impl<'a, 'f> Walker<'a, 'f> {
    fn new(theme: &'f Theme, rels: &'f HashMap<String, String>, image: &'f mut dyn FnMut(&str) -> Option<usize>) -> Self {
        Walker { paras: Vec::new(), theme, rels, image, layout: None, master: None, styles: None, defaults: None, fixed: false, extras: None }
    }

    fn picture(&mut self, blip: N) -> Option<usize> {
        let name = self.rels.get(reference(blip, "embed")?)?;
        (self.image)(name)
    }

    fn paint(&mut self, paint: Option<Paint>) -> (Option<String>, Option<usize>) {
        match paint {
            Some(Paint::Css(css)) => (Some(css), None),
            Some(Paint::Blip(blip)) => (None, self.picture(blip)),
            None => (None, None),
        }
    }

    fn shapes(&mut self, parent: N<'a>, at: Transform, depth: usize, out: &mut Vec<Item>) {
        if depth > MAX_DEPTH {
            return;
        }
        for node in parent.children().filter(Node::is_element) {
            if self.fixed && placeholder(node).is_some() {
                continue;
            }
            let item = match node.tag_name().name() {
                "sp" => Some(self.shape(node, at)),
                "cxnSp" => child(node, "spPr").and_then(|props| {
                    let line = self.line(&[props], child(node, "style"))?;
                    Some((child(props, "xfrm").and_then(|x| at.frame(x)), Shape::Connector { line }))
                }),
                "graphicFrame" => {
                    let frame = child(node, "xfrm").and_then(|x| at.frame(x));
                    if let Some(table) = node.descendants().find(|n| is(*n, "tbl")) {
                        Some((frame, self.table(table)))
                    } else if self.diagram(node, at, out) {
                        None
                    } else {
                        Some((frame, self.chart(node).map_or(Shape::Missing, Shape::Chart)))
                    }
                }
                "pic" => Some(self.pic(node, at)),
                "grpSp" => {
                    let inner = dig(node, &["grpSpPr", "xfrm"]).map_or(at, |x| at.group(x));
                    self.shapes(node, inner, depth + 1, out);
                    None
                }
                // Fallback wiederholt den Inhalt für ältere Programme.
                "AlternateContent" => {
                    if let Some(choice) = child(node, "Choice") {
                        self.shapes(choice, at, depth + 1, out);
                    }
                    None
                }
                _ => None,
            };
            if let Some((frame, shape)) = item {
                out.push(Item { frame, fixed: self.fixed, shape });
            }
        }
    }

    /// Der Teil, auf den die Beziehungskennung `id` der Folie verweist.
    fn extra(&self, id: &str) -> Option<Rc<Part>> {
        self.extras?.get(self.rels.get(id)?).cloned()
    }

    fn chart(&self, node: N<'a>) -> Option<Chart> {
        let reference = node.descendants().find(|n| is(*n, "chart")).and_then(|n| reference(n, "id"))?;
        pptx_chart::read(self.theme, &self.extra(reference)?.source)
    }

    /// SmartArt: die Formen der Zeichnung, die PowerPoint mitspeichert. false, wenn es keine gibt.
    fn diagram(&mut self, node: N<'a>, at: Transform, out: &mut Vec<Item>) -> bool {
        let drawing = || {
            let ids = node.descendants().find(|n| is(*n, "relIds"))?;
            let data = self.extra(reference(ids, "dm")?)?;
            let doc = parse(&data.source).ok()?;
            let id = doc.descendants().find(|n| is(*n, "dataModelExt")).and_then(|n| attr(n, "relId"))?;
            self.extra(id)
        };
        let offset = dig(node, &["xfrm", "off"]).and_then(|o| Some((num(o, "x")?, num(o, "y")?)));
        let (Some(drawing), Some((x, y))) = (drawing(), offset) else { return false };
        let Ok(doc) = parse(&drawing.source) else { return false };
        let Some(tree) = child(doc.root_element(), "spTree") else { return false };
        let before = out.len();
        let mut walker = Walker::new(self.theme, &drawing.rels, &mut *self.image);
        (walker.fixed, walker.defaults) = (true, self.defaults);
        walker.shapes(tree, at.offset(x, y), 0, out);
        out.len() > before
    }

    fn pic(&mut self, node: N<'a>, at: Transform) -> (Option<Frame>, Shape) {
        let ph = placeholder(node);
        let own = child(node, "spPr").and_then(|p| child(p, "xfrm"));
        let inherited = || {
            let ph = ph?;
            [matching(self.layout, ph, true), matching(self.master, ph, false)].into_iter().flatten().find_map(|n| dig(n, &["spPr", "xfrm"]))
        };
        let frame = own.or_else(inherited).and_then(|x| at.frame(x));
        let fill = child(node, "blipFill");
        let rect = fill.and_then(|f| child(f, "srcRect"));
        let crop = ["l", "t", "r", "b"].map(|side| rect.and_then(|r| num(r, side)).map_or(0.0, |v| (v / 100_000.0).clamp(0.0, 0.49)));
        let image = fill.and_then(|f| child(f, "blip")).and_then(|b| self.picture(b));
        (frame, image.map_or(Shape::Missing, |image| Shape::Image { image, crop }))
    }

    /// Linie aus den Eigenschaften (auch geerbt), sonst aus der Formatvorlage der Form.
    fn line(&self, props: &[N], format: Option<N>) -> Option<Line> {
        let own = props.iter().find_map(|p| child(*p, "ln"));
        let reference = format.and_then(|s| child(s, "lnRef")).filter(|r| attr(*r, "idx") != Some("0"));
        let color = match own.and_then(|ln| self.theme.fill(ln)) {
            Some(Some(Paint::Css(css))) => css,
            Some(_) => return None,
            None => self.theme.color(reference?)?,
        };
        Some(Line { color, width: own.and_then(|ln| num(ln, "w")).unwrap_or(12700.0) })
    }

    fn shape(&mut self, node: N<'a>, at: Transform) -> (Option<Frame>, Shape) {
        let ph = placeholder(node);
        let layout = ph.and_then(|p| matching(self.layout, p, true));
        let master = ph.and_then(|p| matching(self.master, p, false));
        let chain: Vec<N<'a>> = [Some(node), layout, master].into_iter().flatten().collect();
        let props: Vec<N<'a>> = chain.iter().filter_map(|n| child(*n, "spPr")).collect();
        let format = child(node, "style");
        let frame = props.iter().find_map(|p| child(*p, "xfrm")).and_then(|x| at.frame(x));
        let paint = match props.iter().find_map(|p| self.theme.fill(*p)) {
            Some(paint) => paint,
            None => format.and_then(|s| child(s, "fillRef")).filter(|r| attr(*r, "idx") != Some("0")).and_then(|r| self.theme.color(r)).map(Paint::Css),
        };
        let (fill, image) = self.paint(paint);
        let line = self.line(&props, format);
        let geometry = props.iter().find_map(|p| child(*p, "prstGeom")).and_then(|g| attr(g, "prst")).unwrap_or("rect").to_owned();

        let mut inherit = Inherit {
            lists: chain.iter().filter_map(|n| dig(*n, &["txBody", "lstStyle"])).collect(),
            bodies: chain.iter().filter_map(|n| dig(*n, &["txBody", "bodyPr"])).collect(),
            color: format.and_then(|s| child(s, "fontRef")).and_then(|r| self.theme.color(r)),
            bold: false,
        };
        // Textfelder erben nur die Vorgaben der Präsentation, Platzhalter zudem die Textformate des Masters.
        let master_style = ph.and_then(|(kind, _)| {
            let name = match family(kind) {
                "title" => "titleStyle",
                "body" => "bodyStyle",
                _ => "otherStyle",
            };
            self.styles.and_then(|s| child(s, name))
        });
        inherit.lists.extend(master_style);

        let body = |name: &str| inherit.bodies.iter().find_map(|b| attr(*b, name));
        let mut inset = [("lIns", 91440.0), ("tIns", 45720.0), ("rIns", 91440.0), ("bIns", 45720.0)].map(|(name, or)| body(name).and_then(|v| v.parse().ok()).unwrap_or(or));
        // SmartArt gibt dem Text einen eigenen Rahmen.
        if let (Some(shape), Some(text)) = (frame, child(node, "txXfrm").and_then(|x| at.frame(x))) {
            let extra = [text.x - shape.x, text.y - shape.y, shape.x + shape.w - text.x - text.w, shape.y + shape.h - text.y - text.h];
            inset.iter_mut().zip(extra).for_each(|(i, e)| *i += e.max(0.0));
        }
        let anchor = body("anchor").unwrap_or("t").to_owned();
        let wrap = body("wrap") != Some("none");
        let paras = child(node, "txBody").map_or_else(Vec::new, |text| self.paragraphs(text, &inherit));
        let title = ph.is_some_and(|(kind, _)| family(kind) == "title");
        (frame, Shape::Text { title, paras, fill, image, line, geometry, anchor, inset, wrap })
    }

    fn table(&mut self, table: N<'a>) -> Shape {
        let widths = child(table, "tblGrid").into_iter().flat_map(|g| g.children()).filter(|n| is(*n, "gridCol")).filter_map(|c| num(c, "w")).collect();
        let settings = child(table, "tblPr");
        // Die Vorlagen stehen nicht in der Datei. Nachgebildet wird nur die übliche (Mittlere Formatvorlage 2, Akzent 1).
        let standard = settings.and_then(|p| child(p, "tableStyleId")).and_then(|n| n.text()) == Some("{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}");
        let flag = |name| standard && settings.is_some_and(|p| matches!(attr(p, name), Some("1" | "true")));
        let (first_row, banded) = (flag("firstRow"), flag("bandRow"));
        let (mut heights, mut rows) = (Vec::new(), Vec::new());
        for (index, row) in table.children().filter(|n| is(*n, "tr")).enumerate() {
            heights.push(num(row, "h").unwrap_or(0.0));
            let head = first_row && index == 0;
            let band = banded && (index - usize::from(first_row && index > 0)) % 2 == 0;
            let standard_fill = match (standard, head, band) {
                (false, ..) => None,
                (true, true, _) => self.theme.tinted("accent1", 1.0),
                (true, false, true) => self.theme.tinted("accent1", 0.4),
                (true, false, false) => self.theme.tinted("accent1", 0.2),
            };
            rows.push(self.row(row, standard_fill, head));
        }
        Shape::Table { widths, heights, rows }
    }

    fn row(&mut self, row: N<'a>, standard: Option<String>, head: bool) -> Vec<TableCell> {
        let span = |cell: Node, name| attr(cell, name).and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, 1000);
        row.children()
            // Von verbundenen Zellen überdeckte fehlen.
            .filter(|c| is(*c, "tc") && !["hMerge", "vMerge"].iter().any(|m| matches!(attr(*c, m), Some("1" | "true"))))
            .map(|cell| {
                let fill = match child(cell, "tcPr").and_then(|p| self.theme.fill(p)) {
                    Some(paint) => self.paint(paint).0,
                    None => standard.clone(),
                };
                let inherit = Inherit { color: if head { self.theme.tinted("lt1", 1.0) } else { None }, bold: head, ..Inherit::default() };
                let paras = child(cell, "txBody").map_or_else(Vec::new, |body| self.paragraphs(body, &inherit));
                TableCell { cols: span(cell, "gridSpan"), rows: span(cell, "rowSpan"), fill, paras }
            })
            .collect()
    }

    fn paragraphs(&mut self, body: N<'a>, inherit: &Inherit<'a>) -> Vec<Para> {
        let scale = inherit.bodies.iter().find_map(|b| child(*b, "normAutofit")).and_then(|n| num(n, "fontScale")).map_or(1.0, |v| (v / 100_000.0).clamp(0.1, 1.0));
        // Stand der Nummerierung je Ebene.
        let mut counters = [0u32; 9];
        body.children()
            .filter(|n| is(*n, "p"))
            .map(|p| {
                let id = self.paras.len();
                self.paras.push(p);
                self.paragraph(p, id, inherit, scale, &mut counters)
            })
            .collect()
    }

    fn paragraph(&self, p: N<'a>, id: usize, inherit: &Inherit<'a>, scale: f64, counters: &mut [u32; 9]) -> Para {
        let own = child(p, "pPr");
        let level = own.and_then(|x| attr(x, "lvl")).and_then(|v| v.parse::<u8>().ok()).unwrap_or(0).min(8);
        let name = format!("lvl{}pPr", level + 1);
        let levels: Vec<N<'a>> = inherit.lists.iter().copied().chain(self.defaults).filter_map(|list| child(list, &name)).collect();
        let props: Vec<N<'a>> = own.into_iter().chain(levels.iter().copied()).collect();
        let defaults: Vec<N<'a>> = levels.iter().filter_map(|n| child(*n, "defRPr")).collect();
        // Die Farbe der Formatvorlage gilt vor den Vorgaben, aber nach dem eigenen Format des Textstücks.
        let format = |rpr: Option<N<'a>>| {
            let chain: Vec<N<'a>> = rpr.into_iter().chain(defaults.iter().copied()).collect();
            let mut font = style::font(self.theme, &chain, scale);
            let explicit = rpr.is_some_and(|r| child(r, "solidFill").is_some());
            if !explicit && inherit.color.is_some() {
                font.color.clone_from(&inherit.color);
            }
            font.bold |= inherit.bold;
            font.size = font.size.or(Some(18.0 * scale));
            font
        };
        let mut runs = Vec::new();
        for c in p.children().filter(Node::is_element) {
            let text = piece(c);
            if !text.is_empty() {
                runs.push(Run { text, font: format(child(c, "rPr")) });
            }
        }
        let text = text_of(p);
        let value = |name: &str| props.iter().find_map(|n| attr(*n, name));
        let length = |name: &str| value(name).and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let spacing = |name: &str, unit: &str| props.iter().find_map(|n| child(*n, name)).and_then(|n| child(n, unit)).and_then(|n| num(n, "val"));
        let kind = props.iter().find_map(|n| n.children().find(|c| matches!(c.tag_name().name(), "buNone" | "buChar" | "buAutoNum")));
        let level_at = usize::from(level);
        counters.iter_mut().skip(level_at + 1).for_each(|c| *c = 0);
        // Leere Absätze haben kein Aufzählungszeichen.
        let bullet = kind.filter(|_| !text.is_empty()).and_then(|b| match b.tag_name().name() {
            "buChar" => attr(b, "char").map(str::to_owned),
            "buAutoNum" => {
                counters[level_at] += 1;
                let start: u32 = attr(b, "startAt").and_then(|v| v.parse().ok()).unwrap_or(1);
                Some(numbered(attr(b, "type").unwrap_or(""), start.saturating_add(counters[level_at] - 1)))
            }
            _ => None,
        });
        Para {
            id,
            level,
            locked: !editable(p),
            font: runs.first().map_or_else(|| format(child(p, "endParaRPr")), |r| r.font.clone()),
            runs,
            text,
            align: value("algn").unwrap_or("l").to_owned(),
            bullet,
            margin: length("marL"),
            indent: length("indent"),
            spacing: spacing("lnSpc", "spcPct").map(|v| v / 100_000.0),
            before: spacing("spcBef", "spcPts").map_or(0.0, |v| v / 100.0),
            after: spacing("spcAft", "spcPts").map_or(0.0, |v| v / 100.0),
        }
    }
}

/// Nummer in der Schreibweise von buAutoNum, etwa arabicPeriod oder alphaLcParenR.
fn numbered(kind: &str, n: u32) -> String {
    let letter = |first: u8| char::from(first + (n.saturating_sub(1) % 26) as u8).to_string();
    let value = if kind.starts_with("alphaLc") {
        letter(b'a')
    } else if kind.starts_with("alphaUc") {
        letter(b'A')
    } else {
        n.to_string()
    };
    if kind.ends_with("ParenR") { format!("{value})") } else { format!("{value}.") }
}

/// Der Text eines Kinds von a:p.
fn piece(node: Node) -> String {
    match node.tag_name().name() {
        "pPr" | "endParaRPr" => String::new(),
        "br" => "\n".into(),
        _ => node.descendants().filter(|n| is(*n, "t")).filter_map(|n| n.text()).collect::<String>().replace('\r', ""),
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

fn tree<'a>(doc: &'a roxmltree::Document<'a>) -> Result<N<'a>, String> {
    dig(doc.root_element(), &["cSld", "spTree"]).ok_or_else(invalid)
}

/// XML eines Teils und seine Beziehungen.
#[derive(Default)]
struct Part {
    source: String,
    rels: HashMap<String, String>,
}

/// Liest Teile nur einmal: Layout, Master und Design teilen sich viele Folien.
#[derive(Default)]
struct Parts {
    read: HashMap<String, Rc<Part>>,
    total: u64,
}

impl Parts {
    fn get(&mut self, zip: &mut ZipArchive<File>, name: &str) -> Result<Rc<Part>, String> {
        if let Some(part) = self.read.get(name) {
            return Ok(part.clone());
        }
        let source = required(zip, name)?;
        self.total += source.len() as u64;
        if self.total > limit(MAX_TOTAL) {
            return Err(too_big());
        }
        let (folder, file) = name.rsplit_once('/').ok_or_else(invalid)?;
        let rels = match docx::xml(zip, &format!("{folder}/_rels/{file}.rels")).map_err(powerpoint)? {
            Some(x) => relations(&x, folder)?,
            None => HashMap::new(),
        };
        let part = Rc::new(Part { source, rels });
        self.read.insert(name.to_owned(), part.clone());
        Ok(part)
    }

    /// Der Teil, auf den `from` mit dieser Art verweist; leer, wenn es keinen gibt.
    fn related(&mut self, zip: &mut ZipArchive<File>, from: &Part, kind: &str) -> Result<Rc<Part>, String> {
        match from.rels.get(&format!("type:{kind}")) {
            Some(name) => self.get(zip, name),
            None => Ok(Rc::default()),
        }
    }
}

/// Bilder, die der Webview nicht kennt (etwa EMF) oder die zu groß sind, werden ausgelassen.
struct Images {
    list: Vec<String>,
    seen: HashMap<String, usize>,
    budget: u64,
}

impl Images {
    fn add(&mut self, zip: &mut ZipArchive<File>, name: &str) -> Option<usize> {
        if let Some(at) = self.seen.get(name) {
            return Some(*at);
        }
        let bytes = docx::part(zip, name, self.budget).ok()??;
        let mime = match bytes.as_slice() {
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [b'G', b'I', b'F', b'8', ..] => "image/gif",
            _ => return None,
        };
        self.budget -= bytes.len() as u64;
        self.list.push(format!("data:{mime};base64,{}", STANDARD.encode(bytes)));
        self.seen.insert(name.to_owned(), self.list.len() - 1);
        Some(self.list.len() - 1)
    }
}

fn optional(source: &str) -> Result<Option<roxmltree::Document<'_>>, String> {
    (!source.is_empty()).then(|| parse(source)).transpose()
}

fn root<'a>(doc: &'a Option<roxmltree::Document<'a>>) -> Option<N<'a>> {
    doc.as_ref().map(|d| d.root_element())
}

/// Die Folie mit allem, was sie von Layout und Master übernimmt.
fn slide(zip: &mut ZipArchive<File>, parts: &mut Parts, images: &mut Images, name: &str, presentation: N) -> Result<Slide, String> {
    let own = parts.get(zip, name)?;
    let layout = parts.related(zip, &own, "slideLayout")?;
    let master = parts.related(zip, &layout, "slideMaster")?;
    let theme = parts.related(zip, &master, "theme")?;
    let doc = parse(&own.source)?;
    let (layout_doc, master_doc, theme_doc) = (optional(&layout.source)?, optional(&master.source)?, optional(&theme.source)?);
    let (layout_root, master_root) = (root(&layout_doc), root(&master_doc));
    // Ein unlesbares Diagramm wird zum Platzhalter, statt das Öffnen abzubrechen.
    let extras: HashMap<String, Rc<Part>> = own
        .rels
        .values()
        .filter(|n| (n.starts_with("ppt/charts/") || n.starts_with("ppt/diagrams/")) && n.ends_with(".xml"))
        .filter_map(|n| Some((n.clone(), parts.get(zip, n).ok()?)))
        .collect();
    let theme = Theme::read(root(&theme_doc), master_root);
    let mut image = |name: &str| images.add(zip, name);
    let mut shapes = Vec::new();

    // Der Hintergrund kommt vom ersten Teil, der einen hat.
    let backgrounds = [(Some(doc.root_element()), &own), (layout_root, &layout), (master_root, &master)];
    let background = backgrounds.into_iter().find_map(|(root, part)| Some((dig(root?, &["cSld", "bg"])?, part)));
    let (mut fill, mut picture) = (None, None);
    if let Some((bg, part)) = background {
        let paint = match child(bg, "bgPr") {
            Some(props) => theme.fill(props).flatten(),
            None => child(bg, "bgRef").and_then(|r| theme.color(r)).map(Paint::Css),
        };
        (fill, picture) = Walker::new(&theme, &part.rels, &mut image).paint(paint);
    }

    let hidden = |root: Option<N>| root.is_some_and(|r| matches!(attr(r, "showMasterSp"), Some("0" | "false")));
    let decorations = [
        (master_root.filter(|_| !hidden(layout_root) && !hidden(Some(doc.root_element()))), &master),
        (layout_root.filter(|_| !hidden(Some(doc.root_element()))), &layout),
    ];
    let defaults = child(presentation, "defaultTextStyle");
    for (root, part) in decorations {
        let Some(tree) = root.and_then(|r| dig(r, &["cSld", "spTree"])) else { continue };
        let mut walker = Walker::new(&theme, &part.rels, &mut image);
        (walker.fixed, walker.defaults) = (true, defaults);
        walker.shapes(tree, Transform::NONE, 0, &mut shapes);
    }

    let mut walker = Walker::new(&theme, &own.rels, &mut image);
    walker.layout = layout_root.and_then(|r| dig(r, &["cSld", "spTree"]));
    walker.master = master_root.and_then(|r| dig(r, &["cSld", "spTree"]));
    walker.styles = master_root.and_then(|r| child(r, "txStyles"));
    walker.defaults = defaults;
    walker.extras = Some(&extras);
    walker.shapes(tree(&doc)?, Transform::NONE, 0, &mut shapes);
    Ok(Slide { fill, image: picture, shapes })
}

pub fn open(path: &str) -> Result<Opened, String> {
    let mtime = preview::mtime(&std::fs::metadata(path).map_err(|e| msg("err.read_file", &[&e.to_string()]))?);
    let (mut zip, names, presentation) = open_zip(path)?;
    let presentation = parse(&presentation)?;
    let root = presentation.root_element();
    // Ohne Angabe gilt das alte Format 4:3.
    let size = |name, or| child(root, "sldSz").and_then(|n| num(n, name)).filter(|v| *v > 0.0).unwrap_or(or);
    let (mut parts, mut images) = (Parts::default(), Images { list: Vec::new(), seen: HashMap::new(), budget: MAX_IMAGES });
    let slides = names.iter().map(|name| slide(&mut zip, &mut parts, &mut images, name, root)).collect::<Result<_, _>>()?;
    Ok(Opened { width: size("cx", 9_144_000.0), height: size("cy", 6_858_000.0), slides, images: images.list, mtime })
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
    let (theme, rels) = (Theme::default(), HashMap::new());
    let mut image = |_: &str| None;
    let mut walker = Walker::new(&theme, &rels, &mut image);
    walker.shapes(tree(&doc)?, Transform::NONE, 0, &mut Vec::new());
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
    let (mut zip, names, _) = open_zip(path)?;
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
