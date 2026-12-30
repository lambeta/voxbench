//! Output generation: `report.html` (fully self-contained: inline CSS, inline
//! SVG charts, small inline vanilla JS for sorting/search — no external
//! resources), `results.json` (full structured results) and `summary.csv`.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result};

use crate::align::{self, AlignedPair, AlignmentTag};
use crate::runner::BenchResults;

pub fn write_outputs(results: &BenchResults, out_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("cannot create {}", out_dir.display()))?;

    let json_path = out_dir.join("results.json");
    std::fs::write(&json_path, serde_json::to_string_pretty(results)?)
        .with_context(|| format!("cannot write {}", json_path.display()))?;

    let csv_path = out_dir.join("summary.csv");
    std::fs::write(&csv_path, summary_csv(results))
        .with_context(|| format!("cannot write {}", csv_path.display()))?;

    let html_path = out_dir.join("report.html");
    std::fs::write(&html_path, report_html(results))
        .with_context(|| format!("cannot write {}", html_path.display()))?;
    Ok(())
}

fn fmt_pct(v: f64) -> String {
    format!("{v:.2}")
}

pub fn summary_csv(r: &BenchResults) -> String {
    let mut out = String::new();
    out.push_str(
        "engine,engine_type,dataset,metric,normalizer,normalizer_numbers,lang,startup_ms,peak_rss_mb,model_bytes,repeats,wall_seconds,\
         offline_micro_error_pct,offline_macro_error_pct,offline_s_pct,offline_d_pct,offline_i_pct,offline_rtf_mean,offline_rtf_median,offline_x_realtime_mean,\
         stream_micro_error_pct,stream_macro_error_pct,stream_s_pct,stream_d_pct,stream_i_pct,stream_vs_offline_divergence_pct,commit_lag_p50_s,commit_lag_p90_s,commit_lag_mean_s,partial_mean_edit,partial_flicker_per_final_word,stream_rtf_mean,stream_rtf_median\n",
    );
    for run in &r.runs {
        let o = run.offline.clone().unwrap_or_default();
        let s = run.stream.clone().unwrap_or_default();
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{:.1},{},{},{},{:.2},{},{},{},{},{},{:.4},{:.4},{:.2},{},{},{},{},{},{},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}",
            run.engine,
            run.engine_type,
            run.dataset,
            run.metric,
            run.normalizer,
            run.normalize_numbers,
            run.lang,
            run.startup_ms,
            opt(run.peak_rss_mb),
            opt_u64(run.model_bytes),
            run.repeats,
            run.wall_seconds,
            o.micro_error_pct,
            o.macro_error_pct,
            o.s_pct,
            o.d_pct,
            o.i_pct,
            o.rtf_mean,
            o.rtf_median,
            o.x_realtime_mean,
            s.micro_error_pct,
            s.macro_error_pct,
            s.s_pct,
            s.d_pct,
            s.i_pct,
            s.vs_offline_micro_error_pct,
            s.commit_lag_p50,
            s.commit_lag_p90,
            s.commit_lag_mean,
            s.partial_mean_edit,
            s.partial_flicker_per_final_word,
            s.rtf_mean,
            s.rtf_median,
        );
    }
    out
}

