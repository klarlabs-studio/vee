//! Severity decided from a reviewer's answers to closed questions (ADR 0085).

use serde::{Deserialize, Serialize};

use crate::Severity;

/// The worst thing a finding's defect leads to.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Damage {
    DataUnrecoverable,
    Security,
    WrongResult,
    CheckPassesWrongly,
    CrashOrNoResult,
    Degraded,
    Cosmetic,
}

/// When the defect happens.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum When {
    NormalUse,
    ChosenByOutsider,
    Unusual,
}

/// The longest evidence sentence or reason kept, in characters.
const MAX_SENTENCE_CHARS: usize = 500;

/// The answers the severity is decided from.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeverityFacts {
    pub damage: Damage,
    pub when: When,
    /// One sentence naming the code that shows `damage` and `when`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// The same party could do the same harm directly, without this defect.
    #[serde(default, deserialize_with = "null_is_false")]
    pub already_possible: bool,
    /// Why; without it `already_possible` counts for nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_possible_reason: Option<String>,
}

/// A strict provider schema sends `null` for an answer it leaves out.
fn null_is_false<'de, D: serde::Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    Ok(Option::<bool>::deserialize(input)?.unwrap_or_default())
}

impl SeverityFacts {
    /// The answers in a provider's `facts`, or nothing when they are missing
    /// or not the ones asked for. Never an error: a bad answer must not
    /// invalidate the findings.
    pub fn from_provider(answers: serde_json::Value) -> Option<Self> {
        // serde would also read an array in field order, or `{"security": null}`
        // for a named answer. Only an object with the answers as text counts.
        let named = |field| answers.get(field).is_some_and(serde_json::Value::is_string);
        if !(named("damage") && named("when")) {
            return None;
        }
        let mut facts: Self = serde_json::from_value(answers).ok()?;
        for text in [&mut facts.evidence, &mut facts.already_possible_reason] {
            *text = text
                .take()
                .map(|text| {
                    // One line: it is quoted in a sentence of Vee's own.
                    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    words.chars().take(MAX_SENTENCE_CHARS).collect::<String>()
                })
                .filter(|text| !text.is_empty());
        }
        Some(facts)
    }
}

/// A severity that `already_possible` made lower than the table's.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lowered {
    pub from: Severity,
    pub reason: String,
}

const LOWERED_PREFIX: &str = "Lowered from ";
const LOWERED_BECAUSE: &str = ": the reviewer says the same party could do this directly: ";
const POSSIBLE: &str = "The reviewer says the same party could do this directly: ";

/// Whether a paragraph is the note Vee writes below a lowered finding's text.
pub fn is_lowered_note(paragraph: &str) -> bool {
    paragraph.starts_with(LOWERED_PREFIX) && paragraph.contains(LOWERED_BECAUSE)
}

/// How a finding's severity came about. Absent on findings recorded before
/// facts, and on findings no reviewer wrote.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Rating {
    Facts {
        facts: SeverityFacts,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lowered: Option<Lowered>,
    },
    /// The reviewer sent no usable facts, so its own severity stands.
    Reviewer,
}

impl Rating {
    /// The note of a severity that was lowered.
    pub fn lowered_note(&self) -> Option<String> {
        self.lowered_from().and_then(|_| self.note())
    }

    /// The severity a lowered finding would have had.
    pub fn lowered_from(&self) -> Option<Severity> {
        match self {
            Self::Facts {
                lowered: Some(lowered),
                ..
            } => Some(lowered.from),
            _ => None,
        }
    }

    /// What a reader needs to know about the severity, if anything.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::Facts {
                lowered: Some(lowered),
                ..
            } => Some(format!(
                "{LOWERED_PREFIX}{}{LOWERED_BECAUSE}{}",
                lowered.from.as_str(),
                lowered.reason
            )),
            Self::Facts { facts, .. } => facts
                .already_possible_reason
                .as_deref()
                .filter(|_| facts.already_possible)
                .map(|reason| {
                    let reason = reason.trim_end_matches('.');
                    format!("{POSSIBLE}{reason}. The severity stands.")
                }),
            Self::Reviewer => {
                Some("Severity is the reviewer's own, not decided from facts.".into())
            }
        }
    }
}

/// What the facts decide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decided {
    pub severity: Severity,
    pub lowered: Option<Lowered>,
}

