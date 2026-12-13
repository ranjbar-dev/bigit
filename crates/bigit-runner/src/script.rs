//! POSIX shell script generation for job steps.
//!
//! The generated script works with `bash` and with plain `sh` (dash, busybox
//! ash). It exports the job variables, materialises file-type variables,
//! changes into the project directory and runs each command with a GitLab-style
//! `$ command` echo. `set -e` makes the first failing command end the step with
//! its exit code; `pipefail` is enabled when the shell supports it.

use std::fmt::Write as _;

/// One variable as the script sees it.
#[derive(Clone)]
pub struct ScriptVar<'a> {
    pub key: &'a str,
    pub value: &'a str,
    /// File-type variable: the value is written to a file and the variable
    /// holds the file's path.
    pub file: bool,
}

pub struct ScriptSpec<'a> {
    pub vars: &'a [ScriptVar<'a>],
    /// Directory for file-type variables (created with mode 0700).
    pub tmp_dir: &'a str,
    pub project_dir: &'a str,
    pub commands: &'a [String],
}

/// Problems found while generating a script; reported in the trace.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptWarnings {
    pub invalid_keys: Vec<String>,
    pub nul_values: Vec<String>,
}

/// Quotes a string for POSIX shells: `'...'` with embedded quotes as `'\''`.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// Valid environment variable name for the shell.
pub fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// The line echoed before a command runs. Multi-line commands show their first
/// line only, like GitLab.
pub fn echo_text(command: &str) -> String {
    let mut lines = command.lines();
    let first = lines.next().unwrap_or("");
    if lines.next().is_some() {
        format!("$ {first} # collapsed multi-line command")
    } else {
        format!("$ {first}")
    }
}

/// Builds the step script.
pub fn build(spec: &ScriptSpec<'_>) -> (String, ScriptWarnings) {
    let mut w = ScriptWarnings::default();
    let mut s = String::new();
    s.push_str("set -e\n");
    s.push_str("if (set -o pipefail) 2>/dev/null; then set -o pipefail; fi\n");
    let mut have_file_vars = false;
    for v in spec.vars {
        if !valid_key(v.key) {
            w.invalid_keys.push(v.key.to_owned());
            continue;
        }
        if v.value.contains('\0') {
            // A shell cannot hold NUL bytes; refuse the value instead of
            // silently truncating a secret.
            w.nul_values.push(v.key.to_owned());
            continue;
        }
        if v.file {
            if !have_file_vars {
                let _ = writeln!(
                    s,
                    "(umask 077 && mkdir -p {dir})",
                    dir = quote(spec.tmp_dir)
                );
                have_file_vars = true;
            }
            let path = format!("{}/{}", spec.tmp_dir.trim_end_matches('/'), v.key);
            let _ = writeln!(
                s,
                "(umask 077 && printf '%s' {val} > {path})",
                val = quote(v.value),
                path = quote(&path)
            );
            let _ = writeln!(s, "export {}={}", v.key, quote(&path));
        } else {
            let _ = writeln!(s, "export {}={}", v.key, quote(v.value));
        }
    }
    let _ = writeln!(s, "cd {}", quote(spec.project_dir));
    for cmd in spec.commands {
        let _ = writeln!(
            s,
            "printf '\\033[32;1m%s\\033[0;m\\n' {}",
            quote(&echo_text(cmd))
        );
        s.push_str(cmd);
        s.push('\n');
    }
    (s, w)
}

/// Wraps a script so it can be fed to `sh` on standard input.
///
/// The bootstrap writes the script to `script_path` through a here-document,
/// then runs it with bash when available (`sh` otherwise) and with stdin from
/// `/dev/null`, so commands that read stdin cannot consume the script. It does
/// not need EOF on stdin because it ends with `exec`.
pub fn bootstrap(script: &str, script_path: &str) -> String {
    let delim = heredoc_delimiter(script);
    let dir = match script_path.rfind('/') {
        Some(0) => "/",
        Some(i) => &script_path[..i],
        None => ".",
    };
    let mut s = String::with_capacity(script.len() + 512);
    let _ = writeln!(s, "(umask 077 && mkdir -p {})", quote(dir));
    let _ = writeln!(s, "(umask 077 && cat > {}) <<'{delim}'", quote(script_path));
    s.push_str(script);
    if !script.ends_with('\n') {
        s.push('\n');
    }
    let _ = writeln!(s, "{delim}");
    let path = quote(script_path);
    let _ = writeln!(
        s,
        "if command -v bash >/dev/null 2>&1; then exec bash {path} </dev/null; else exec sh {path} </dev/null; fi"
    );
    s
}

