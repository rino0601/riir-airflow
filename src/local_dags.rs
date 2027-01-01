//! One local scan. Discovery order chooses the owner of each ID, while
//! display order is lexical for both CLI views.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

pub(crate) fn lock_bundle(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::create(path)?;
    file.lock()?;
    Ok(file)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BundleConfig {
    pub team_name: Option<String>,
    #[serde(rename = "importers")]
    _importers: Option<Vec<serde_json::Value>>,
    pub name: String,
    pub classpath: String,
    pub kwargs: serde_json::Map<String, serde_json::Value>,
}

impl BundleConfig {
    pub fn local(&self) -> bool {
        self.classpath == "airflow.dag_processing.bundles.local.LocalDagBundle"
    }

    pub fn root(&self, default: &Path) -> PathBuf {
        self.kwargs
            .get("path")
            .and_then(|p| p.as_str())
            .map_or_else(|| default.to_owned(), PathBuf::from)
    }
}

pub(crate) fn configured_bundles(config: &str, multi_team: bool) -> Option<Vec<BundleConfig>> {
    let bundles: Vec<BundleConfig> = serde_json::from_str(config).ok()?;
    let mut names = BTreeSet::new();
    for bundle in &bundles {
        if bundle.name.is_empty()
            || bundle.name == "example_dags"
            || !names.insert(&bundle.name)
            || (!multi_team && bundle.team_name.is_some())
            || (bundle.local()
                && bundle
                    .kwargs
                    .iter()
                    .any(|(key, value)| key != "path" || !(value.is_null() || value.is_string())))
        {
            return None;
        }
    }
    (!bundles.is_empty()).then_some(bundles)
}

pub(crate) const DEFAULT_POOL: &str = "default_pool";

pub(crate) fn team_pool(team: &str) -> Option<String> {
    (!team.is_empty()).then(|| format!("{DEFAULT_POOL}_{team}"))
}

#[derive(Default)]
pub(crate) struct LocalDags {
    pub(crate) dags: BTreeMap<String, String>,
    pub(crate) errors: BTreeMap<String, String>,
    versions: HashMap<String, String>,
}

#[derive(Default)]
pub(crate) struct Inventory(BTreeMap<PathBuf, FileParse>);

#[derive(Default)]
pub(crate) struct FileParse {
    finished: Option<chrono::DateTime<chrono::Utc>>,
}

impl Inventory {
    pub(crate) fn observed(&self, location: &Path) -> bool {
        self.0.contains_key(location)
    }

    pub(crate) fn stale(&self, location: &Path, parsed: Option<&str>, threshold: i32) -> bool {
        let Some(file) = location.ancestors().find_map(|path| self.0.get(path)) else {
            return true;
        };
        let Some((finished, parsed)) = file.finished.zip(parsed) else {
            return false;
        };
        chrono::NaiveDateTime::parse_from_str(parsed, "%Y-%m-%d %H:%M:%S%.f").is_ok_and(|time| {
            finished.naive_utc() - time > chrono::TimeDelta::seconds(threshold.into())
        })
    }

    // Archive members share one physical file but have distinct DAG locations.
    pub(crate) fn listed(&mut self, root: &Path, source: &Path) -> Option<&mut FileParse> {
        let location = root.join(source);
        let relative = location.strip_prefix(root).ok()?;
        if relative
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            return None;
        }
        enclosing_file(&location)?.strip_prefix(root).ok()?;
        Some(self.0.entry(relative.to_owned()).or_default())
    }
}

impl FileParse {
    pub(crate) fn complete(&mut self) {
        self.finished = Some(chrono::Utc::now());
    }
}

#[derive(Default)]
pub(crate) struct BundleVersion {
    pub version: Option<String>,
    pub data: Option<String>,
}

pub(crate) struct BundleRefresh {
    pub(crate) version: BundleVersion,
    pub(crate) name: String,
    pub(crate) started: chrono::DateTime<chrono::Utc>,
    pub(crate) inventory: Inventory,
    pub(crate) files: SyncFiles,
}

/// A configured source can be a directory, a single file, or an archive member.
pub(crate) fn discovery_scope(root: &Path) -> Option<&Path> {
    if root.is_dir() {
        Some(root)
    } else {
        enclosing_file(root)
    }
}

impl LocalDags {
    pub(crate) fn render(&self, import_errors: bool, output: &str) -> String {
        let (rows, key, value) = if import_errors {
            (&self.errors, "filepath", "error")
        } else {
            (&self.dags, "dag_id", "fileloc")
        };
        if output == "json" {
            let data = rows
                .iter()
                .map(|(id, detail)| serde_json::json!({(key): id, (value): detail}))
                .collect();
            return serde_json::Value::Array(data).to_string();
        }
        if rows.is_empty() {
            return "No data found".to_owned();
        }
        let width = rows
            .keys()
            .map(|id| id.chars().count())
            .max()
            .unwrap_or_default()
            .max(key.len());
        let mut lines = vec![format!("{key:width$} | {value}")];
        for (id, detail) in rows {
            lines.push(format!("{id:width$} | {detail}"));
        }
        lines.join("\n")
    }

