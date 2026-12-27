//! One local scan. Discovery order chooses the owner of each ID, while
//! display order is lexical for both CLI views.
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

#[derive(Default)]
pub(crate) struct LocalDags {
    pub(crate) dags: BTreeMap<String, String>,
    pub(crate) errors: BTreeMap<String, String>,
    versions: HashMap<String, String>,
}

/// A configured source can be a directory, a single file, or an archive member.
pub(crate) fn discovery_scope(root: &Path) -> Option<&Path> {
    if root.is_dir() {
        Some(root)
    } else {
        root.ancestors().find(|path| path.is_file())
    }
}

impl LocalDags {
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

    pub(crate) fn parsed(&self) -> Vec<&String> {
        self.versions.keys().collect()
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
