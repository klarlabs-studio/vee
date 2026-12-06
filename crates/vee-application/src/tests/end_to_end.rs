use super::{choose, context, detect, Framework, Target};
use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) {
    assert!(Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .status()
        .unwrap()
        .success());
}

/// A repository with `files` committed, and `src/app.ts` changed in the
/// working tree.
fn repository(files: &[(&str, &str)]) -> (tempfile::TempDir, vee_core::ChangeSet) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "vee@example.invalid"]);
    git(root, &["config", "user.name", "Vee test"]);
    for (path, text) in files
        .iter()
        .chain([("src/app.ts", "export const a = 1;\n")].iter())
    {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "base"]);
    std::fs::write(root.join("src/app.ts"), "export const a = 2;\n").unwrap();
    let change_set = crate::capture_change_set(root, vee_git::ChangeScope::WorkingTree).unwrap();
    (directory, change_set)
}

/// A name, the committed files, and the framework, evidence and test
/// directories Vee should find.
type DetectionCase = (
    &'static str,
    &'static [(&'static str, &'static str)],
    Framework,
    &'static str,
    &'static [&'static str],
);

#[test]
fn detects_each_framework_and_where_its_tests_live() {
    let cases: &[DetectionCase] = &[
        (
            "playwright with testDir",
            &[
                (
                    "web/playwright.config.ts",
                    "export default defineConfig({ testDir: './e2e', use: {} });\n",
                ),
                (
                    "web/e2e/login.spec.ts",
                    "import { test } from '@playwright/test';\n",
                ),
            ],
            Framework::Playwright,
            "web/playwright.config.ts",
            &["web/e2e"],
        ),
        (
            "playwright from package.json, default directory",
            &[(
                "package.json",
                r#"{"devDependencies": {"@playwright/test": "^1.50.0"}}"#,
            )],
            Framework::Playwright,
            "package.json",
            &["tests"],
        ),
        (
            "cypress",
            &[
                ("cypress.config.ts", "export default {};\n"),
                ("cypress/e2e/home.cy.ts", "describe('home', () => {});\n"),
            ],
            Framework::Cypress,
            "cypress.config.ts",
            &["cypress/e2e"],
        ),
        (
            "webdriverio",
            &[
                ("wdio.conf.ts", "export const config = {};\n"),
                ("test/specs/login.e2e.ts", "describe('login', () => {});\n"),
            ],
            Framework::Webdriverio,
            "wdio.conf.ts",
            &["test/specs", "test"],
        ),
        (
            "detox",
            &[
                ("mobile/.detoxrc.js", "module.exports = {};\n"),
                ("mobile/e2e/start.test.js", "describe('start', () => {});\n"),
            ],
            Framework::Detox,
            "mobile/.detoxrc.js",
            &["mobile/e2e"],
        ),
        (
            "maestro",
            &[(
                "app/.maestro/login.yaml",
                "appId: com.example\n---\n- launchApp\n",
            )],
            Framework::Maestro,
            "app/.maestro/login.yaml",
            &["app/.maestro"],
        ),
        (
            "selenium in python",
            &[
                ("requirements-dev.txt", "pytest==8.3\nselenium==4.27.1\n"),
                ("tests/ui/test_login.py", "from selenium import webdriver\n"),
                (
                    "tests/unit/test_math.py",
                    "def test_add(): assert 1 + 1 == 2\n",
                ),
            ],
            Framework::Selenium,
            "requirements-dev.txt",
            &["tests/ui"],
        ),
    ];
    for (name, files, framework, evidence, roots) in cases {
        let (directory, change_set) = repository(files);
        let targets = detect(directory.path(), &change_set).unwrap();
        assert_eq!(targets.len(), 1, "{name}: {targets:?}");
        let target = &targets[0];
        assert_eq!(target.framework, *framework, "{name}");
        assert_eq!(target.evidence, *evidence, "{name}");
        assert_eq!(target.roots, *roots, "{name}");
    }
}

