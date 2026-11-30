//! `behavior.toml`: how to run one version of the code on one input, where
//! inputs come from, and which differences are noise. It is read from the new
//! code, so the change under test can edit it; the report flags any change to
//! it since the base and lists every normalizer with its reason.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::json::PathPattern;
use crate::limits;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    /// Runs of each version on each input. Two or more, so noise shows up.
    #[serde(default = "default_repeat")]
    pub repeat: u32,
    #[serde(default)]
    pub env: Env,
    #[serde(default)]
    pub setup: Vec<Step>,
    pub harness: Harness,
    #[serde(default)]
    pub inputs: Vec<Source>,
    #[serde(default)]
    pub normalize: Vec<Normalizer>,
    /// Named kinds of difference that a claim's `[claim.compare] declared`
    /// can list. A difference takes the first category whose paths match it,
    /// or else the top-level part it is in (`exit`, `stdout`, `stderr`,
    /// `files`, `code_changes`).
    #[serde(default)]
    pub category: Vec<CategoryDef>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CategoryDef {
    pub name: String,
    pub paths: Vec<String>,
    /// Only differences on inputs from these sources. Default: any source.
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Category {
    pub name: String,
    pub paths: Vec<PathPattern>,
    pub sources: Vec<String>,
}

fn default_repeat() -> u32 {
    2
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Env {
    /// Variables passed through from vibecheck-behavior's own environment.
    #[serde(default)]
    pub pass: Vec<String>,
    /// Variables set to fixed values, such as `TZ = "UTC"`.
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    /// Directories kept between runs, one per version, never shared.
    #[serde(default)]
    pub cache_dirs: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub run: String,
    #[serde(default = "default_setup_timeout")]
    pub timeout_secs: u64,
}

fn default_setup_timeout() -> u64 {
    900
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// One process per input: the input on stdin and in
    /// `$VIBECHECK_BEHAVIOR_INPUT`, a fresh `$VIBECHECK_BEHAVIOR_SCRATCH`.
    Each,
    /// One process for all inputs: JSON lines in `$VIBECHECK_BEHAVIOR_INPUTS`,
    /// one JSON line per input written to `$VIBECHECK_BEHAVIOR_OUTPUTS`.
    Batch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stdout {
    Json,
    Lines,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Harness {
    pub run: String,
    #[serde(default = "default_mode")]
    pub mode: Mode,
    /// Files from the new code copied into the old copy before it runs, such
    /// as the harness script itself.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default = "default_harness_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_stdout")]
    pub stdout: Stdout,
    /// Compare stderr too. Off by default: it is mostly logging.
    #[serde(default)]
    pub stderr: bool,
    /// The entry points the harness exercises, for the record's `called`
    /// (self-reported). Default: the harness command itself.
    #[serde(default)]
    pub called: Vec<String>,
}

impl Harness {
    pub fn called(&self) -> Vec<String> {
        if self.called.is_empty() {
            vec![self.run.clone()]
        } else {
            self.called.clone()
        }
    }
}

fn default_mode() -> Mode {
    Mode::Each
}
fn default_harness_timeout() -> u64 {
    60
}
fn default_stdout() -> Stdout {
    Stdout::Json
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// JSON lines in a file in the new code, such as recorded traffic.
    File,
    /// A command in the new copy that prints JSON lines.
    Command,
    /// A command, such as the test suite, that appends JSON lines to
    /// `$VIBECHECK_BEHAVIOR_RECORD` as it runs.
    Record,
    /// Inputs made from a template and a seed.
    Generate,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub kind: SourceKind,
    pub name: String,
    pub path: Option<String>,
    pub run: Option<String>,
    pub timeout_secs: Option<u64>,
    pub count: Option<u32>,
    pub seed: Option<u64>,
    pub template: Option<toml::Table>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Differences here are not compared; the report lists them as ignored.
    Ignore,
    /// Arrays here are compared as sets of lines, in sorted order.
    Sort,
    /// Parts of strings here that look like `masks` are replaced first.
    Mask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MaskKind {
    Timestamp,
    Uuid,
    Hex,
    /// 40 or more base64 characters, such as a public key.
    Base64,
    Digits,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Normalizer {
    pub path: String,
    pub action: Action,
    #[serde(default)]
    pub masks: Vec<MaskKind>,
    /// Why this is noise and not behavior. Required: it is shown to people.
    pub reason: String,
}

/// A normalizer with its pattern parsed.
#[derive(Debug, Clone)]
pub struct Rule {
    pub pattern: PathPattern,
    pub action: Action,
    pub masks: Vec<MaskKind>,
    pub reason: String,
}

pub fn parse(text: &str) -> Result<Config, String> {
    let config: Config = toml::from_str(text).map_err(|e| format!("behavior.toml: {e}"))?;
    check(&config)?;
    Ok(config)
}

fn check(c: &Config) -> Result<(), String> {
    if c.version != 0 {
        return Err(format!(
            "behavior.toml: version {} is not supported; use 0",
            c.version
        ));
    }
    if !(limits::MIN_REPEAT..=limits::MAX_REPEAT).contains(&c.repeat) {
        return Err(format!(
            "behavior.toml: repeat must be {} to {}, so noise can show up",
            limits::MIN_REPEAT,
            limits::MAX_REPEAT
        ));
    }
    bounded("setup steps", c.setup.len(), limits::MAX_SETUP_STEPS)?;
    bounded(
        "harness files",
        c.harness.files.len(),
        limits::MAX_HARNESS_FILES,
    )?;
    bounded("input sources", c.inputs.len(), limits::MAX_INPUT_SOURCES)?;
    bounded("normalizers", c.normalize.len(), limits::MAX_NORMALIZERS)?;
    if c.inputs.is_empty() {
        return Err("behavior.toml: no [[inputs]]; nothing would be compared".into());
    }
    let timeouts = c.setup.iter().map(|s| s.timeout_secs);
    for t in timeouts.chain([c.harness.timeout_secs]) {
        if t == 0 || t > limits::MAX_TIMEOUT_SECS {
            return Err(format!(
                "behavior.toml: timeout_secs must be 1 to {}",
                limits::MAX_TIMEOUT_SECS
            ));
        }
    }
    for path in c.harness.files.iter().chain(&c.env.cache_dirs) {
        relative(path)?;
    }
    let mut names = std::collections::BTreeSet::new();
    for source in &c.inputs {
        check_source(source)?;
        if !names.insert(source.name.as_str()) {
            return Err(format!(
                "behavior.toml: two input sources are named `{}`",
                source.name
            ));
        }
    }
    categories(c)?;
    rules(c).map(|_| ())
}

pub fn categories(c: &Config) -> Result<Vec<Category>, String> {
    let names: Vec<&str> = c.inputs.iter().map(|i| i.name.as_str()).collect();
    categories_from(&c.category, &names)
}

/// Checks and parses category definitions; `sources` are the input source
/// names they may refer to.
pub fn categories_from(defs: &[CategoryDef], sources: &[&str]) -> Result<Vec<Category>, String> {
    bounded("categories", defs.len(), limits::MAX_NORMALIZERS)?;
    let mut out: Vec<Category> = Vec::new();
    for def in defs {
        let ok = !def.name.is_empty()
            && def.name.len() <= 64
            && def
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if !ok || out.iter().any(|o| o.name == def.name) || def.paths.is_empty() {
            return Err(format!(
                "behavior.toml: category `{}` needs a unique name of a-z0-9_- and at least one path",
                def.name
            ));
        }
        let mut paths = Vec::new();
        for p in &def.paths {
            paths.push(PathPattern::parse(p).map_err(|e| format!("behavior.toml: {e}"))?);
        }
        for src in &def.sources {
            if !sources.contains(&src.as_str()) {
                return Err(format!(
                    "behavior.toml: category `{}` names input source `{src}`, which does not exist",
                    def.name
                ));
            }
        }
        out.push(Category {
            name: def.name.clone(),
            paths,
            sources: def.sources.clone(),
        });
    }
    Ok(out)
}

fn bounded(what: &str, n: usize, max: usize) -> Result<(), String> {
    if n > max {
        return Err(format!("behavior.toml: {n} {what}; at most {max}"));
    }
    Ok(())
}

/// A path inside the copy: relative, no `..`, no empty segments.
pub fn relative(path: &str) -> Result<(), String> {
    let bad = path.is_empty()
        || path.starts_with('/')
        || path
            .split('/')
            .any(|s| s.is_empty() || s == ".." || s == ".");
    if bad {
        return Err(format!(
            "behavior.toml: `{path}` must be a plain relative path"
        ));
    }
    Ok(())
}

fn check_source(s: &Source) -> Result<(), String> {
    let name_ok = !s.name.is_empty()
        && s.name.len() <= 64
        && s.name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !name_ok {
        return Err(format!(
            "behavior.toml: input source name `{}` must be 1 to 64 of a-z0-9-_",
            s.name
        ));
    }
    let need = |field: bool, what: &str| -> Result<(), String> {
        if field {
            Ok(())
        } else {
            Err(format!(
                "behavior.toml: input source `{}` needs `{what}`",
                s.name
            ))
        }
    };
    let only = |extra: bool| -> Result<(), String> {
        if extra {
            Err(format!(
                "behavior.toml: input source `{}` has fields its kind does not use",
                s.name
            ))
        } else {
            Ok(())
        }
    };
    match s.kind {
        SourceKind::File => {
            need(s.path.is_some(), "path")?;
            relative(s.path.as_deref().unwrap_or(""))?;
            only(s.run.is_some() || s.count.is_some() || s.seed.is_some() || s.template.is_some())
        }
        SourceKind::Command | SourceKind::Record => {
            need(s.run.is_some(), "run")?;
            only(s.path.is_some() || s.count.is_some() || s.seed.is_some() || s.template.is_some())
        }
        SourceKind::Generate => {
            need(s.template.is_some(), "template")?;
            need(s.count.is_some(), "count")?;
            only(s.path.is_some() || s.run.is_some() || s.timeout_secs.is_some())
        }
    }
}

pub fn rules(c: &Config) -> Result<Vec<Rule>, String> {
    rules_from(&c.normalize)
}

/// Checks and parses normalizers.
pub fn rules_from(normalizers: &[Normalizer]) -> Result<Vec<Rule>, String> {
    bounded("normalizers", normalizers.len(), limits::MAX_NORMALIZERS)?;
    let mut out = Vec::new();
    for n in normalizers {
        if n.reason.trim().is_empty() {
            return Err(format!(
                "behavior.toml: normalizer `{}` needs a reason",
                n.path
            ));
        }
        if (n.action == Action::Mask) == n.masks.is_empty() {
            return Err(format!(
                "behavior.toml: normalizer `{}`: `masks` is required with action \"mask\" and only then",
                n.path
            ));
        }
        out.push(Rule {
            pattern: PathPattern::parse(&n.path).map_err(|e| format!("behavior.toml: {e}"))?,
            action: n.action,
            masks: n.masks.clone(),
            reason: n.reason.clone(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
version = 0
[harness]
run = "./h.sh"
[[inputs]]
kind = "generate"
name = "g"
count = 3
template = { a = { int = [0, 3] } }
[[normalize]]
path = "stdout.at"
action = "mask"
masks = ["timestamp"]
reason = "the clock"
"#;

    #[test]
    fn parses_a_minimal_config_with_defaults() {
        let c = parse(GOOD).unwrap();
        assert_eq!(c.repeat, 2);
        assert_eq!(c.harness.mode, Mode::Each);
        assert_eq!(rules(&c).unwrap().len(), 1);
    }

    #[test]
    fn rejects_what_would_hide_behavior_or_noise() {
        let once = GOOD.replace("version = 0", "version = 0\nrepeat = 1");
        assert!(parse(&once).unwrap_err().contains("repeat"));
        let unknown = GOOD.replace("[harness]", "[harness]\nstdin = true");
        assert!(parse(&unknown).is_err());
        let no_reason = GOOD.replace("reason = \"the clock\"", "reason = \" \"");
        assert!(parse(&no_reason).unwrap_err().contains("reason"));
        let mask_without = GOOD.replace("masks = [\"timestamp\"]", "");
        assert!(parse(&mask_without).is_err());
        let escape = GOOD.replace("run = \"./h.sh\"", "run = \"./h.sh\"\nfiles = [\"../x\"]");
        assert!(parse(&escape).is_err());
        let no_inputs = "version = 0\n[harness]\nrun = \"x\"\n";
        assert!(parse(no_inputs).unwrap_err().contains("no [[inputs]]"));
    }
}
