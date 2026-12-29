//! Shared plumbing for this workspace's github-metrics WASM plugins.
//!
//! The plugin ABI of
//! <https://github.com/mjun0812/github-metrics/blob/main/docs/wasm-plugins.md>:
//! an i64 return packs the output's pointer (high 32 bits) and length (low 32
//! bits); the host writes a call's JSON input into a buffer `alloc` returned.
//! Every call instantiates the module afresh, so one static result buffer per
//! module is enough, and input buffers may leak.
//!
//! Zero keys: `fetch` goes through the host, which sends no token or cookie
//! and reaches only the hosts the module's manifest declares, only while the
//! run passes `plugins_wasm_network=yes`.

use serde::Serialize;

static mut RESULT: Vec<u8> = Vec::new();

/// Serializes `value` and answers it to the host, i64-packed.
pub fn answer(value: &impl Serialize) -> i64 {
    let bytes = serde_json::to_vec(value).unwrap_or_else(|_| b"{\"error\":\"serialize\"}".to_vec());
    unsafe {
        let result = &mut *core::ptr::addr_of_mut!(RESULT);
        *result = bytes;
        (((result.as_ptr() as u32 as u64) << 32) | result.len() as u32 as u64) as i64
    }
}

/// # Safety
/// The host passes the pointer and length of a buffer `alloc` returned.
pub unsafe fn input<'a>(ptr: i32, len: i32) -> &'a [u8] {
    if ptr == 0 || len <= 0 {
        &[]
    } else {
        core::slice::from_raw_parts(ptr as u32 as *const u8, len as u32 as usize)
    }
}

/// The module's `alloc` export; `#[no_mangle]` carries it into each plugin's
/// cdylib that links this crate.
#[no_mangle]
pub extern "C" fn alloc(size: i32) -> i32 {
    if size <= 0 {
        return 0;
    }
    let mut buffer = Vec::<u8>::with_capacity(size as usize);
    let ptr = buffer.as_mut_ptr();
    core::mem::forget(buffer);
    ptr as i32
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "metrics")]
extern "C" {
    fn http_get(ptr: *const u8, len: i32) -> i64;
    fn http_read(handle: i32, ptr: *mut u8, len: i32) -> i32;
}

/// HTTPS GET through the host; answers the status and body text.
#[cfg(target_arch = "wasm32")]
pub fn fetch(url: &str, accept: &str) -> Result<(u16, String), String> {
    use base64::Engine as _;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Deserialize)]
    struct Response {
        status: Option<u16>,
        body: Option<String>,
        error: Option<String>,
    }

    let request = serde_json::to_vec(&json!({ "url": url, "accept": accept }))
        .map_err(|error| error.to_string())?;
    let packed = unsafe { http_get(request.as_ptr(), request.len() as i32) };
    if packed == 0 {
        return Err("http_get call budget exhausted".to_string());
    }
    let handle = ((packed as u64) >> 32) as u32 as i32;
    let length = ((packed as u64) & 0xffff_ffff) as u32 as usize;
    let mut buffer = vec![0u8; length];
    let copied = unsafe { http_read(handle, buffer.as_mut_ptr(), length as i32) };
    if copied < 0 {
        return Err("http_read failed".to_string());
    }
    buffer.truncate(copied as usize);

    let response: Response =
        serde_json::from_slice(&buffer).map_err(|error| error.to_string())?;
    if let Some(error) = response.error {
        return Err(error);
    }
    let body = base64::engine::general_purpose::STANDARD
        .decode(response.body.unwrap_or_default())
        .map_err(|error| error.to_string())?;

    Ok((response.status.unwrap_or(0), String::from_utf8_lossy(&body).into_owned()))
}

/// Host-side stand-in so `cargo test` links; fetch paths are not exercised
/// off wasm.
#[cfg(not(target_arch = "wasm32"))]
pub fn fetch(_url: &str, _accept: &str) -> Result<(u16, String), String> {
    Err("no host".to_string())
}

/// The organization a plugin reads: the `key` input when given, else the
/// envelope's user login.
pub fn org_input(request: &serde_json::Value, key: &str) -> String {
    let given = request["inputs"][key].as_str().unwrap_or("").trim();
    if given.is_empty() {
        request["envelope"]["user"]["login"].as_str().unwrap_or("").trim().to_string()
    } else {
        given.to_string()
    }
}

