//! `codecov` — a github-metrics (mjun0812/github-metrics) WASM plugin that
//! shows each repository's code coverage from Codecov, with a chart of
//! coverage over time.
//!
//! Zero keys: it reads Codecov's public v2 API
//! (`api.codecov.io/api/v2/github/<org>/…`), which needs no token for public
//! repositories; see the `abi` crate for the plugin ABI and the host-gated
//! HTTP.
//!
//! Inputs:
//! - `plugin_codecov: yes` enables it.
//! - `plugin_codecov_org`: the Codecov owner to list (defaults to the
//!   envelope's user login).
//!
//! The markdown section embeds the plugin's own SVG (which the host writes to
//! the output directory as `codecov.svg`) for the chart, under the table.

use abi::{answer, escape_markdown, escape_xml, fetch, input, line_chart, Series};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Coverage history fetched per repository (1 request each).
const MAX_HISTORY_REPOS: usize = 6;

/// Repository pages followed (100 repositories each).
const MAX_REPO_PAGES: usize = 3;

#[no_mangle]
pub extern "C" fn manifest() -> i64 {
    answer(&json!({
        "description": "Per-repository code coverage and its history from Codecov's keyless public API",
        "hosts": ["api.codecov.io"],
    }))
}

/// # Safety
/// Called by the host per the plugin ABI.
#[no_mangle]
pub unsafe extern "C" fn build(ptr: i32, len: i32) -> i64 {
    let request: Value = match serde_json::from_slice(input(ptr, len)) {
        Ok(value) => value,
        Err(error) => return answer(&json!({ "error": format!("codecov: bad input: {error}") })),
    };

    let org = abi::org_input(&request, "plugin_codecov_org");
    if org.is_empty() {
        return answer(&json!({ "error": "codecov: no organization (set plugin_codecov_org)" }));
    }

    match list_coverage(&org) {
        Ok(repos) => answer(&json!({ "result": { "org": org, "repos": repos } })),
        Err(error) => answer(&json!({ "error": format!("codecov: {error}") })),
    }
}

