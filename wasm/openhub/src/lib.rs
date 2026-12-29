//! `openhub` — a github-metrics (mjun0812/github-metrics) WASM plugin that
//! shows Open Hub (openhub.net) project metrics.
//!
//! Zero keys: it reads only Open Hub's public widget endpoints
//! (`/p/<slug>/widgets/…`), which need no API key; see the `abi` crate for the
//! plugin ABI and the host-gated HTTP.
//!
//! Inputs:
//! - `plugin_openhub: yes` enables it.
//! - `plugin_openhub_projects`: comma-separated Open Hub project url_names
//!   (default `edge-toolkit`), at most 8.

mod parse;

use abi::{answer, escape_markdown, escape_xml, fetch, group_digits, input};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use parse::Language;

const DEFAULT_PROJECTS: &str = "edge-toolkit";
const MAX_PROJECTS: usize = 8;

#[no_mangle]
pub extern "C" fn manifest() -> i64 {
    answer(&json!({
        "description": "Open Hub (openhub.net) project metrics from its keyless public widgets",
        "hosts": ["openhub.net", "www.openhub.net"],
    }))
}

/// # Safety
/// Called by the host per the plugin ABI.
#[no_mangle]
pub unsafe extern "C" fn build(ptr: i32, len: i32) -> i64 {
    let request: Value = match serde_json::from_slice(input(ptr, len)) {
        Ok(value) => value,
        Err(error) => return answer(&json!({ "error": format!("openhub: bad input: {error}") })),
    };

    let projects_input = request["inputs"]["plugin_openhub_projects"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let source = if projects_input.is_empty() { DEFAULT_PROJECTS } else { &projects_input };
    let mut slugs: Vec<&str> = source
        .split(',')
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .take(MAX_PROJECTS)
        .collect();
    // An input of only separators would otherwise succeed with an empty
    // section.
    if slugs.is_empty() {
        slugs = DEFAULT_PROJECTS.split(',').collect();
    }

    let projects: Vec<Project> = slugs.into_iter().map(lookup).collect();

    // When nothing was reachable at all (network off, or Open Hub down),
    // fail the plugin rather than render an empty section.
    if !projects.is_empty() && projects.iter().all(|p| p.error.is_some()) {
        let first = projects[0].error.clone().unwrap_or_default();
        return answer(&json!({ "error": format!("openhub: {first}") }));
    }

    answer(&json!({ "result": { "projects": projects } }))
}

fn svg_of(result: &ProjectsResult) -> (String, i64) {
    svg_section(&result.projects)
}

fn markdown_of(result: &ProjectsResult) -> String {
    markdown_section(&result.projects)
}

abi::export_renderers!("openhub", ProjectsResult, svg_of, markdown_of);

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
struct Project {
    slug: String,
    url: String,
    found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    main_language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_code_lines: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_contributors: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    languages: Vec<Language>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    factoids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort_person_years: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimated_cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated: Option<String>,
}

#[derive(Deserialize)]
struct ProjectsResult {
    #[serde(default)]
    projects: Vec<Project>,
}

fn widget_url(slug: &str, widget: &str) -> String {
    format!("https://openhub.net/p/{slug}/widgets/{widget}")
}

fn lookup(slug: &str) -> Project {
    let mut project = Project {
        slug: slug.to_string(),
        url: format!("https://openhub.net/p/{slug}"),
        ..Project::default()
    };

    let basic = match fetch(&widget_url(slug, "project_basic_stats"), "text/html") {
        Err(error) => {
            project.error = Some(error);
            return project;
        }
        Ok((status, _)) if status == 404 => return project,
        // Anything else that is not a success (a 500, a 429) is a request
        // error, not a missing project.
        Ok((status, _)) if !(200..300).contains(&status) => {
            project.error = Some(format!("Open Hub answered {status}"));
            return project;
        }
        Ok((_, html)) => match parse::basic_stats(&html) {
            None => return project,
            Some(stats) => stats,
        },
    };

    project.found = true;
    project.title = basic.title;
    project.main_language = basic.main_language;
    project.total_code_lines = basic.total_code_lines;
    project.active_contributors = basic.active_contributors;
    project.updated = basic.updated;

    // The extra widgets are garnish: a failure, a 500 included, loses only
    // itself.
    if let Ok((status, html)) = fetch(&widget_url(slug, "project_factoids"), "text/html") {
        if (200..300).contains(&status) {
            project.factoids = parse::factoids(&html);
        }
    }
    if let Ok((status, html)) = fetch(&widget_url(slug, "project_languages"), "text/html") {
        if (200..300).contains(&status) {
            project.languages = parse::languages(&html);
        }
    }
    if let Ok((status, html)) = fetch(&widget_url(slug, "project_cocomo"), "text/html") {
        if (200..300).contains(&status) {
            if let Some(cost) = parse::cocomo(&html) {
                project.effort_person_years = cost.effort_person_years;
                project.estimated_cost_usd = cost.estimated_cost_usd;
            }
        }
    }

    project
}

/// 675264757 → "$675.3m"
fn compact_usd(value: f64) -> String {
    if value >= 1e9 {
        format!("${:.1}b", value / 1e9)
    } else if value >= 1e6 {
        format!("${:.1}m", value / 1e6)
    } else if value >= 1e3 {
        format!("${:.1}k", value / 1e3)
    } else {
        format!("${value:.0}")
    }
}

fn stats_line(project: &Project) -> String {
    let mut parts = Vec::new();
    if let Some(language) = &project.main_language {
        parts.push(language.clone());
    }
    if let Some(lines) = project.total_code_lines {
        parts.push(format!("{} lines of code", group_digits(lines)));
    }
    if let Some(contributors) = project.active_contributors {
        parts.push(format!("{} active contributors", group_digits(contributors)));
    }
    if let Some(cost) = project.estimated_cost_usd {
        let effort = project
            .effort_person_years
            .map(|years| format!(" ({} person-years)", group_digits(years)))
            .unwrap_or_default();
        parts.push(format!("{} est. cost{effort}", compact_usd(cost)));
    }
    parts.join(" · ")
}

fn languages_line(languages: &[Language]) -> String {
    languages
        .iter()
        .map(|language| format!("{} {}%", language.name, language.percent))
        .collect::<Vec<_>>()
        .join(", ")
}

fn svg_section(projects: &[Project]) -> (String, i64) {
    let mut out = String::new();
    let mut y: i64 = 14;

    let mut text = |line: &str, size: i64, fill: &str, bold: bool, at: i64| {
        let weight = if bold { " font-weight=\"600\"" } else { "" };
        out.push_str(&format!(
            "<text x=\"0\" y=\"{at}\" font-size=\"{size}\" fill=\"{fill}\"{weight}>{}</text>",
            escape_xml(line)
        ));
    };

    for project in projects {
        if !project.found {
            let note = match &project.error {
                Some(error) => format!("{}: {error}", project.slug),
                None => format!("{} is not registered on Open Hub", project.slug),
            };
            text(&note, 12, "#999999", false, y);
            y += 18;
            continue;
        }

        let title = project.title.clone().unwrap_or_else(|| project.slug.clone());
        text(&format!("{title} on Open Hub"), 13, "#555555", true, y);
        y += 18;
        let stats = stats_line(project);
        if !stats.is_empty() {
            text(&stats, 12, "#777777", false, y);
            y += 17;
        }
        if !project.languages.is_empty() {
            text(&languages_line(&project.languages), 11, "#999999", false, y);
            y += 16;
        }
        for factoid in &project.factoids {
            text(&format!("• {factoid}"), 11, "#777777", false, y);
            y += 15;
        }
        y += 6;
    }

    (out, y)
}

fn markdown_section(projects: &[Project]) -> String {
    let mut lines = vec!["### Open Hub".to_string(), String::new()];

    let found: Vec<&Project> = projects.iter().filter(|project| project.found).collect();
    if !found.is_empty() {
        lines.push("| Project | Main language | Lines of code | Active contributors | Est. cost |".to_string());
        lines.push("|---|---|--:|--:|--:|".to_string());
        for project in &found {
            let title = project.title.clone().unwrap_or_else(|| project.slug.clone());
            let cost = match project.estimated_cost_usd {
                Some(cost) => {
                    let effort = project
                        .effort_person_years
                        .map(|years| format!(" ({} py)", group_digits(years)))
                        .unwrap_or_default();
                    format!("{}{effort}", compact_usd(cost))
                }
                None => "—".to_string(),
            };
            lines.push(format!(
                "| [{}]({}) | {} | {} | {} | {} |",
                escape_markdown(&title),
                project.url,
                project.main_language.as_deref().map(escape_markdown).unwrap_or_else(|| "—".into()),
                project.total_code_lines.map(group_digits).unwrap_or_else(|| "—".into()),
                project.active_contributors.map(group_digits).unwrap_or_else(|| "—".into()),
                cost,
            ));
        }
        lines.push(String::new());

        for project in &found {
            if !project.languages.is_empty() {
                let title = project.title.clone().unwrap_or_else(|| project.slug.clone());
                lines.push(format!(
                    "{}: {}",
                    escape_markdown(&title),
                    escape_markdown(&languages_line(&project.languages))
                ));
                lines.push(String::new());
            }
            for factoid in &project.factoids {
                lines.push(format!("- {}", escape_markdown(factoid)));
            }
            if !project.factoids.is_empty() {
                lines.push(String::new());
            }
        }
    }

    for project in projects {
        if project.found {
            continue;
        }
        // A request error is not "unregistered": say which it was.
        if let Some(error) = &project.error {
            lines.push(format!(
                "_{}: Open Hub could not be read ({})._",
                escape_markdown(&project.slug),
                escape_markdown(error)
            ));
        } else {
            lines.push(format!(
                "_{} is not registered on [Open Hub](https://openhub.net); add it at openhub.net/projects/new._",
                escape_markdown(&project.slug)
            ));
        }
        lines.push(String::new());
    }

    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_project() -> Project {
        Project {
            slug: "edge-toolkit".into(),
            url: "https://openhub.net/p/edge-toolkit".into(),
            found: true,
            title: Some("Edge Toolkit".into()),
            main_language: Some("Rust".into()),
            total_code_lines: Some(156_400.0),
            active_contributors: Some(5.0),
            languages: vec![
                Language { name: "Rust".into(), percent: 81.0 },
                Language { name: "Python".into(), percent: 12.0 },
            ],
            factoids: vec!["Increasing Y-O-Y development activity".into()],
            effort_person_years: Some(39.0),
            estimated_cost_usd: Some(8_100_000.0),
            updated: Some("Dec 13, 2026".into()),
            error: None,
        }
    }

    #[test]
    fn markdown_has_table_and_facts() {
        let markdown = markdown_section(&[sample_project()]);
        assert!(markdown.starts_with("### Open Hub"), "{markdown}");
        let row = "| [Edge Toolkit](https://openhub.net/p/edge-toolkit) | Rust | 156,400 | 5 | $8.1m (39 py) |";
        assert!(markdown.contains(row), "{markdown}");
        assert!(markdown.contains("- Increasing Y-O-Y development activity"), "{markdown}");
        assert!(markdown.contains("Rust 81%, Python 12%"), "{markdown}");
        assert!(!markdown.contains("<!-- github-metrics:"), "{markdown}");
        assert!(!markdown.contains("updated"), "{markdown}");
    }

    #[test]
    fn markdown_names_an_unregistered_project() {
        let missing = Project { slug: "edge-toolkit-docs".into(), ..Project::default() };
        let markdown = markdown_section(&[missing]);
        assert!(markdown.contains("edge-toolkit-docs is not registered"), "{markdown}");
    }

    #[test]
    fn svg_is_wellformed_enough() {
        let (svg, height) = svg_section(&[sample_project()]);
        assert!(svg.contains("Edge Toolkit on Open Hub"), "{svg}");
        assert!(svg.matches("<text").count() == svg.matches("</text>").count());
        assert!(!svg.contains("Updated"), "{svg}");
        assert!(height > 40);
    }

    #[test]
    fn compacts_usd() {
        assert_eq!(compact_usd(675_264_757.0), "$675.3m");
        assert_eq!(compact_usd(2_038_691.0), "$2.0m");
    }
}
