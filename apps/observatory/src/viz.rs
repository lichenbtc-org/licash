//! The pictures of the pages, as HTML and SVG that need no script: a meter
//! (a bar cut in parts), an uptime strip, a row of status dots, a small
//! line of a value over time, and a chart of several. Each part carries a
//! `title` and each picture its words beside it, so that none is the only
//! way to read a value.

use std::fmt::Write as _;

use crate::{format::esc, view::Bucket};

/// A part of a [`meter`]: its style class, its share of the full bar (0 to
/// 1) and what it says when hovered.
pub struct Part<'a> {
    pub class: &'a str,
    pub share: f64,
    pub title: String,
}

/// A bar cut in `parts`, laid end to end from the left. Shares beyond what
/// fits are cut, and one too small to see is still drawn as a sliver, so
/// that a value never looks like none.
pub fn meter(parts: &[Part]) -> String {
    let mut left = 1.0_f64;
    let mut out = String::from("<span class=\"meter\" aria-hidden=\"true\">");
    for part in parts {
        let share = part.share.clamp(0.0, left);
        if share <= 0.0 {
            continue;
        }
        left -= share;
        let _ = write!(
            out,
            "<i class=\"{}\" style=\"width:{:.2}%\" title=\"{}\"></i>",
            part.class,
            (share * 100.0).max(0.8),
            esc(&part.title)
        );
    }
    out.push_str("</span>");
    out
}

/// A one-part meter of `share` of the full bar.
pub fn bar(class: &str, share: f64, title: &str) -> String {
    meter(&[Part {
        class,
        share,
        title: title.to_owned(),
    }])
}

/// What a bucket of probes says, as a class and in words.
fn said(bucket: &Bucket) -> (&'static str, String) {
    match (bucket.ok, bucket.total) {
        (_, 0) => ("none", "not probed".to_owned()),
        (ok, total) if ok == total => ("ok", format!("{ok} of {total} answered")),
        (0, total) => ("bad", format!("none of {total} answered")),
        (ok, total) => ("some", format!("{ok} of {total} answered")),
    }
}

/// A service's probes over the range as a strip of cells, each green if all
/// its probes answered, amber if some, red if none, and grey if none was
/// made.
pub fn strip(chart: &[Bucket], label: &str) -> String {
    const CELL: f64 = 4.0;
    const GAP: f64 = 1.0;
    let n = chart.len().max(1) as f64;
    let width = n * (CELL + GAP) - GAP;
    let mut out = format!(
        "<svg class=\"strip\" viewBox=\"0 0 {width} 16\" preserveAspectRatio=\"none\" \
         role=\"img\" aria-label=\"{}\">",
        esc(label)
    );
    for (i, bucket) in chart.iter().enumerate() {
        let (class, said) = said(bucket);
        let _ = write!(
            out,
            "<rect class=\"{class}\" x=\"{}\" y=\"0\" width=\"{CELL}\" height=\"16\" rx=\"1.5\">\
             <title>{said}</title></rect>",
            i as f64 * (CELL + GAP)
        );
    }
    out.push_str("</svg>");
    out
}

/// A line through `values`, each at its index's place across `width`,
/// broken where a value is none: an SVG path's data, and the points alone
/// (no value either side), which a path would not show, apart.
fn path(
    values: &[Option<f64>],
    x: impl Fn(usize) -> f64,
    y: impl Fn(f64) -> f64,
) -> (String, Vec<(f64, f64)>) {
    let mut d = String::new();
    let mut lone = Vec::new();
    for (i, value) in values.iter().enumerate() {
        let Some(v) = value else { continue };
        let before = i > 0 && values[i - 1].is_some();
        let after = values.get(i + 1).is_some_and(Option::is_some);
        let _ = write!(
            d,
            "{}{:.1} {:.1} ",
            if before { "L" } else { "M" },
            x(i),
            y(*v)
        );
        if !before && !after {
            lone.push((x(i), y(*v)));
        }
    }
    (d.trim_end().to_owned(), lone)
}

/// The highest of `values`, or 1 if none is above 0.
fn top(values: impl Iterator<Item = f64>) -> f64 {
    let top = values.fold(0.0_f64, f64::max);
    if top > 0.0 {
        top
    } else {
        1.0
    }
}

