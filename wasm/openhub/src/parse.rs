//! Open Hub public widget HTML → structured data. The widget endpoints
//! (`openhub.net/p/<id>/widgets/…`) need no API key, so no credential exists
//! anywhere in this toolchain.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Language {
    pub name: String,
    pub percent: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct BasicStats {
    pub title: Option<String>,
    pub main_language: Option<String>,
    pub total_code_lines: Option<f64>,
    pub active_contributors: Option<f64>,
    pub updated: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Cocomo {
    pub codebase_lines: Option<f64>,
    pub effort_person_years: Option<f64>,
    pub estimated_cost_usd: Option<f64>,
}

/// Open Hub answers an unknown project's widget with 200 and this text.
pub fn is_missing(html: &str) -> bool {
    visible_text(html).contains("could not be found")
}

/// The `project_basic_stats` widget; None when the project is not on Open Hub.
pub fn basic_stats(html: &str) -> Option<BasicStats> {
    // Search only visible markup, so an `<h3>` inside a script or style
    // cannot pass as the title.
    let markup = strip_element(&strip_element(html, "script"), "style");
    let title = inner_texts(&markup, "h3").into_iter().next();
    let text = visible_text(html);
    if text.contains("could not be found") || title.is_none() {
        return None;
    }

    Some(BasicStats {
        title,
        main_language: words_after(&text, "Main Language:", &["Total", "Active", "Commit"]),
        total_code_lines: number_after(&text, "Total Lines of Code:"),
        active_contributors: number_after(&text, "Active Contributors:"),
        updated: updated_date(&text),
    })
}

/// The `project_factoids` widget's qualitative lines.
pub fn factoids(html: &str) -> Vec<String> {
    if is_missing(html) {
        return Vec::new();
    }
    inner_texts(html, "li")
        .into_iter()
        .filter(|item| !item.starts_with("more at"))
        .collect()
}

/// The `project_languages` widget's name/percent breakdown.
pub fn languages(html: &str) -> Vec<Language> {
    let text = visible_text(html);
    if text.contains("could not be found") {
        return Vec::new();
    }

    // The breakdown sits between the "Languages" heading and the "more at"
    // footer: language names (possibly multi-word) each followed by "NN%".
    let scope_start = text.find("Languages").map_or(0, |at| at + "Languages".len());
    let scope_end = text.find("more at").unwrap_or(text.len());
    let scope = if scope_start < scope_end {
        &text[scope_start..scope_end]
    } else {
        ""
    };

    let mut entries = Vec::new();
    let mut name_words: Vec<&str> = Vec::new();
    for word in scope.split_whitespace() {
        if let Some(percent) = percent_token(word) {
            if !name_words.is_empty() {
                entries.push(Language {
                    name: name_words.join(" "),
                    percent,
                });
            }
            name_words.clear();
        } else {
            name_words.push(word);
        }
    }
    entries
}

/// The `project_cocomo` widget's estimates.
pub fn cocomo(html: &str) -> Option<Cocomo> {
    let text = visible_text(html);
    if text.contains("could not be found") || !text.contains("Estimated Cost") {
        return None;
    }

    Some(Cocomo {
        codebase_lines: number_after(&text, "Codebase"),
        effort_person_years: number_after(&text, "Effort (est.)"),
        estimated_cost_usd: number_after(&text, "Estimated Cost $"),
    })
}

/// "Updated Dec 13, 2026" → "Dec 13, 2026" (the widgets' footer date).
fn updated_date(text: &str) -> Option<String> {
    let at = text.rfind("Updated")? + "Updated".len();
    let words: Vec<&str> = text[at..].split_whitespace().take(3).collect();
    if words.is_empty() {
        None
    } else {
        Some(words.join(" "))
    }
}

/// "29%" → 29.0; anything else → None.
fn percent_token(word: &str) -> Option<f64> {
    let digits = word.strip_suffix('%')?;
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        return None;
    }
    digits.parse().ok()
}

