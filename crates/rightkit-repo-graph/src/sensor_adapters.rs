//! Language adapters: analyser tools mapped to tiers, suppression syntax and completion contracts.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::diagnostic_problem::{SuppressionScope, SuppressionSite};
use crate::sensor_key::{SensorLanguage, SensorTier};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolAuthority {
    Pure,
    CompileCapable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionContract {
    ProcessExit,
    LspVersionAndQuiescence,
    Undeclared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SensorTool {
    pub name: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub tier: SensorTier,
    pub authority: ToolAuthority,
    pub completion: CompletionContract,
    pub requires_config: Option<&'static [&'static str]>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletionSignal {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub document_version_sent: Option<u64>,
    pub document_version_reported: Option<u64>,
    pub quiescent: bool,
}

pub fn result_is_complete(contract: CompletionContract, signal: &CompletionSignal) -> bool {
    if signal.timed_out {
        return false;
    }
    match contract {
        CompletionContract::ProcessExit => signal.exit_code.is_some(),
        CompletionContract::LspVersionAndQuiescence => {
            signal.quiescent
                && signal.document_version_sent.is_some()
                && signal.document_version_sent == signal.document_version_reported
        }
        CompletionContract::Undeclared => false,
    }
}

pub trait SensorAdapter {
    fn language(&self) -> SensorLanguage;
    fn tools(&self) -> &'static [SensorTool];
    fn suppression_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite>;
    fn test_skip_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite>;

    fn tools_for_tier(&self, tier: SensorTier) -> Vec<&'static SensorTool> {
        self.tools()
            .iter()
            .filter(|tool| tool.tier == tier)
            .collect()
    }

    fn configured_tools(&self, root: &Path) -> Vec<&'static SensorTool> {
        self.tools()
            .iter()
            .filter(|tool| match tool.requires_config {
                None => true,
                Some(files) => files.iter().any(|f| root.join(f).exists()),
            })
            .collect()
    }
}

pub fn adapter_for(language: SensorLanguage) -> &'static dyn SensorAdapter {
    match language {
        SensorLanguage::Rust => &RustAdapter,
        SensorLanguage::TypeScript => &TypeScriptAdapter,
        SensorLanguage::Python => &PythonAdapter,
        SensorLanguage::Swift => &SwiftAdapter,
    }
}

fn line_site(path: &str, marker: &str, line: u32, last: u32) -> SuppressionSite {
    SuppressionSite {
        path: path.to_string(),
        marker: marker.to_string(),
        scope: SuppressionScope::Lines { first: line, last },
    }
}

fn file_site(path: &str, marker: &str) -> SuppressionSite {
    SuppressionSite {
        path: path.to_string(),
        marker: marker.to_string(),
        scope: SuppressionScope::File,
    }
}

fn rust_item_end(lines: &[&str], attribute_index: usize) -> usize {
    let mut index = attribute_index + 1;
    while index < lines.len() {
        let trimmed = lines[index].trim_start();
        if trimmed.is_empty() || trimmed.starts_with("#[") || trimmed.starts_with("//") {
            index += 1;
        } else {
            break;
        }
    }
    let mut depth: i64 = 0;
    let mut seen_open = false;
    let mut end = index.min(lines.len().saturating_sub(1));
    while index < lines.len() {
        for ch in lines[index].chars() {
            match ch {
                '{' => {
                    depth += 1;
                    seen_open = true;
                }
                '}' => depth -= 1,
                ';' if depth == 0 && !seen_open => {
                    return index;
                }
                _ => {}
            }
        }
        end = index;
        if seen_open && depth <= 0 {
            return index;
        }
        index += 1;
    }
    end
}

pub struct RustAdapter;

static RUST_TOOLS: [SensorTool; 4] = [
    SensorTool {
        name: "rustfmt",
        program: "rustfmt",
        args: &[
            "--check",
            "--edition",
            "2021",
            "--config",
            "skip_children=true",
        ],
        tier: SensorTier::FastLocal,
        authority: ToolAuthority::Pure,
        completion: CompletionContract::ProcessExit,
        requires_config: None,
    },
    SensorTool {
        name: "rust-analyzer",
        program: "rust-analyzer",
        args: &[],
        tier: SensorTier::LiveSemantic,
        authority: ToolAuthority::CompileCapable,
        completion: CompletionContract::LspVersionAndQuiescence,
        requires_config: None,
    },
    SensorTool {
        name: "cargo-check",
        program: "cargo",
        args: &["check", "--message-format=json"],
        tier: SensorTier::Targeted,
        authority: ToolAuthority::CompileCapable,
        completion: CompletionContract::ProcessExit,
        requires_config: None,
    },
    SensorTool {
        name: "clippy",
        program: "cargo",
        args: &["clippy", "--message-format=json"],
        tier: SensorTier::Targeted,
        authority: ToolAuthority::CompileCapable,
        completion: CompletionContract::ProcessExit,
        requires_config: None,
    },
];

