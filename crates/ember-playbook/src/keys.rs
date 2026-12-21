pub(crate) const PLAY: &[&str] = &[
    "name",
    "hosts",
    "needs",
    "vars",
    "vars_files",
    "roles",
    "pre_tasks",
    "tasks",
    "post_tasks",
    "handlers",
    "become",
    "become_user",
    "become_method",
    "environment",
    "serial",
    "strategy",
    "any_errors_fatal",
    "tags",
    "check_mode",
];

pub(crate) const COMMON: &[&str] = &[
    "name",
    "when",
    "tags",
    "become",
    "become_user",
    "become_method",
    "check_mode",
    "environment",
    "delegate_to",
    "run_once",
    "vars",
    "secret",
    "ignore_errors",
    "any_errors_fatal",
];

pub(crate) const MODULE_TASK: &[&str] = &[
    "notify",
    "register",
    "loop",
    "loop_control",
    "changed_when",
    "failed_when",
    "until",
    "retries",
    "delay",
];

pub(crate) const HANDLER: &[&str] = &["listen"];

pub(crate) const BLOCK: &[&str] = &["block", "rescue", "always"];

pub(crate) const IMPORT: &[&str] = &["name", "when", "tags", "vars"];

pub(crate) const ROLE_ENTRY: &[&str] = &["role", "vars", "when", "tags"];

pub(crate) fn hint(key: &str) -> Option<&'static str> {
    Some(match key {
        "no_log" => "use `secret: true` to keep a task's output out of logs",
        "gather_facts" => "facts are gathered automatically when a play uses them",
        "collections" => "external modules are written as namespace.module",
        "include_tasks" => "use import_tasks",
        "include_role" => "use import_role",
        "args" => "put the arguments under the module",
        "local_action" => "use delegate_to: localhost",
        _ if key.starts_with("with_") => "use loop",
        _ => return None,
    })
}
