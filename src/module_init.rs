//! Planning is independent of Python. Only prerequisites for creating module
//! contents belong here, never method bodies, lazy exports or provider discovery.
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Module {
    pub name: &'static str,
    pub requires: &'static [&'static str],
    pub upstream: &'static [&'static str],
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Plan {
    pub order: Vec<&'static str>,
    pub blocked: BTreeMap<&'static str, BTreeSet<&'static str>>,
}

pub(crate) fn plan(modules: &[Module]) -> Result<Plan, String> {
    let mut pending = BTreeMap::new();
    for module in modules {
        if pending.insert(module.name, module).is_some() {
            return Err(format!("duplicate registration: {}", module.name));
        }
    }
    for module in modules {
        for &target in module.requires {
            if !pending.contains_key(target) {
                return Err(format!("{} requires unknown module {target}", module.name));
            }
        }
        for &target in module.upstream {
            if pending.contains_key(target) {
                return Err(format!(
                    "{} marks registered {target} as upstream",
                    module.name
                ));
            }
        }
    }

    let mut result = Plan::default();
    while !pending.is_empty() {
        // Break ties only among ready modules. Check blocked subgraphs too.
        let Some((&name, &module)) = pending.iter().find(|(_, module)| {
            module
                .requires
                .iter()
                .all(|target| !pending.contains_key(target))
        }) else {
            return Err(format!("initialization cycle among {:?}", pending.keys()));
        };
        pending.remove(name);
        let mut missing = BTreeSet::from_iter(module.upstream.iter().copied());
        for target in module.requires {
            if let Some(inherited) = result.blocked.get(target) {
                missing.extend(inherited);
            }
        }
        if !missing.is_empty() {
            result.blocked.insert(name, missing);
        }
        result.order.push(name);
    }
    Ok(result)
}
