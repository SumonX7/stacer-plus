use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Speed {
    pub latency_ms: u64,
    pub bytes_per_second: u64,
    pub metadata_seconds: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mirror {
    pub url: String,
    pub result: Result<Speed, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackmanSettings {
    pub current: String,
    pub previous: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorReport {
    pub review: u32,
    pub oss_enabled: bool,
    pub settings: Result<PackmanSettings, String>,
    pub oss: Vec<Mirror>,
    pub packman: Vec<Mirror>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MirrorChange {
    pub review: u32,
    pub current: String,
    pub target: String,
    pub restore: bool,
}