/// Exports a plugin's `render_svg` and `render_markdown`, which every plugin
/// would otherwise repeat verbatim: each parses the host's input, hands its
/// `result` to the given section function, and answers per the ABI.
#[macro_export]
macro_rules! export_renderers {
    ($name:literal, $result:ty, $svg:path, $markdown:path) => {
        /// # Safety
        /// Called by the host per the plugin ABI.
        #[no_mangle]
        pub unsafe extern "C" fn render_svg(ptr: i32, len: i32) -> i64 {
            #[derive(serde::Deserialize)]
            struct RenderInput {
                result: $result,
            }
            match serde_json::from_slice::<RenderInput>($crate::input(ptr, len)) {
                Ok(request) => {
                    let (svg, height) = $svg(&request.result);
                    $crate::answer(&serde_json::json!({ "svg": svg, "height": height }))
                }
                Err(error) => $crate::answer(
                    &serde_json::json!({ "error": format!("{}: bad input: {error}", $name) }),
                ),
            }
        }

        /// # Safety
        /// Called by the host per the plugin ABI.
        #[no_mangle]
        pub unsafe extern "C" fn render_markdown(ptr: i32, len: i32) -> i64 {
            #[derive(serde::Deserialize)]
            struct RenderInput {
                result: $result,
            }
            match serde_json::from_slice::<RenderInput>($crate::input(ptr, len)) {
                Ok(request) => {
                    $crate::answer(&serde_json::json!({ "markdown": $markdown(&request.result) }))
                }
                Err(error) => $crate::answer(
                    &serde_json::json!({ "error": format!("{}: bad input: {error}", $name) }),
                ),
            }
        }
    };
}

/// Percent-encodes everything but RFC 3986 unreserved characters, for a URL
/// query value.
pub fn urlencode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 forbids most control characters even escaped; drop
            // them so one malformed upstream string cannot break the SVG.
            other if other < ' ' && !matches!(other, '\t' | '\n' | '\r') => {}
            '\u{7f}' => {}
            other => out.push(other),
        }
    }
    out
}

/// Escapes markdown syntax in text that lands in table cells and bold spans;
/// line breaks become spaces so a value cannot end its table row.
pub fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' => {}
            '\n' => out.push(' '),
            _ => {
                if matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~') {
                    out.push('\\');
                }
                out.push(ch);
            }
        }
    }
    out
}

/// 1234567 → "1,234,567"
pub fn group_digits(value: f64) -> String {
    let whole = value.round() as i64;
    let digits = whole.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if whole < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// "2026-12-07" → days since the civil epoch (Howard Hinnant's
/// days-from-civil), so chart x-positions space calendar days truly.
pub fn day_number(date: &str) -> f64 {
    let mut parts = date.split('-').filter_map(|part| part.parse::<i64>().ok());
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return 0.0;
    };
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year - era * 400;
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    (era * 146_097 + day_of_era) as f64
}

/// One line of [`line_chart`]: ISO "YYYY-MM-DD" dates and their values.
pub struct Series {
    pub label: String,
    pub points: Vec<(String, f64)>,
}

/// Literal line colors per series, as the rasterizer resolves no var(); they
/// also cap how many series one chart draws.
pub const LINE_COLORS: [&str; 6] = ["#4c71f2", "#8250df", "#1b7c83", "#fb8f44", "#bf3989", "#57606a"];

