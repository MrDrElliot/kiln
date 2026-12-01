use crate::cmake_gen::Generated;
use crate::manifest::{GenerateStep, Manifest};
use crate::sources;
use crate::ui;
use anyhow::{bail, Context, Result};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const STAMP_FILE: &str = ".kiln-generate-stamp";

pub struct Job<'a> {
    pub root: &'a Path,
    pub manifest: &'a Manifest,
    pub index: usize,
    pub step: &'a GenerateStep,
}

impl Job<'_> {
    fn label(&self) -> String {
        self.step.name.clone().unwrap_or_else(|| self.index.to_string())
    }

    pub fn output_dir(&self, binary_dir: &Path) -> PathBuf {
        let unit: String = self.manifest.package.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        binary_dir.join("gen").join(unit).join(self.label())
    }
}

pub struct GenerateContext<'a> {
    pub binary_dir: &'a Path,
    pub profile: &'a str,
    pub features: Vec<String>,
    pub global_defines: Vec<String>,
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_list(items: impl IntoIterator<Item = String>) -> String {
    let parts: Vec<String> = items.into_iter().map(|item| json_string(&item)).collect();
    format!("[{}]", parts.join(", "))
}

fn forward(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn describe(job: &Job<'_>, context: &GenerateContext<'_>, output: &Path, sources: &[PathBuf], headers: &[PathBuf]) -> String {
    let build = &job.manifest.build;
    let package = &job.manifest.package;
    let mut defines = context.global_defines.clone();
    defines.extend(build.public_defines.iter().cloned());
    defines.extend(build.defines.iter().cloned());
    let include_dirs = build.include_dirs().iter().chain(&build.private_include_dirs()).map(|dir| forward(&job.root.join(dir))).collect::<Vec<_>>();
    let kind = match package.kind {
        crate::manifest::Kind::Bin => "bin",
        crate::manifest::Kind::Lib => "lib",
        crate::manifest::Kind::Shared => "shared",
    };
    let mut text = String::from("{\n");
    let _ = writeln!(text, "  \"name\": {},", json_string(&package.name));
    let _ = writeln!(text, "  \"kind\": {},", json_string(kind));
    let _ = writeln!(text, "  \"root\": {},", json_string(&forward(job.root)));
    let _ = writeln!(text, "  \"output\": {},", json_string(&forward(output)));
    let _ = writeln!(text, "  \"profile\": {},", json_string(context.profile));
    let _ = writeln!(text, "  \"features\": {},", json_list(context.features.iter().cloned()));
    let _ = writeln!(text, "  \"defines\": {},", json_list(defines));
    let _ = writeln!(text, "  \"include_dirs\": {},", json_list(include_dirs));
    let _ = writeln!(text, "  \"sources\": {},", json_list(sources.iter().map(|path| forward(path))));
    let _ = writeln!(text, "  \"headers\": {}", json_list(headers.iter().map(|path| forward(path))));
    text.push_str("}\n");
    text
}

pub fn fingerprint(parts: &[String], files: &[PathBuf]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    for part in parts {
        feed(part.as_bytes());
    }
    for file in files {
        feed(file.to_string_lossy().as_bytes());
        if let Ok(metadata) = fs::metadata(file) {
            feed(&metadata.len().to_le_bytes());
            if let Ok(modified) = metadata.modified() {
                if let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH) {
                    feed(&since.as_nanos().to_le_bytes());
                }
            }
        }
    }
    format!("{hash:016x}")
}

fn expand(argument: &str, job: &Job<'_>, context: &GenerateContext<'_>, description: &Path, output: &Path) -> String {
    argument
        .replace("{description}", &forward(description))
        .replace("{output}", &forward(output))
        .replace("{root}", &forward(job.root))
        .replace("{name}", &job.manifest.package.name)
        .replace("{profile}", context.profile)
}

fn input_files(job: &Job<'_>, sources: &[PathBuf], headers: &[PathBuf]) -> Vec<PathBuf> {
    if job.step.inputs.is_empty() {
        return sources.iter().chain(headers).cloned().collect();
    }
    sources::files_under(job.root)
        .into_iter()
        .filter(|path| job.step.inputs.iter().any(|pattern| sources::path_matches(pattern, &sources::relative(job.root, path))))
        .collect()
}

pub fn run(job: &Job<'_>, tool: &Path, context: &GenerateContext<'_>) -> Result<()> {
    let output = job.output_dir(context.binary_dir);
    let build = &job.manifest.build;
    let unit_sources = sources::select(job.root, build)?;
    let headers = sources::headers(job.root, build);
    let description_path = output.with_extension("json");
    let description = describe(job, context, &output, &unit_sources, &headers);
    let arguments: Vec<String> = job.step.args.iter().map(|argument| expand(argument, job, context, &description_path, &output)).collect();

    let mut parts = vec![forward(tool), description.clone()];
    parts.extend(arguments.iter().cloned());
    let mut watched = input_files(job, &unit_sources, &headers);
    if tool.is_file() {
        watched.push(tool.to_path_buf());
    }
    let stamp = fingerprint(&parts, &watched);
    if output.is_dir() && fs::read_to_string(output.join(STAMP_FILE)).is_ok_and(|existing| existing == stamp) {
        return Ok(());
    }

    if output.exists() {
        fs::remove_dir_all(&output).with_context(|| format!("could not clear {}", output.display()))?;
    }
    fs::create_dir_all(&output).with_context(|| format!("could not create {}", output.display()))?;
    fs::write(&description_path, &description).with_context(|| format!("could not write {}", description_path.display()))?;
    let tool_name = tool.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    ui::status("Generating", &format!("{} ({tool_name})", job.manifest.package.name));
    let result = Command::new(tool)
        .args(&arguments)
        .current_dir(job.root)
        .output()
        .with_context(|| format!("could not start {}", tool.display()))?;
    if !result.status.success() {
        eprint!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        bail!("the [[generate]] step `{}` of `{}` failed", job.label(), job.manifest.package.name);
    }
    fs::write(output.join(STAMP_FILE), stamp).with_context(|| format!("could not write the stamp in {}", output.display()))?;
    Ok(())
}

pub fn collect(job: &Job<'_>, binary_dir: &Path, into: &mut Generated) {
    let output = job.output_dir(binary_dir);
    into.include_dirs.push(output.clone());
    into.sources.extend(sources::files_under(&output).into_iter().filter(|path| sources::is_source(path)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_json_strings() {
        assert_eq!(json_string("C:/a \"b\"\\c\n"), "\"C:/a \\\"b\\\"\\\\c\\n\"");
        assert_eq!(json_list(["x".to_owned(), "y".to_owned()]), "[\"x\", \"y\"]");
    }

    #[test]
    fn fingerprint_changes_with_parts() {
        let a = fingerprint(&["one".to_owned()], &[]);
        let b = fingerprint(&["two".to_owned()], &[]);
        assert_ne!(a, b);
        assert_eq!(a, fingerprint(&["one".to_owned()], &[]));
    }
}
