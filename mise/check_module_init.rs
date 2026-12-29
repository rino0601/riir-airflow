#[path = "../src/compat/registration/catalog.rs"]
mod catalog;
#[path = "../src/module_init.rs"]
mod module_init;

use std::path::Path;

fn main() -> Result<(), String> {
    let root = std::env::args().nth(1).expect("site-packages path");
    for standalone in [false, true] {
        let modules = catalog::declarations(standalone);
        // Sort the actual registry to reject cycles and dangling dependencies.
        module_init::plan(&modules)?;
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
        }
    }
    Ok(())
}