/// A small line of how `values` went, from 0 at its foot: none where a
/// value is none, its last value dotted. Said in words beside it.
pub fn spark(values: &[Option<f64>], class: &str, label: &str) -> String {
    const W: f64 = 120.0;
    const H: f64 = 28.0;
    if values.iter().all(Option::is_none) {
        return String::new();
    }
    let n = values.len().max(1) as f64;
    let max = top(values.iter().flatten().copied());
    let x = |i: usize| (i as f64 + 0.5) * W / n;
    let y = |v: f64| H - 2.0 - (v / max) * (H - 4.0);
    let (d, lone) = path(values, x, y);
    let mut out = format!(
        "<svg class=\"spark {class}\" viewBox=\"0 0 {W} {H}\" preserveAspectRatio=\"none\" \
         role=\"img\" aria-label=\"{}\"><path d=\"{d}\"/>",
        esc(label)
    );
    let last = values.iter().rposition(Option::is_some);
    let dots = lone
        .into_iter()
        .chain(last.map(|i| (x(i), y(values[i].unwrap_or(0.0)))));
    for (cx, cy) in dots {
        let _ = write!(out, "<circle cx=\"{cx:.1}\" cy=\"{cy:.1}\" r=\"2\"/>");
    }
    out.push_str("</svg>");
    out
}

/// A series of a [`lines`] chart: its name, its color's class (`c1` to
/// `c6`), and a value for each bucket, none where nothing is known.
pub struct Series {
    pub label: String,
    pub class: &'static str,
    pub values: Vec<Option<f64>>,
}

/// A chart of `series` over the buckets of a range, from 0, each a line
/// (and its area if `fill`) broken where nothing is known. Each bucket says
/// in words what it holds (`tips`) when hovered, as the script shows it,
/// or the browser without it; `axis` says a value as the scale does.
pub fn lines(
    series: &[Series],
    tips: &[String],
    label: &str,
    fill: bool,
    axis: impl Fn(f64) -> String,
) -> String {
    const W: f64 = 720.0;
    const H: f64 = 160.0;
    let n = tips.len().max(1);
    let step = W / n as f64;
    let max = top(series
        .iter()
        .flat_map(|s| s.values.iter().flatten().copied()))
        * 1.08;
    let x = |i: usize| (i as f64 + 0.5) * step;
    let y = |v: f64| H - 1.0 - (v / max) * (H - 8.0);
    let mut out = format!(
        "<figure class=\"chart lines\"><div class=\"plot\"><span class=\"tick top\">{}</span>\
         <span class=\"tick mid\">{}</span><span class=\"tick foot\">0</span>\
         <svg viewBox=\"0 0 {W} {H}\" preserveAspectRatio=\"none\" role=\"img\" aria-label=\"{}\">",
        esc(&axis(max)),
        esc(&axis(max / 2.0)),
        esc(label)
    );
    for share in [0.5, 1.0] {
        let gy = y(max * share);
        let _ = write!(
            out,
            "<line class=\"grid\" x1=\"0\" x2=\"{W}\" y1=\"{gy:.1}\" y2=\"{gy:.1}\"/>"
        );
    }
    for s in series {
        let (d, lone) = path(&s.values, x, y);
        if d.is_empty() {
            continue;
        }
        if fill {
            // Each run of known values closed down to the foot.
            for run in d.split('M').filter(|r| !r.trim().is_empty()) {
                let points: Vec<&str> = run.split('L').map(str::trim).collect();
                let (Some(first), Some(last)) = (points.first(), points.last()) else {
                    continue;
                };
                let x0 = first.split(' ').next().unwrap_or("0");
                let x1 = last.split(' ').next().unwrap_or("0");
                let _ = write!(
                    out,
                    "<path class=\"area {}\" d=\"M{x0} {H} L{} L{x1} {H} Z\"/>",
                    s.class,
                    points.join(" L")
                );
            }
        }
        let _ = write!(out, "<path class=\"line {}\" d=\"{d}\"/>", s.class);
        for (cx, cy) in lone {
            let _ = write!(
                out,
                "<circle class=\"{}\" cx=\"{cx:.1}\" cy=\"{cy:.1}\" r=\"3\"/>",
                s.class
            );
        }
    }
    let _ = write!(
        out,
        "<line class=\"cross\" x1=\"0\" x2=\"0\" y1=\"0\" y2=\"{H}\"/>"
    );
    for (i, tip) in tips.iter().enumerate() {
        let _ = write!(
            out,
            "<rect class=\"hit\" x=\"{:.1}\" y=\"0\" width=\"{step:.1}\" height=\"{H}\">\
             <title>{}</title></rect>",
            i as f64 * step,
            esc(tip)
        );
    }
    out.push_str("</svg></div><ul class=\"legend\">");
    for s in series {
        let now = s.values.last().copied().flatten();
        let _ = write!(
            out,
            "<li><i class=\"key {}\"></i> {} <b>{}</b></li>",
            s.class,
            esc(&s.label),
            now.map_or_else(|| "–".to_owned(), |v| esc(&axis(v)))
        );
    }
    out.push_str("</ul></figure>");
    out
}