impl SensorAdapter for RustAdapter {
    fn language(&self) -> SensorLanguage {
        SensorLanguage::Rust
    }

    fn tools(&self) -> &'static [SensorTool] {
        &RUST_TOOLS
    }

    fn suppression_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let lines: Vec<&str> = source.lines().collect();
        let mut out = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let trimmed = line.trim_start();
            let number = (index + 1) as u32;
            let is_lint_attr = |prefix: &str| {
                trimmed.starts_with(&format!("{prefix}allow("))
                    || trimmed.starts_with(&format!("{prefix}expect("))
            };
            if is_lint_attr("#![") {
                out.push(file_site(path, "#![allow]"));
            } else if is_lint_attr("#[") {
                let end = rust_item_end(&lines, index) as u32 + 1;
                out.push(line_site(path, "#[allow]", number, end));
            }
        }
        out
    }

    fn test_skip_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let lines: Vec<&str> = source.lines().collect();
        let mut out = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if line.trim_start().starts_with("#[ignore") {
                let end = rust_item_end(&lines, index) as u32 + 1;
                out.push(line_site(path, "#[ignore]", (index + 1) as u32, end));
            }
        }
        out
    }
}

pub struct TypeScriptAdapter;

static TYPESCRIPT_TOOLS: [SensorTool; 3] = [
    SensorTool {
        name: "eslint",
        program: "eslint",
        args: &["--format", "json"],
        tier: SensorTier::FastLocal,
        authority: ToolAuthority::Pure,
        completion: CompletionContract::ProcessExit,
        requires_config: Some(&[
            "eslint.config.js",
            "eslint.config.mjs",
            "eslint.config.ts",
            ".eslintrc",
            ".eslintrc.json",
            ".eslintrc.js",
            "biome.json",
        ]),
    },
    SensorTool {
        name: "typescript-language-server",
        program: "typescript-language-server",
        args: &["--stdio"],
        tier: SensorTier::LiveSemantic,
        authority: ToolAuthority::Pure,
        completion: CompletionContract::LspVersionAndQuiescence,
        requires_config: Some(&["tsconfig.json", "jsconfig.json"]),
    },
    SensorTool {
        name: "tsc",
        program: "tsc",
        args: &["--noEmit"],
        tier: SensorTier::Targeted,
        authority: ToolAuthority::CompileCapable,
        completion: CompletionContract::ProcessExit,
        requires_config: Some(&["tsconfig.json"]),
    },
];

impl SensorAdapter for TypeScriptAdapter {
    fn language(&self) -> SensorLanguage {
        SensorLanguage::TypeScript
    }

    fn tools(&self) -> &'static [SensorTool] {
        &TYPESCRIPT_TOOLS
    }

    fn suppression_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let mut out = Vec::new();
        let mut block_open: Option<u32> = None;
        let total = source.lines().count() as u32;
        for (index, line) in source.lines().enumerate() {
            let number = (index + 1) as u32;
            if line.contains("@ts-nocheck") {
                out.push(file_site(path, "@ts-nocheck"));
            } else if line.contains("@ts-ignore") {
                out.push(line_site(path, "@ts-ignore", number, number + 1));
            } else if line.contains("@ts-expect-error") {
                out.push(line_site(path, "@ts-expect-error", number, number + 1));
            } else if line.contains("eslint-disable-next-line") {
                out.push(line_site(
                    path,
                    "eslint-disable-next-line",
                    number,
                    number + 1,
                ));
            } else if line.contains("eslint-disable-line") {
                out.push(line_site(path, "eslint-disable-line", number, number));
            } else if line.contains("eslint-enable") {
                if let Some(first) = block_open.take() {
                    out.push(line_site(path, "eslint-disable", first, number));
                }
            } else if line.contains("eslint-disable") {
                block_open = Some(number);
            }
        }
        if let Some(first) = block_open {
            out.push(line_site(path, "eslint-disable", first, total.max(first)));
        }
        out
    }

    fn test_skip_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let mut out = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let number = (index + 1) as u32;
            let skipped = [
                ".skip(",
                "xit(",
                "xdescribe(",
                "xtest(",
                "it.todo(",
                "test.todo(",
            ]
            .iter()
            .any(|marker| line.contains(marker));
            if skipped {
                out.push(line_site(path, "skip", number, number + 20));
            }
        }
        out
    }
}