#[test]
fn a_target_allows_only_its_own_test_files_in_its_directories() {
    let cases: &[(Framework, &[&str], &str, bool)] = &[
        (
            Framework::Playwright,
            &["web/e2e"],
            "web/e2e/checkout.spec.ts",
            true,
        ),
        (
            Framework::Playwright,
            &["web/e2e"],
            "web/e2e/nested/cart.spec.ts",
            true,
        ),
        (
            Framework::Playwright,
            &["web/e2e"],
            "web/src/checkout.spec.ts",
            false,
        ),
        (
            Framework::Playwright,
            &["web/e2e"],
            "web/e2e/helpers.ts",
            false,
        ),
        (
            Framework::Playwright,
            &["web/e2e"],
            "web/e2e/../src/app.spec.ts",
            false,
        ),
        (
            Framework::Playwright,
            &["web/e2e"],
            "web/e2e/node_modules/x.spec.ts",
            false,
        ),
        (
            Framework::Playwright,
            &["web/e2e"],
            "web/e2e2/x.spec.ts",
            false,
        ),
        (
            Framework::Cypress,
            &["cypress/e2e"],
            "cypress/e2e/home.cy.ts",
            true,
        ),
        (
            Framework::Cypress,
            &["cypress/e2e"],
            "cypress/e2e/home.spec.ts",
            false,
        ),
        (
            Framework::Maestro,
            &["app/.maestro"],
            "app/.maestro/checkout.yaml",
            true,
        ),
        (
            Framework::Maestro,
            &["app/.maestro"],
            "app/config.yaml",
            false,
        ),
        (
            Framework::Selenium,
            &["tests/ui"],
            "tests/ui/test_checkout.py",
            true,
        ),
        (
            Framework::Selenium,
            &["tests/ui"],
            "tests/ui/conftest.py",
            false,
        ),
    ];
    for (framework, roots, path, allowed) in cases {
        let target = Target {
            framework: *framework,
            evidence: String::new(),
            roots: roots.iter().map(|root| (*root).to_owned()).collect(),
        };
        assert_eq!(target.allows(path), *allowed, "{framework:?} {path}");
    }
}

#[test]
fn vee_never_picks_a_framework_for_the_repository() {
    // None set up.
    let (directory, change_set) = repository(&[("README.md", "# app\n")]);
    let error = choose(detect(directory.path(), &change_set).unwrap(), None).unwrap_err();
    assert!(error.contains("does not pick one"), "{error}");
    let error = choose(
        detect(directory.path(), &change_set).unwrap(),
        Some(Framework::Playwright),
    )
    .unwrap_err();
    assert!(error.contains("no playwright setup"), "{error}");

    // Two set up: the caller chooses.
    let (directory, change_set) = repository(&[
        ("playwright.config.ts", "export default {};\n"),
        ("mobile/.maestro/login.yaml", "appId: x\n"),
    ]);
    let targets = detect(directory.path(), &change_set).unwrap();
    let error = choose(targets.clone(), None).unwrap_err();
    assert!(error.contains("--framework"), "{error}");
    assert_eq!(
        choose(targets, Some(Framework::Maestro)).unwrap().framework,
        Framework::Maestro
    );

    // A dependency without any test: nowhere known to write.
    let (directory, change_set) = repository(&[("requirements.txt", "selenium==4.27.1\n")]);
    let error = choose(detect(directory.path(), &change_set).unwrap(), None).unwrap_err();
    assert!(error.contains("no test uses it yet"), "{error}");
}

#[test]
fn the_context_shows_the_configuration_and_existing_tests() {
    let (directory, change_set) = repository(&[
        (
            "cypress.config.ts",
            "export default { e2e: { baseUrl: 'http://localhost:3000' } };\n",
        ),
        (
            "cypress/e2e/home.cy.ts",
            "describe('home', () => { cy.visit('/'); });\n",
        ),
        (
            "cypress/support/commands.ts",
            "Cypress.Commands.add('login', () => {});\n",
        ),
    ]);
    let target = choose(detect(directory.path(), &change_set).unwrap(), None).unwrap();
    let context = context(directory.path(), &change_set, &target).unwrap();
    assert_eq!(context["framework"], "cypress");
    assert!(context["evidence"]["text"]
        .as_str()
        .unwrap()
        .contains("baseUrl"));
    let examples = context["existing_tests"].as_array().unwrap();
    assert_eq!(examples.len(), 1);
    assert_eq!(examples[0]["path"], "cypress/e2e/home.cy.ts");
    assert_eq!(context["test_roots"], serde_json::json!(["cypress/e2e"]));
}
