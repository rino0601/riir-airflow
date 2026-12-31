use ignore::gitignore::GitignoreBuilder;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(crate) fn might_contain_dag(bytes: &[u8]) -> bool {
    let contains = |word: &[u8]| {
        bytes
            .windows(word.len())
            .any(|s| s.eq_ignore_ascii_case(word))
    };
    contains(b"airflow") && (contains(b"dag") || contains(b"asset"))
}

pub(crate) fn parse_context(source: &str, line: usize) -> String {
    let start = line.saturating_sub(6);
    source
        .lines()
        .enumerate()
        .skip(start)
        .take(line.saturating_add(5) - start)
        .map(|(index, text)| {
            let number = index + 1;
            if number == line {
                format!(">{number:3} | {text}")
            } else {
                format!("{number:4} | {text}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) enum Error {
    Read(io::Error),
    Loop(PathBuf),
    Pattern(String),
}

type Rule<'a, E> = Rc<dyn Fn(&Path, bool) -> Result<Option<bool>, E> + 'a>;

pub(crate) fn discover<'a, E: From<Error> + 'a>(
    root: &Path,
    regexp: bool,
    compile: impl Fn(&str) -> Result<Option<Rule<'a, E>>, E>,
) -> Result<Vec<PathBuf>, E> {
    let mut files = Vec::new();
    let mut visited = HashSet::new();
    let mut pending = vec![(root.to_owned(), Vec::<Rule<'a, E>>::new())];
    while let Some((dir, mut rules)) = pending.pop() {
        let Ok(entries) = dir.read_dir() else {
            continue;
        };
        let ignore = dir.join(".airflowignore");
        if ignore.is_file() {
            let contents = std::fs::read_to_string(&ignore).map_err(Error::Read)?;
            let mut builder = GitignoreBuilder::new(&dir);
            for line in contents.lines() {
                let pattern = line.split_once('#').map_or(line, |(p, _)| p.trim_end());
                if pattern.is_empty() {
                    continue;
                }
                if regexp {
                    if let Some(rule) = compile(pattern)? {
                        rules.push(rule);
                    }
                } else if pattern.trim() != "/" {
                    builder
                        .add_line(None, pattern)
                        .map_err(|e| Error::Pattern(e.to_string()))?;
                }
            }
            if !regexp {
                let matcher = builder.build().map_err(|e| Error::Pattern(e.to_string()))?;
                rules.push(Rc::new(move |path, is_dir| {
                    let m = matcher.matched(path, is_dir);
                    Ok((!m.is_none()).then(|| m.is_ignore()))
                }));
            }
        }
        let mut children = vec![];
        for entry in entries.flatten() {
            let path = entry.path();
            let is_dir = path.is_dir();
            if !is_dir && path == ignore {
                continue;
            }
            // A nested glob can re-include a file excluded by a parent.
            let mut ignored = false;
            for rule in rules.iter().rev() {
                if let Some(value) = rule(&path, is_dir)? {
                    ignored = value;
                    break;
                }
            }
            if ignored {
                continue;
            }
            if is_dir {
                let resolved = path.canonicalize().map_err(Error::Read)?;
                if !visited.insert(resolved.clone()) {
                    return Err(Error::Loop(resolved).into());
                }
                children.push((path, rules.clone()));
            } else {
                files.push(path)
            }
        }
        pending.extend(children.into_iter().rev());
    }
    Ok(files)
}
