//! Darstellung der PowerPoint-Folien: Farben, Füllungen, Lage der Formen und die Vererbung der Textformate.
use crate::docx::{attr, child, is};
use roxmltree::Node;
use serde::Serialize;
use std::collections::HashMap;

pub(crate) type N<'a> = Node<'a, 'a>;

pub(crate) fn path<'a>(node: N<'a>, names: &[&str]) -> Option<N<'a>> {
    names.iter().try_fold(node, |n, name| child(n, name))
}

pub(crate) fn num(node: N, name: &str) -> Option<f64> {
    attr(node, name)?.parse().ok().filter(|v: &f64| v.is_finite())
}

/// Farben und Schriften des Designs samt der Farbzuordnung des Folienmasters.
#[derive(Default)]
pub(crate) struct Theme {
    colors: HashMap<String, [f64; 3]>,
    map: HashMap<String, String>,
    major: Option<String>,
    minor: Option<String>,
}

/// Nur geprüfte Werte gelangen in die Oberfläche.
fn hex(value: &str) -> Option<[f64; 3]> {
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(value, 16).ok()?;
    Some([16, 8, 0].map(|shift| f64::from((v >> shift) & 0xff)))
}

fn base_color(node: N) -> Option<[f64; 3]> {
    match node.tag_name().name() {
        "srgbClr" => hex(attr(node, "val")?),
        "sysClr" => hex(attr(node, "lastClr")?),
        "prstClr" => hex(match attr(node, "val")? {
            "white" => "ffffff",
            "red" => "ff0000",
            "green" => "008000",
            "blue" => "0000ff",
            "yellow" => "ffff00",
            "gray" => "808080",
            _ => "000000",
        }),
        _ => None,
    }
}

/// Helligkeit im HSL-Raum ändern (lumMod, lumOff).
fn luminance(rgb: [f64; 3], factor: f64, offset: f64) -> [f64; 3] {
    let [r, g, b] = rgb.map(|c| c / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (light, chroma) = ((max + min) / 2.0, max - min);
    let next = (light * factor + offset).clamp(0.0, 1.0);
    // Bei gleichem Farbton und gleicher Sättigung wächst die Buntheit mit diesem Faktor.
    let scale = |l: f64| 1.0 - (2.0 * l - 1.0).abs();
    let keep = if scale(light) > 0.0 { scale(next) / scale(light) } else { 0.0 };
    [r, g, b].map(|c| ((next + (c - light) * if chroma > 0.0 { keep } else { 0.0 }) * 255.0).clamp(0.0, 255.0))
}

impl Theme {
    pub(crate) fn read(theme: Option<N>, master: Option<N>) -> Self {
        let mut out = Theme::default();
        let elements = theme.and_then(|t| child(t, "themeElements"));
        for entry in elements.and_then(|e| child(e, "clrScheme")).into_iter().flat_map(|s| s.children()).filter(Node::is_element) {
            if let Some(rgb) = entry.children().find_map(base_color) {
                out.colors.insert(entry.tag_name().name().to_owned(), rgb);
            }
        }
        let face = |name| elements.and_then(|e| path(e, &["fontScheme", name, "latin"])).and_then(|n| attr(n, "typeface")).map(str::to_owned);
        (out.major, out.minor) = (face("majorFont"), face("minorFont"));
        if let Some(map) = master.and_then(|m| child(m, "clrMap")) {
            out.map = map.attributes().map(|a| (a.name().to_owned(), a.value().to_owned())).collect();
        }
        out
    }

    fn scheme(&self, name: &str) -> Option<[f64; 3]> {
        let fallback = match name {
            "bg1" => "lt1",
            "tx1" => "dk1",
            "bg2" => "lt2",
            "tx2" => "dk2",
            other => other,
        };
        self.colors.get(self.map.get(name).map_or(fallback, String::as_str)).copied()
    }

    /// Die Farbe unter `parent` als CSS.
    pub(crate) fn color(&self, parent: N) -> Option<String> {
        let (node, mut rgb) = parent.children().find_map(|n| {
            let rgb = if is(n, "schemeClr") { self.scheme(attr(n, "val")?) } else { base_color(n) };
            Some((n, rgb?))
        })?;
        let mut alpha = 1.0;
        for change in node.children().filter(Node::is_element) {
            let Some(v) = num(change, "val").map(|v| v / 100_000.0) else { continue };
            match change.tag_name().name() {
                "lumMod" => rgb = luminance(rgb, v, 0.0),
                "lumOff" => rgb = luminance(rgb, 1.0, v),
                "shade" => rgb = rgb.map(|c| c * v.clamp(0.0, 1.0)),
                "tint" => rgb = rgb.map(|c| 255.0 - (255.0 - c) * v.clamp(0.0, 1.0)),
                "alpha" => alpha = v.clamp(0.0, 1.0),
                _ => {}
            }
        }
        let [r, g, b] = rgb.map(|c| c.round() as u8);
        Some(if alpha < 1.0 { format!("rgba({r},{g},{b},{alpha:.2})") } else { format!("#{r:02x}{g:02x}{b:02x}") })
    }

    /// Eine Designfarbe, für die eingebaute Tabellenvorlage.
    pub(crate) fn tinted(&self, name: &str, tint: f64) -> Option<String> {
        let [r, g, b] = self.scheme(name)?.map(|c| (255.0 - (255.0 - c) * tint).round() as u8);
        Some(format!("#{r:02x}{g:02x}{b:02x}"))
    }

    /// `+mj-lt` und `+mn-lt` stehen für die Schriften des Designs.
    fn family(&self, face: &str) -> Option<String> {
        match face {
            f if f.starts_with("+mj") => self.major.clone(),
            f if f.starts_with("+mn") => self.minor.clone(),
            f => Some(f.to_owned()),
        }
        .filter(|f| !f.is_empty())
    }

    /// Füllung in den Eigenschaften: None, wenn dort keine steht; Some(None) heißt ausdrücklich keine.
    pub(crate) fn fill<'a>(&self, props: N<'a>) -> Option<Option<Paint<'a>>> {
        props.children().find_map(|n| match n.tag_name().name() {
            "noFill" => Some(None),
            "solidFill" => Some(self.color(n).map(Paint::Css)),
            "gradFill" => Some(self.gradient(n).map(Paint::Css)),
            "blipFill" => Some(child(n, "blip").map(Paint::Blip)),
            _ => None,
        })
    }

    fn gradient(&self, fill: N) -> Option<String> {
        let stops: Vec<String> = child(fill, "gsLst")?.children().filter(|n| is(*n, "gs")).filter_map(|gs| Some(format!("{} {}%", self.color(gs)?, num(gs, "pos")? / 1000.0))).collect();
        // PowerPoint zählt ab „nach rechts“, CSS ab „nach oben“.
        let angle = child(fill, "lin").and_then(|n| num(n, "ang")).unwrap_or(5_400_000.0) / 60_000.0 + 90.0;
        match stops.len() {
            0 => None,
            1 => stops[0].split(' ').next().map(str::to_owned),
            _ => Some(format!("linear-gradient({angle}deg,{})", stops.join(","))),
        }
    }
}