/// The widget's visible text: style/script blocks gone, tags gone,
/// entities decoded, whitespace collapsed.
pub fn visible_text(html: &str) -> String {
    let no_style = strip_element(html, "style");
    let no_script = strip_element(&no_style, "script");
    let stripped = strip_tags(&no_script);
    collapse_whitespace(&unescape_html(&stripped))
}

/// Whether the byte after `<tag` really ends the tag name.
fn ends_tag_name(html: &str, at: usize) -> bool {
    matches!(
        html.as_bytes().get(at),
        None | Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')
    )
}

/// Removes every `<tag …>…</tag>` block, case-insensitively.
fn strip_element(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase(); // per-byte, so offsets map back exactly
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;

    while let Some(found) = lower[cursor..].find(&open) {
        let start = cursor + found;
        if !ends_tag_name(&lower, start + open.len()) {
            out.push_str(&html[cursor..start + open.len()]);
            cursor = start + open.len();
            continue;
        }
        out.push_str(&html[cursor..start]);
        match lower[start..].find(&close) {
            Some(end) => cursor = start + end + close.len(),
            None => {
                cursor = html.len();
                break;
            }
        }
    }
    out.push_str(&html[cursor..]);
    out
}

/// Replaces every `<…>` with a space.
fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            other if !in_tag => out.push(other),
            _ => {}
        }
    }
    out
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// The visible inner text of every `<tag …>…</tag>`, in order.
fn inner_texts(html: &str, tag: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase(); // per-byte, so offsets map back exactly
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut cursor = 0;

    while let Some(found) = lower[cursor..].find(&open) {
        let start = cursor + found;
        if !ends_tag_name(&lower, start + open.len()) {
            cursor = start + open.len();
            continue;
        }
        let Some(gt) = html[start..].find('>') else { break };
        let body_start = start + gt + 1;
        let Some(end) = lower[body_start..].find(&close) else { break };
        let text = visible_text(&html[body_start..body_start + end]);
        if !text.is_empty() {
            out.push(text);
        }
        cursor = body_start + end + close.len();
    }
    out
}

/// The words after `label`, up to the next stop word (or 6 words).
fn words_after(text: &str, label: &str, stops: &[&str]) -> Option<String> {
    let at = text.find(label)? + label.len();
    let mut words = Vec::new();
    for word in text[at..].split_whitespace() {
        if stops.iter().any(|stop| word.starts_with(stop)) || words.len() >= 6 {
            break;
        }
        words.push(word);
    }
    if words.is_empty() {
        None
    } else {
        Some(words.join(" "))
    }
}

/// The first number after `label`, thousands separators stripped.
fn number_after(text: &str, label: &str) -> Option<f64> {
    let at = text.find(label)? + label.len();
    let token = text[at..].split_whitespace().next()?;
    let cleaned: String = token
        .chars()
        .filter(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        cleaned.parse().ok()
    }
}

fn unescape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let semi = match rest.find(';') {
            Some(index) if index <= 10 => index,
            _ => {
                out.push('&');
                rest = &rest[1..];
                continue;
            }
        };
        let entity = &rest[1..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "nbsp" => out.push(' '),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()));
                match code.and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => {
                        out.push('&');
                        rest = &rest[1..];
                        continue;
                    }
                }
            }
        }
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<style>div.gadget { font-size: 10px; }</style>
<div class='gadget'>
  <div class='logo'><a href='https://openhub.net/p/firefox'><img alt='logo' src='x.png'/></a></div>
  <div class='main'>
    <h3><a href='https://openhub.net/p/firefox' target='_top'>Mozilla Firefox</a></h3>
    <p>Main Language: <a href='/languages/js'>JavaScript</a></p>
    <p>Total Lines of Code: 30,606,125</p>
    <p>Active Contributors: 1797</p>
    <p>Commit Activity</p>
  </div>
  <div class='updated'><p>Updated Dec 13, 2026</p></div>
</div>"#;

    const FACTOIDS: &str = r#"<style>.factoids{}</style>
<div class='factoids'><ul>
  <li class='LanguageMostly'>Mostly written in <a href='/languages/js'>JavaScript</a></li>
  <li>Mature, well-established codebase</li>
  <li>Very large, active development team</li>
