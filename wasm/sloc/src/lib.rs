//! `sloc` — a github-metrics (mjun0812/github-metrics) WASM plugin that shows
//! lines of code per repository from sloc.xyz, and their total for the
//! organization.
//!
//! Zero keys: sloc.xyz serves public badge SVGs
//! (`sloc.xyz/github/<owner>/<repo>?category=…`) with no token; see the `abi`
//! crate for the plugin ABI and the host-gated HTTP.
//!
//! sloc.xyz rounds its badge values ("153k"), so every count here is
//! approximate, and the organization total doubly so; the section says as
//! much.
//!
//! Inputs:
//! - `plugin_sloc: yes` enables it.
//! - `plugin_sloc_org`: the GitHub owner (defaults to the envelope's user
//!   login).
//! - `plugin_sloc_repos`: comma-separated repository names to count.

use abi::{answer, escape_markdown, escape_xml, fetch, group_digits, input};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Repositories counted, at three badges each.
const MAX_REPOS: usize = 12;

/// Stacked-bar segment colors: code, comments, blanks.
const SEGMENT_COLORS: [&str; 3] = ["#4c71f2", "#8250df", "#d0d7de"];

#[no_mangle]
pub extern "C" fn manifest() -> i64 {
    answer(&json!({
        "description": "Lines of code per repository from sloc.xyz's keyless public badges",
        "hosts": ["sloc.xyz"],
    }))
}

/// # Safety
/// Called by the host per the plugin ABI.
#[no_mangle]
pub unsafe extern "C" fn build(ptr: i32, len: i32) -> i64 {
    let request: Value = match serde_json::from_slice(input(ptr, len)) {
        Ok(value) => value,
        Err(error) => return answer(&json!({ "error": format!("sloc: bad input: {error}") })),
    };

    let org = abi::org_input(&request, "plugin_sloc_org");
    if org.is_empty() {
        return answer(&json!({ "error": "sloc: no organization (set plugin_sloc_org)" }));
    }
    let repos: Vec<String> = request["inputs"]["plugin_sloc_repos"]
        .as_str()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .take(MAX_REPOS)
        .map(str::to_string)
        .collect();
    if repos.is_empty() {
        return answer(&json!({ "error": "sloc: no repositories (set plugin_sloc_repos)" }));
    }

    match count_repos(&org, &repos) {
        Ok(counts) => answer(&json!({ "result": { "org": org, "repos": counts } })),
        Err(error) => answer(&json!({ "error": format!("sloc: {error}") })),
    }
}

abi::export_renderers!("sloc", SlocResult, svg_section, markdown_section);

/// One repository's (approximate) line counts.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Counts {
    name: String,
    code: u64,
    comments: u64,
    blanks: u64,
}

