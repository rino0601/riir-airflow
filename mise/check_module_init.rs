#[path = "../src/compat/registration/catalog.rs"]
mod catalog;
#[path = "../src/module_init.rs"]
mod module_init;

use std::{collections::BTreeMap, path::Path};

fn main() -> Result<(), String> {
    let root = std::env::args().nth(1).expect("site-packages path");
    for standalone in [false, true] {
        let mut modules = catalog::declarations(standalone);
        let plan = module_init::plan(&modules)?;
        modules.reverse();
        if plan != module_init::plan(&modules)? {
            return Err("initialization depends on registration order".into());
        }
        let positions: BTreeMap<_, _> = plan
            .order
            .iter()
            .copied()
            .enumerate()
            .map(|(i, name)| (name, i))
            .collect();
        for module in modules {
            for &target in module.upstream {
                let path = Path::new(&root).join(target.replace('.', "/"));
                if !target.starts_with("airflow.")
                    || !target.split('.').all(|part| {
                        !part.is_empty()
                            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    })
                    || !(path.with_extension("py").is_file() || path.join("__init__.py").is_file())
                {
                    return Err(format!(
                        "{} requires unknown upstream module {target}",
                        module.name
                    ));
                }
            }
            for target in module.requires {
                if positions[target] >= positions[module.name] {
                    return Err(format!("{} must follow {target}", module.name));
                }
            }
        }
    }
    Ok(())
}
