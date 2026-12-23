//! Shell commands that only look at files: `Get-ChildItem`, `Get-Content`, `dir`, `cat`, `Select-String` and the like.
//!
//! The model often uses `run_shell` for this although `list_dir`, `glob`, `grep` and `read_file` do the same in
//! milliseconds (a PowerShell start takes seconds) and never ask for approval, while a command with `;` or `|` in it can
//! never be allowed in advance. Recognising such a command lets the agent loop (a) tell the model to use the dedicated
//! tools, (b) notice when the same folders and files are looked at again and again, and (c) not count the command as
//! having changed anything, which is what let such repeats go unnoticed before.
//!
//! This is only a reader for those two purposes. It is not a security check: what a command may do is decided by
//! `policy.rs`, and a command this module does not understand is simply not recognised (`None`).

/// What a command only looked at: the folders it listed, the files it read, and how many searches it ran.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Looking {
    /// folders (or patterns) listed, normalised: see [`norm_path`]
    pub lists: Vec<String>,
    /// files read, normalised
    pub reads: Vec<String>,
    /// searches inside files (`Select-String`, `findstr`, `grep`)
    pub searches: usize,
}

const LIST: &[&str] = &["get-childitem", "gci", "ls", "dir", "tree"];
const READ: &[&str] = &["get-content", "gc", "cat", "type"];
const SEARCH: &[&str] = &["select-string", "sls", "findstr", "grep", "rg"];
/// Say something between two parts of a command: neither looks nor changes anything.
const SAY: &[&str] = &["echo", "write-output", "write-host", "write"];
/// What may follow a `|`: they only cut down or reshape what came out of the first part.
const FILTERS: &[&str] = &[
    "select-object",
    "select",
    "where-object",
    "where",
    "?",
    "sort-object",
    "sort",
    "measure-object",
    "measure",
    "out-string",
    "out-host",
    "format-table",
    "ft",
    "format-list",
    "fl",
    "head",
    "tail",
    "wc",
    "uniq",
    "grep",
    "findstr",
    "select-string",
    "sls",
];
/// Flags that take a value, which must not be taken for a path.
const VALUE_FLAGS: &[&str] = &[
    "-depth",
    "-filter",
    "-include",
    "-exclude",
    "-totalcount",
    "-head",
    "-tail",
    "-readcount",
    "-encoding",
    "-attributes",
    "-stream",
    "-delimiter",
    "-pattern",
    "-first",
    "-last",
    "-skip",
    "-property",
    "-expandproperty",
    "-n",
    "-m",
    "-e",
    "-f",
];
const PATH_FLAGS: &[&str] = &["-path", "-literalpath", "-lp"];

/// Split at any of `seps` that is outside quotes and braces.
fn split_outside(s: &str, seps: &[char]) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let (mut quote, mut depth) = (None::<char>, 0i32);
    for ch in s.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
                cur.push(ch);
            }
            None => {
                if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                } else if ch == '{' {
                    depth += 1;
                } else if ch == '}' {
                    depth -= 1;
                }
                if depth <= 0 && seps.contains(&ch) {
                    out.push(std::mem::take(&mut cur));
                    continue;
                }
                cur.push(ch);
            }
        }
    }
    out.push(cur);
    out
}

/// Words, split at white space outside quotes, with the quotes taken off.
pub fn tokens(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote = None::<char>;
    let mut any = false;
    for ch in s.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    any = true;
                } else if ch.is_whitespace() {
                    if any || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        any = false;
                    }
                } else {
                    cur.push(ch);
                }
            }
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A folder or file name as one spelling: forward slashes, no leading `./` or trailing `/`, lower case, and `.` for the
/// folder the command runs in. So `Jobs\`, `./jobs` and `jobs` are the same place.
pub fn norm_path(p: &str) -> String {
    let mut s = p.trim().trim_matches(|c| c == '"' || c == '\'').replace('\\', "/").to_lowercase();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    let s = s.trim_end_matches('/');
    if s.is_empty() {
        ".".into()
    } else {
        s.into()
    }
}

/// The paths among a command's arguments (a flag with a value, such as `-Depth 2`, is not one; `a,b,c` is three).
fn paths_of(tok: &[String]) -> Vec<String> {
    let mut out = vec![];
    let mut push = |v: &str| {
        for part in v.split(',') {
            if !part.trim().is_empty() {
                out.push(norm_path(part));
            }
        }
    };
    let mut i = 1;
    while i < tok.len() {
        let t = tok[i].as_str();
        let lower = t.to_lowercase();
        if PATH_FLAGS.contains(&lower.as_str()) {
            if let Some(v) = tok.get(i + 1) {
                push(v);
            }
            i += 2;
        } else if VALUE_FLAGS.contains(&lower.as_str()) {
            i += 2;
        } else if t.len() > 1 && t.starts_with('-') && !t[1..].starts_with(|c: char| c.is_ascii_digit()) {
            i += 1; // a switch: -Recurse, -Name, -Force, -la
        } else {
            push(t);
            i += 1;
        }
    }
    out
}

