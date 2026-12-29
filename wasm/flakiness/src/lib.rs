//! `flakiness` — a github-metrics (mjun0812/github-metrics) WASM plugin that
//! shows each project's test health from flakiness.io, with a chart of test
//! volume over time.
//!
//! Zero keys: it reads flakiness.io's JSON API with one anonymous GET
//! (`/api/organization/listProjects?input=…`), which serves public projects
//! without a token; see the `abi` crate for the plugin ABI and the host-gated
//! HTTP.
//!
//! Inputs:
//! - `plugin_flakiness: yes` enables it.
//! - `plugin_flakiness_org`: the flakiness.io organization slug (defaults to
//!   the envelope's user login).
//!
//! The markdown section embeds the plugin's own SVG (which the host writes to
//! the output directory as `flakiness.svg`) for the chart, under the table.

use abi::{answer, escape_markdown, escape_xml, fetch, group_digits, input, line_chart, urlencode, Series};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Projects shown, so one section stays a section; the chart itself draws at
/// most [`abi::LINE_COLORS`]' worth of lines.
const MAX_PROJECTS: usize = 8;

#[no_mangle]
pub extern "C" fn manifest() -> i64 {
    answer(&json!({
        "description": "Per-project test health and volume from flakiness.io's keyless public API",
        "hosts": ["flakiness.io"],
    }))
}

/// # Safety
/// Called by the host per the plugin ABI.
#[no_mangle]
pub unsafe extern "C" fn build(ptr: i32, len: i32) -> i64 {
    let request: Value = match serde_json::from_slice(input(ptr, len)) {
        Ok(value) => value,
        Err(error) => return answer(&json!({ "error": format!("flakiness: bad input: {error}") })),
    };

    let org = abi::org_input(&request, "plugin_flakiness_org");
    if org.is_empty() {
        return answer(&json!({ "error": "flakiness: no organization (set plugin_flakiness_org)" }));
    }

    match list_projects(&org) {
        Ok(projects) => answer(&json!({ "result": { "org": org, "projects": projects } })),
        Err(error) => answer(&json!({ "error": format!("flakiness: {error}") })),
    }
}

abi::export_renderers!("flakiness", FlakinessResult, svg_section, markdown_section);

/// The latest default report's test outcomes, by flakiness.io's statuses.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Outcomes {
    expected: u64,
    unexpected: u64,
    regressed: u64,
    skipped: u64,
    flaked: u64,
}

/// One day of the project's test activity.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Day {
    /// "YYYY-MM-DD"
    day: String,
    runs: u64,
    tests: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