abi::export_renderers!("codecov", CoverageResult, svg_section, markdown_section);

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Point {
    /// "YYYY-MM-DD"
    date: String,
    coverage: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
struct Repo {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    coverage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lines: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    history: Vec<Point>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CoverageResult {
    org: String,
    repos: Vec<Repo>,
}

/// Parses one repository page; also answers the `next` page's URL when
/// Codecov gives one.
fn parse_listing(body: &str) -> Result<(Vec<Repo>, Option<String>), String> {
    #[derive(Deserialize)]
    struct Listing {
        #[serde(default)]
        results: Vec<Entry>,
        next: Option<String>,
    }
    #[derive(Deserialize)]
    struct Entry {
        name: String,
        language: Option<String>,
        totals: Option<Totals>,
    }
    #[derive(Deserialize)]
    struct Totals {
        coverage: Option<f64>,
        lines: Option<f64>,
    }

    let listing: Listing = serde_json::from_str(body).map_err(|error| error.to_string())?;
    let repos: Vec<Repo> = listing
        .results
        .into_iter()
        .filter_map(|entry| {
            let totals = entry.totals?;
            totals.coverage?;
            Some(Repo {
                name: entry.name,
                language: entry.language,
                coverage: totals.coverage,
                lines: totals.lines,
                history: Vec::new(),
            })
        })
        .collect();

    Ok((repos, listing.next))
}

fn parse_timeseries(body: &str) -> Vec<Point> {
    #[derive(Deserialize)]
    struct Series {
        #[serde(default)]
        results: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        timestamp: String,
        avg: Option<f64>,
    }

    let Ok(series) = serde_json::from_str::<Series>(body) else {
        return Vec::new();
    };
    series
        .results
        .into_iter()
        .filter_map(|entry| {
            Some(Point {
                date: entry.timestamp.get(..10)?.to_string(),
                coverage: entry.avg?,
            })
        })
        .collect()
}

fn list_coverage(org: &str) -> Result<Vec<Repo>, String> {
    let mut repos = Vec::new();
    let mut url = format!("https://api.codecov.io/api/v2/github/{org}/repos/?page_size=100");
    // Pagination is followed, but boundedly: the host budgets http_get calls,
    // and a profile section shows at most a screenful.
    for page in 0..MAX_REPO_PAGES {
        let (status, body) = fetch(&url, "application/json")?;
        if status == 404 {
            return Err(format!("{org} is not on Codecov"));
        }
        if !(200..300).contains(&status) {
            return Err(format!("Codecov answered {status}"));
        }
        let (page_repos, next) = parse_listing(&body)?;
        repos.extend(page_repos);
        match next {
            // Follow only Codecov itself: the manifest allows no other host.
            Some(next) if page + 1 < MAX_REPO_PAGES
                && next.starts_with("https://api.codecov.io/") =>
            {
                url = next;
            }
            _ => break,
        }
    }
    repos.sort_by(|a, b| a.name.cmp(&b.name));

    // Coverage history, one request per repository; a failure loses only
    // that repository's chart line.
    for repo in repos.iter_mut().take(MAX_HISTORY_REPOS) {
        let url = format!(
            "https://api.codecov.io/api/v2/github/{org}/repos/{}/coverage/?interval=7d&page_size=50",
            repo.name
        );
        if let Ok((status, body)) = fetch(&url, "application/json") {
            if (200..300).contains(&status) {
                repo.history = parse_timeseries(&body);
            }
        }
    }

    Ok(repos)
}

fn percent(coverage: f64) -> String {
    format!("{coverage:.1}%")
}

/// A literal traffic-light fill for a coverage bar.
fn bar_color(coverage: f64) -> &'static str {
    if coverage >= 80.0 {
        "#2da44e"
    } else if coverage >= 60.0 {
        "#d4a72c"
    } else {
        "#cf222e"
    }
}

fn svg_section(result: &CoverageResult) -> (String, i64) {
    let mut out = String::new();
    let mut y: i64 = 14;

    if result.repos.is_empty() {
        out.push_str(&format!(
            "<text x=\"0\" y=\"{y}\" font-size=\"12\" fill=\"#999999\">No coverage reported on Codecov</text>"
        ));
        return (out, y + 8);
    }

    // Current coverage bars.
    for repo in &result.repos {
        let Some(coverage) = repo.coverage else { continue };
        let width = (coverage.clamp(0.0, 100.0) * 2.0).round() as i64;
        out.push_str(&format!(
            "<text x=\"0\" y=\"{y}\" font-size=\"12\" fill=\"#555555\">{}</text>",
            escape_xml(&repo.name)
        ));
        out.push_str(&format!(
            "<rect x=\"160\" y=\"{}\" width=\"200\" height=\"8\" rx=\"4\" fill=\"#eeeeee\"/>",
            y - 8
        ));
        out.push_str(&format!(
            "<rect x=\"160\" y=\"{}\" width=\"{width}\" height=\"8\" rx=\"4\" fill=\"{}\"/>",
            y - 8,
            bar_color(coverage)
        ));
        out.push_str(&format!(
            "<text x=\"370\" y=\"{y}\" font-size=\"12\" fill=\"#777777\">{}</text>",
            percent(coverage)
        ));
        y += 20;
    }

    // Coverage over time: one line per repository with history, on a shared
    // date axis and a 0–100% scale.
    let charted: Vec<Series> = result
        .repos
        .iter()
        .filter(|repo| repo.history.len() >= 2)
        .map(|repo| Series {
            label: repo.name.clone(),
            points: repo.history.iter().map(|point| (point.date.clone(), point.coverage)).collect(),
        })
        .collect();
    if !charted.is_empty() {
        let marks =
            [(0.0, "0".to_string()), (50.0, "50".to_string()), (100.0, "100".to_string())];
        let (chart, bottom) = line_chart(&charted, y + 8, 100.0, &marks, 24.0);
        out.push_str(&chart);
        y = bottom;
    }

    (out, y)
}

fn markdown_section(result: &CoverageResult) -> String {
    let mut lines = vec!["### Code coverage".to_string(), String::new()];

    if result.repos.is_empty() {
        lines.push("_No coverage reported on Codecov._".to_string());
        return lines.join("\n");
    }

    lines.push("| Repository | Language | Coverage |".to_string());
    lines.push("|---|---|--:|".to_string());
    for repo in &result.repos {
        let Some(coverage) = repo.coverage else { continue };
        lines.push(format!(
            "| [{}](https://app.codecov.io/gh/{}/{}) | {} | {} |",
            escape_markdown(&repo.name),
            result.org,
            repo.name,
            repo.language.as_deref().map(escape_markdown).unwrap_or_else(|| "—".into()),
            percent(coverage),
        ));
    }

    // The chart: the host writes this plugin's SVG section next to the
    // generated README as codecov.svg.
    if result.repos.iter().any(|repo| repo.history.len() >= 2) {
        lines.push(String::new());
        lines.push("<img src=\"codecov.svg\" alt=\"coverage over time\" width=\"480\">".to_string());
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> CoverageResult {
        CoverageResult {
            org: "edge-toolkit".into(),
            repos: vec![
                Repo {
                    name: "core".into(),
                    language: Some("rust".into()),
                    coverage: Some(91.25),
                    lines: Some(52_000.0),
                    history: vec![
                        Point { date: "2026-11-30".into(), coverage: 88.0 },
                        Point { date: "2026-12-07".into(), coverage: 90.1 },
                        Point { date: "2026-12-14".into(), coverage: 91.25 },
                    ],
                },
                Repo {
                    name: "research".into(),
                    language: Some("python".into()),
                    coverage: Some(85.13),
                    lines: Some(6_840.0),
                    history: vec![
                        Point { date: "2026-12-07".into(), coverage: 63.2 },
                        Point { date: "2026-12-14".into(), coverage: 84.66 },
                    ],
                },
            ],
        }
    }

    #[test]
    fn markdown_has_the_table_and_chart() {
        let markdown = markdown_section(&sample());
        assert!(markdown.starts_with("### Code coverage"), "{markdown}");
        assert!(
            markdown.contains("| [core](https://app.codecov.io/gh/edge-toolkit/core) | rust | 91.2% |"),
            "{markdown}"
        );
        assert!(
            markdown.contains("| [research](https://app.codecov.io/gh/edge-toolkit/research) | python | 85.1% |"),
            "{markdown}"
        );
        assert!(markdown.contains("<img src=\"codecov.svg\""), "{markdown}");
        assert!(!markdown.contains("<!-- github-metrics:"), "{markdown}");
    }

    #[test]
    fn svg_draws_bars_and_lines() {
        let (svg, height) = svg_section(&sample());
        assert!(svg.contains(">core</text>"), "{svg}");
        assert!(svg.contains("width=\"183\""), "bar width for 91.25%: {svg}");
        assert!(svg.contains("<polyline"), "{svg}");
        assert_eq!(svg.matches("<polyline").count(), 2);
        assert!(svg.contains("2026-11-30"), "{svg}");
        assert!(svg.contains("2026-12-14"), "{svg}");
        assert!(height > 120, "chart adds height: {height}");
    }

    #[test]
    fn empty_coverage_renders_a_note() {
        let empty = CoverageResult { org: "edge-toolkit".into(), repos: Vec::new() };
        assert!(markdown_section(&empty).contains("No coverage reported"));
        let (svg, _) = svg_section(&empty);
        assert!(svg.contains("No coverage reported"));
    }

    #[test]
    fn no_history_means_no_chart() {
        let mut flat = sample();
        for repo in &mut flat.repos {
            repo.history.clear();
        }
        assert!(!markdown_section(&flat).contains("codecov.svg"));
        let (svg, _) = svg_section(&flat);
        assert!(!svg.contains("<polyline"));
    }

    #[test]
    fn parses_a_codecov_listing() {
        // The shape api.codecov.io/api/v2/github/<org>/repos/ answers;
        // .github has no totals and is left out.
        let body = r#"{"count":2,"next":null,"results":[
            {"name":".github","language":null,"totals":null},
            {"name":"research","language":"python","totals":{"files":69,"lines":6840,"hits":5823,"coverage":85.13}}
        ]}"#;
        let (repos, next) = parse_listing(body).unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "research");
        assert_eq!(repos[0].coverage, Some(85.13));
        assert!(next.is_none());
    }

    #[test]
    fn a_listing_page_carries_its_next_url() {
        let body = r#"{"count":120,
            "next":"https://api.codecov.io/api/v2/github/o/repos/?page=2&page_size=100",
            "results":[]}"#;
        let (_, next) = parse_listing(body).unwrap();
        assert!(next.unwrap().contains("page=2"));
    }

    #[test]
    fn parses_a_timeseries() {
        // The shape .../repos/<repo>/coverage/?interval=7d answers.
        let body = r#"{"count":2,"results":[
            {"timestamp":"2026-12-07T00:00:00Z","min":63.2,"max":63.2,"avg":63.20124},
            {"timestamp":"2026-12-14T00:00:00Z","min":84.18,"max":85.13,"avg":84.65892}
        ]}"#;
        let points = parse_timeseries(body);
        assert_eq!(points.len(), 2);
        assert_eq!(points[0], Point { date: "2026-12-07".into(), coverage: 63.20124 });
    }
}
