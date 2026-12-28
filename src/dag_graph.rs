//! Ordered DAG and sibling graphs. Indices always follow declaration order.
use std::collections::{HashMap, HashSet};

type Edges = Vec<Vec<usize>>;

// A back edge identifies its source for DAG diagnostics. Group projections can
// contain cycles, so keep the finish order for the second pass of Kosaraju.
fn finish_order(edges: &[Vec<usize>]) -> (Vec<usize>, Option<usize>) {
    let mut active = vec![false; edges.len()];
    let mut seen = vec![false; edges.len()];
    let mut finished = Vec::with_capacity(edges.len());
    let mut faulty = None;
    let mut stack = vec![];
    for start in 0..edges.len() {
        if seen[start] {
            continue;
        }
        stack.push((start, 0));
        while let Some((node, i)) = stack.pop() {
            seen[node] = true;
            active[node] = true;
            if let Some(&next) = edges[node].get(i) {
                stack.push((node, i + 1));
                if active[next] {
                    faulty.get_or_insert(node);
                } else if !seen[next] {
                    stack.push((next, 0));
                }
            } else {
                active[node] = false;
                finished.push(node);
            }
        }
    }
    (finished, faulty)
}

pub(crate) fn faulty_task(tasks: &[(String, Vec<String>)]) -> Option<&str> {
    let ids: HashMap<_, _> = tasks
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (id, i))
        .collect();
    let edges: Edges = tasks
        .iter()
        .map(|(_, children)| {
            children
                .iter()
                .filter_map(|id| ids.get(id).copied())
                .collect()
        })
        .collect();
    finish_order(&edges).1.map(|i| tasks[i].0.as_str())
}

pub(crate) fn flatten<T, I, E>(
    root: T,
    mut children: impl FnMut(T) -> Result<I, E>,
    mut is_group: impl FnMut(&T) -> Result<bool, E>,
) -> Result<Vec<T>, E>
where
    I: Iterator<Item = Result<T, E>>,
{
    let mut tasks = vec![];
    let mut stack = vec![children(root)?];
    while let Some(iter) = stack.last_mut() {
        let Some(child) = iter.next() else {
            stack.pop();
            continue;
        };
        let child = child?;
        if is_group(&child)? {
            stack.push(children(child)?);
        } else {
            tasks.push(child);
        }
    }
    Ok(tasks)
}