struct Project {
    slug: String,
    runs_count: u64,
    test_runs_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    acceptable_flakiness_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcomes: Option<Outcomes>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sparkline: Vec<Day>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FlakinessResult {
    org: String,
    projects: Vec<Project>,
}

/// Parses `/api/organization/listProjects`'s answer: an array of projects,
/// each with a `snapshot` holding totals, the latest default report's
/// outcomes, and a per-day sparkline.
fn parse_projects(body: &str) -> Result<Vec<Project>, String> {
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct ApiProject {
        project_slug: String,
        runs_count: u64,
        acceptable_flakiness_ratio: Option<f64>,
        snapshot: Option<ApiSnapshot>,
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct ApiSnapshot {
        test_runs_count: u64,
        default_report: Option<ApiReport>,
        sparkline: Vec<ApiDay>,
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct ApiReport {
        test_outcomes: Option<Outcomes>,
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    struct ApiDay {
        day: String,
        runs_count: u64,
        tests_count: u64,
    }

    let listed: Vec<ApiProject> = serde_json::from_str(body).map_err(|error| error.to_string())?;
    let mut projects: Vec<Project> = listed
        .into_iter()
        .map(|project| {
            let mut snapshot = project.snapshot.unwrap_or_default();
            // The sparkline's last day is the day of the latest upload, still
            // accumulating when the render runs, so its count would plot as a
            // dive toward zero: leave it off the chart.
            snapshot.sparkline.pop();
            Project {
                slug: project.project_slug,
                runs_count: project.runs_count,
                test_runs_count: snapshot.test_runs_count,
                acceptable_flakiness_ratio: project.acceptable_flakiness_ratio,
                outcomes: snapshot.default_report.and_then(|report| report.test_outcomes),
                sparkline: snapshot
                    .sparkline
                    .into_iter()
                    .map(|day| Day { day: day.day, runs: day.runs_count, tests: day.tests_count })
                    .collect(),
            }
        })
        .collect();
    projects.sort_by(|a, b| a.slug.cmp(&b.slug));
    projects.truncate(MAX_PROJECTS);

    Ok(projects)
}

fn list_projects(org: &str) -> Result<Vec<Project>, String> {
    let url = format!(
        "https://flakiness.io/api/organization/listProjects?input={}",
        urlencode(&json!({ "orgSlug": org }).to_string())
    );
    let (status, body) = fetch(&url, "application/json")?;
    if status == 404 {
        return Err(format!("{org} is not on flakiness.io"));
    }
    if !(200..300).contains(&status) {
        return Err(format!("flakiness.io answered {status}"));
    }
    parse_projects(&body)
}

/// The latest report in one phrase: "5,276 passing" or what stands out.
fn outcome_phrase(outcomes: &Outcomes) -> String {
    let mut parts = Vec::new();
    if outcomes.flaked > 0 {
        parts.push(format!("{} flaked", group_digits(outcomes.flaked as f64)));
    }
    if outcomes.unexpected > 0 {
        parts.push(format!("{} failing", group_digits(outcomes.unexpected as f64)));
    }
    if outcomes.regressed > 0 {
        parts.push(format!("{} regressed", group_digits(outcomes.regressed as f64)));
    }
    if outcomes.skipped > 0 {
        parts.push(format!("{} skipped", group_digits(outcomes.skipped as f64)));
    }
    if parts.is_empty() {
        format!("{} passing", group_digits(outcomes.expected as f64))
    } else {
        format!("{} passing, {}", group_digits(outcomes.expected as f64), parts.join(", "))
    }
}

/// Every test of the latest report, skipped ones included.
fn total_tests(outcomes: &Outcomes) -> u64 {
    outcomes.expected + outcomes.unexpected + outcomes.regressed + outcomes.skipped + outcomes.flaked
}

fn health_color(outcomes: &Outcomes) -> &'static str {
    if outcomes.unexpected > 0 || outcomes.regressed > 0 {
        "#cf222e"
    } else if outcomes.flaked > 0 {
        "#d4a72c"
    } else {
        "#2da44e"
    }
}

fn svg_section(result: &FlakinessResult) -> (String, i64) {
    let mut out = String::new();
    let mut y: i64 = 14;

    if result.projects.is_empty() {
        out.push_str(&format!(
            "<text x=\"0\" y=\"{y}\" font-size=\"12\" fill=\"#999999\">No projects on flakiness.io</text>"
        ));
        return (out, y + 8);
    }

    // One status row per project.
    for project in &result.projects {
        let Some(outcomes) = &project.outcomes else { continue };
        out.push_str(&format!(
            "<circle cx=\"5\" cy=\"{}\" r=\"4\" fill=\"{}\"/>",
            y - 4,
            health_color(outcomes)
        ));
        out.push_str(&format!(
            "<text x=\"16\" y=\"{y}\" font-size=\"12\" fill=\"#555555\">{}</text>",
            escape_xml(&project.slug)
        ));
        out.push_str(&format!(
            "<text x=\"160\" y=\"{y}\" font-size=\"12\" fill=\"#777777\">{} ({} runs)</text>",
            escape_xml(&outcome_phrase(outcomes)),
            group_digits(project.runs_count as f64)
        ));
        y += 20;
    }

    // Tests run per day: one line per project with a sparkline, on a shared
    // date axis, scaled to the busiest day.
    let mut charted: Vec<Series> = result
        .projects
        .iter()
        .filter(|project| project.sparkline.len() >= 2)
        .map(|project| Series {
            label: project.slug.clone(),
            points: project
                .sparkline
                .iter()
                .map(|day| (day.day.clone(), day.tests as f64))
                .collect(),
        })
        .collect();
    // The chart draws at most LINE_COLORS' worth of series: scale the axis to
    // what is drawn, not to a line that is not.
    charted.truncate(abi::LINE_COLORS.len());
    let peak = charted
        .iter()
        .flat_map(|line| line.points.iter().map(|(_, tests)| *tests))
        .fold(0.0, f64::max);
    if !charted.is_empty() && peak > 0.0 {
        let marks: Vec<(f64, String)> =
            [0.0, peak / 2.0, peak].map(|mark| (mark, group_digits(mark))).into();
        let (chart, bottom) = line_chart(&charted, y + 8, peak, &marks, 34.0);
        out.push_str(&chart);
        y = bottom;
    }

    (out, y)
}

fn markdown_section(result: &FlakinessResult) -> String {
    let mut lines = vec!["### Test health".to_string(), String::new()];

    if result.projects.is_empty() {
        lines.push("_No projects on flakiness.io._".to_string());
        return lines.join("\n");
    }

    lines.push("| Project | Latest tests | Flaked | Failing | Regressed | Skipped | Runs |".to_string());
    lines.push("|---|--:|--:|--:|--:|--:|--:|".to_string());
    for project in &result.projects {
        let Some(outcomes) = &project.outcomes else { continue };
        lines.push(format!(
            "| [{}](https://flakiness.io/{}/{}) | {} | {} | {} | {} | {} | {} |",
            escape_markdown(&project.slug),
            result.org,
            project.slug,
            group_digits(total_tests(outcomes) as f64),
            group_digits(outcomes.flaked as f64),
            group_digits(outcomes.unexpected as f64),
            group_digits(outcomes.regressed as f64),
            group_digits(outcomes.skipped as f64),
            group_digits(project.runs_count as f64),
        ));
    }

    // The chart: the host writes this plugin's SVG section next to the
    // generated README as flakiness.svg.
    if result.projects.iter().any(|project| project.sparkline.len() >= 2) {
        lines.push(String::new());
        lines.push("<img src=\"flakiness.svg\" alt=\"tests run per day\" width=\"480\">".to_string());
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FlakinessResult {
        FlakinessResult {
            org: "edge-toolkit".into(),
            projects: vec![Project {
                slug: "core".into(),
                runs_count: 1475,
                test_runs_count: 948_986,
                acceptable_flakiness_ratio: Some(0.015),
                outcomes: Some(Outcomes {
                    expected: 5276,
                    unexpected: 0,
                    regressed: 0,
                    skipped: 0,
                    flaked: 2,
                }),
                sparkline: vec![
                    Day { day: "2026-12-02".into(), runs: 35, tests: 19_683 },
                    Day { day: "2026-12-03".into(), runs: 22, tests: 11_870 },
                    Day { day: "2026-12-05".into(), runs: 22, tests: 13_291 },
                ],
            }],
        }
    }

    #[test]
    fn markdown_has_the_table_and_chart() {
        let markdown = markdown_section(&sample());
        assert!(markdown.starts_with("### Test health"), "{markdown}");
        let row = "| [core](https://flakiness.io/edge-toolkit/core) \
                    | 5,278 | 2 | 0 | 0 | 0 | 1,475 |";
        assert!(markdown.contains(row), "{markdown}");
        assert!(markdown.contains("<img src=\"flakiness.svg\""), "{markdown}");
        assert!(!markdown.contains("<!-- github-metrics:"), "{markdown}");
    }

    #[test]
    fn svg_draws_status_and_chart() {
        let (svg, height) = svg_section(&sample());
        assert!(svg.contains(">core</text>"), "{svg}");
        assert!(svg.contains("5,276 passing, 2 flaked (1,475 runs)"), "{svg}");
        assert!(svg.contains("fill=\"#d4a72c\""), "flaked tests color the dot amber: {svg}");
        assert_eq!(svg.matches("<polyline").count(), 1, "{svg}");
        assert!(svg.contains("2026-12-02"), "{svg}");
        assert!(svg.contains("19,683"), "peak label: {svg}");
        assert!(height > 100, "chart adds height: {height}");
    }

    #[test]
    fn all_passing_is_green() {
        let mut result = sample();
        result.projects[0].outcomes.as_mut().unwrap().flaked = 0;
        let (svg, _) = svg_section(&result);
        assert!(svg.contains("fill=\"#2da44e\""), "{svg}");
        assert!(svg.contains("5,276 passing (1,475 runs)"), "{svg}");
    }

    #[test]
    fn empty_org_renders_a_note() {
        let empty = FlakinessResult { org: "edge-toolkit".into(), projects: Vec::new() };
        assert!(markdown_section(&empty).contains("No projects on flakiness.io"));
        let (svg, _) = svg_section(&empty);
        assert!(svg.contains("No projects on flakiness.io"));
    }

    #[test]
    fn parses_a_project_listing() {
        // The shape /api/organization/listProjects answers, trimmed to the
        // fields read.
        let body = r#"[{
            "projectSlug": "core",
            "visibility": "public",
            "runsCount": 2879,
            "acceptableFlakinessRatio": 0.015,
            "snapshot": {
                "testRunsCount": 948986,
                "defaultReport": {
                    "headCommitId": "af1431e",
                    "testOutcomes": {
                        "expected": 5276, "unexpected": 0, "regressed": 0,
                        "skipped": 0, "flaked": 0
                    }
                },
                "sparkline": [
                    {"day": "2026-11-29", "runsCount": 6, "testsCount": 4147},
                    {"day": "2026-11-30", "runsCount": 26, "testsCount": 19082},
                    {"day": "2026-12-01", "runsCount": 2, "testsCount": 310}
                ]
            }
        }]"#;
        let projects = parse_projects(body).unwrap();
        assert_eq!(projects.len(), 1);
        let project = &projects[0];
        assert_eq!(project.slug, "core");
        assert_eq!(project.runs_count, 2879);
        assert_eq!(project.test_runs_count, 948_986);
        assert_eq!(project.outcomes.as_ref().unwrap().expected, 5276);
        // The last day (2026-12-01) is still accumulating and is dropped.
        assert_eq!(
            project.sparkline,
            vec![
                Day { day: "2026-11-29".into(), runs: 6, tests: 4147 },
                Day { day: "2026-11-30".into(), runs: 26, tests: 19_082 },
            ]
        );
    }

    #[test]
    fn a_project_without_reports_is_kept_without_outcomes() {
        let body = r#"[{"projectSlug": "docs", "runsCount": 0}]"#;
        let projects = parse_projects(body).unwrap();
        assert_eq!(projects.len(), 1);
        assert!(projects[0].outcomes.is_none());
        // No outcomes → no table row, but also no error.
        let result = FlakinessResult { org: "edge-toolkit".into(), projects };
        assert!(!markdown_section(&result).contains("| [docs]"));
    }
}
