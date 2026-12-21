use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ember_model::{Error, Node, Origin};
use ember_modules::copy::{self, Source};
use ember_modules::unpack;
use ember_template::Templar;
use sha2::{Digest, Sha256};

use crate::plan::Step;

const DIFF_LINES: usize = 200;

pub struct Prepared {
    pub args: copy::Args,
    pub content: Vec<u8>,
    pub secret: bool,
}

pub fn handles(module: &str) -> bool {
    module == copy::NAME || module == copy::TEMPLATE
}

pub fn prepare(
    templar: &Templar<'_>,
    step: &Step,
    rendered: &Node,
    diff: bool,
) -> Result<Prepared, Error> {
    let spec = copy::spec(&step.module, rendered)?;
    let template = step.module == copy::TEMPLATE;
    let (content, secret) = match &spec.source {
        Source::Content { text, secret } => (text.clone().into_bytes(), *secret),
        Source::File(src) => {
            let kind = if template { "templates" } else { "files" };
            let path = find(src, step, kind)
                .map_err(|message| Error::new(rendered.origin.clone(), message))?;
            let shown = shown(&path, &step.root);
            let bytes = fs::read(&path).map_err(|error| {
                Error::new(
                    rendered.origin.clone(),
                    format!("cannot read `{shown}`: {error}"),
                )
            })?;
            if template {
                let text = String::from_utf8(bytes).map_err(|_| {
                    Error::new(
                        rendered.origin.clone(),
                        format!("the template `{shown}` is not UTF-8 text"),
                    )
                })?;
                let origin = Origin {
                    file: Arc::from(shown),
                    line: 1,
                    column: 1,
                };
                let (out, secret) = templar.template(&text, &origin)?;
                (out.into_bytes(), secret)
            } else {
                (bytes, false)
            }
        }
    };
    if content.len() > copy::LARGEST {
        return Err(Error::new(
            rendered.origin.clone(),
            format!(
                "the content is {} KiB; files larger than {} KiB are not supported yet",
                content.len() / 1024,
                copy::LARGEST / 1024
            ),
        ));
    }
    Ok(Prepared {
        args: spec.args(&content, diff && !secret),
        content,
        secret,
    })
}

fn find(src: &str, step: &Step, kind: &str) -> Result<PathBuf, String> {
    let wanted = Path::new(src);
    if wanted.is_absolute() {
        return if wanted.is_file() {
            Ok(wanted.to_path_buf())
        } else {
            Err(format!("cannot find `{src}`"))
        };
    }
    let task_file = step.root.join(&*step.origin.file);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = task_file.parent() {
        let role = dir.ancestors().find_map(|ancestor| {
            let name = ancestor.file_name()?.to_str()?;
            matches!(name, "tasks" | "handlers")
                .then(|| ancestor.parent())
                .flatten()
        });
        if let Some(role) = role {
            candidates.push(role.join(kind).join(src));
            candidates.push(role.join(src));
        }
        candidates.push(dir.join(kind).join(src));
        candidates.push(dir.join(src));
    }
    candidates.push(step.root.join(kind).join(src));
    candidates.push(step.root.join(src));
    let mut unique: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    if let Some(found) = unique.iter().find(|candidate| candidate.is_file()) {
        return Ok(found.clone());
    }
    let looked: Vec<String> = unique
        .iter()
        .map(|candidate| shown(candidate, &step.root))
        .collect();
    Err(format!(
        "cannot find `{src}`; looked for {}",
        looked.join(", ")
    ))
}

fn shown(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

pub fn diff(before: &str, after: &[u8], dest: &str) -> Vec<String> {
    let Ok(after) = std::str::from_utf8(after) else {
        return vec!["    binary content changed".to_owned()];
    };
    let text = similar::TextDiff::from_lines(before, after);
    let unified = text
        .unified_diff()
        .context_radius(3)
        .header(&format!("{dest} (before)"), &format!("{dest} (after)"))
        .to_string();
    let lines: Vec<&str> = unified.lines().collect();
    let mut out: Vec<String> = lines
        .iter()
        .take(DIFF_LINES)
        .map(|line| format!("    {line}"))
        .collect();
    if lines.len() > DIFF_LINES {
        out.push(format!("    … {} more lines", lines.len() - DIFF_LINES));
    }
    out
}

pub struct Archive {
    pub path: PathBuf,
    pub sha256: String,
    pub args: Vec<u8>,
}

pub fn locate_archive(step: &Step, rendered: &Node) -> Result<Option<PathBuf>, Error> {
    let args = unpack::from_node(rendered)?;
    let unpack::Source::Controller(src) = &args.source else {
        return Ok(None);
    };
    find(src, step, "files")
        .map(Some)
        .map_err(|message| Error::new(rendered.origin.clone(), message))
}

pub fn archive(step: &Step, rendered: &Node) -> Result<Option<Archive>, String> {
    let Some(path) = locate_archive(step, rendered).map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    let mut args = unpack::from_node(rendered).map_err(|error| error.to_string())?;
    let mut file = fs::File::open(&path)
        .map_err(|error| format!("cannot read `{}`: {error}", shown(&path, &step.root)))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer)
            .map_err(|error| format!("cannot read `{}`: {error}", shown(&path, &step.root)))?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
    let sha256: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    args.source = unpack::Source::Cached {
        sha256: sha256.clone(),
        name: shown(&path, &step.root),
    };
    let args = ember_protocol::to_body(&args).map_err(|error| error.to_string())?;
    Ok(Some(Archive { path, sha256, args }))
}
