//! Baut aus dem Diff einer Datei einen Patch, der nur die ausgewählten Zeilen ändert.
use std::collections::HashSet;

struct Line<'a> {
    tag: u8,
    text: &'a [u8],
    /// Darunter steht „\ No newline at end of file“.
    noeol: bool,
}

/// `lines` sind Zeilennummern (ab 0) im Diff. `reverse` heißt: Der Patch wird mit `git apply -R` angewendet.
/// `None`, wenn keine dieser Zeilen eine Änderung ist, die sich einzeln anwenden lässt.
pub fn select(diff: &[u8], lines: &HashSet<usize>, reverse: bool) -> Option<Vec<u8>> {
    let all: Vec<&[u8]> = diff.strip_suffix(b"\n").unwrap_or(diff).split(|b| *b == b'\n').collect();
    let first = all.iter().position(|l| l.starts_with(b"@@ "))?;
    let header = &all[..first];

    let mut body = Vec::new();
    // Gesamtzahl der Zeilen auf der alten und neuen Seite
    let mut totals = (0, 0);
    // Um so viele Zeilen ist die Zielseite bis hierher länger als die Ausgangsseite.
    let mut delta: i64 = 0;
    let mut at = first;
    while at < all.len() {
        let start = source_start(all[at], reverse)?;
        let end = all[at + 1..].iter().position(|l| l.starts_with(b"@@ ")).map_or(all.len(), |n| at + 1 + n);
        let hunk = pick(&all[at + 1..end], at + 1, lines, reverse)?;
        at = end;
        if hunk.iter().all(|l| l.tag == b' ') {
            continue;
        }
        let old = hunk.iter().filter(|l| l.tag != b'+').count() as i64;
        let new = hunk.iter().filter(|l| l.tag != b'-').count() as i64;
        let (source, target) = if reverse { (new, old) } else { (old, new) };
        // Bei null Zeilen nennt der Kopf die Zeile davor.
        let target_start = start + i64::from(source == 0) + delta - i64::from(target == 0);
        delta += target - source;
        totals = (totals.0 + old, totals.1 + new);
        let (a, c) = if reverse { (target_start, start) } else { (start, target_start) };
        body.extend(format!("@@ -{a},{old} +{c},{new} @@\n").into_bytes());
        for l in with_newlines(hunk, reverse) {
            body.push(l.tag);
            body.extend_from_slice(l.text);
            body.push(b'\n');
            if l.noeol {
                body.extend_from_slice(b"\\ No newline at end of file\n");
            }
        }
    }
    if body.is_empty() {
        return None;
    }
    let mut patch = file_header(header, totals)?;
    patch.append(&mut body);
    Some(patch)
}

/// Erste Zeilennummer der Seite, auf die der Patch trifft: alt beim Vormerken, neu beim Zurücknehmen.
fn source_start(head: &[u8], reverse: bool) -> Option<i64> {
    let text = String::from_utf8_lossy(head);
    let range = text.split(' ').nth(if reverse { 2 } else { 1 })?;
    range.get(1..)?.split(',').next()?.parse().ok()
}

/// Nicht gewählte Änderungen fallen weg oder werden zu Kontext, je nachdem, ob die Zeile am Ziel schon steht.
fn pick<'a>(hunk: &[&'a [u8]], offset: usize, lines: &HashSet<usize>, reverse: bool) -> Option<Vec<Line<'a>>> {
    let mut out: Vec<Line> = Vec::new();
    let mut kept = false;
    for (i, raw) in hunk.iter().enumerate() {
        let (tag, text) = raw.split_first().map_or((b' ', *raw), |(t, rest)| (*t, rest));
        let tag = match tag {
            b'\\' => {
                if let Some(last) = out.last_mut().filter(|_| kept) {
                    last.noeol = true;
                }
                continue;
            }
            b' ' => Some(b' '),
            b'+' | b'-' if lines.contains(&(offset + i)) => Some(tag),
            b'+' => reverse.then_some(b' '),
            b'-' => (!reverse).then_some(b' '),
            _ => return None,
        };
        kept = tag.is_some();
        out.extend(tag.map(|tag| Line { tag, text, noeol: false }));
    }
    Some(out)
}

/// Folgt auf eine Zeile ohne Zeilenende am Ziel noch eine weitere, braucht sie dort eines.
fn with_newlines(hunk: Vec<Line>, reverse: bool) -> Vec<Line> {
    let other = if reverse { b'+' } else { b'-' };
    let last = hunk.iter().rposition(|l| l.tag != other);
    let mut out = Vec::new();
    for (i, line) in hunk.into_iter().enumerate() {
        if !line.noeol || line.tag == other || Some(i) == last {
            out.push(line);
        } else if line.tag == b' ' {
            out.push(Line { tag: b'-', text: line.text, noeol: !reverse });
            out.push(Line { tag: b'+', text: line.text, noeol: reverse });
        } else {
            out.push(Line { noeol: false, ..line });
        }
    }
    out
}

/// Anlegen und Löschen bleiben nur, wenn die fehlende Seite wirklich leer ist. Sonst ist es eine
/// gewöhnliche Änderung, und Umbenennung oder Rechtewechsel bleiben außen vor.
fn file_header(header: &[&[u8]], (old, new): (i64, i64)) -> Option<Vec<u8>> {
    let find = |prefix: &[u8]| header.iter().find_map(|l| l.strip_prefix(prefix));
    let (a, b) = (find(b"--- ")?, find(b"+++ ")?);
    if (a == b"/dev/null" && old == 0) || (b == b"/dev/null" && new == 0) {
        return Some(header.iter().flat_map(|l| [*l, b"\n"].concat()).collect());
    }
    let name = if b == b"/dev/null" { a } else { b };
    // Ungewöhnliche Namen setzt git in Anführungszeichen: "b/…"
    let quote: &[u8] = if name.starts_with(b"\"") { b"\"" } else { b"" };
    let path = name.get(quote.len() + 2..)?;
    Some([b"--- ", quote, b"a/", path, b"\n+++ ", quote, b"b/", path, b"\n"].concat())
}