/// One dot for each of `states`: up, down, or not probed lately.
pub fn dots(states: &[Option<bool>]) -> String {
    let mut out = String::from("<span class=\"dots\" aria-hidden=\"true\">");
    for state in states {
        let class = match state {
            Some(true) => "ok",
            Some(false) => "bad",
            None => "idle",
        };
        let _ = write!(out, "<i class=\"{class}\"></i>");
    }
    out.push_str("</span>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(ok: u32, total: u32) -> Bucket {
        Bucket {
            at: 0,
            ok,
            total,
            rtt: None,
        }
    }

    #[test]
    fn a_meter_never_overflows_and_never_hides_a_small_part() {
        let html = meter(&[
            Part {
                class: "a",
                share: 0.7,
                title: "seventy".into(),
            },
            Part {
                class: "b",
                share: 0.7,
                title: "cut".into(),
            },
            Part {
                class: "c",
                share: 0.0,
                title: "none".into(),
            },
        ]);
        assert!(html.contains("width:70.00%"), "{html}");
        assert!(
            html.contains("width:30.00%"),
            "the second is cut to what is left"
        );
        assert!(!html.contains("class=\"c\""), "an empty part is not drawn");
        let tiny = bar("a", 0.0001, "tiny");
        assert!(tiny.contains("width:0.80%"), "{tiny}");
    }

    #[test]
    fn a_strip_has_a_cell_for_each_bucket_in_words() {
        let html = strip(
            &[bucket(3, 3), bucket(1, 3), bucket(0, 3), bucket(0, 0)],
            "x",
        );
        for class in ["ok", "some", "bad", "none"] {
            assert!(html.contains(&format!("class=\"{class}\"")), "{class}");
        }
        assert!(html.contains("1 of 3 answered") && html.contains("not probed"));
        assert_eq!(html.matches("<rect").count(), 4);
    }

    #[test]
    fn a_line_is_broken_where_nothing_is_known_and_a_lone_point_shown() {
        let values = [Some(1.0), Some(2.0), None, Some(2.0), None, None];
        let (d, lone) = path(&values, |i| i as f64, |v| v);
        assert_eq!(d, "M0.0 1.0 L1.0 2.0 M3.0 2.0");
        assert_eq!(lone, [(3.0, 2.0)]);
        assert_eq!(
            spark(&[None, None], "a", "x"),
            "",
            "nothing known, nothing drawn"
        );
        let html = spark(&values, "a", "fee");
        assert!(html.contains("<circle"), "{html}");
    }

    #[test]
    fn a_chart_says_each_bucket_and_each_series_now() {
        let series = [
            Series {
                label: "Into hubs".into(),
                class: "c1",
                values: vec![None, Some(10.0), Some(20.0)],
            },
            Series {
                label: "Lending".into(),
                class: "c2",
                values: vec![Some(5.0), None, None],
            },
        ];
        let tips: Vec<String> = (0..3).map(|i| format!("tip {i}")).collect();
        let html = lines(&series, &tips, "liquidity", true, |v| format!("{v:.0} sat"));
        assert_eq!(html.matches("class=\"hit\"").count(), 3);
        assert!(html.contains("<title>tip 2</title>"));
        assert!(html.contains("Into hubs <b>20 sat</b>"), "{html}");
        assert!(html.contains("Lending <b>–</b>"), "unknown now, not none");
        assert_eq!(html.matches("class=\"area c1\"").count(), 1);
    }

    #[test]
    fn dots_show_each_state() {
        let html = dots(&[Some(true), Some(false), None]);
        assert_eq!(html.matches("<i ").count(), 3);
        assert!(html.contains("class=\"bad\""));
    }
}