/// One part of a command (between `;`): Some(()) if it only looks or says something, filling `out`.
fn statement(st: &str, out: &mut Looking) -> Option<()> {
    // anything that writes, runs something else or substitutes is not a plain look
    let bare: String = {
        let mut keep = String::new();
        let (mut quote, mut depth) = (None::<char>, 0i32);
        for ch in st.chars() {
            match quote {
                Some(q) => {
                    if ch == q {
                        quote = None;
                    }
                }
                None => {
                    if ch == '\'' || ch == '"' {
                        quote = Some(ch);
                    } else if ch == '{' {
                        depth += 1;
                    } else if ch == '}' {
                        depth -= 1;
                    } else if depth <= 0 {
                        keep.push(ch);
                    }
                }
            }
        }
        keep
    };
    if bare.contains(['>', '<', '&', '`']) || bare.contains("$(") {
        return None;
    }
    let stages = split_outside(st, &['|']);
    let first = tokens(&stages[0]);
    let Some(cmd) = first.first().map(|c| c.to_lowercase()) else { return Some(()) };
    let cmd = cmd.as_str();
    if SAY.contains(&cmd) {
        // saying something: but a filter after it would be strange, so it must stand alone
        return (stages.len() == 1).then_some(());
    } else if LIST.contains(&cmd) {
        let mut p = paths_of(&first);
        if p.is_empty() {
            p.push(".".into());
        }
        out.lists.extend(p);
    } else if READ.contains(&cmd) {
        out.reads.extend(paths_of(&first));
    } else if SEARCH.contains(&cmd) {
        out.searches += 1;
    } else {
        return None;
    }
    for later in &stages[1..] {
        let t = tokens(later);
        let name = t.first()?.to_lowercase();
        if !FILTERS.contains(&name.as_str()) {
            return None;
        }
    }
    Some(())
}

/// If every part of `cmd` only looks at files (and at least one part does), what it looked at; otherwise None.
pub fn parse(cmd: &str) -> Option<Looking> {
    let mut out = Looking::default();
    for st in split_outside(cmd, &[';', '\n', '\r']) {
        if !st.trim().is_empty() {
            statement(&st, &mut out)?;
        }
    }
    (!out.lists.is_empty() || !out.reads.is_empty() || out.searches > 0).then_some(out)
}