fn opt(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.1}")).unwrap_or_default()
}
fn opt_u64(v: Option<u64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn report_html(r: &BenchResults) -> String {
    let mut h = String::new();
    h.push_str("<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    let _ = write!(h, "<title>voxbench — {}</title>", esc(&r.bench_name));
    h.push_str("<style>");
    h.push_str(CSS);
    h.push_str("</style></head><body>");

    // header
    h.push_str("<header><h1>voxbench</h1>");
    let _ = write!(h, "<div class=\"sub\">{}</div>", esc(&r.bench_name));
    h.push_str("<div class=\"meta\">");
    let _ = write!(h, "<span><b>Generated</b> {}</span>", esc(&r.generated_at));
    let _ = write!(h, "<span><b>OS</b> {}</span>", esc(&r.environment.os));
    let _ = write!(h, "<span><b>CPU</b> {}</span>", esc(&r.environment.cpu));
    let _ = write!(h, "<span><b>Arch</b> {}</span>", esc(&r.environment.arch));
    let _ = write!(h, "<span><b>Cores</b> {}</span>", r.environment.cores);
    let normalizers: Vec<String> = r
        .config
        .datasets
        .iter()
        .map(|d| {
            if d.normalize_numbers {
                format!("{}+num", d.normalizer)
            } else {
                d.normalizer.clone()
            }
        })
        .collect();
    let _ = write!(
        h,
        "<span><b>Normalizers</b> {}</span>",
        esc(&normalizers.join(", "))
    );
    let _ = write!(h, "<span><b>Repeats</b> {}</span>", r.config.repeats.max(1));
    h.push_str("</div>");
    h.push_str("<p class=\"note\">Scores are comparable only between runs using the same text normalizer, judge settings, and language. Commit lag and partial flicker are algorithmic metrics based on <code>t_audio</code> (audio seconds pushed), independent of machine CPU speed.</p>");
    h.push_str("</header>");

    // summary table
    h.push_str("<section><h2>Summary</h2><table id=\"summary\" class=\"sortable\"><thead><tr>");
    let headers = [
        "Engine",
        "Dataset",
        "Metric",
        "Err",
        "Micro %",
        "Macro %",
        "S %",
        "D %",
        "I %",
        "RTF",
        "x-realtime",
        "Load ms",
        "Peak RSS MB",
        "Model MB",
        "Stream %",
        "S/O div %",
        "Lag p50 s",
        "Lag p90 s",
        "Flicker/word",
    ];
    for hd in headers {
        let _ = write!(h, "<th>{hd}</th>");
    }
    h.push_str("</tr></thead><tbody>");
    for run in &r.runs {
        h.push_str("<tr>");
        let _ = write!(
            h,
            "<td>{}</td><td>{}</td><td>{}</td>",
            esc(&run.engine),
            esc(&run.dataset),
            run.metric
        );
        if run.error_utterances > 0 {
            let _ = write!(h, "<td class=\"errcount\">{}</td>", run.error_utterances);
        } else {
            h.push_str("<td>0</td>");
        }
        if let Some(o) = &run.offline {
            let _ = write!(
                h,
                "<td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{:.3}</td><td>{:.1}</td>",
                fmt_pct(o.micro_error_pct),
                fmt_pct(o.macro_error_pct),
                fmt_pct(o.s_pct),
                fmt_pct(o.d_pct),
                fmt_pct(o.i_pct),
                o.rtf_mean,
                o.x_realtime_mean
            );
        } else {
            h.push_str("<td colspan=\"7\">—</td>");
        }
        let _ = write!(h, "<td>{:.0}</td>", run.startup_ms);
        match run.peak_rss_mb {
            Some(m) => {
                let _ = write!(h, "<td>{m:.0}</td>");
            }
            None => h.push_str("<td>—</td>"),
        }
        match run.model_bytes {
            Some(b) => {
                let _ = write!(h, "<td>{:.1}</td>", b as f64 / 1_048_576.0);
            }
            None => h.push_str("<td>—</td>"),
        }
        if let Some(s) = &run.stream {
            let _ = write!(
                h,
                "<td>{}</td><td>{}</td><td>{:.2}</td><td>{:.2}</td><td>{:.3}</td>",
                fmt_pct(s.micro_error_pct),
                fmt_pct(s.vs_offline_micro_error_pct),
                s.commit_lag_p50,
                s.commit_lag_p90,
                s.partial_flicker_per_final_word
            );
        } else {
            h.push_str("<td colspan=\"5\">—</td>");
        }
        h.push_str("</tr>");
    }
    h.push_str("</tbody></table>");
    if !r.skipped_pairs.is_empty() {
        let _ = write!(
            h,
            "<p class=\"note\">{} engine × dataset pair(s) skipped by engine allowlists (not scored):",
            r.skipped_pairs.len()
        );
        for s in &r.skipped_pairs {
            let _ = write!(
                h,
                "<br>{} × {} — {}",
                esc(&s.engine),
                esc(&s.dataset),
                esc(&s.reason)
            );
        }
        h.push_str("</p>");
    }
    h.push_str("</section>");

    // charts
    h.push_str("<section><h2>Charts</h2><div class=\"charts\">");
    h.push_str(&chart_error_by_engine(r));
    h.push_str(&chart_rtf_by_engine(r));
    h.push_str(&chart_divergence(r));
    h.push_str("</div></section>");

    // per-utterance detail
    h.push_str("<section><h2>Per-utterance detail</h2>");
    h.push_str("<div class=\"legend\">");
    h.push_str("<span class=\"lg correct\">match</span>");
    h.push_str("<span class=\"lg sub\">substitution ref→hyp</span>");
    h.push_str("<span class=\"lg del\">deletion</span>");
    h.push_str("<span class=\"lg ins\">insertion</span>");
    h.push_str("</div>");
    h.push_str("<div class=\"filters\">");
    h.push_str("<label>Dataset <select id=\"fDataset\"><option value=\"\">all</option>");
    let mut datasets: Vec<&str> = r.runs.iter().map(|x| x.dataset.as_str()).collect();
    datasets.sort();
    datasets.dedup();
    for d in &datasets {
        let _ = write!(h, "<option>{}</option>", esc(d));
    }
    h.push_str("</select></label>");
    h.push_str("<label>Engine <select id=\"fEngine\"><option value=\"\">all</option>");
    let mut engines: Vec<&str> = r.runs.iter().map(|x| x.engine.as_str()).collect();
    engines.sort();
    engines.dedup();
    for e in &engines {
        let _ = write!(h, "<option>{}</option>", esc(e));
    }
    h.push_str("</select></label>");
    h.push_str(
        "<label>Search <input id=\"fText\" type=\"search\" placeholder=\"text filter\"></label>",
    );
    h.push_str("</div>");

    h.push_str("<table id=\"detail\"><thead><tr><th>ID</th><th>Engine</th><th>Dataset</th><th>Audio s</th><th>Error %</th><th>Reference → Hypothesis (aligned)</th></tr></thead><tbody>");
    for run in &r.runs {
        let cer = run.metric == "cer";
        for u in &run.utterances {
            let text_blob = format!(
                "{} {} {}",
                u.id,
                u.ref_text,
                u.hyp_text.as_deref().unwrap_or("")
            );
            let _ = write!(
                h,
                "<tr data-ds=\"{}\" data-en=\"{}\" data-text=\"{}\">",
                esc(&run.dataset),
                esc(&run.engine),
                esc(&text_blob)
            );
            let _ = write!(h, "<td>{}</td>", esc(&u.id));
            let _ = write!(
                h,
                "<td>{}</td><td>{}</td>",
                esc(&run.engine),
                esc(&run.dataset)
            );
            match &u.audio_seconds {
                Some(a) => {
                    let _ = write!(h, "<td>{a:.2}</td>");
                }
                None => h.push_str("<td>—</td>"),
            }
            if let Some(err) = &u.error {
                let _ = write!(
                    h,
                    "<td class=\"err\">error</td><td class=\"err\">{}</td>",
                    esc(err)
                );
            } else {
                let _ = write!(h, "<td>{}</td>", fmt_pct(u.error_rate_pct));
                h.push_str("<td class=\"aligned\">");
                if let (Some(hyp), Some(norm_hyp)) = (&u.hyp_text, &u.norm_hyp) {
                    let (pairs, _) = align::align_texts(&u.norm_ref, norm_hyp, cer);
                    h.push_str(&render_pairs(&pairs, &u.ref_text, hyp));
                } else if let Some(su) = &u.stream {
                    let _ = write!(
                        h,
                        "<i>(offline pass disabled; stream error {:.2}%)</i>",
                        su.error_rate_pct
                    );
                }
                h.push_str("</td>");
            }
            h.push_str("</tr>");
            // streaming expandable row
            if let Some(su) = &u.stream {
                h.push_str("<tr class=\"streamrow\" data-ds=\"");
                h.push_str(&esc(&run.dataset));
                h.push_str("\" data-en=\"");
                h.push_str(&esc(&run.engine));
                let _ = write!(h, "\" data-text=\"{}\">", esc(&text_blob));
                h.push_str("<td></td><td colspan=\"5\"><details><summary>streaming: ");
                let _ = write!(
                    h,
                    "lag p50 {:.2}s · flicker/word {:.3} · vs-offline {:.2}%</summary>",
                    su.commit_lag_p50,
                    su.partial_flicker_per_final_word,
                    su.vs_offline_error_rate_pct
                );
                let _ = write!(
                    h,
                    "<div class=\"streamtext\"><b>stream:</b> {}</div>",
                    esc(&su.text)
                );
                if let Some(norm_hyp) = &u.norm_hyp {
                    let (pairs, _) = align::align_texts(norm_hyp, &su.norm_text, cer);
                    h.push_str("<div class=\"streamtext\"><b>offline → stream diff:</b> ");
                    h.push_str(&render_pairs(
                        &pairs,
                        u.hyp_text.as_deref().unwrap_or(""),
                        &su.text,
                    ));
                    h.push_str("</div>");
                }
                h.push_str("</details></td></tr>");
            }
        }
    }
    h.push_str("</tbody></table></section>");

    h.push_str("<footer><p>voxbench ");
    h.push_str(env!("CARGO_PKG_VERSION"));
    h.push_str(" · Apache-2.0 core · engine adapters run as isolated subprocesses · scores are only comparable with identical normalizer/judge settings.</p></footer>");

    h.push_str("<script>");
    h.push_str(JS);
    h.push_str("</script></body></html>");
    h
}

/// Render aligned pairs as color-coded tokens. Falls back to raw strings if
/// normalization was identity (norm == raw anyway, so pairs align with the
/// raw text in every supported profile).
/// True when the token ends/starts with an ASCII letter or digit, i.e. it is
/// a grouped Latin run under mixed CER tokenization (two of those in a row
/// need a space between them when rendered).
fn is_latin_run(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric())
}

fn render_pairs(pairs: &[AlignedPair], ref_raw: &str, hyp_raw: &str) -> String {
    let mut h = String::new();
    h.push_str("<span class=\"refline\">");
    h.push_str(&esc(ref_raw));
    h.push_str("</span><br><span class=\"hypline\">");
    let _ = hyp_raw;
    let mut prev_latin = false;
    for p in pairs {
        let shown = match p.tag {
            AlignmentTag::Del => p.reference.as_str(),
            _ => p.hypothesis.as_str(),
        };
        if prev_latin && is_latin_run(shown) {
            h.push(' ');
        }
        match p.tag {
            AlignmentTag::Correct => {
                let _ = write!(h, "<span class=\"t correct\">{}</span>", esc(&p.hypothesis));
            }
            AlignmentTag::Sub => {
                let _ = write!(
                    h,
                    "<span class=\"t sub\" title=\"{} → {}\">{}→{}</span>",
                    esc(&p.reference),
                    esc(&p.hypothesis),
                    esc(&p.reference),
                    esc(&p.hypothesis)
                );
            }
            AlignmentTag::Del => {
                let _ = write!(h, "<span class=\"t del\">{}</span>", esc(&p.reference));
            }
            AlignmentTag::Ins => {
                let _ = write!(h, "<span class=\"t ins\">+{}</span>", esc(&p.hypothesis));
            }
        }
        prev_latin = is_latin_run(shown);
    }
    h.push_str("</span>");
    h
}

// ---------- inline SVG charts ----------

fn svg_open(width: f64, height: f64) -> String {
    format!(
        "<svg viewBox=\"0 0 {width} {height}\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\">"
    )
}

fn chart_error_by_engine(r: &BenchResults) -> String {
    let mut datasets: Vec<&str> = r.runs.iter().map(|x| x.dataset.as_str()).collect();
    datasets.sort();
    datasets.dedup();
    let mut engines: Vec<&str> = r.runs.iter().map(|x| x.engine.as_str()).collect();
    engines.sort();
    engines.dedup();
    if r.runs.iter().all(|x| x.offline.is_none()) {
        return String::new();
    }
    let maxv = r
        .runs
        .iter()
        .filter_map(|x| x.offline.as_ref())
        .map(|o| o.micro_error_pct)
        .fold(1.0f64, f64::max)
        .max(0.5);
    let row_h = 30.0;
    let label_w = 190.0;
    let chart_w = 560.0;
    // count only visible rows: pairs excluded by allowlists are skipped
    let visible_rows = datasets
        .iter()
        .map(|ds| {
            engines
                .iter()
                .filter(|en| {
                    r.runs
                        .iter()
                        .any(|x| x.dataset == **ds && x.engine == **en && x.offline.is_some())
                })
                .count()
        })
        .sum::<usize>();
    let height = 40.0
        + datasets.len() as f64 * 20.0
        + visible_rows as f64 * (row_h + 4.0)
        + datasets.len() as f64 * 14.0;
    let mut s = String::new();
    s.push_str("<div class=\"chart\"><h3>Offline error rate by engine (%)</h3>");
    let _ = write!(s, "{}", svg_open(label_w + chart_w + 80.0, height));
    let _ = write!(
        s,
        "<text x=\"0\" y=\"18\" class=\"ctitle\">offline error rate %</text>"
    );
    let mut y = 40.0;
    for ds in &datasets {
        let _ = write!(
            s,
            "<text x=\"0\" y=\"{y}\" class=\"cgroup\">{}</text>",
            esc(ds)
        );
        y += 20.0;
        for en in &engines {
            let val = r
                .runs
                .iter()
                .find(|x| x.dataset == *ds && x.engine == *en)
                .and_then(|x| x.offline.as_ref())
                .map(|o| o.micro_error_pct);
            // pairs excluded by engine allowlists are not shown at all
            let Some(v) = val else { continue };
            let w = v / maxv * chart_w;
            let txt = format!("{v:.2}");
            let color = bar_color(v, maxv);
            let _ = write!(
                s,
                "<text x=\"0\" y=\"{:.0}\" class=\"clabel\">{}</text>",
                y + row_h / 2.0 + 4.0,
                esc(en)
            );
            let _ = write!(
                s,
                "<rect x=\"{label_w}\" y=\"{y}\" width=\"{w:.1}\" height=\"{row_h}\" rx=\"3\" fill=\"{color}\"/>"
            );
            let _ = write!(
                s,
                "<text x=\"{:.1}\" y=\"{:.0}\" class=\"cval\">{}</text>",
                label_w + w + 6.0,
                y + row_h / 2.0 + 4.0,
                txt
            );
            y += row_h + 4.0;
        }
        y += 14.0;
    }
    s.push_str("</svg></div>");
    s
}

fn chart_rtf_by_engine(r: &BenchResults) -> String {
    let mut pairs: Vec<(&str, &str, f64)> = r
        .runs
        .iter()
        .filter_map(|x| {
            x.offline
                .as_ref()
                .map(|o| (x.engine.as_str(), x.dataset.as_str(), o.rtf_mean))
        })
        .collect();
    if pairs.is_empty() {
        pairs = r
            .runs
            .iter()
            .filter_map(|x| {
                x.stream
                    .as_ref()
                    .map(|o| (x.engine.as_str(), x.dataset.as_str(), o.rtf_mean))
            })
            .collect();
    }
    if pairs.is_empty() {
        return String::new();
    }
    let maxv = pairs.iter().map(|p| p.2).fold(0.01f64, f64::max);
    let row_h = 30.0;
    let label_w = 220.0;
    let chart_w = 520.0;
    let height = 40.0 + pairs.len() as f64 * (row_h + 4.0);
    let mut s = String::new();
    s.push_str("<div class=\"chart\"><h3>Decode RTF by engine (lower is faster)</h3>");
    let _ = write!(s, "{}", svg_open(label_w + chart_w + 90.0, height));
    let mut y = 40.0;
    for (en, ds, v) in &pairs {
        let w = v / maxv * chart_w;
        let _ = write!(
            s,
            "<text x=\"0\" y=\"{:.0}\" class=\"clabel\">{} · {}</text>",
            y + row_h / 2.0 + 4.0,
            esc(en),
            esc(ds)
        );
        let _ = write!(s, "<rect x=\"{label_w}\" y=\"{y}\" width=\"{w:.1}\" height=\"{row_h}\" rx=\"3\" fill=\"#4c7dd9\"/>");
        let _ = write!(
            s,
            "<text x=\"{:.1}\" y=\"{:.0}\" class=\"cval\">{v:.3} ({:.1}x)</text>",
            label_w + w + 6.0,
            y + row_h / 2.0 + 4.0,
            if *v > 0.0 { 1.0 / v } else { 0.0 }
        );
        y += row_h + 4.0;
    }
    s.push_str("</svg></div>");
    s
}

fn chart_divergence(r: &BenchResults) -> String {
    let pairs: Vec<(&str, &str, f64)> = r
        .runs
        .iter()
        .filter_map(|x| {
            x.stream.as_ref().map(|s| {
                (
                    x.engine.as_str(),
                    x.dataset.as_str(),
                    s.vs_offline_micro_error_pct,
                )
            })
        })
        .collect();
    if pairs.is_empty() {
        return String::new();
    }
    let maxv = pairs.iter().map(|p| p.2).fold(0.1f64, f64::max);
    let row_h = 30.0;
    let label_w = 220.0;
    let chart_w = 520.0;
    let height = 40.0 + pairs.len() as f64 * (row_h + 4.0);
    let mut s = String::new();
    s.push_str("<div class=\"chart\"><h3>Streaming vs Offline divergence (%)</h3>");
    let _ = write!(s, "{}", svg_open(label_w + chart_w + 90.0, height));
    let mut y = 40.0;
    for (en, ds, v) in &pairs {
        let w = v / maxv * chart_w;
        let _ = write!(
            s,
            "<text x=\"0\" y=\"{:.0}\" class=\"clabel\">{} · {}</text>",
            y + row_h / 2.0 + 4.0,
            esc(en),
            esc(ds)
        );
        // faint full-width track so a 0.00 value still reads as a bar row
        let _ = write!(s, "<rect x=\"{label_w}\" y=\"{y}\" width=\"{chart_w}\" height=\"{row_h}\" rx=\"3\" fill=\"#f0f1f4\"/>");
        let _ = write!(s, "<rect x=\"{label_w}\" y=\"{y}\" width=\"{w:.1}\" height=\"{row_h}\" rx=\"3\" fill=\"#d9964c\"/>");
        let _ = write!(
            s,
            "<text x=\"{:.1}\" y=\"{:.0}\" class=\"cval\">{v:.2}</text>",
            label_w + w.max(4.0) + 6.0,
            y + row_h / 2.0 + 4.0
        );
        y += row_h + 4.0;
    }
    s.push_str("</svg></div>");
    s
}

fn bar_color(v: f64, max: f64) -> &'static str {
    if max <= 0.0 {
        return "#3d9e5f";
    }
    let t = v / max;
    if t < 0.25 {
        "#3d9e5f"
    } else if t < 0.6 {
        "#d9964c"
    } else {
        "#c94f4f"
    }
}