    pub(crate) fn rejected(&mut self, path: &str, kind: &str, reason: &str) {
        self.errors
            .insert(path.to_owned(), format!("{kind}: {reason}"));
    }

    pub(crate) fn needs_import(&self, path: &str, token: &str) -> bool {
        self.versions.get(path).is_none_or(|old| old != token)
    }

    pub(crate) fn imported(&mut self, path: String, token: String) {
        self.versions.insert(path, token);
    }

    pub(crate) fn import_error(
        &mut self,
        root: &Path,
        source: &str,
        trace: Option<String>,
        message: String,
    ) {
        self.errors.insert(
            root.join(source).to_string_lossy().into_owned(),
            trace.filter(|s| !s.is_empty()).unwrap_or(message),
        );
    }

    pub(crate) fn sync_files<E>(
        &self,
        name: &str,
        root: &Path,
        mut claimed: impl FnMut(&Path) -> Result<bool, E>,
    ) -> Result<SyncFiles, E> {
        let mut files = SyncFiles::default();
        let key = |path: &Path| {
            (
                name.to_owned(),
                path.strip_prefix(root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        for source in self
            .versions
            .keys()
            .chain(self.errors.keys())
            .collect::<BTreeSet<_>>()
        {
            let file = key(Path::new(source));
            let path = root.join(&file.1);
            if claimed(&path)? {
                continue;
            }
            if let Some(error) = self.errors.get(source) {
                files.errors.insert(file.clone(), error.clone());
            }
            files.parsed.insert(file);
            if self.versions.contains_key(source)
                && let Some(archive) = enclosing_file(&path)
            {
                files.parsed.insert(key(archive));
            }
        }
        Ok(files)
    }

    pub(crate) fn accept(&mut self, id: String, path: String) -> bool {
        if let Some(existing) = self.dags.get(&id).filter(|existing| **existing != path) {
            let error = format!(
                "AirflowDagDuplicatedIdException: Ignoring DAG {id} from {path} - also found in {existing}"
            );
            self.errors.insert(path, error);
            return false;
        }
        self.dags.insert(id, path);
        true
    }
}

fn enclosing_file(path: &Path) -> Option<&Path> {
    path.ancestors().find(|candidate| candidate.is_file())
}

#[derive(Default)]
pub(crate) struct SyncFiles {
    pub(crate) parsed: BTreeSet<(String, String)>,
    pub(crate) errors: BTreeMap<(String, String), String>,
}

/// Explicit routes win even if their importer declines the file.
pub(crate) fn select_importer<T, E>(
    route: Option<T>,
    registered: impl FnOnce() -> Result<Vec<T>, E>,
    mut handles: impl FnMut(&T) -> Result<bool, E>,
) -> Result<Option<T>, E> {
    if route.is_some() {
        return Ok(route);
    }
    for importer in registered()?.into_iter().rev() {
        if handles(&importer)? {
            return Ok(Some(importer));
        }
    }
    Ok(None)
}

/// Airflow keys imported modules by the full source path, including archive members.
pub(crate) fn dag_module_name(reference: &str) -> String {
    use sha1::{Digest, Sha1};
    let hash = Sha1::digest(reference.as_bytes());
    let stem = Path::new(reference)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .replace(['.', '-'], "_");
    format!("unusual_prefix_{hash:x}_{stem}")
}

// DAG collection validates names without loading executor implementations.
pub(crate) fn executor_names(
    config: &str,
    multi_team: bool,
    team: Option<&str>,
) -> Result<BTreeSet<String>, &'static str> {
    let mut names = BTreeSet::new();
    let mut teams = BTreeSet::new();
    for group in config.split(';') {
        let (owner, entries) = match group.split_once('=') {
            Some(("", entries)) => (None, entries),
            Some((name, entries)) if multi_team => (Some(name), entries),
            Some(_) => continue,
            None => (None, group),
        };
        if !teams.insert(owner) {
            return Err("Duplicate executor team");
        }
        let mut modules = BTreeSet::new();
        for entry in entries.split(',').map(str::trim) {
            let (alias, target) = entry.split_once(':').unwrap_or(("", entry));
            let path = match target {
                "LocalExecutor" => "airflow.executors.local_executor.LocalExecutor",
                "CeleryExecutor" => {
                    "airflow.providers.celery.executors.celery_executor.CeleryExecutor"
                }
                "KubernetesExecutor" => {
                    "airflow.providers.cncf.kubernetes.executors.kubernetes_executor.KubernetesExecutor"
                }
                _ if target.is_empty()
                    || target.contains(':')
                    || (entry.contains(':') && !target.contains('.')) =>
                {
                    return Err("Invalid executor configuration");
                }
                _ => target,
            };
            if !modules.insert(path) {
                return Err("Duplicate executor module");
            }
            if owner.is_none() || owner == team {
                names.insert(path.to_owned());
                if let Some((_, class)) = path.rsplit_once('.') {
                    names.insert(class.to_owned());
                }
                if !alias.is_empty() {
                    names.insert(alias.to_owned());
                }
            }
        }
    }
    if !teams.contains(&None) {
        return Err("Missing global executor");
    }
    Ok(names)
}