/// What to tell the model after it ran a command that only looked at files.
pub fn hint(l: &Looking) -> String {
    let mut tools = vec![];
    if !l.lists.is_empty() {
        tools.push("list_dir (a folder) or glob (files by pattern)");
    }
    if !l.reads.is_empty() {
        tools.push("read_file (a file)");
    }
    if l.searches > 0 {
        tools.push("grep (search inside files)");
    }
    format!(
        "[Harness: that command only looked at files. {} do the same in milliseconds (a shell start takes seconds) and need no approval: use them instead of the shell, and keep run_shell for what they cannot do.]",
        tools.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(cmd: &str) -> Looking {
        parse(cmd).unwrap_or_else(|| panic!("should read as only looking: {cmd}"))
    }
    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// The seven shell commands of the chat that showed the problem (the saved chat, in full).
    #[test]
    fn the_real_commands_are_recognised() {
        let a = l(r"Get-ChildItem -Recurse -Depth 2 -Name | Where-Object { $_ -notmatch 'node_modules|__pycache__|\.git' } | Select-Object -First 80");
        assert_eq!(a.lists, v(&["."]));
        let b = l("Get-ChildItem -Recurse -Depth 3 -Name jobs,tooling,common,skeletons,app,.harness | Select-Object -First 60");
        assert_eq!(b.lists, v(&["jobs", "tooling", "common", "skeletons", "app", ".harness"]));
        let c = l("Get-ChildItem -Recurse jobs,common,skeletons,app,.harness -Name | Select-Object -First 40; echo ---; Get-Content app/requirements.txt");
        assert_eq!(c.lists, v(&["jobs", "common", "skeletons", "app", ".harness"]));
        assert_eq!(c.reads, v(&["app/requirements.txt"]));
        let d = l("Get-ChildItem -Recurse jobs -Name; echo ---; Get-Content tooling/links.py -TotalCount 30");
        assert_eq!((d.lists, d.reads), (v(&["jobs"]), v(&["tooling/links.py"])));
        let e = l("Get-ChildItem -Recurse common,skeletons,jobs,app -Name -Force | Select-Object -First 30; echo ---; Get-Content webapp/requirements.txt");
        assert_eq!(e.lists, v(&["common", "skeletons", "jobs", "app"]));
        let f = l("Get-ChildItem jobs/01_build -Recurse -Force | Select-Object FullName,Length; echo ---; Get-Content vendor-tool/settings.ini -TotalCount 10");
        assert_eq!((f.lists, f.reads), (v(&["jobs/01_build"]), v(&["vendor-tool/settings.ini"])));
        let g = l("Get-ChildItem -Recurse jobs -Force | Select-Object FullName,Length; echo ---; Get-ChildItem common,skeletons -Force | Select-Object Name,Length; echo ---; Get-ChildItem app -Force | Select-Object Name,Length");
        assert_eq!(g.lists, v(&["jobs", "common", "skeletons", "app"]));
    }

    #[test]
    fn the_same_place_has_one_spelling() {
        assert_eq!(norm_path("Jobs\\"), "jobs");
        assert_eq!(norm_path("./jobs/"), "jobs");
        assert_eq!(norm_path("'src\\Utils'"), "src/utils");
        assert_eq!(norm_path(""), ".");
        assert_eq!(norm_path("."), ".");
        assert_eq!(norm_path(".\\"), ".");
        assert_eq!(norm_path(".harness"), ".harness");
    }

    #[test]
    fn flags_and_their_values_are_not_paths() {
        assert_eq!(l("Get-ChildItem -Recurse -Depth 2 -Filter *.py src").lists, v(&["src"]));
        assert_eq!(l("ls -la src").lists, v(&["src"]));
        assert_eq!(l("dir").lists, v(&["."]));
        assert_eq!(l("Get-ChildItem -Path 'my folder' -Force").lists, v(&["my folder"]));
        assert_eq!(l("Get-Content -TotalCount 5 -Path a.txt,b.txt").reads, v(&["a.txt", "b.txt"]));
        assert_eq!(l("cat README.md | Select-Object -First 20").reads, v(&["readme.md"]));
        assert_eq!(l("Get-ChildItem -Recurse -Name | Sort-Object | Select-Object -First 5").lists, v(&["."]));
    }

    #[test]
    fn searches_are_counted() {
        let s = l("Select-String -Pattern TODO -Path src/*.rs");
        assert_eq!((s.searches, s.lists.len(), s.reads.len()), (1, 0, 0));
        let t = l("Get-ChildItem src | Select-String foo");
        assert_eq!((t.searches, t.lists), (0, v(&["src"])), "a filter after a listing is not a second search");
    }

    #[test]
    fn anything_that_does_more_than_look_is_not_recognised() {
        for cmd in [
            "git status",
            "npm test",
            "python -m pytest",
            "Get-ChildItem | ForEach-Object { Remove-Item $_ }",
            "Get-ChildItem -Recurse | Out-File list.txt",
            "Get-ChildItem > list.txt",
            "Get-Content a.txt | Set-Content b.txt",
            "Get-ChildItem; Remove-Item x",
            "dir && del x",
            "echo hi | clip",
            "Get-ChildItem $(Get-Location)",
            "Get-Content `x",
            "Start-Process notepad",
            "cat a.txt | python script.py",
            "",
            "   ",
            "echo only saying something",
        ] {
            assert!(parse(cmd).is_none(), "not a plain look: {cmd:?}");
        }
    }

    #[test]
    fn quotes_and_braces_hide_their_separators() {
        // a ; or | inside quotes or a script block is not the end of the part
        let x = l("Get-ChildItem 'a;b' | Where-Object { $_.Name -match 'x|y'; $true }");
        assert_eq!(x.lists, v(&["a;b"]));
        assert!(parse("Get-ChildItem \"a|b\"").is_some());
    }

    #[test]
    fn the_hint_names_the_tools_that_fit() {
        let h = hint(&l("Get-ChildItem src; Get-Content a.txt"));
        assert!(h.contains("list_dir") && h.contains("glob") && h.contains("read_file") && !h.contains("grep"), "{h}");
        let s = hint(&l("Select-String x a.txt"));
        assert!(s.contains("grep") && !s.contains("list_dir"), "{s}");
        assert!(h.contains("need no approval"));
    }
}
