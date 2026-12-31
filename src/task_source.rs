pub(crate) fn task_decorator(name: &str, operator: &str) -> bool {
    matches!(name, "setup" | "teardown" | "task.skip_if" | "task.run_if")
        || name == operator.trim_matches('@')
}
