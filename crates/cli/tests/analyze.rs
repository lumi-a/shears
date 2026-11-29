//! Runs `shears analyze` on a small graph.

#![expect(
    unused_crate_dependencies,
    reason = "this integration test only runs the binary and builds its input with \
              shears_core, not every dependency the binary declares."
)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use shears_core::ingest::{self, RawFile};

/// Writes `contents` to the file `name` in this test binary's temporary directory, and
/// returns its path.
fn write(name: &str, contents: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::write(&path, contents).expect("the temporary directory is writable");
    path
}

/// A `graph.json` where planks make sticks, and dirt is just there.
fn graph_json() -> String {
    let files = [
        (
            "registries/item.json",
            r#"{"minecraft:dirt": "c", "minecraft:oak_planks": "c", "minecraft:stick": "c"}"#,
        ),
        (
            "recipes/minecraft/stick.json",
            r##"{"type": "minecraft:crafting_shaped", "key": {"#": {"item": "minecraft:oak_planks"}}, "pattern": ["#", "#"], "result": {"item": "minecraft:stick", "count": 4}}"##,
        ),
    ]
    .map(|(path, text)| RawFile {
        path: path.to_owned(),
        bytes: text.as_bytes().to_vec(),
    });
    let (graph, _report) = ingest::ingest(&files, "").expect("an empty parsing.toml parses");
    serde_json::to_string(&graph).expect("a graph serializes")
}

/// Runs `shears` with `args`.
fn shears(args: &[&PathBuf]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shears"))
        .arg("analyze")
        .args(args)
        .output()
        .expect("shears runs")
}

/// `output`'s stdout and stderr as text.
fn texts(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::{graph_json, shears, texts, write};

    #[test]
    fn analyze_summarizes_what_the_rules_require() {
        let graph = write("summary-graph.json", &graph_json());
        let rules = write(
            "summary-rules.toml",
            "[[item-rule]]\nreason = \"sticks\"\nfilter = { id = \"minecraft:stick\" }\naction.required = true\n\n[[item-rule]]\nreason = \"nothing\"\nfilter = { id = \"minecraft:dirt\" }\naction = {}\n",
        );

        let output = shears(&[&graph, &"--rules".into(), &rules]);

        assert!(output.status.success());
        assert_eq!(
            texts(&output),
            (
                format!(
                    "3 items, 1 recipes\n1 required directly, 2 transitively required (1 recipes propagate)\n1 warning(s):\n  {}: item-rule[1]'s action table is empty, this rule does nothing\n",
                    rules.display()
                ),
                String::new()
            )
        );
    }

    #[test]
    fn analyze_fails_on_invalid_rules() {
        let graph = write("invalid-rules-graph.json", &graph_json());
        let rules = write(
            "invalid-rules.toml",
            "[[item-rule]]\nreason = \"\"\nfilter = 5\n",
        );

        let output = shears(&[&graph, &"--rules".into(), &rules]);

        assert!(!output.status.success());
        let (stdout, stderr) = texts(&output);
        assert_eq!(stdout, "");
        assert!(
            stderr.starts_with(&format!("error: {}: ", rules.display())),
            "unexpected stderr: {stderr}"
        );
    }

    #[test]
    fn analyze_fails_on_a_graph_that_isnt_one() {
        let graph = write("not-a-graph.json", "[]");

        let output = shears(&[&graph]);

        assert!(!output.status.success());
        let (stdout, stderr) = texts(&output);
        assert_eq!(stdout, "");
        assert!(
            stderr.starts_with(&format!("error: {}: invalid graph: ", graph.display())),
            "unexpected stderr: {stderr}"
        );
    }
}