const CSS: &str = r#"
:root { --bg:#f7f8fa; --card:#ffffff; --ink:#1c2330; --mut:#5b6572; --line:#e2e6ec;
        --green:#2f8f53; --amber:#b97b1e; --red:#c23b3b; --blue:#2f6fb3; }
* { box-sizing: border-box; }
body { margin:0; background:var(--bg); color:var(--ink);
       font:14px/1.5 -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif; }
header { background:linear-gradient(135deg,#1d2b45,#2c4a7c); color:#fff; padding:26px 34px; }
header h1 { margin:0; font-size:26px; letter-spacing:.5px; }
header .sub { opacity:.85; font-size:15px; margin-top:2px; }
header .meta { display:flex; flex-wrap:wrap; gap:8px 22px; margin-top:14px; font-size:12.5px; opacity:.95; }
header .meta b { font-weight:600; margin-right:5px; opacity:.75; }
header p.note { font-size:12px; color:rgba(255,255,255,.85); max-width:980px; margin:12px 0 0; opacity:1; }
header code { background:rgba(255,255,255,.18); color:#fff; }
section { background:var(--card); margin:18px auto; padding:20px 24px; max-width:1280px;
          border:1px solid var(--line); border-radius:10px; box-shadow:0 1px 2px rgba(20,30,50,.04); }
h2 { margin:0 0 14px; font-size:17px; }
h3 { margin:0 0 8px; font-size:14px; color:var(--mut); font-weight:600; }
table { border-collapse:collapse; width:100%; font-size:12.8px; }
thead th { position:sticky; top:0; background:#eef1f5; text-align:left; padding:7px 9px;
           border-bottom:2px solid var(--line); white-space:nowrap; font-weight:600; cursor:pointer; user-select:none; }
tbody td { padding:6px 9px; border-bottom:1px solid var(--line); vertical-align:top; }
tbody tr:hover { background:#f4f8fd; }
td { font-variant-numeric: tabular-nums; }
.err { color:var(--red); }
td.errcount { color:#fff; background:var(--red); border-radius:8px; font-weight:700; text-align:center; }
p.note { font-size:12px; color:var(--mut); }
.charts { display:flex; flex-wrap:wrap; gap:18px; }
.chart { flex:1 1 420px; min-width:380px; border:1px solid var(--line); border-radius:8px; padding:12px; overflow-x:auto; }
svg { width:100%; height:auto; }
.ctitle { font-size:12px; fill:var(--mut); font-weight:600; }
.cgroup { font-size:12px; fill:var(--ink); font-weight:700; }
.clabel { font-size:11.5px; fill:var(--ink); }
.cval { font-size:11.5px; fill:var(--mut); font-family:ui-monospace, SFMono-Regular, Menlo, monospace; }
.legend { display:flex; gap:14px; margin-bottom:10px; font-size:12px; }
.lg { padding:2px 8px; border-radius:4px; border:1px solid var(--line); }
.lg.correct { background:#e7f4ec; color:var(--green); }
.lg.sub { background:#fbf0dc; color:var(--amber); }
.lg.del { background:#f9e6e6; color:var(--red); text-decoration:line-through; }
.lg.ins { background:#e5eef8; color:var(--blue); text-decoration:underline; }
.filters { display:flex; gap:16px; margin-bottom:12px; font-size:13px; align-items:center; flex-wrap:wrap; }
.filters select, .filters input { padding:4px 8px; border:1px solid var(--line); border-radius:6px; font-size:13px; }
.aligned { max-width:640px; }
.refline { color:var(--mut); font-size:12px; }
.hypline { font-size:13px; }
.t { padding:0 2px; border-radius:3px; }
.t.correct { color:var(--green); }
.t.sub { background:#fbf0dc; color:var(--amber); }
.t.del { color:var(--red); text-decoration:line-through; }
.t.ins { color:var(--blue); text-decoration:underline; }
.streamrow td { background:#fbfcfe; border-bottom:1px solid var(--line); }
details summary { cursor:pointer; font-size:12.5px; color:var(--mut); }
.streamtext { margin:6px 0 2px; font-size:12.5px; }
footer { text-align:center; color:var(--mut); font-size:12px; padding:18px; }
code { background:rgba(120,140,170,.15); padding:1px 5px; border-radius:4px; }
"#;

const JS: &str = r#"
// column sorting for the summary table
document.querySelectorAll('#summary th').forEach(function(th, idx) {
  th.addEventListener('click', function() {
    var table = th.closest('table'), tbody = table.tBodies[0];
    var rows = Array.from(tbody.rows);
    var asc = th.dataset.asc !== '1';
    th.dataset.asc = asc ? '1' : '0';
    rows.sort(function(a, b) {
      var ca = a.cells[idx], cb = b.cells[idx];
      if (!ca || !cb) return 0;
      var va = ca.textContent.trim(), vb = cb.textContent.trim();
      var na = parseFloat(va), nb = parseFloat(vb);
      var cmp = (!isNaN(na) && !isNaN(nb) && va !== '' && vb !== '') ? na - nb : va.localeCompare(vb);
      return asc ? cmp : -cmp;
    });
    rows.forEach(function(r) { tbody.appendChild(r); });
  });
});
// detail table filtering
function applyFilter() {
  var ds = document.getElementById('fDataset').value;
  var en = document.getElementById('fEngine').value;
  var tx = document.getElementById('fText').value.toLowerCase();
  document.querySelectorAll('#detail tbody tr').forEach(function(tr) {
    var ok = (!ds || tr.dataset.ds === ds) && (!en || tr.dataset.en === en)
      && (!tx || (tr.dataset.text || '').toLowerCase().indexOf(tx) !== -1);
    tr.style.display = ok ? '' : 'none';
  });
}
['fDataset','fEngine','fText'].forEach(function(id) {
  var el = document.getElementById(id);
  if (el) el.addEventListener('input', applyFilter);
});
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::{align_texts, AlignmentTag};

    #[test]
    fn cer_sub_renders_as_one_token_pair() {
        let (pairs, counts) = align_texts("telegram的语音识别", "philigram的语音识别", true);
        assert_eq!((counts.substitutions, counts.n_ref), (1, 6));
        let html = render_pairs(&pairs, "Telegram 的语音识别", "Philigram 的语音识别");
        assert!(
            html.contains("telegram→philigram"),
            "single substitution token: {html}"
        );
        // no scattered single letters
        assert!(!html.contains("t→p"));
        // CJK chars render individually, latin run as one token
        assert!(html.contains(">的</span>"));
    }

    #[test]
    fn latin_runs_get_spaces_between_them() {
        // en text under cer groups words; rendering must keep them separated
        let (pairs, _) = align_texts("hello world", "hello brave world", true);
        let html = render_pairs(&pairs, "hello world", "hello brave world");
        assert!(html.contains(">hello</span> <span"));
        assert!(html.contains(">world</span>"));
    }

    #[test]
    fn errcount_cell_only_when_errors() {
        // summary row HTML is covered end-to-end by the mock smoke run; here
        // check the CSS class is emitted for errored runs via report_html
        let results = crate::runner::BenchResults {
            tool: "voxbench".into(),
            tool_version: "0".into(),
            bench_name: "t".into(),
            generated_at: String::new(),
            environment: crate::runner::EnvInfo {
                os: "t".into(),
                arch: "x".into(),
                cpu: "c".into(),
                cores: 1,
            },
            config: crate::config::BenchConfig {
                name: "t".into(),
                threads: 1,
                repeats: 1,
                modes: crate::config::Modes::default(),
                engines: vec![],
                datasets: vec![],
            },
            runs: vec![crate::runner::RunResult {
                engine: "e".into(),
                engine_type: "mock".into(),
                dataset: "d".into(),
                metric: "wer".into(),
                normalizer: "basic_en".into(),
                normalize_numbers: false,
                lang: "en".into(),
                startup_ms: 0.0,
                peak_rss_mb: None,
                model_bytes: None,
                repeats: 1,
                wall_seconds: 0.0,
                error_utterances: 2,
                offline: None,
                stream: None,
                utterances: vec![],
            }],
            skipped_pairs: vec![crate::runner::SkippedPair {
                engine: "e2".into(),
                dataset: "d2".into(),
                reason: "lang".into(),
            }],
        };
        let html = report_html(&results);
        assert!(html.contains("errcount"));
        assert!(html.contains("skipped by engine allowlists"));
    }

    #[test]
    fn chart_labels_two_decimals_and_skip_missing() {
        // a run missing for one engine is simply absent from the chart
        let results = crate::runner::BenchResults {
            tool: "voxbench".into(),
            tool_version: "0".into(),
            bench_name: "t".into(),
            generated_at: String::new(),
            environment: crate::runner::EnvInfo {
                os: "t".into(),
                arch: "x".into(),
                cpu: "c".into(),
                cores: 1,
            },
            config: crate::config::BenchConfig {
                name: "t".into(),
                threads: 1,
                repeats: 1,
                modes: crate::config::Modes::default(),
                engines: vec![],
                datasets: vec![],
            },
            runs: vec![crate::runner::RunResult {
                engine: "only".into(),
                engine_type: "mock".into(),
                dataset: "ds".into(),
                metric: "wer".into(),
                normalizer: "basic_en".into(),
                normalize_numbers: false,
                lang: "en".into(),
                startup_ms: 0.0,
                peak_rss_mb: None,
                model_bytes: None,
                repeats: 1,
                wall_seconds: 0.0,
                error_utterances: 0,
                offline: Some(crate::runner::ModeAgg {
                    micro_error_pct: 11.27,
                    rtf_mean: 0.5,
                    ..Default::default()
                }),
                stream: Some(crate::runner::StreamAgg {
                    vs_offline_micro_error_pct: 0.0,
                    rtf_mean: 0.5,
                    ..Default::default()
                }),
                utterances: vec![],
            }],
            skipped_pairs: vec![],
        };
        let html = report_html(&results);
        // two-decimal label, not a rounded integer
        assert!(html.contains("11.27"), "chart label keeps decimals");
        assert!(!html.contains(">11<"));
        // zero divergence still renders a track
        assert!(html.contains("#f0f1f4"), "zero-value track present");
    }
}
