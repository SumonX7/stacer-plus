//! Progress messages accepted from package-manager output.

use crate::util::parse_size_to_bytes;

pub(super) fn parse(line: &str) -> Option<String> {
    let line = line.trim();
    if line.starts_with('<') {
        let document = roxmltree::Document::parse(line).ok()?;
        let root = document.root_element();
        if root.attribute("done").is_some() {
            return None;
        }
        if root.has_tag_name("progress") {
            let name = root.attribute("name")?.trim();
            let value = percent(root.attribute("value")?)?;
            return (!name.is_empty()).then(|| format!("{name} · {value}%"));
        }
        if root.has_tag_name("download") {
            // Zypper reports a single file's percentage, never aggregate bytes.
            let value = percent(root.attribute("percent")?)?;
            let mut text = format!("Downloading file · {value}%");
            if let Some(rate) = root.attribute("rate").and_then(|s| s.parse::<u64>().ok()) {
                text.push_str(&format!(" · {:.2} MB/s", rate as f64 / 1_000_000.0));
            }
            return Some(text);
        }
        return None;
    }

    let mut fields = line.split_whitespace();
    if !fields.next()?.eq_ignore_ascii_case("downloading") {
        return None;
    }
    let current = megabytes(fields.next()?, fields.next()?)?;
    if fields.next()? != "/" {
        return None;
    }
    let total = megabytes(fields.next()?, fields.next()?)?;
    let value = percent(fields.next()?.strip_suffix('%')?)?;
    if current > total || total == 0.0 {
        return None;
    }
    let mut text = format!("{current:.2} MB / {total:.2} MB · {value}%");
    if let Some(number) = fields.next() {
        let rate = megabytes(number, fields.next()?.strip_suffix("/s")?)?;
        text.push_str(&format!(" · {rate:.2} MB/s"));
    }
    Some(text)
}

fn percent(value: &str) -> Option<u8> {
    value.parse().ok().filter(|v| *v <= 100)
}

fn megabytes(number: &str, unit: &str) -> Option<f64> {
    let multiplier = parse_size_to_bytes(&format!("1 {unit}"));
    let value = number.parse::<f64>().ok()? * (multiplier as f64 / 1_000_000.0);
    (multiplier > 0 && value.is_finite() && value >= 0.0).then_some(value)
}