/// Draws a shared-date-axis line chart: gridlines with labels at `marks`, one
/// polyline per series (at most [`LINE_COLORS`]' worth, so the legend always
/// fits beside the chart), a legend, and the first and last date under the
/// axis. Answers the SVG fragment and the y below it.
pub fn line_chart(series: &[Series], top: i64, max_value: f64, marks: &[(f64, String)], left: f64) -> (String, i64) {
    let mut out = String::new();
    let series: Vec<&Series> = series.iter().take(LINE_COLORS.len()).collect();
    let chart_height = 90.0;
    let right = 360.0;

    let days: Vec<f64> = series
        .iter()
        .flat_map(|line| line.points.iter().map(|(date, _)| day_number(date)))
        .collect();
    let (first, last) = (
        days.iter().copied().fold(f64::INFINITY, f64::min),
        days.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    );
    let span = (last - first).max(1.0);
    let place_x = |date: &str| left + (day_number(date) - first) / span * (right - left);
    let place_y =
        |value: f64| top as f64 + (1.0 - (value / max_value).clamp(0.0, 1.0)) * chart_height;

    for (mark, label) in marks {
        let at = place_y(*mark);
        out.push_str(&format!(
            "<line x1=\"{left}\" y1=\"{at:.1}\" x2=\"{right}\" y2=\"{at:.1}\" \
            stroke=\"#eeeeee\" stroke-width=\"1\"/>"
        ));
        out.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"9\" fill=\"#aaaaaa\" text-anchor=\"end\">{}</text>",
            left - 4.0,
            at + 3.0,
            escape_xml(label)
        ));
    }

    for (index, line) in series.iter().enumerate() {
        let color = LINE_COLORS[index];
        let points: Vec<String> = line
            .points
            .iter()
            .map(|(date, value)| format!("{:.1},{:.1}", place_x(date), place_y(*value)))
            .collect();
        out.push_str(&format!(
            "<polyline points=\"{}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" \
            stroke-linejoin=\"round\" stroke-linecap=\"round\"/>",
            points.join(" ")
        ));
        // Legend, to the right of the chart.
        let legend_y = top as f64 + 10.0 + index as f64 * 14.0;
        out.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"8\" height=\"3\" fill=\"{color}\"/>",
            right + 8.0,
            legend_y - 3.0
        ));
        out.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"10\" fill=\"#777777\">{}</text>",
            right + 20.0,
            legend_y,
            escape_xml(&line.label)
        ));
    }

    // First and last dates under the axis; ISO dates order lexically.
    let dates: Vec<&str> = series
        .iter()
        .flat_map(|line| line.points.iter().map(|(date, _)| date.as_str()))
        .collect();
    let bottom = if let (Some(min_date), Some(max_date)) = (dates.iter().min(), dates.iter().max())
    {
        let labels_y = top as f64 + chart_height + 12.0;
        out.push_str(&format!(
            "<text x=\"{left}\" y=\"{labels_y:.1}\" font-size=\"9\" fill=\"#aaaaaa\">{}</text>",
            escape_xml(min_date)
        ));
        out.push_str(&format!(
            "<text x=\"{right}\" y=\"{labels_y:.1}\" font-size=\"9\" fill=\"#aaaaaa\" \
            text-anchor=\"end\">{}</text>",
            escape_xml(max_date)
        ));
        labels_y as i64 + 6
    } else {
        top + chart_height as i64 + 16
    };

    (out, bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_group() {
        assert_eq!(group_digits(30_606_125.0), "30,606,125");
        assert_eq!(group_digits(5.0), "5");
    }

    #[test]
    fn escapes() {
        assert_eq!(escape_xml("a<b & c"), "a&lt;b &amp; c");
        assert_eq!(escape_xml("a\u{1}b\u{7f}c\td"), "abc\td", "control characters are dropped");
        assert_eq!(escape_markdown("a|b_c"), "a\\|b\\_c");
        assert_eq!(escape_markdown("a\r\nb~~c"), "a b\\~\\~c", "no row breaks, no strikethrough");
    }

    #[test]
    fn counts_civil_days() {
        assert_eq!(day_number("2026-12-01") - day_number("2026-11-30"), 1.0);
        assert_eq!(day_number("2027-03-01") - day_number("2027-02-28"), 1.0);
        assert_eq!(day_number("2028-02-29") - day_number("2028-02-28"), 1.0, "2028 is a leap year");
        assert_eq!(day_number("2027-01-01") - day_number("2026-12-31"), 1.0);
    }

    #[test]
    fn charts_series() {
        let series = [Series {
            label: "core".into(),
            points: vec![("2026-11-30".into(), 10.0), ("2026-12-02".into(), 50.0)],
        }];
        let marks = [(0.0, "0".to_string()), (100.0, "100".to_string())];
        let (svg, bottom) = line_chart(&series, 20, 100.0, &marks, 24.0);
        assert_eq!(svg.matches("<polyline").count(), 1);
        assert!(svg.contains(">core</text>"), "{svg}");
        assert!(svg.contains("2026-11-30") && svg.contains("2026-12-02"), "{svg}");
        assert!(bottom > 110, "{bottom}");
    }

    #[test]
    fn urlencodes() {
        assert_eq!(urlencode(r#"{"orgSlug":"edge-toolkit"}"#), "%7B%22orgSlug%22%3A%22edge-toolkit%22%7D");
        assert_eq!(urlencode("a_b.c~d-e"), "a_b.c~d-e");
    }
}