/// A here-document delimiter that does not occur as a line of `body`.
fn heredoc_delimiter(body: &str) -> String {
    let mut n: u32 = 0;
    loop {
        let candidate = if n == 0 {
            "BIGIT_SCRIPT_EOF".to_owned()
        } else {
            format!("BIGIT_SCRIPT_EOF_{n}")
        };
        if !body.lines().any(|l| l == candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote("plain"), "'plain'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("$(rm -rf /) `x` \"y\""), "'$(rm -rf /) `x` \"y\"'");
    }

    #[test]
    fn keys() {
        assert!(valid_key("CI_JOB_ID"));
        assert!(valid_key("_x1"));
        assert!(!valid_key("1abc"));
        assert!(!valid_key("A-B"));
        assert!(!valid_key("A;rm"));
        assert!(!valid_key(""));
    }

    #[test]
    fn echo() {
        assert_eq!(echo_text("cargo test"), "$ cargo test");
        assert_eq!(
            echo_text("echo a\necho b"),
            "$ echo a # collapsed multi-line command"
        );
    }

    #[test]
    fn builds_a_script() {
        let vars = [
            ScriptVar {
                key: "A",
                value: "it's $HOME",
                file: false,
            },
            ScriptVar {
                key: "bad-key",
                value: "x",
                file: false,
            },
            ScriptVar {
                key: "KUBECONFIG",
                value: "line1\nline2'",
                file: true,
            },
        ];
        let cmds = vec!["echo hi".to_owned()];
        let (s, w) = build(&ScriptSpec {
            vars: &vars,
            tmp_dir: "/builds/p.tmp",
            project_dir: "/builds/p",
            commands: &cmds,
        });
        assert_eq!(w.invalid_keys, vec!["bad-key"]);
        assert!(s.starts_with("set -e\n"));
        assert!(s.contains("export A='it'\\''s $HOME'\n"));
        assert!(!s.contains("bad-key"));
        assert!(s.contains("printf '%s' 'line1\nline2'\\''' > '/builds/p.tmp/KUBECONFIG'"));
        assert!(s.contains("export KUBECONFIG='/builds/p.tmp/KUBECONFIG'\n"));
        assert!(s.contains("cd '/builds/p'\n"));
        assert!(s.ends_with("'$ echo hi'\necho hi\n"));
    }

    #[test]
    fn nul_values_are_refused() {
        let vars = [ScriptVar {
            key: "X",
            value: "a\0b",
            file: false,
        }];
        let (s, w) = build(&ScriptSpec {
            vars: &vars,
            tmp_dir: "/t",
            project_dir: "/p",
            commands: &[],
        });
        assert_eq!(w.nul_values, vec!["X"]);
        assert!(!s.contains("export X"));
    }

    #[test]
    fn bootstrap_picks_a_free_delimiter() {
        let script = "echo one\nBIGIT_SCRIPT_EOF\necho two\n";
        let b = bootstrap(script, "/builds/x.tmp/script.sh");
        assert!(b.contains("<<'BIGIT_SCRIPT_EOF_1'\n"));
        assert!(b.contains("\nBIGIT_SCRIPT_EOF_1\n"));
        assert!(b.contains("mkdir -p '/builds/x.tmp'"));
        assert!(b.trim_end().ends_with("fi"));
    }

    /// Runs generated scripts with a real `sh` when one is available (Linux
    /// CI, Git Bash on Windows).
    #[test]
    fn scripts_run_in_a_real_shell() {
        let Some(sh) = find_sh() else {
            eprintln!("skipping: no sh found");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        let project_s = project.to_string_lossy().replace('\\', "/");
        let tmp_s = format!("{project_s}.tmp");
        let hostile = "a'b\"c $(echo pwned) `echo pwned` \\ ; | & \n end";
        let vars = [
            ScriptVar {
                key: "HOSTILE",
                value: hostile,
                file: false,
            },
            ScriptVar {
                key: "FILEVAR",
                value: hostile,
                file: true,
            },
        ];
        let cmds = vec![
            "printf '%s' \"$HOSTILE\" > out.txt".to_owned(),
            "cat \"$FILEVAR\" > file.txt".to_owned(),
            "false | true".to_owned(),
            "echo unreachable > unreachable.txt".to_owned(),
        ];
        let (script, _) = build(&ScriptSpec {
            vars: &vars,
            tmp_dir: &tmp_s,
            project_dir: &project_s,
            commands: &cmds,
        });
        let boot = bootstrap(&script, &format!("{tmp_s}/script.sh"));
        let out = run_sh(&sh, &boot);
        let out_txt = std::fs::read_to_string(project.join("out.txt")).unwrap();
        assert_eq!(out_txt, hostile);
        let file_txt = std::fs::read_to_string(project.join("file.txt")).unwrap();
        assert_eq!(file_txt, hostile);
        // pipefail (when supported) or plain sh: `false | true` succeeds in
        // plain POSIX sh, fails with pipefail.
        let pipefail = out.status.code() == Some(1);
        assert_eq!(project.join("unreachable.txt").exists(), !pipefail);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("$ cat \"$FILEVAR\" > file.txt"), "{stdout}");
        assert!(!stdout.contains("pwned"));

        // Exit codes propagate.
        let cmds = vec!["echo before".to_owned(), "exit 42".to_owned()];
        let (script, _) = build(&ScriptSpec {
            vars: &[],
            tmp_dir: &tmp_s,
            project_dir: &project_s,
            commands: &cmds,
        });
        let out = run_sh(&sh, &bootstrap(&script, &format!("{tmp_s}/s2.sh")));
        assert_eq!(out.status.code(), Some(42));

        // A command reading stdin does not eat the rest of the script.
        let cmds = vec!["cat".to_owned(), "echo after-cat > after.txt".to_owned()];
        let (script, _) = build(&ScriptSpec {
            vars: &[],
            tmp_dir: &tmp_s,
            project_dir: &project_s,
            commands: &cmds,
        });
        let out = run_sh(&sh, &bootstrap(&script, &format!("{tmp_s}/s3.sh")));
        assert_eq!(out.status.code(), Some(0));
        assert!(project.join("after.txt").exists());
    }

    fn find_sh() -> Option<std::path::PathBuf> {
        let candidates = [
            "/bin/sh",
            "C:/Program Files/Git/usr/bin/sh.exe",
            "C:/Program Files/Git/bin/sh.exe",
        ];
        candidates
            .iter()
            .map(std::path::PathBuf::from)
            .find(|p| p.exists())
    }

    fn run_sh(sh: &std::path::Path, input: &str) -> std::process::Output {
        use std::io::Write;
        let mut child = std::process::Command::new(sh)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}