</ul>
<div class='more'>more at <a href='x'>Open Hub</a></div>
<p>Updated Dec 13, 2026</p></div>"#;

    const LANGUAGES: &str = r#"<div class='languages'><h2>Languages</h2>
<table><tr><td>JavaScript</td><td>29%</td></tr>
<tr><td>C++</td><td>24%</td></tr>
<tr><td>44 Other</td><td>36%</td></tr></table>
<p>more at Open Hub</p><p>Updated Dec 13, 2026</p></div>"#;

    const COCOMO: &str = r#"<div class='cocomo'><h2>Project Cost</h2>
<table><tr><td>Codebase</td><td>37,139,119 Lines</td></tr>
<tr><td>Effort (est.)</td><td>12278 Person Years</td></tr>
<tr><td>Estimated Cost</td><td>$ 675,264,757</td></tr></table>
<p>Updated Dec 13, 2026</p></div>"#;

    const MISSING: &str = "Sorry, the widget you requested could not be found";

    #[test]
    fn parses_basic_stats() {
        let stats = basic_stats(SAMPLE).expect("found");
        assert_eq!(stats.title.as_deref(), Some("Mozilla Firefox"));
        assert_eq!(stats.main_language.as_deref(), Some("JavaScript"));
        assert_eq!(stats.total_code_lines, Some(30_606_125.0));
        assert_eq!(stats.active_contributors, Some(1797.0));
        assert_eq!(stats.updated.as_deref(), Some("Dec 13, 2026"));
    }

    #[test]
    fn parses_factoids() {
        let facts = factoids(FACTOIDS);
        assert_eq!(facts.len(), 3);
        assert_eq!(facts[0], "Mostly written in JavaScript");
        assert_eq!(facts[1], "Mature, well-established codebase");
    }

    #[test]
    fn parses_languages() {
        let langs = languages(LANGUAGES);
        assert_eq!(
            langs,
            vec![
                Language { name: "JavaScript".into(), percent: 29.0 },
                Language { name: "C++".into(), percent: 24.0 },
                Language { name: "44 Other".into(), percent: 36.0 },
            ]
        );
    }

    #[test]
    fn parses_cocomo() {
        let cost = cocomo(COCOMO).expect("found");
        assert_eq!(cost.codebase_lines, Some(37_139_119.0));
        assert_eq!(cost.effort_person_years, Some(12_278.0));
        assert_eq!(cost.estimated_cost_usd, Some(675_264_757.0));
    }

    #[test]
    fn reports_a_missing_project() {
        assert!(basic_stats(MISSING).is_none());
        assert!(factoids(MISSING).is_empty());
        assert!(languages(MISSING).is_empty());
        assert!(cocomo(MISSING).is_none());
        assert!(is_missing(MISSING));
    }

    /// Host-side checks against really fetched widgets: set
    /// OPENHUB_FIXTURE_DIR to a folder holding project_basic_stats.html,
    /// project_factoids.html, project_languages.html, project_cocomo.html.
    #[test]
    fn parses_real_widgets_when_fixtures_given() {
        let Ok(dir) = std::env::var("OPENHUB_FIXTURE_DIR") else { return };
        // The folder was named on purpose: an unreadable fixture is a
        // failure, not a silent skip.
        let load = |name: &str| {
            std::fs::read_to_string(format!("{dir}/{name}"))
                .unwrap_or_else(|error| panic!("OPENHUB_FIXTURE_DIR set but {name}: {error}"))
        };

        let stats = basic_stats(&load("project_basic_stats.html")).expect("basic stats parse");
        assert!(stats.total_code_lines.is_some());
        assert!(stats.title.is_some());
        assert!(!factoids(&load("project_factoids.html")).is_empty());
        assert!(!languages(&load("project_languages.html")).is_empty());
        let cost = cocomo(&load("project_cocomo.html"));
        assert!(cost.and_then(|c| c.estimated_cost_usd).is_some());
    }
}
