use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::schema::Validator;

// Apache Airflow 3.4.0 provider_info.schema.json (Apache-2.0). The SDK must
// validate entry points even when the Core distribution isn't installed.
pub(crate) fn validator() -> Result<Validator, String> {
    let schema = serde_json::from_str(include_str!("provider_info.schema.json"))
        .map_err(|e| e.to_string())?;
    Validator::compile(&schema, false, None)
}

#[derive(Default)]
pub(crate) struct Registry {
    pub decorators: HashMap<String, String>,
    pub config: serde_json::Map<String, Value>,
    pub plugins: std::collections::BTreeSet<(String, String, String)>,
    assets: Vec<Asset>,
    hooks: Vec<Hook>,
}

struct Asset {
    schemes: Vec<String>,
    handler: Option<String>,
    factory: Option<String>,
}

enum Hook {
    Declared(String, HookTarget),
    Legacy(String),
}

#[derive(Clone)]
pub(crate) enum HookTarget {
    Class(String),
    Unavailable,
    Placeholder,
}

fn allowed(package: &str, path: &str) -> bool {
    !package.starts_with("apache-airflow")
        || path.starts_with(&package["apache-".len()..].replace('-', "."))
}

fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

impl Registry {
    // Distribution discovery keeps the first installation. Extension priority
    // across different distributions follows normalized package order.
    pub fn new(providers: BTreeMap<String, Value>) -> Self {
        let mut registry = Self::default();
        for (package, data) in providers {
            let permitted = |path: &&str| allowed(&package, path);
            // Config collisions replace the whole section. PluginInfo identity
            // includes the distribution, with class path determining load order.
            if let Some(config) = data["config"].as_object() {
                registry.config.extend(config.clone());
            }
            for item in entries(&data["plugins"]) {
                if let (Some(path), Some(name)) = (
                    item["plugin-class"].as_str().filter(permitted),
                    item["name"].as_str(),
                ) {
                    registry
                        .plugins
                        .insert((path.into(), name.into(), package.clone()));
                }
            }
            for item in entries(&data["task-decorators"]) {
                if let (Some(name), Some(path)) = (
                    item["name"].as_str(),
                    item["class-name"].as_str().filter(permitted),
                ) {
                    registry
                        .decorators
                        .entry(name.into())
                        .or_insert_with(|| path.into());
                }
            }
            for item in entries(&data["asset-uris"]) {
                let Some(handler) = item.get("handler") else {
                    continue;
                };
                registry.assets.push(Asset {
                    schemes: entries(&item["schemes"])
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect(),
                    handler: handler
                        .as_str()
                        .filter(permitted)
                        .map(String::from)
                        .or_else(|| {
                            handler
                                .is_null()
                                .then(|| "airflow.sdk.definitions.asset.normalize_noop".into())
                        }),
                    factory: item["factory"].as_str().filter(permitted).map(String::from),
                });
            }
            let mut declared = HashSet::new();
            for item in entries(&data["connection-types"]) {
                if let (Some(name), Some(path)) = (
                    item["connection-type"].as_str(),
                    item["hook-class-name"].as_str(),
                ) {
                    declared.insert(path);
                    let target = if allowed(&package, path) {
                        HookTarget::Class(path.into())
                    } else {
                        HookTarget::Unavailable
                    };
                    registry.hooks.push(Hook::Declared(name.into(), target));
                }
            }
            for path in entries(&data["hook-class-names"])
                .filter_map(Value::as_str)
                .filter(permitted)
            {
                if !declared.contains(path) {
                    registry.hooks.push(Hook::Legacy(path.into()));
                }
            }
        }
        registry
    }

    // Only a successfully loaded resource supersedes an earlier one.
    pub fn assets<T: Clone, E>(
        &self,
        mut load: impl FnMut(&str) -> Result<Option<T>, E>,
    ) -> Result<Assets<T>, E> {
        let mut assets = Assets {
            handlers: HashMap::new(),
            factories: HashMap::new(),
        };
        for asset in &self.assets {
            for (path, map) in [
                (&asset.handler, &mut assets.handlers),
                (&asset.factory, &mut assets.factories),
            ] {
                if let Some(path) = path
                    && let Some(resource) = load(path)?
                {
                    for scheme in &asset.schemes {
                        map.insert(scheme.clone(), resource.clone());
                    }
                }
            }
        }
        Ok(assets)
    }

    pub fn hooks<E>(
        &self,
        mut legacy_type: impl FnMut(&str) -> Result<Option<String>, E>,
    ) -> Result<HashMap<String, HookTarget>, E> {
        let mut hooks = HashMap::new();
        for hook in &self.hooks {
            match hook {
                Hook::Declared(name, target) => {
                    hooks.entry(name.clone()).or_insert_with(|| target.clone());
                }
                Hook::Legacy(path) => {
                    if let Some(name) = legacy_type(path)? {
                        hooks
                            .entry(name)
                            .or_insert_with(|| HookTarget::Class(path.clone()));
                    }
                }
            }
        }
        for name in ["email", "generic"] {
            hooks.entry(name.into()).or_insert(HookTarget::Placeholder);
        }
        for (name, path) in [
            ("fs", "airflow.providers.standard.hooks.filesystem.FSHook"),
            (
                "package_index",
                "airflow.providers.standard.hooks.package_index.PackageIndexHook",
            ),
        ] {
            hooks
                .entry(name.into())
                .or_insert_with(|| HookTarget::Class(path.into()));
        }
        Ok(hooks)
    }
}

#[derive(Default)]
pub(crate) struct Assets<T> {
    pub handlers: HashMap<String, T>,
    pub factories: HashMap<String, T>,
}
