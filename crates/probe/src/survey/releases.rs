//! The table of known server platforms and their releases (`data/releases.json`, or the file
//! given with `--releases`): which platform and version a version string names, and what the
//! releases after it brought, from their public release notes.

use serde_json::Value;

/// The table built into the probe.
pub const BUILT_IN: &str = include_str!("../../data/releases.json");

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    /// When the table was last brought up to date (YYYY-MM-DD).
    pub updated: String,
    pub sources: Vec<String>,
    /// Feature keys and what they are.
    pub features: Vec<(String, String)>,
    pub platforms: Vec<Platform>,
    /// Platforms known by name only, with no release data.
    pub unlisted: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Platform {
    pub id: String,
    pub name: String,
    /// Texts whose presence in a version string names this platform, tried in order.
    pub matches: Vec<String>,
    /// Oldest first.
    pub releases: Vec<Release>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub date: String,
    /// A release candidate, not yet a release.
    pub candidate: bool,
    /// Feature keys this release introduced.
    pub features: Vec<String>,
    /// Features this release introduced that an operator turns on, with the setting.
    pub opt_in: Vec<(String, String)>,
    pub brings: Vec<String>,
}

/// What a version string says, against the table.
#[derive(Debug, Clone, PartialEq)]
pub struct Identified {
    /// The platform's name ("OpenSim-NGC Tranquillity"), or a name the table knows without data.
    pub platform: String,
    /// The table's id, when it has release data for it.
    pub platform_id: Option<String>,
    /// The version numbers found ("1.1.3.120"), empty when none.
    pub version: String,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

impl Table {
    pub fn parse(text: &str) -> Result<Table, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("releases table: {e}"))?;
        let updated = v["updated"]
            .as_str()
            .ok_or("releases table: no \"updated\" date")?
            .to_owned();
        let features = v["features"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, d)| (k.clone(), d.as_str().unwrap_or("").to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let mut platforms = Vec::new();
        for p in v["platforms"].as_array().into_iter().flatten() {
            let mut releases = Vec::new();
            for r in p["releases"].as_array().into_iter().flatten() {
                let version = r["version"]
                    .as_str()
                    .ok_or("releases table: a release without a version")?;
                releases.push(Release {
                    version: version.to_owned(),
                    date: r["date"].as_str().unwrap_or("").to_owned(),
                    candidate: r["candidate"].as_bool().unwrap_or(false),
                    features: strings(&r["features"]),
                    opt_in: r["opt_in"]
                        .as_object()
                        .map(|m| {
                            m.iter()
                                .map(|(k, s)| (k.clone(), s.as_str().unwrap_or("").to_owned()))
                                .collect()
                        })
                        .unwrap_or_default(),
                    brings: strings(&r["brings"]),
                });
            }
            releases.sort_by(|a, b| compare(&a.version, &b.version));
            platforms.push(Platform {
                id: p["id"].as_str().unwrap_or("").to_owned(),
                name: p["name"].as_str().unwrap_or("").to_owned(),
                matches: strings(&p["match"]),
                releases,
            });
        }
        Ok(Table {
            updated,
            sources: strings(&v["sources"]),
            features,
            platforms,
            unlisted: strings(&v["unlisted"]),
        })
    }

    pub fn built_in() -> Table {
        Table::parse(BUILT_IN).expect("the built-in releases table parses (a unit test checks it)")
    }

    pub fn platform(&self, id: &str) -> Option<&Platform> {
        self.platforms.iter().find(|p| p.id == id)
    }

    /// The platform and version a simulator's version string names ("OpenSim-NGC Tranquillity
    /// Release 1.1.3.120+abc", "OpenSim 0.9.2.2 Release", "OpenSim 0.9.3.0 Nessie Release").
    /// Platforms are tried in the table's order, so the most specific comes first.
    pub fn identify(&self, text: &str) -> Option<Identified> {
        let t = text.trim();
        if t.is_empty() {
            return None;
        }
        let version = version_in(t);
        for p in &self.platforms {
            if p.matches.iter().any(|m| t.contains(m.as_str())) {
                return Some(Identified {
                    platform: p.name.clone(),
                    platform_id: Some(p.id.clone()),
                    version,
                });
            }
        }
        let lower = t.to_ascii_lowercase();
        self.unlisted
            .iter()
            .find(|n| lower.contains(&n.to_ascii_lowercase()))
            .map(|n| Identified {
                platform: n.clone(),
                platform_id: None,
                version,
            })
    }
}

impl Platform {
    /// The newest release that is not a candidate.
    pub fn latest(&self) -> Option<&Release> {
        self.releases.iter().rev().find(|r| !r.candidate)
    }

    /// The releases newer than `version`, oldest first, candidates left out.
    pub fn newer_than(&self, version: &str) -> Vec<&Release> {
        self.releases
            .iter()
            .filter(|r| !r.candidate && compare(&r.version, version) == std::cmp::Ordering::Greater)
            .collect()
    }

    /// The release that introduced a feature, when the table says.
    pub fn introduced(&self, feature: &str) -> Option<&Release> {
        self.releases
            .iter()
            .find(|r| r.features.iter().any(|f| f == feature))
    }