/// The table of ADR 0085.
fn table(damage: Damage, when: When) -> Severity {
    use Severity::{Critical, High, Low, Medium};
    let unusual = when == When::Unusual;
    match damage {
        Damage::DataUnrecoverable => Critical,
        Damage::Security if unusual => High,
        Damage::Security => Critical,
        Damage::WrongResult | Damage::CheckPassesWrongly | Damage::CrashOrNoResult if unusual => {
            Medium
        }
        Damage::WrongResult | Damage::CheckPassesWrongly | Damage::CrashOrNoResult => High,
        Damage::Degraded => Medium,
        Damage::Cosmetic => Low,
    }
}

/// Folders whose files are tests.
const TEST_FOLDERS: &[&str] = &["tests", "test", "__tests__", "testdata"];
/// Name endings of test files that no release builds.
const TEST_NAME_ENDINGS: &[&str] = &[
    "_test.go",
    ".test.ts",
    ".test.tsx",
    ".test.js",
    ".test.jsx",
    ".test.mjs",
    ".test.cjs",
    ".spec.ts",
    ".spec.tsx",
    ".spec.js",
    ".spec.jsx",
    ".spec.mjs",
    ".spec.cjs",
];
/// Test and build files by their whole name, outside every `src` folder.
const TEST_AND_BUILD_FILES: &[&str] = &["conftest.py", "Makefile", "Dockerfile", "build.rs"];
/// CI folders and files, only at the root of the repository.
const CI_FOLDERS: &[&str] = &[".github/workflows/", ".circleci/", ".buildkite/"];
const CI_FILES: &[&str] = &[
    ".gitlab-ci.yml",
    "azure-pipelines.yml",
    "bitbucket-pipelines.yml",
    "Jenkinsfile",
];

/// Whether `path` is a test, a build script or a workflow, the only places
/// where `already_possible` can lower a finding (ADR 0085). The list is closed,
/// compares case exactly, and takes a doubtful path for product code.
pub fn may_be_lowered(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    if path.contains('\\') || parts.iter().any(|part| matches!(*part, "" | "." | "..")) {
        return false;
    }
    let Some((name, folders)) = parts.split_last() else {
        return false;
    };
    // Go ships every file but `_test.go`, wherever it lies.
    if name.ends_with(".go") && !name.ends_with("_test.go") {
        return false;
    }
    if CI_FILES.contains(&path) || CI_FOLDERS.iter().any(|folder| path.starts_with(folder)) {
        return true;
    }
    // Maven and Gradle ship `src/main`, whatever its folders are called.
    if folders.windows(2).any(|pair| pair == ["src", "main"]) {
        return false;
    }
    // Below `src` such a name is an ordinary file, such as a module `build.rs`.
    if (TEST_AND_BUILD_FILES.contains(name) && !folders.contains(&"src"))
        || TEST_NAME_ENDINGS
            .iter()
            .any(|ending| name.ends_with(ending))
        // A `src` folder below `scripts` is a program of its own.
        || (folders.first() == Some(&"scripts") && !folders.contains(&"src"))
        || folders.contains(&"__tests__")
    {
        return true;
    }
    let test_folder = folders
        .iter()
        .position(|folder| TEST_FOLDERS.contains(folder));
    let Some(at) = test_folder else {
        return false;
    };
    // Below `src`, only `src/test` is known not to ship: a `tests` folder
    // there may be compiled into the product.
    let under_source = folders[..at].contains(&"src");
    let source_test = at > 0 && folders[at - 1] == "src" && folders[at] == "test";
    !under_source || source_test
}

/// The severity of a finding with these facts in the file at `path`.
/// `already_possible` makes it at most low only with a reason, only in a test,
/// a build script or a workflow, never for a check that passes wrongly, and
/// never for harm in normal use.
pub fn decide_severity(facts: &SeverityFacts, path: Option<&str>) -> Decided {
    let severity = table(facts.damage, facts.when);
    let reason = facts
        .already_possible_reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty() && facts.already_possible);
    let applies = facts.when != When::NormalUse
        && facts.damage != Damage::CheckPassesWrongly
        && path.is_some_and(may_be_lowered);
    match reason {
        Some(reason) if applies && severity.rank() > Severity::Low.rank() => Decided {
            severity: Severity::Low,
            lowered: Some(Lowered {
                from: severity,
                reason: reason.to_owned(),
            }),
        },
        _ => Decided {
            severity,
            lowered: None,
        },
    }
}