pub(crate) fn valid_setup_dependencies<T, I, E>(
    tasks: impl Iterator<Item = Result<T, E>>,
    is_setup: impl Fn(&T) -> Result<bool, E>,
    downstream: impl Fn(&T) -> Result<I, E>,
    is_teardown: impl Fn(&T) -> Result<bool, E>,
    trigger_rule_matches: impl Fn(&T, &str) -> Result<bool, E>,
) -> Result<bool, E>
where
    I: Iterator<Item = Result<T, E>>,
{
    for task in tasks {
        let task = task?;
        if !is_setup(&task)? {
            continue;
        }
        for child in downstream(&task)? {
            let child = child?;
            if !is_teardown(&child)? && !trigger_rule_matches(&child, "all_success")? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(crate) fn boundary<T, E>(
    tasks: Vec<T>,
    upstream: bool,
    id: impl Fn(&T) -> Result<String, E>,
    edges: impl Fn(&T, bool) -> Result<HashSet<String>, E>,
    is_teardown: impl Fn(&T) -> Result<bool, E>,
    is_setup: impl Fn(&T) -> Result<bool, E>,
    neighbors: impl Fn(&T, bool) -> Result<Vec<T>, E>,
) -> Result<Vec<T>, E> {
    let local = tasks.iter().map(&id).collect::<Result<HashSet<_>, _>>()?;
    let mut result = vec![];
    for task in tasks {
        if !edges(&task, upstream)?.is_disjoint(&local) {
            continue;
        }
        if upstream || !is_teardown(&task)? {
            result.push(task);
            continue;
        }

        // Each teardown path contributes its last work tasks, including repeats.
        // Push in reverse to visit predecessors in their original order.
        let mut stack = neighbors(&task, true)?;
        stack.reverse();
        'path: while let Some(prev) = stack.pop() {
            if !local.contains(&id(&prev)?) {
                continue;
            }
            if is_teardown(&prev)? {
                stack.extend(neighbors(&prev, true)?.into_iter().rev());
            } else if !is_setup(&prev)? {
                for next in neighbors(&prev, false)? {
                    if local.contains(&id(&next)?) && !is_teardown(&next)? {
                        continue 'path;
                    }
                }
                result.push(prev);
            }
        }
    }
    Ok(result)
}

pub(crate) struct Projection {
    deps: Edges,
}

impl Projection {
    // Resolve only as far as the nearest direct child. An upstream outside this
    // subtree has no bearing on the relative order of these siblings.
    pub(crate) fn build<E, G>(
        ids: &[String],
        mut upstream: impl FnMut(usize) -> Result<HashSet<String>, E>,
        mut group_for: impl FnMut(&str) -> Result<Option<G>, E>,
        mut group_id: impl FnMut(&G) -> Result<Option<String>, E>,
        mut parent: impl FnMut(&G) -> Result<Option<G>, E>,
    ) -> Result<Self, E> {
        let indices: HashMap<_, _> = ids.iter().enumerate().map(|(i, id)| (id, i)).collect();
        let mut deps = Vec::with_capacity(ids.len());
        for i in 0..ids.len() {
            let mut parents = HashSet::new();
            for id in upstream(i)? {
                if let Some(&j) = indices.get(&id) {
                    parents.insert(j);
                    continue;
                }
                let mut group = group_for(&id)?;
                while let Some(current) = group {
                    if let Some(key) = group_id(&current)?
                        && let Some(&j) = indices.get(&key)
                    {
                        parents.insert(j);
                        break;
                    }
                    group = parent(&current)?;
                }
            }
            parents.remove(&i);
            deps.push(parents.into_iter().collect());
        }
        Ok(Self { deps })
    }

    fn components(&self, finish: Vec<usize>) -> (Vec<usize>, Edges) {
        let mut reverse = vec![vec![]; self.deps.len()];
        for (i, parents) in self.deps.iter().enumerate() {
            for &j in parents {
                reverse[j].push(i);
            }
        }
        let mut roots = vec![None; reverse.len()];
        for start in finish.into_iter().rev() {
            if roots[start].is_some() {
                continue;
            }
            let mut stack = vec![start];
            roots[start] = Some(start);
            while let Some(i) = stack.pop() {
                for &j in &reverse[i] {
                    if roots[j].is_none() {
                        roots[j] = Some(start);
                        stack.push(j);
                    }
                }
            }
        }
        let mut numbering = HashMap::new();
        let mut members = Edges::new();
        let mut component = vec![];
        for (i, root) in roots.into_iter().enumerate() {
            let c = *numbering.entry(root).or_insert_with(|| {
                members.push(vec![]);
                members.len() - 1
            });
            members[c].push(i);
            component.push(c);
        }
        (component, members)
    }

    pub(crate) fn cycles(&self) -> Edges {
        let (finish, cycle) = finish_order(&self.deps);
        if cycle.is_none() {
            return vec![];
        }
        let (_, mut members) = self.components(finish);
        members.retain(|group| group.len() > 1);
        members
    }

    pub(crate) fn order(&self) -> Vec<usize> {
        let (finish, cycle) = finish_order(&self.deps);
        if cycle.is_none() {
            return pass_order(&self.deps, finish);
        }
        // Collapse each cycle into one unit positioned at its first child.
        let (component, members) = self.components(finish);
        let mut units = vec![vec![]; members.len()];
        for (i, parents) in self.deps.iter().enumerate() {
            for &j in parents {
                if component[i] != component[j] {
                    units[component[i]].push(component[j]);
                }
            }
        }
        pass_order(&units, finish_order(&units).0)
            .into_iter()
            .flat_map(|c| members[c].iter().copied())
            .collect()
    }
}

// Dependencies finish before their children in an acyclic graph. A later
// sibling forces the child into the next insertion-order sweep.
fn pass_order(deps: &[Vec<usize>], finish: Vec<usize>) -> Vec<usize> {
    let mut pass = vec![0; deps.len()];
    for i in finish {
        pass[i] = deps[i]
            .iter()
            .map(|&j| pass[j] + usize::from(j > i))
            .max()
            .unwrap_or(0);
    }
    let mut order: Vec<_> = (0..deps.len()).collect();
    order.sort_by_key(|&i| pass[i]);
    order
}

#[derive(Default)]
pub(crate) struct GroupCycleReport {
    listed: Vec<String>,
    omitted: usize,
}

impl GroupCycleReport {
    pub(crate) fn record(&mut self, members: &[String]) {
        const MAX_CYCLES: usize = 10;
        const MAX_MEMBERS: usize = 5;

        if members.len() < 2 {
            return;
        }
        if self.listed.len() == MAX_CYCLES {
            self.omitted += 1;
            return;
        }
        let n = members.len();
        self.listed.push(if n > MAX_MEMBERS {
            format!(
                "{} and {} more",
                members[..MAX_MEMBERS].join(", "),
                n - MAX_MEMBERS
            )
        } else {
            format!("{} and {}", members[..n - 1].join(", "), members[n - 1])
        });
    }

    pub(crate) fn summary(&self) -> Option<String> {
        if self.listed.is_empty() {
            return None;
        }
        let note = match self.omitted {
            0 => String::new(),
            1 => " (1 more cycle not listed)".to_owned(),
            n => format!(" ({n} more cycles not listed)"),
        };
        Some(format!(
            "{} depend on each other in a cycle{note}. Cyclic TaskGroup \
             dependencies are deprecated and will fail Dag parsing in Airflow 3.5. See \
             \"Cyclic TaskGroup dependencies\" in the docs.",
            self.listed.join("; ")
        ))
    }
}

pub(crate) enum Relatives {
    Downstream,
    DirectDownstream,
    Upstream,
    SetupsAndTeardowns,
}

pub(crate) struct Subset {
    pub downstream: bool,
    pub upstream: bool,
    pub direct_upstream: bool,
}

impl Subset {
    pub(crate) fn select<T, I, E>(
        self,
        matched: Vec<(String, T)>,
        id: impl Fn(&T) -> Result<String, E>,
        is_setup: impl Fn(&T) -> Result<bool, E>,
        is_teardown: impl Fn(&T) -> Result<bool, E>,
        relatives: impl Fn(&T, Relatives) -> Result<I, E>,
        parents: impl Fn(&str) -> Result<HashSet<String>, E>,
    ) -> Result<HashSet<String>, E>
    where
        I: Iterator<Item = Result<T, E>>,
    {
        let mut keep = HashSet::new();
        let include_scope = |task: &T, keep: &mut HashSet<String>| -> Result<(), E> {
            if !is_setup(task)? && !is_teardown(task)? {
                for relative in relatives(task, Relatives::SetupsAndTeardowns)? {
                    keep.insert(id(&relative?)?);
                }
            }
            Ok(())
        };
        for (key, task) in matched {
            keep.insert(key);
            if self.downstream {
                for child in relatives(&task, Relatives::Downstream)? {
                    let child = child?;
                    keep.insert(id(&child)?);
                    include_scope(&child, &mut keep)?;
                }
            } else if is_setup(&task)? {
                for child in relatives(&task, Relatives::DirectDownstream)? {
                    let child = child?;
                    if is_teardown(&child)? {
                        keep.insert(id(&child)?);
                    }
                }
            }
            if self.upstream {
                for relative in relatives(&task, Relatives::Upstream)? {
                    keep.insert(id(&relative?)?);
                }
            } else {
                include_scope(&task, &mut keep)?;
            }
        }
        // Expand the completed selection by exactly one edge.
        if self.direct_upstream {
            let mut extra = HashSet::new();
            for key in &keep {
                extra.extend(parents(key)?);
            }
            keep.extend(extra);
        }
        Ok(keep)
    }
}

// A group survives only if at least one descendant task survives.
pub(crate) fn prune_group<G, I, E>(
    group: &G,
    selected: &HashSet<String>,
    children: &impl Fn(&G) -> Result<I, E>,
    attach: &impl Fn(&G, &str) -> Result<(), E>,
    remove: &impl Fn(&G, &str) -> Result<(), E>,
) -> Result<bool, E>
where
    I: Iterator<Item = Result<(String, Option<G>), E>>,
{
    let mut nonempty = false;
    for child in children(group)? {
        let (id, subgroup) = child?;
        let retain = if let Some(subgroup) = subgroup {
            prune_group(&subgroup, selected, children, attach, remove)?
        } else if selected.contains(&id) {
            attach(group, &id)?;
            true
        } else {
            false
        };
        if retain {
            nonempty = true;
        } else {
            remove(group, &id)?;
        }
    }
    Ok(nonempty)
}

#[derive(Clone, Copy)]
pub(crate) enum KeyKind {
    TaskOrDag,
    Group,
}

impl KeyKind {
    pub(crate) fn validate(self, key: &str) -> Result<(), String> {
        let (limit, extra) = match self {
            Self::TaskOrDag => (250, "dots, "),
            Self::Group => (200, ""),
        };
        let length = key.chars().count();
        if length > limit {
            return Err(format!(
                "The key has to be less than {limit} characters, not {length}"
            ));
        }
        // Python's $ also matches before a single final newline.
        let value = key.strip_suffix('\n').unwrap_or(key);
        if value.is_empty()
            || !value.chars().all(|c| {
                c.is_alphanumeric()
                    || matches!(c, '-' | '_')
                    || (c == '.' && matches!(self, Self::TaskOrDag))
            })
        {
            return Err(format!(
                "The key {key:?} has to be made of alphanumeric characters, dashes, {extra}and underscores exclusively"
            ));
        }
        Ok(())
    }
}

pub(crate) fn relative_ids<E>(
    mut frontier: HashSet<String>,
    depth: Option<usize>,
    adjacent: impl Fn(&str) -> Result<HashSet<String>, E>,
) -> Result<HashSet<String>, E> {
    let mut seen = HashSet::new();
    for _ in 0..depth.unwrap_or(usize::MAX) {
        if frontier.is_empty() {
            break;
        }
        let mut next = HashSet::new();
        for id in frontier {
            if !seen.contains(&id) {
                next.extend(adjacent(&id)?);
                seen.insert(id);
            }
        }
        frontier = next;
    }
    Ok(seen)
}

pub(crate) fn upstream_scope<T, E>(
    upstream: Vec<T>,
    downstream: Option<Vec<T>>,
    only_setups: bool,
    setup: impl Fn(&T) -> Result<bool, E>,
    teardown: impl Fn(&T) -> Result<bool, E>,
    children: impl Fn(&T) -> Result<Vec<T>, E>,
    id: impl Fn(&T) -> Result<String, E>,
) -> Result<Vec<T>, E> {
    let mut reachable = HashSet::new();
    if let Some(tasks) = &downstream {
        for task in tasks {
            if teardown(task)? {
                reachable.insert(id(task)?);
            }
        }
    }
    let mut result = Vec::new();
    for task in upstream {
        if !setup(&task)? {
            if downstream.is_none() {
                result.push(task);
            }
            continue;
        }
        let mut cleanups = Vec::new();
        let mut relevant = downstream.is_none();
        for child in children(&task)? {
            if teardown(&child)? {
                relevant |= reachable.contains(&id(&child)?);
                cleanups.push(child);
            }
        }
        if relevant || cleanups.is_empty() {
            result.push(task);
            if !only_setups {
                result.extend(cleanups);
            }
        }
    }
    Ok(result)
}