    /// The setting that turns a feature on, when it is opt-in.
    pub fn opt_in(&self, feature: &str) -> Option<&str> {
        self.releases
            .iter()
            .flat_map(|r| r.opt_in.iter())
            .find(|(f, _)| f == feature)
            .map(|(_, s)| s.as_str())
    }

    /// Whether `version` has the feature, by the table: `None` when the table does not say.
    pub fn has(&self, feature: &str, version: &str) -> Option<bool> {
        let intro = self.introduced(feature)?;
        Some(compare(version, &intro.version) != std::cmp::Ordering::Less)
    }
}

/// The first run of dot-separated numbers in a text: "Release 1.1.3.120+abc" gives "1.1.3.120".
pub fn version_in(text: &str) -> String {
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == '.') {
                j += 1;
            }
            let run: String = bytes[i..j].iter().collect();
            let run = run.trim_end_matches('.');
            if run.contains('.') {
                return run.to_owned();
            }
            i = j;
        } else {
            i += 1;
        }
    }
    String::new()
}

/// A server's version against a release's: only as many numbers as the release has, so that a
/// build of release 1.1.3 ("1.1.3.7") is that release, not a newer one.
pub fn against_release(version: &str, release: &str) -> std::cmp::Ordering {
    let n = release.split('.').count();
    let short: Vec<&str> = version.split('.').take(n).collect();
    compare(&short.join("."), release)
}

/// Versions compared number by number; a missing number counts as 0 ("1.1" = "1.1.0").
pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    let nums = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| {
                p.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (a, b) = (nums(a), nums(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn the_built_in_table_parses_and_is_dated() {
        let t = Table::parse(BUILT_IN).expect("parses");
        assert_eq!(t.updated.len(), 10);
        assert!(t.platform("tranquillity").is_some());
        assert!(t.platform("opensim").is_some());
        assert!(!t.sources.is_empty());
        for p in &t.platforms {
            for r in &p.releases {
                for f in &r.features {
                    assert!(t.features.iter().any(|(k, _)| k == f), "{f}");
                }
            }
        }
    }

    #[test]
    fn versions() {
        assert_eq!(
            version_in("OpenSim-NGC Tranquillity Release 1.1.3.120+1a2b3c"),
            "1.1.3.120"
        );
        assert_eq!(
            version_in("OpenSim-NGC Tranquillity 0.9.3.9441"),
            "0.9.3.9441"
        );
        assert_eq!(version_in("OpenSim 0.9.2.2 Release"), "0.9.2.2");
        assert_eq!(version_in("OpenSim 0.9.3.0 Nessie Release"), "0.9.3.0");
        assert_eq!(version_in("Ferrobot Test Grid 1.0"), "1.0");
        assert_eq!(version_in("no numbers here 42"), "");
        assert_eq!(compare("1.1", "1.1.0.0"), Ordering::Equal);
        assert_eq!(compare("0.9.3.9441", "1.0"), Ordering::Less);
        assert_eq!(compare("1.0.49", "1.0"), Ordering::Greater);
        assert_eq!(compare("1.1.3.120", "1.1.3"), Ordering::Greater);
        assert_eq!(against_release("1.1.3.120", "1.1.3"), Ordering::Equal);
        assert_eq!(against_release("1.2.281", "1.1.3"), Ordering::Greater);
        assert_eq!(against_release("0.9.2.2", "0.9.3.0"), Ordering::Less);
    }

    #[test]
    fn platforms_from_version_strings() {
        let t = Table::built_in();
        let id = t
            .identify("OpenSim-NGC Tranquillity Release 1.0.49.3+deadbeef  ")
            .expect("known");
        assert_eq!(id.platform_id.as_deref(), Some("tranquillity"));
        assert_eq!(id.version, "1.0.49.3");
        let id = t.identify("OpenSim 0.9.2.2 Release").expect("known");
        assert_eq!(id.platform_id.as_deref(), Some("opensim"));
        let id = t.identify("Halcyon 1.2.3 server").expect("by name");
        assert_eq!(id.platform, "Halcyon");
        assert_eq!(id.platform_id, None);
        assert_eq!(t.identify("Something Else 2.0"), None);
        assert_eq!(t.identify(""), None);
    }

    #[test]
    fn what_newer_releases_bring() {
        let t = Table::built_in();
        let tq = t.platform("tranquillity").expect("tranquillity");
        assert_eq!(tq.latest().expect("latest").version, "1.1.3");
        let newer: Vec<&str> = tq
            .newer_than("1.0.49.3")
            .iter()
            .map(|r| r.version.as_str())
            .collect();
        assert_eq!(newer, ["1.1", "1.1.2", "1.1.3"]);
        assert_eq!(tq.has("ais", "1.0.49"), Some(false));
        assert_eq!(tq.has("ais", "1.1.3.5"), Some(true));
        assert_eq!(tq.has("pbr", "0.9.3.9441"), Some(true));
        assert_eq!(
            tq.opt_in("ssb"),
            Some("[Appearance] ServerSideBaking = true")
        );
        let core = t.platform("opensim").expect("core");
        assert_eq!(core.has("ais", "0.9.3.0"), None);
        assert_eq!(core.has("pbr", "0.9.2.2"), Some(false));
        assert_eq!(core.latest().expect("latest").version, "0.9.3.0");
    }
}