pub struct PythonAdapter;

static PYTHON_TOOLS: [SensorTool; 3] = [
    SensorTool {
        name: "ruff",
        program: "ruff",
        args: &["check", "--output-format", "json"],
        tier: SensorTier::FastLocal,
        authority: ToolAuthority::Pure,
        completion: CompletionContract::ProcessExit,
        requires_config: Some(&["ruff.toml", ".ruff.toml", "pyproject.toml"]),
    },
    SensorTool {
        name: "pyright",
        program: "pyright",
        args: &["--outputjson"],
        tier: SensorTier::LiveSemantic,
        authority: ToolAuthority::Pure,
        completion: CompletionContract::ProcessExit,
        requires_config: Some(&["pyrightconfig.json", "pyproject.toml"]),
    },
    SensorTool {
        name: "pytest",
        program: "pytest",
        args: &["-q"],
        tier: SensorTier::Targeted,
        authority: ToolAuthority::CompileCapable,
        completion: CompletionContract::ProcessExit,
        requires_config: Some(&["pytest.ini", "pyproject.toml", "tox.ini", "setup.cfg"]),
    },
];

impl SensorAdapter for PythonAdapter {
    fn language(&self) -> SensorLanguage {
        SensorLanguage::Python
    }

    fn tools(&self) -> &'static [SensorTool] {
        &PYTHON_TOOLS
    }

    fn suppression_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let mut out = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let number = (index + 1) as u32;
            if line.contains("# ruff: noqa")
                || line.contains("# flake8: noqa")
                || line.contains("# pyright: basic")
            {
                out.push(file_site(path, "file noqa"));
            } else if line.contains("# noqa") {
                out.push(line_site(path, "# noqa", number, number));
            } else if line.contains("# type: ignore") {
                out.push(line_site(path, "# type: ignore", number, number));
            } else if line.contains("# pyright: ignore") {
                out.push(line_site(path, "# pyright: ignore", number, number));
            }
        }
        out
    }

    fn test_skip_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let mut out = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let number = (index + 1) as u32;
            let trimmed = line.trim_start();
            let skipped = trimmed.starts_with("@pytest.mark.skip")
                || trimmed.starts_with("@pytest.mark.xfail")
                || trimmed.starts_with("@unittest.skip")
                || trimmed.contains("pytest.skip(");
            if skipped {
                out.push(line_site(path, "skip", number, number + 20));
            }
        }
        out
    }
}

pub struct SwiftAdapter;

static SWIFT_TOOLS: [SensorTool; 2] = [
    SensorTool {
        name: "swiftlint",
        program: "swiftlint",
        args: &["lint", "--reporter", "json"],
        tier: SensorTier::FastLocal,
        authority: ToolAuthority::Pure,
        completion: CompletionContract::ProcessExit,
        requires_config: Some(&[".swiftlint.yml", ".swiftlint.yaml"]),
    },
    SensorTool {
        name: "sourcekit-lsp",
        program: "sourcekit-lsp",
        args: &[],
        tier: SensorTier::LiveSemantic,
        authority: ToolAuthority::CompileCapable,
        completion: CompletionContract::LspVersionAndQuiescence,
        requires_config: Some(&["Package.swift"]),
    },
];

impl SensorAdapter for SwiftAdapter {
    fn language(&self) -> SensorLanguage {
        SensorLanguage::Swift
    }

    fn tools(&self) -> &'static [SensorTool] {
        &SWIFT_TOOLS
    }

    fn suppression_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let mut out = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let number = (index + 1) as u32;
            if line.contains("swiftlint:disable:next") {
                out.push(line_site(
                    path,
                    "swiftlint:disable:next",
                    number,
                    number + 1,
                ));
            } else if line.contains("swiftlint:disable:this")
                || line.contains("swiftlint:disable:previous")
            {
                out.push(line_site(
                    path,
                    "swiftlint:disable",
                    number.saturating_sub(1),
                    number + 1,
                ));
            } else if line.contains("swiftlint:disable") {
                out.push(file_site(path, "swiftlint:disable"));
            }
        }
        out
    }

    fn test_skip_sites(&self, path: &str, source: &str) -> Vec<SuppressionSite> {
        let mut out = Vec::new();
        for (index, line) in source.lines().enumerate() {
            if line.contains("XCTSkip") || line.contains(".disabled(") {
                let number = (index + 1) as u32;
                out.push(line_site(path, "skip", number, number + 20));
            }
        }
        out
    }
}