impl Counts {
    fn total(&self) -> u64 {
        self.code + self.comments + self.blanks
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SlocResult {
    org: String,
    repos: Vec<Counts>,
}

/// "153k" → 153000, "1.2m" → 1200000, "999" → 999. sloc.xyz abbreviates, so
/// the result is approximate.
fn parse_abbrev(text: &str) -> Option<u64> {
    let cleaned = text.trim().replace(',', "").to_lowercase();
    let (digits, factor) = match cleaned.strip_suffix(['k', 'm', 'b']) {
        Some(rest) if cleaned.ends_with('k') => (rest, 1_000.0),
        Some(rest) if cleaned.ends_with('m') => (rest, 1_000_000.0),
        Some(rest) => (rest, 1_000_000_000.0),
        None => (cleaned.as_str(), 1.0),
    };
    let value: f64 = digits.trim().parse().ok()?;
    (value >= 0.0).then_some((value * factor).round() as u64)
}

/// Pulls the value out of a sloc.xyz badge: the last `<text>` element's
/// content ("153k").
fn badge_value(svg: &str) -> Option<u64> {
    let mut last = None;
    let mut rest = svg;
    while let Some(start) = rest.find("<text") {
        let after = &rest[start..];
        let open_end = after.find('>')?;
        let close = after.find("</text>")?;
        if open_end < close {
            last = Some(after[open_end + 1..close].trim());
        }
        rest = &after[close + 7..];
    }
    parse_abbrev(last?)
}

fn count_repos(org: &str, repos: &[String]) -> Result<Vec<Counts>, String> {
    let mut counts = Vec::new();
    let mut errors = Vec::new();
    for name in repos {
        let mut values = [None; 3];
        for (category, slot) in [("code", 0), ("comments", 1), ("blanks", 2)] {
            let url = format!("https://sloc.xyz/github/{org}/{name}?category={category}");
            match fetch(&url, "image/svg+xml") {
                Ok((status, body)) if (200..300).contains(&status) => {
                    match badge_value(&body) {
                        Some(value) => values[slot] = Some(value),
                        None => errors.push(format!("{name}: no value in {category} badge")),
                    }
                }
                Ok((status, _)) => errors.push(format!("{name}: sloc.xyz answered {status}")),
                Err(error) => errors.push(format!("{name}: {error}")),
            }
        }
        // All three categories or nothing: one failed badge would otherwise
        // show as a true zero and corrupt the totals.
        if let [Some(code), Some(comments), Some(blanks)] = values {
            counts.push(Counts { name: name.clone(), code, comments, blanks });
        }
    }
    if counts.is_empty() {
        return Err(errors.first().cloned().unwrap_or_else(|| "no badge parsed".into()));
    }
    counts.sort_by(|a, b| b.total().cmp(&a.total()).then(a.name.cmp(&b.name)));

    Ok(counts)
}

/// "153,000"; sloc.xyz rounds, which the section's footer says once.
fn count(value: u64) -> String {
    group_digits(value as f64)
}

fn svg_section(result: &SlocResult) -> (String, i64) {
    let mut out = String::new();
    let mut y: i64 = 14;

    if result.repos.is_empty() {
        out.push_str(&format!(
            "<text x=\"0\" y=\"{y}\" font-size=\"12\" fill=\"#999999\">No line counts from sloc.xyz</text>"
        ));
        return (out, y + 8);
    }

    let peak = result.repos.iter().map(Counts::total).max().unwrap_or(1).max(1);

    // One stacked bar per repository: code, comments, blanks.
    for repo in &result.repos {
        out.push_str(&format!(
            "<text x=\"0\" y=\"{y}\" font-size=\"12\" fill=\"#555555\">{}</text>",
            escape_xml(&repo.name)
        ));
        let mut x = 110.0;
        for (index, value) in [repo.code, repo.comments, repo.blanks].into_iter().enumerate() {
            let width = value as f64 / peak as f64 * 250.0;
            if width >= 0.5 {
                out.push_str(&format!(
                    "<rect x=\"{x:.1}\" y=\"{}\" width=\"{width:.1}\" height=\"8\" fill=\"{}\"/>",
                    y - 8,
                    SEGMENT_COLORS[index]
                ));
            }
            x += width;
        }
        out.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{y}\" font-size=\"12\" fill=\"#777777\">{}</text>",
            x + 6.0,
            count(repo.total())
        ));
        y += 20;
    }

    // The organization total, and what the segments mean.
    let total: u64 = result.repos.iter().map(Counts::total).sum();
    let code: u64 = result.repos.iter().map(|repo| repo.code).sum();
    y += 6;
    out.push_str(&format!(
        "<text x=\"0\" y=\"{y}\" font-size=\"12\" fill=\"#555555\">All: {} lines, {} code</text>",
        count(total),
        count(code)
    ));
    y += 18;
    let mut x = 0.0;
    for (index, label) in ["code", "comments", "blanks"].into_iter().enumerate() {
        out.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{}\" width=\"8\" height=\"8\" fill=\"{}\"/>",
            y - 8,
            SEGMENT_COLORS[index]
        ));
        out.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{y}\" font-size=\"10\" fill=\"#999999\">{label}</text>",
            x + 12.0
        ));
        x += 80.0;
    }

    (out, y)
}

