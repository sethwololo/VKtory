//! The clippy policy lives in the root `Cargo.toml`; the greenfield and wine workspaces carry
//! copies (a workspace reads only its own `[workspace.lints]`). The test keeps them equal.

/// The settings of `[workspace.lints.clippy]` in a manifest: its lines without comments or
/// blank lines, up to the next table.
fn clippy_table(manifest: &str) -> Vec<String> {
    manifest
        .lines()
        .skip_while(|l| l.trim() != "[workspace.lints.clippy]")
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with('['))
        .map(|l| l.split('#').next().unwrap_or("").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::clippy_table;

    #[test]
    fn lint_tables_match() {
        let root = crate::workspace_root();
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        let want = clippy_table(&read("Cargo.toml"));
        assert!(!want.is_empty(), "the root Cargo.toml has no [workspace.lints.clippy]");
        for copy in ["greenfield/Cargo.toml", "greenfield/wine/Cargo.toml"] {
            assert_eq!(clippy_table(&read(copy)), want, "{copy}: [workspace.lints.clippy] differs from the root's");
        }
    }

    #[test]
    fn reads_up_to_the_next_table() {
        let t = "[workspace.lints.clippy]\n# why\nall = \"warn\" # trailing\n\n[profile.dev]\nopt-level = 2\n";
        assert_eq!(clippy_table(t), ["all = \"warn\""]);
    }
}