pub(crate) enum Paint<'a> {
    Css(String),
    Blip(N<'a>),
}

/// Lage einer Form auf der Folie, Längen in EMU.
#[derive(Debug, Serialize, Clone, Copy)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Grad im Uhrzeigersinn.
    pub rot: f64,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// Umrechnung aus den Koordinaten einer Gruppe in die der Folie.
#[derive(Clone, Copy)]
pub(crate) struct Transform {
    sx: f64,
    sy: f64,
    dx: f64,
    dy: f64,
}

fn pair(node: N, name: &str, x: &str, y: &str) -> Option<(f64, f64)> {
    let node = child(node, name)?;
    Some((num(node, x)?, num(node, y)?))
}

impl Transform {
    pub(crate) const NONE: Transform = Transform { sx: 1.0, sy: 1.0, dx: 0.0, dy: 0.0 };

    pub(crate) fn frame(self, xfrm: N) -> Option<Frame> {
        let (x, y) = pair(xfrm, "off", "x", "y")?;
        let (w, h) = pair(xfrm, "ext", "cx", "cy")?;
        let flag = |name| matches!(attr(xfrm, name), Some("1" | "true"));
        let rot = num(xfrm, "rot").unwrap_or(0.0) / 60_000.0;
        Some(Frame { x: self.dx + self.sx * x, y: self.dy + self.sy * y, w: self.sx * w, h: self.sy * h, rot, flip_h: flag("flipH"), flip_v: flag("flipV") })
    }

    /// Für Inhalt, dessen Koordinaten an der Stelle (x, y) beginnen.
    pub(crate) fn offset(self, x: f64, y: f64) -> Transform {
        Transform { dx: self.dx + self.sx * x, dy: self.dy + self.sy * y, ..self }
    }

    /// Die Umrechnung für den Inhalt einer Gruppe. Gedrehte Gruppen werden nicht gedreht.
    pub(crate) fn group(self, xfrm: N) -> Transform {
        let parts = (pair(xfrm, "off", "x", "y"), pair(xfrm, "ext", "cx", "cy"), pair(xfrm, "chOff", "x", "y"), pair(xfrm, "chExt", "cx", "cy"));
        let (Some(off), Some(ext), Some(from), Some(size)) = parts else { return self };
        let scale = |to: f64, of: f64| if of > 0.0 { to / of } else { 1.0 };
        let (sx, sy) = (scale(ext.0, size.0), scale(ext.1, size.1));
        Transform { sx: self.sx * sx, sy: self.sy * sy, dx: self.dx + self.sx * (off.0 - from.0 * sx), dy: self.dy + self.sy * (off.1 - from.1 * sy) }
    }
}

/// Zeichenformat; die Größe in Punkt.
#[derive(Debug, Default, Serialize, Clone)]
pub struct Font {
    pub size: Option<f64>,
    pub color: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub family: Option<String>,
}

/// `chain` sind rPr/defRPr, die wichtigste zuerst; `fallback` ist die Farbe aus der Formatvorlage der Form.
pub(crate) fn font(theme: &Theme, chain: &[N], scale: f64) -> Font {
    let value = |name: &str| chain.iter().find_map(|n| attr(*n, name));
    let flag = |name| matches!(value(name), Some("1" | "true"));
    Font {
        size: value("sz").and_then(|v| v.parse::<f64>().ok()).map(|v| v / 100.0 * scale),
        color: chain.iter().find_map(|n| child(*n, "solidFill").and_then(|f| theme.color(f))),
        bold: flag("b"),
        italic: flag("i"),
        underline: value("u").is_some_and(|u| u != "none"),
        family: chain.iter().find_map(|n| child(*n, "latin")).and_then(|n| attr(n, "typeface")).and_then(|f| theme.family(f)),
    }
}