fn markdown_section(result: &SlocResult) -> String {
    let mut lines = vec!["### Lines of code".to_string(), String::new()];

    if result.repos.is_empty() {
        lines.push("_No line counts from sloc.xyz._".to_string());
        return lines.join("\n");
    }

    lines.push("| Repository | Code | Comments | Blank | Total |".to_string());
    lines.push("|---|--:|--:|--:|--:|".to_string());
    for repo in &result.repos {
        lines.push(format!(
            "| [{}](https://github.com/{}/{}) | {} | {} | {} | {} |",
            escape_markdown(&repo.name),
            result.org,
            repo.name,
            count(repo.code),
            count(repo.comments),
            count(repo.blanks),
            count(repo.total()),
        ));
    }
    let total = Counts {
        name: String::new(),
        code: result.repos.iter().map(|repo| repo.code).sum(),
        comments: result.repos.iter().map(|repo| repo.comments).sum(),
        blanks: result.repos.iter().map(|repo| repo.blanks).sum(),
    };
    lines.push(format!(
        "| **All** | **{}** | **{}** | **{}** | **{}** |",
        count(total.code),
        count(total.comments),
        count(total.blanks),
        count(total.total()),
    ));
    lines.push(String::new());
    lines.push(
        "_Counts from [sloc.xyz](https://sloc.xyz/) badges, which round, so every figure is \
        approximate._"
            .to_string(),
    );

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SlocResult {
        SlocResult {
            org: "edge-toolkit".into(),
            repos: vec![
                Counts { name: "core".into(), code: 153_000, comments: 22_000, blanks: 16_000 },
                Counts { name: "docs".into(), code: 1_800, comments: 200, blanks: 200 },
            ],
        }
    }

    #[test]
    fn parses_abbreviated_values() {
        assert_eq!(parse_abbrev("153k"), Some(153_000));
        assert_eq!(parse_abbrev("2.2k"), Some(2_200));
        assert_eq!(parse_abbrev("1.2m"), Some(1_200_000));
        assert_eq!(parse_abbrev("999"), Some(999));
        assert_eq!(parse_abbrev("Total lines"), None);
    }

    #[test]
    fn reads_a_badge_value() {
        let badge = r##"<svg><g><text x="1" y="2">Code lines</text>
            <text x="1" y="3">Code lines</text><text x="8" y="2">153k</text>
            <text x="8" y="3">153k</text></g></svg>"##;
        assert_eq!(badge_value(badge), Some(153_000));
        assert_eq!(badge_value("<svg></svg>"), None);
    }

    #[test]
    fn markdown_has_rows_totals_and_the_caveat() {
        let markdown = markdown_section(&sample());
        assert!(markdown.starts_with("### Lines of code"), "{markdown}");
        let row = "| [core](https://github.com/edge-toolkit/core) \
                    | 153,000 | 22,000 | 16,000 | 191,000 |";
        assert!(markdown.contains(row), "{markdown}");
        assert!(markdown.contains("| **All** | **154,800** |"), "{markdown}");
        assert!(markdown.contains("approximate"), "{markdown}");
        assert!(!markdown.contains("<!-- github-metrics:"), "{markdown}");
    }

    #[test]
    fn svg_draws_stacked_bars_and_the_total() {
        let (svg, height) = svg_section(&sample());
        assert!(svg.contains(">core</text>"), "{svg}");
        assert!(svg.contains("191,000"), "{svg}");
        assert!(svg.contains("All: 193,200 lines, 154,800 code"), "{svg}");
        assert!(svg.matches("fill=\"#4c71f2\"").count() >= 2, "code segments: {svg}");
        assert!(height > 60, "{height}");
    }

    #[test]
    fn empty_result_renders_a_note() {
        let empty = SlocResult { org: "edge-toolkit".into(), repos: Vec::new() };
        assert!(markdown_section(&empty).contains("No line counts"));
        let (svg, _) = svg_section(&empty);
        assert!(svg.contains("No line counts"));
    }
}
