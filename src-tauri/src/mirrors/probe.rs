use super::{Source, OSS, PACKMAN};
use roxmltree::Document;
use stacer_plus_shared::mirrors::{Mirror, Speed};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_PACKMAN_AGE: u64 = 14 * 86_400;
const MAX_OSS_AGE: u64 = 60 * 86_400;
const SAMPLE_BYTES: usize = 256 * 1024;

pub(super) fn index_body(mut bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if bytes.len() > SAMPLE_BYTES + 4 || !bytes.ends_with(b"\n200") {
        return Err("expected a complete index without redirects".into());
    }
    bytes.truncate(bytes.len() - 4);
    Ok(bytes)
}

// Only benchmark constructs URLs, from constants and a validated primary filename.
pub(super) fn fetch(url: &str, range: bool) -> Result<Vec<u8>, String> {
    let mut curl = Command::new("/usr/bin/curl");
    // --disable must come first so personal curl settings cannot add redirects,
    // proxies, extra transfers, insecure TLS options or output files.
    curl.env_clear()
        .env("LC_ALL", "C")
        .args([
            "--disable",
            "--globoff",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--connect-timeout",
            "3",
            "--max-time",
            "8",
            "--max-filesize",
        ])
        .arg(SAMPLE_BYTES.to_string());
    if range {
        curl.arg("--range")
            .arg(format!("0-{}", SAMPLE_BYTES - 1))
            .args([
                "--write-out",
                "\n%{http_code} %{time_starttransfer} %{speed_download} %header{content-range}",
            ]);
    } else {
        curl.args(["--write-out", "\n%{http_code}"]);
    }
    let output = curl
        .arg("--url")
        .arg(url)
        .output()
        .map_err(|_| "could not start /usr/bin/curl")?;
    if !output.status.success() {
        return Err(match output.status.code() {
            Some(28) => "request timed out",
            Some(63) => "response exceeded the download limit",
            _ => "could not download repository metadata over HTTPS",
        }
        .into());
    }
    if range {
        Ok(output.stdout)
    } else {
        index_body(output.stdout)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Primary {
    pub(super) href: String,
    pub(super) timestamp: u64,
    pub(super) size: u64,
}

pub(super) fn source_root(source: Source) -> &'static str {
    match source {
        Source::Oss => "https://download.opensuse.org/slowroll/repo/oss/",
        Source::Packman => PACKMAN[0],
    }
}

fn valid_href(source: Source, href: &str) -> bool {
    let suffix = match source {
        Source::Oss => "primary.xml.zst",
        Source::Packman => "primary.xml.gz",
    };
    let Some(prefix) = href
        .strip_prefix("repodata/")
        .and_then(|name| name.strip_suffix(suffix))
    else {
        return false;
    };
    prefix.is_empty()
        || prefix.strip_suffix('-').is_some_and(|digest| {
            matches!(digest.len(), 64 | 128) && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

const REPO_NS: &str = "http://linux.duke.edu/metadata/repo";

fn field<'a, 'input>(
    parent: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Result<roxmltree::Node<'a, 'input>, String> {
    let mut matches = parent.children().filter(|n| n.has_tag_name(name));
    let node = matches
        .next()
        .ok_or_else(|| format!("metadata has no {name}"))?;
    if matches.next().is_some()
        || node.tag_name().namespace() != Some(REPO_NS)
        || node.children().any(|n| !n.is_text())
    {
        return Err(format!("ambiguous metadata field: {name}"));
    }
    Ok(node)
}

pub(super) fn primary(xml: &str, source: Source, now: u64) -> Result<Primary, String> {
    let doc = Document::parse(xml).map_err(|_| "metadata is not valid XML".to_string())?;
    let root = doc.root_element();
    if !root.has_tag_name((REPO_NS, "repomd")) {
        return Err("invalid repository index".into());
    }
    field(root, "revision")?
        .text()
        .filter(|value| !value.trim().is_empty())
        .ok_or("metadata has no revision")?;
    let mut entries = root
        .children()
        .filter(|node| node.has_tag_name("data") && node.attribute("type") == Some("primary"));
    let data = entries.next().ok_or("metadata has no primary data")?;
    if entries.next().is_some() || data.tag_name().namespace() != Some(REPO_NS) {
        return Err("ambiguous primary metadata".into());
    }
    let location = field(data, "location")?;
    if location.attributes().len() != 1 {
        return Err("ambiguous primary location".into());
    }
    let href = location
        .attribute("href")
        .ok_or("metadata has no primary location")?;
    if !valid_href(source, href) {
        return Err("metadata points outside the trusted branch".into());
    }
    let timestamp = field(data, "timestamp")?
        .text()
        .ok_or("metadata has no timestamp")?
        .parse::<u64>()
        .map_err(|_| "metadata timestamp is invalid".to_string())?;
    let size = field(data, "size")?
        .text()
        .unwrap_or("0")
        .parse::<u64>()
        .map_err(|_| "metadata size is invalid".to_string())?;
    let age = now
        .checked_sub(timestamp)
        .ok_or("metadata timestamp is in the future")?;
    let max_age = match source {
        Source::Oss => MAX_OSS_AGE,
        Source::Packman => MAX_PACKMAN_AGE,
    };
    if size < SAMPLE_BYTES as u64 || age > max_age {
        return Err("metadata is outside the freshness window".into());
    }
    Ok(Primary {
        href: href.to_owned(),
        timestamp,
        size,
    })
}

pub(super) fn measure(bytes: &[u8], index: &Primary) -> Result<Speed, String> {
    let magic: &[u8] = if index.href.ends_with(".gz") {
        b"\x1f\x8b\x08"
    } else {
        b"\x28\xb5\x2f\xfd"
    };
    if !bytes.starts_with(magic) || bytes.get(SAMPLE_BYTES) != Some(&b'\n') {
        return Err("mirror returned an invalid sample".into());
    }
    let trailer = std::str::from_utf8(&bytes[SAMPLE_BYTES + 1..])
        .map_err(|_| "mirror returned an invalid response")?;
    let mut parts = trailer.split(' ');
    if parts.next() != Some("206") {
        return Err("mirror did not return a partial response".into());
    }
    let latency = parts
        .next()
        .ok_or("mirror response omitted latency")?
        .parse::<f64>()
        .map_err(|_| "mirror latency is invalid")?;
    let speed = parts
        .next()
        .ok_or("mirror response omitted speed")?
        .parse::<f64>()
        .map_err(|_| "mirror speed is invalid")?;
    if !latency.is_finite()
        || latency < 0.0
        || !speed.is_finite()
        || speed < 1.0
        || parts.next() != Some("bytes")
    {
        return Err("mirror response omitted range unit".into());
    }
    let range = parts.next().ok_or("mirror response omitted range")?;
    if range != format!("0-{}/{}", SAMPLE_BYTES - 1, index.size) || parts.next().is_some() {
        return Err("mirror returned an incomplete metadata sample".into());
    }
    Ok(Speed {
        latency_ms: (latency * 1_000.0).round() as u64,
        bytes_per_second: speed.round() as u64,
        metadata_seconds: 0,
    })
}

pub(super) fn benchmark<F>(source: Source, now: u64, mut fetch: F) -> Vec<Mirror>
where
    F: FnMut(&str, bool) -> Result<Vec<u8>, String>,
{
    let roots: &[&str] = match source {
        Source::Oss => &OSS,
        Source::Packman => &PACKMAN,
    };
    let reference = source_root(source);
    let index = fetch(&format!("{reference}repodata/repomd.xml"), false).and_then(|bytes| {
        let xml = std::str::from_utf8(&bytes).map_err(|_| "invalid metadata encoding")?;
        primary(xml, source, now).map(|info| (bytes, info))
    });
    let mut rows = roots
        .iter()
        .map(|root| {
            let index_url = format!("{root}repodata/repomd.xml");
            let result = index
                .as_ref()
                .map_err(|e| format!("Reference index: {e}"))
                .and_then(|(expected, index)| {
                    // Compare the entire index, including revision, sizes and checksums.
                    if *root != reference && fetch(&index_url, false)? != *expected {
                        return Err("mirror metadata does not match the trusted source".into());
                    }
                    let url = format!("{root}{}", index.href);
                    fetch(&url, true)
                        .and_then(|sample| measure(&sample, index))
                        .map(|mut speed| {
                            speed.metadata_seconds = now - index.timestamp;
                            speed
                        })
                });
            Mirror {
                url: (*root).to_owned(),
                result,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| match (&left.result, &right.result) {
        (Ok(left), Ok(right)) => left
            .bytes_per_second
            .cmp(&right.bytes_per_second)
            .reverse()
            .then(left.latency_ms.cmp(&right.latency_ms)),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => left.url.cmp(&right.url),
    });
    rows
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}
