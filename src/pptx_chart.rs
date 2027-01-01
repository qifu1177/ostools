//! Diagramme der PowerPoint-Vorschau: die in der Datei zwischengespeicherten Werte. Gezeichnet wird in ui/pptxchart.js.
use crate::docx::{self, attr, child, is};
use crate::pptx_style::{num, path, Paint, Theme, N};
use serde::Serialize;

const MAX_SERIES: usize = 50;
const MAX_POINTS: usize = 2000;

#[derive(Debug, Serialize)]
pub struct Chart {
    pub title: Option<String>,
    pub legend: bool,
    /// Liegende Balken.
    pub horizontal: bool,
    /// Die Rubriken laufen von hinten nach vorn.
    pub reversed: bool,
    /// clustered, stacked oder percentStacked.
    pub grouping: String,
    /// Loch des Rings als Anteil; 0 beim Kreis.
    pub hole: f64,
    pub categories: Vec<String>,
    /// Die Rubriken sind Excel-Datumszahlen.
    pub dates: bool,
    pub series: Vec<Series>,
    /// Schriftfarbe des Designs.
    pub color: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Series {
    /// bar, line, area, pie oder scatter.
    pub kind: &'static str,
    pub name: String,
    pub values: Vec<Option<f64>>,
    /// Nur bei Punktdiagrammen.
    pub x: Vec<Option<f64>>,
    pub color: String,
    /// Abweichende Farben einzelner Punkte; beim Kreis die aller Stücke.
    pub colors: Vec<Option<String>>,
}

/// Die zwischengespeicherten Punkte unter c:cat, c:val usw., nach ihrer Nummer.
fn points<'a>(source: Option<N<'a>>) -> Vec<Option<&'a str>> {
    let mut out = Vec::new();
    for pt in source.into_iter().flat_map(|s| s.descendants()).filter(|n| is(*n, "pt")) {
        let Some(at) = attr(pt, "idx").and_then(|v| v.parse::<usize>().ok()).filter(|i| *i < MAX_POINTS) else { continue };
        if out.len() <= at {
            out.resize(at + 1, None);
        }
        out[at] = child(pt, "v").and_then(|v| v.text());
    }
    out
}

fn numbers(source: Option<N>) -> Vec<Option<f64>> {
    points(source).into_iter().map(|v| v?.parse().ok().filter(|v: &f64| v.is_finite())).collect()
}

fn setting<'a>(node: N<'a>, name: &str) -> Option<&'a str> {
    child(node, name).and_then(|n| attr(n, "val"))
}

/// Füllfarbe, bei Linien die Linienfarbe.
fn color(theme: &Theme, node: N, line: bool) -> Option<String> {
    let props = child(node, "spPr")?;
    let props = if line { child(props, "ln")? } else { props };
    match theme.fill(props)?? {
        Paint::Css(css) => Some(css),
        Paint::Blip(_) => None,
    }
}

fn accent(theme: &Theme, index: usize) -> String {
    const FALLBACK: [&str; 6] = ["#4472c4", "#ed7d31", "#a5a5a5", "#ffc000", "#5b9bd5", "#70ad47"];
    theme.tinted(&format!("accent{}", index % 6 + 1), 1.0).unwrap_or_else(|| FALLBACK[index % 6].into())
}

/// None, wenn die Art nicht gezeichnet werden kann oder keine Werte gespeichert sind.
pub(crate) fn read(theme: &Theme, source: &str) -> Option<Chart> {
    let doc = docx::parse(source).ok()?;
    let chart = child(doc.root_element(), "chart")?;
    let area = child(chart, "plotArea")?;
    let mut out = Chart {
        title: None,
        legend: child(chart, "legend").is_some(),
        horizontal: false,
        reversed: path(area, &["catAx", "scaling"]).and_then(|s| setting(s, "orientation")) == Some("maxMin"),
        grouping: "clustered".into(),
        hole: 0.0,
        categories: Vec::new(),
        dates: false,
        series: Vec::new(),
        color: theme.tinted("tx1", 1.0),
    };
    for plot in area.children().filter(|n| n.tag_name().name().ends_with("Chart")) {
        let kind = match plot.tag_name().name() {
            "barChart" | "bar3DChart" => "bar",
            "lineChart" | "line3DChart" => "line",
            "areaChart" | "area3DChart" => "area",
            "pieChart" | "pie3DChart" | "doughnutChart" => "pie",
            "scatterChart" => "scatter",
            // Lieber nichts zeigen als ein unvollständiges Diagramm.
            _ => return None,
        };
        out.horizontal |= setting(plot, "barDir") == Some("bar");
        if let Some(grouping @ ("stacked" | "percentStacked")) = setting(plot, "grouping") {
            out.grouping = grouping.into();
        }
        if plot.tag_name().name() == "doughnutChart" {
            out.hole = child(plot, "holeSize").and_then(|n| num(n, "val")).map_or(0.5, |v| (v / 100.0).clamp(0.1, 0.9));
        }
        for ser in plot.children().filter(|n| is(*n, "ser")) {
            if out.series.len() >= MAX_SERIES {
                break;
            }
            let values = numbers(child(ser, if kind == "scatter" { "yVal" } else { "val" }));
            let categories = child(ser, "cat");
            if out.categories.is_empty() {
                out.categories = points(categories).into_iter().map(|v| v.unwrap_or_default().to_owned()).collect();
                let format = categories.and_then(|c| c.descendants().find(|n| is(*n, "formatCode"))).and_then(|n| n.text());
                out.dates = format.is_some_and(|f| f.contains("yy") || f.contains("mmm") || f.contains("d/"));
            }
            let index = out.series.len();
            let line = matches!(kind, "line" | "scatter");
            let own = color(theme, ser, line).unwrap_or_else(|| accent(theme, index));
            let mut colors: Vec<Option<String>> = if kind == "pie" { (0..values.len()).map(|i| Some(accent(theme, i))).collect() } else { Vec::new() };
            for point in ser.children().filter(|n| is(*n, "dPt")) {
                let Some(at) = setting(point, "idx").and_then(|v| v.parse::<usize>().ok()).filter(|i| *i < values.len()) else { continue };
                if let Some(c) = color(theme, point, false) {
                    if colors.len() <= at {
                        colors.resize(at + 1, None);
                    }
                    colors[at] = Some(c);
                }
            }
            let name = points(child(ser, "tx")).into_iter().flatten().next().map(str::to_owned);
            let name = name.or_else(|| path(ser, &["tx", "v"]).and_then(|v| v.text()).map(str::to_owned)).unwrap_or_default();
            out.series.push(Series { kind, name, values, x: numbers(child(ser, "xVal")), color: own, colors });
        }
    }
    if out.series.iter().all(|s| s.values.is_empty()) {
        return None;
    }
    if setting(chart, "autoTitleDeleted") != Some("1") {
        if let Some(title) = child(chart, "title") {
            let text: String = title.descendants().filter(|n| is(*n, "t")).filter_map(|n| n.text()).collect();
            // Ein Titel ohne eigenen Text zeigt bei genau einer Reihe deren Namen.
            let single = (out.series.len() == 1).then(|| out.series[0].name.clone());
            out.title = Some(text).filter(|t| !t.is_empty()).or(single).filter(|t| !t.is_empty());
        }
    }
    Some(out)
}
