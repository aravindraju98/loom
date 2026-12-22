//! Code map: an index of the workspace's definitions (functions, classes, types…) and the places
//! that use them, built locally with tree-sitter. No model calls, no embeddings.
//!
//! It serves local models in two ways:
//! - a short, ranked overview of the most important files and their definitions, added to the
//!   system prompt once per chat (so the prompt prefix stays byte-identical and the KV cache holds);
//! - the `code_map` tool, which answers "where is X defined / where is X used / what is in this
//!   file" in a few lines instead of the model reading whole files to find out.
//!
//! The index is cached per workspace and kept fresh by the workspace watcher and by agent edits.
use crate::util::LockExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tree_sitter::{Language, Parser, Query, QueryCursor, StreamingIterator};

/// Bump when parsing changes what is stored, so old caches are rebuilt.
const CACHE_VERSION: u32 = 2;
const MAX_FILE_BYTES: u64 = 1_000_000;
/// Bigger workspaces get the tool but no overview in the prompt.
pub const MAX_FILES: usize = 20_000;
/// Workspaces this small are re-indexed in milliseconds; not worth a cache file.
const CACHE_MIN_FILES: usize = 50;
/// Without a watcher, re-check the files on disk at most this often.
const RESCAN_AFTER: Duration = Duration::from_secs(2);

// ---------------------------------------------------------------------------------------------
// Languages

pub struct LangSpec {
    pub id: &'static str,
    exts: &'static [&'static str],
    language: Language,
    query: Query,
}

/// Patterns the grammars' own tags queries leave out: calls in C-family languages, constants,
/// enums and type aliases.
const C_EXTRA: &str = r#"
(call_expression function: (identifier) @name) @reference.call
(call_expression function: (field_expression field: (field_identifier) @name)) @reference.call
"#;
const CPP_EXTRA: &str = r#"
(call_expression function: (identifier) @name) @reference.call
(call_expression function: (field_expression field: (field_identifier) @name)) @reference.call
(call_expression function: (qualified_identifier name: (identifier) @name)) @reference.call
"#;
const CSHARP_EXTRA: &str = r#"
(struct_declaration name: (identifier) @name) @definition.class
(enum_declaration name: (identifier) @name) @definition.enum
(record_declaration name: (identifier) @name) @definition.class
(invocation_expression function: (identifier) @name) @reference.call
"#;
const JAVA_EXTRA: &str = r#"
(enum_declaration name: (identifier) @name) @definition.enum
(record_declaration name: (identifier) @name) @definition.class
"#;
const RUST_EXTRA: &str = r#"
(call_expression function: (scoped_identifier name: (identifier) @name)) @reference.call
(struct_expression name: (type_identifier) @name) @reference.class
(source_file (const_item name: (identifier) @name) @definition.constant)
(source_file (static_item name: (identifier) @name) @definition.constant)
"#;
const JS_EXTRA: &str = r#"
(program (lexical_declaration (variable_declarator name: (identifier) @name)) @definition.constant)
(program (export_statement declaration: (lexical_declaration (variable_declarator name: (identifier) @name)) @definition.constant))
"#;
const TS_EXTRA: &str = r#"
(type_alias_declaration name: (type_identifier) @name) @definition.type
(enum_declaration name: (identifier) @name) @definition.enum
"#;

fn spec(id: &'static str, exts: &'static [&'static str], language: Language, queries: &[&str]) -> Option<LangSpec> {
    match Query::new(&language, &queries.concat()) {
        Ok(query) => Some(LangSpec { id, exts, language, query }),
        Err(e) => {
            crate::log::error("codemap", &format!("{id} query: {e}"));
            None
        }
    }
}

pub fn langs() -> &'static [LangSpec] {
    static L: OnceLock<Vec<LangSpec>> = OnceLock::new();
    L.get_or_init(|| {
        let js = tree_sitter_javascript::TAGS_QUERY;
        let ts = tree_sitter_typescript::TAGS_QUERY;
        [
            spec("python", &["py", "pyi"], tree_sitter_python::LANGUAGE.into(), &[tree_sitter_python::TAGS_QUERY]),
            spec("javascript", &["js", "jsx", "mjs", "cjs"], tree_sitter_javascript::LANGUAGE.into(), &[js, JS_EXTRA]),
            spec("typescript", &["ts", "mts", "cts"], tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), &[js, ts, JS_EXTRA, TS_EXTRA]),
            spec("tsx", &["tsx"], tree_sitter_typescript::LANGUAGE_TSX.into(), &[js, ts, JS_EXTRA, TS_EXTRA]),
            spec("rust", &["rs"], tree_sitter_rust::LANGUAGE.into(), &[tree_sitter_rust::TAGS_QUERY, RUST_EXTRA]),
            spec("go", &["go"], tree_sitter_go::LANGUAGE.into(), &[tree_sitter_go::TAGS_QUERY]),
            spec("java", &["java"], tree_sitter_java::LANGUAGE.into(), &[tree_sitter_java::TAGS_QUERY, JAVA_EXTRA]),
            spec("c", &["c", "h"], tree_sitter_c::LANGUAGE.into(), &[tree_sitter_c::TAGS_QUERY, C_EXTRA]),
            spec("cpp", &["cc", "cpp", "cxx", "hpp", "hh", "hxx"], tree_sitter_cpp::LANGUAGE.into(), &[tree_sitter_cpp::TAGS_QUERY, CPP_EXTRA]),
            spec("csharp", &["cs"], tree_sitter_c_sharp::LANGUAGE.into(), &[tree_sitter_c_sharp::TAGS_QUERY, CSHARP_EXTRA]),
        ]
        .into_iter()
        .flatten()
        .collect()
    })
}

fn lang_index(path: &Path) -> Option<usize> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    langs().iter().position(|l| l.exts.contains(&ext.as_str()))
}

pub fn supported(path: &Path) -> bool {
    lang_index(path).is_some()
}

// ---------------------------------------------------------------------------------------------
// Parsing one file

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Symbol {
    pub name: String,
    /// function, method, class, interface, type, enum, module, macro, constant
    pub kind: String,
    /// 1-based line of the name
    pub line: u32,
    pub end_line: u32,
    /// the definition's first line, trimmed
    pub sig: String,
    /// enclosing class/module, if any
    #[serde(default)]
    pub parent: Option<String>,
    /// defined inside a function body (a helper, a callback): left out of the overview
    #[serde(default)]
    pub local: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct FileEntry {
    pub mtime: u64,
    pub size: u64,
    pub lang: String,
    pub symbols: Vec<Symbol>,
    /// (name, line) of calls and type uses
    pub refs: Vec<(String, u32)>,
}

/// Lower is preferred when two patterns tag the same name on the same line
/// (e.g. a Rust method is both a `function_item` and a method in a `declaration_list`).
fn kind_rank(k: &str) -> u8 {
    match k {
        "method" => 0,
        "function" => 1,
        "class" | "interface" | "enum" | "type" | "module" | "macro" => 2,
        _ => 3,
    }
}

/// Test files and folders: indexed for the tool, left out of the prompt overview.
fn is_test_path(rel: &str) -> bool {
    let l = rel.to_lowercase();
    let name = l.rsplit('/').next().unwrap_or(&l);
    l.split('/').any(|c| matches!(c, "test" | "tests" | "__tests__" | "spec" | "testdata" | "fixtures"))
        || name.starts_with("test_")
        || [".test.", ".spec.", "_test.", "_spec."].iter().any(|t| name.contains(t))
}

/// Unit tests inside a source file (Rust `mod tests`).
fn is_test_symbol(s: &Symbol) -> bool {
    s.parent.as_deref() == Some("tests") || (s.kind == "module" && s.name == "tests")
}

/// Public API first, private (`_name`) last.
fn visibility_rank(s: &Symbol) -> u8 {
    if ["pub ", "pub(", "export ", "public "].iter().any(|p| s.sig.starts_with(p)) {
        0
    } else if s.name.starts_with('_') {
        2
    } else {
        1
    }
}

fn is_container(k: &str) -> bool {
    matches!(k, "class" | "interface" | "module" | "enum")
}

/// `Foo<T>`, `ns.Foo`, `a::b::Foo` → `Foo`; anything that isn't an identifier → None.
fn clean_name(raw: &str) -> Option<String> {
    let s = raw.trim();
    let s = s.split(['<', '(', '[']).next().unwrap_or(s);
    let s = s.rsplit("::").next().unwrap_or(s);
    let s = s.rsplit('.').next().unwrap_or(s).trim();
    let ok = !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    ok.then(|| s.to_string())
}

fn signature(line: &str) -> String {
    let t = line.trim();
    let t = t.strip_suffix('{').unwrap_or(t).trim_end();
    if t.len() > 160 {
        format!("{}…", &t[..t.floor_char_boundary(160)])
    } else {
        t.to_string()
    }
}

/// Definitions and references in `text` (with `\n` endings).
pub fn parse_text(lang: &LangSpec, parser: &mut Parser, text: &str) -> (Vec<Symbol>, Vec<(String, u32)>) {
    if parser.set_language(&lang.language).is_err() {
        return (vec![], vec![]);
    }
    let Some(tree) = parser.parse(text, None) else { return (vec![], vec![]) };
    let src = text.as_bytes();
    let lines: Vec<&str> = text.split('\n').collect();
    let names = lang.query.capture_names();
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(10_000);
    let mut defs: Vec<Symbol> = vec![];
    let mut refs: Vec<(String, u32)> = vec![];
    let mut it = cursor.matches(&lang.query, tree.root_node(), src);
    while let Some(m) = it.next() {
        let mut name_node = None;
        let mut tag = None;
        for c in m.captures() {
            let cn = names[c.index as usize];
            if cn == "name" {
                name_node = Some(c.node);
            } else if let Some(k) = cn.strip_prefix("definition.") {
                tag = Some((true, k, c.node));
            } else if let Some(k) = cn.strip_prefix("reference.") {
                tag = Some((false, k, c.node));
            }
        }
        let (Some(n), Some((is_def, kind, node))) = (name_node, tag) else { continue };
        let Some(name) = n.utf8_text(src).ok().and_then(clean_name) else { continue };
        let line = n.start_position().row as u32 + 1;
        if is_def {
            let sig = signature(lines.get(line as usize - 1).copied().unwrap_or(""));
            let kind = if kind == "implementation" { "class" } else { kind };
            defs.push(Symbol { name, kind: kind.to_string(), line, end_line: node.end_position().row as u32 + 1, sig, parent: None, local: false });
        } else {
            refs.push((name, line));
        }
    }
    // one entry per (name, line), keeping the most specific kind
    defs.sort_by(|a, b| (a.line, &a.name, kind_rank(&a.kind)).cmp(&(b.line, &b.name, kind_rank(&b.kind))));
    defs.dedup_by(|b, a| a.line == b.line && a.name == b.name);
    // enclosing container: innermost earlier definition whose range covers this one;
    // anything inside a function or method body is local
    let mut stack: Vec<(u32, String)> = vec![];
    let mut bodies: Vec<u32> = vec![];
    for d in defs.iter_mut() {
        while stack.last().map(|(end, _)| *end < d.line).unwrap_or(false) {
            stack.pop();
        }
        while bodies.last().map(|end| *end < d.line).unwrap_or(false) {
            bodies.pop();
        }
        d.parent = stack.last().map(|(_, n)| n.clone());
        d.local = !bodies.is_empty();
        if is_container(&d.kind) && d.end_line > d.line {
            stack.push((d.end_line, d.name.clone()));
        }
        if matches!(d.kind.as_str(), "function" | "method") && d.end_line > d.line {
            bodies.push(d.end_line);
        }
    }
    let at_def: HashSet<(&str, u32)> = defs.iter().map(|d| (d.name.as_str(), d.line)).collect();
    refs.retain(|(n, l)| !at_def.contains(&(n.as_str(), *l)));
    refs.sort();
    refs.dedup();
    refs.truncate(5000);
    (defs, refs)
}

fn file_stamp(md: &std::fs::Metadata) -> u64 {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn parse_file(path: &Path, li: usize, parser: &mut Parser) -> Option<FileEntry> {
    let md = std::fs::metadata(path).ok()?;
    if !md.is_file() || md.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if crate::textfile::looks_binary(&bytes) {
        return None;
    }
    let text = crate::textfile::decode(&bytes).text;
    // minified/generated bundles: one enormous line says nothing useful
    let n_lines = text.lines().count().max(1);
    if text.len() > 20_000 && text.len() / n_lines > 400 {
        return None;
    }
    let lang = &langs()[li];
    let (symbols, refs) = parse_text(lang, parser, &text);
    Some(FileEntry { mtime: file_stamp(&md), size: md.len(), lang: lang.id.to_string(), symbols, refs })
}

/// Parse files on a few threads; each thread keeps its own parser.
fn parse_many(items: Vec<(String, PathBuf, usize)>) -> Vec<(String, Option<FileEntry>)> {
    if items.is_empty() {
        return vec![];
    }
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 8).min(items.len());
    let chunk = items.len().div_ceil(threads);
    std::thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    let mut parser = Parser::new();
                    part.iter().map(|(rel, p, li)| (rel.clone(), parse_file(p, *li, &mut parser))).collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// Line numbers of the definitions in `text`, for `read_file outline=true`; None for languages
/// the code map doesn't parse.
pub fn outline_lines(path: &Path, text: &str) -> Option<Vec<usize>> {
    let li = lang_index(path)?;
    let mut parser = Parser::new();
    let (defs, _) = parse_text(&langs()[li], &mut parser, text);
    let mut v: Vec<usize> = defs.iter().map(|d| d.line as usize).collect();
    v.dedup();
    Some(v)
}

// ---------------------------------------------------------------------------------------------
// Syntax check: tells the model when an edit leaves a file that does not parse

/// One place the parser could not make sense of.
#[derive(Debug, PartialEq, Eq)]
pub struct SyntaxProblem {
    /// 1-based, as `read_file` numbers lines
    pub line: u32,
    pub what: String,
    /// touches the end of the text: what a file written in several parts looks like until the last part arrives
    pub at_end: bool,
}

#[derive(Debug)]
pub struct SyntaxCheck {
    pub lang: &'static str,
    /// every problem found
    pub count: usize,
    /// the first few, in file order
    pub problems: Vec<SyntaxProblem>,
}

const MAX_PROBLEMS_KEPT: usize = 8;

/// The languages whose grammar was run over real projects without raising false alarms (`real_syntax_has_no_false_alarms`).
/// C and C++ are left out on purpose: without a preprocessor, macros, `#ifdef` and `namespace` blocks make most real
/// headers "fail" (58 of 59 C files and 68 of 490 C++ files of one project). Go, Java and C# are left out because they
/// were not measured. Add a language here only after running that test on code written in it.
const SYNTAX_CHECKED: &[&str] = &["python", "javascript", "typescript", "tsx", "rust"];

/// Parse `text` as the language `path` says it is. None for a language the check does not cover, and for a file too
/// big or too dense (a minified bundle) to be worth it.
pub fn syntax_check(path: &Path, text: &str) -> Option<SyntaxCheck> {
    let li = lang_index(path)?;
    if !SYNTAX_CHECKED.contains(&langs()[li].id) {
        return None;
    }
    if text.len() as u64 > MAX_FILE_BYTES || (text.len() > 20_000 && text.len() / text.lines().count().max(1) > 400) {
        return None;
    }
    let lang = &langs()[li];
    let mut parser = Parser::new();
    parser.set_language(&lang.language).ok()?;
    let tree = parser.parse(text, None)?;
    let end = text.trim_end().len();
    let src = text.as_bytes();
    let mut check = SyntaxCheck { lang: lang.id, count: 0, problems: vec![] };
    // an explicit stack: a deeply nested file must not overflow the call stack
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if !node.has_error() {
            continue;
        }
        let what = if node.is_error() {
            let snippet = node.utf8_text(src).unwrap_or("").lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
            let snippet: String = snippet.chars().take(60).collect();
            Some(if snippet.is_empty() { "unexpected token".to_string() } else { format!("unexpected `{snippet}`") })
        } else if node.is_missing() {
            Some(format!("missing `{}`", node.kind()))
        } else {
            None
        };
        if let Some(what) = what {
            check.count += 1;
            if check.problems.len() < MAX_PROBLEMS_KEPT {
                check.problems.push(SyntaxProblem { line: node.start_position().row as u32 + 1, what, at_end: node.end_byte() >= end });
            }
            // what is inside an error is the same mistake, not another
            continue;
        }
        let mut cur = node.walk();
        let kids: Vec<_> = node.children(&mut cur).collect();
        // reversed, so the stack gives them back in file order
        stack.extend(kids.into_iter().rev());
    }
    check.problems.sort_by_key(|p| p.line);
    Some(check)
}

/// What to tell the model after a file was written: None when there is nothing to say.
///
/// Only problems this change made: a file that already did not parse (or that the grammar cannot read) says nothing
/// new. A file written in parts is incomplete until the last part, so `append` is never checked, and in a file with
/// nothing before it, problems at the very end are left alone. `max` caps the lines listed.
pub fn syntax_report(path: &Path, rel: &str, before: Option<&str>, after: &str, kind: &str, max: usize) -> Option<String> {
    if kind == "append" {
        return None;
    }
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
        return json_report(rel, before, after);
    }
    let now = syntax_check(path, after)?;
    if now.count == 0 {
        return None;
    }
    let was = before.and_then(|b| syntax_check(path, b)).map(|b| b.count);
    if was.is_some_and(|w| now.count <= w) {
        return None;
    }
    let mut shown: Vec<&SyntaxProblem> = now.problems.iter().filter(|p| before.is_some() || !p.at_end).collect();
    if shown.is_empty() {
        return None;
    }
    let more = now.count.saturating_sub(shown.len().min(max));
    shown.truncate(max);
    let mut out = format!(
        "Syntax check ({}): {rel} has {} syntax problem{}{}:",
        now.lang,
        now.count,
        if now.count == 1 { "" } else { "s" },
        was.filter(|w| *w > 0).map(|w| format!(" (it had {w} before this change)")).unwrap_or_default()
    );
    for p in &shown {
        out.push_str(&format!("\n  line {}: {}", p.line, p.what));
    }
    if more > 0 {
        out.push_str(&format!("\n  … and {more} more"));
    }
    out.push_str("\nThis is a parser's guess and can be wrong for unusual syntax. If it is a real mistake, fix it now with read_file and edit_file.");
    Some(out)
}

/// JSON files: reported only when they parsed before this change and do not now (many `.json` files in a project are
/// really JSON with comments, which this parser rejects).
fn json_report(rel: &str, before: Option<&str>, after: &str) -> Option<String> {
    let before = before?;
    serde_json::from_str::<serde::de::IgnoredAny>(before.trim_start_matches('\u{feff}')).ok()?;
    let e = serde_json::from_str::<serde::de::IgnoredAny>(after.trim_start_matches('\u{feff}')).err()?;
    Some(format!("Syntax check (json): {rel} was valid JSON before this change and is not now: {e}.\nFix it now with read_file and edit_file."))
}

// ---------------------------------------------------------------------------------------------
// The index of one workspace

pub struct CodeMap {
    root: PathBuf,
    pub files: BTreeMap<String, FileEntry>,
    dirty: HashSet<String>,
    scanned: Option<Instant>,
    /// more than MAX_FILES source files: indexed up to the cap, no prompt overview
    pub too_big: bool,
    changed: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    version: u32,
    files: BTreeMap<String, FileEntry>,
}

fn cache_dir() -> PathBuf {
    if cfg!(test) {
        std::env::temp_dir().join(format!("harness_codemap_cache_{}", std::process::id()))
    } else {
        crate::store::data_dir().join("codemap")
    }
}

fn cache_path(root: &Path) -> PathBuf {
    let id = crate::textfile::sha256_hex(norm_key(root).as_bytes());
    cache_dir().join(format!("{}.json", &id[..16]))
}

/// Path as a comparable key: forward slashes, lower case (Windows paths are case-insensitive).
fn norm_key(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// A source file found by the walk.
struct OnDisk {
    rel: String,
    path: PathBuf,
    lang: usize,
    stamp: u64,
    size: u64,
}

const SKIP_DIRS: &[&str] = &["node_modules", "target", ".git", "__pycache__", ".venv", "venv", ".next", "dist", "build", "vendor"];

impl CodeMap {
    fn load(root: PathBuf) -> CodeMap {
        let files = std::fs::read(cache_path(&root))
            .ok()
            .and_then(|b| serde_json::from_slice::<Cache>(&b).ok())
            .filter(|c| c.version == CACHE_VERSION)
            .map(|c| c.files)
            .unwrap_or_default();
        CodeMap { root, files, dirty: HashSet::new(), scanned: None, too_big: false, changed: false }
    }

    fn save(&mut self) {
        self.changed = false;
        if self.files.len() < CACHE_MIN_FILES {
            return;
        }
        let c = Cache { version: CACHE_VERSION, files: std::mem::take(&mut self.files) };
        if let Ok(bytes) = serde_json::to_vec(&c) {
            let _ = std::fs::create_dir_all(cache_dir());
            let _ = crate::util::write_atomic(&cache_path(&self.root), &bytes);
        }
        self.files = c.files;
    }

    /// Workspace-relative path with forward slashes; None outside the workspace.
    fn rel(&self, p: &Path) -> Option<String> {
        let ps = p.to_string_lossy().replace('\\', "/");
        let rs = self.root.to_string_lossy().replace('\\', "/");
        let rs = rs.trim_end_matches('/');
        let head = ps.get(..rs.len())?;
        (head.eq_ignore_ascii_case(rs) && ps[rs.len()..].starts_with('/')).then(|| ps[rs.len() + 1..].to_string())
    }

    /// Supported source files on disk, and whether the MAX_FILES cap was hit.
    fn walk(&self) -> (Vec<OnDisk>, bool) {
        let mut out = vec![];
        let walker = ignore::WalkBuilder::new(&self.root)
            .filter_entry(|e| !(e.file_type().map(|t| t.is_dir()).unwrap_or(false) && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref())))
            .build();
        for e in walker.flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let Some(li) = lang_index(e.path()) else { continue };
            let Ok(md) = e.metadata() else { continue };
            if md.len() > MAX_FILE_BYTES {
                continue;
            }
            let Some(rel) = self.rel(e.path()) else { continue };
            out.push(OnDisk { rel, path: e.path().to_path_buf(), lang: li, stamp: file_stamp(&md), size: md.len() });
            if out.len() >= MAX_FILES {
                return (out, true);
            }
        }
        (out, false)
    }

    /// Compare with the disk and re-parse what changed.
    fn full_scan(&mut self) {
        let (found, too_big) = self.walk();
        self.too_big = too_big;
        let present: HashSet<&str> = found.iter().map(|f| f.rel.as_str()).collect();
        let before = self.files.len();
        self.files.retain(|k, _| present.contains(k.as_str()));
        if self.files.len() != before {
            self.changed = true;
        }
        let todo: Vec<(String, PathBuf, usize)> = found
            .iter()
            .filter(|d| self.files.get(&d.rel).map(|f| f.mtime != d.stamp || f.size != d.size).unwrap_or(true))
            .map(|d| (d.rel.clone(), d.path.clone(), d.lang))
            .collect();
        self.apply(parse_many(todo));
        self.dirty.clear();
        self.scanned = Some(Instant::now());
    }

    fn reparse_dirty(&mut self) {
        let dirty: Vec<String> = self.dirty.drain().collect();
        let mut todo: Vec<(String, PathBuf, usize)> = vec![];
        for rel in dirty {
            let p = self.root.join(&rel);
            let skipped = rel.split('/').any(|c| SKIP_DIRS.contains(&c));
            match lang_index(&p) {
                Some(li) if p.is_file() && !skipped => todo.push((rel, p, li)),
                _ => self.changed |= self.files.remove(&rel).is_some(),
            }
        }
        self.apply(parse_many(todo));
    }

    fn apply(&mut self, parsed: Vec<(String, Option<FileEntry>)>) {
        for (rel, entry) in parsed {
            self.changed = true;
            match entry {
                Some(e) => self.files.insert(rel, e),
                None => self.files.remove(&rel),
            };
        }
    }

    fn refresh(&mut self) {
        let watched = WATCHED.lk().as_deref() == Some(norm_key(&self.root).as_str());
        let stale = self.scanned.map(|t| !watched && t.elapsed() > RESCAN_AFTER).unwrap_or(true);
        if stale {
            self.full_scan();
        } else if !self.dirty.is_empty() {
            self.reparse_dirty();
        }
        if self.changed {
            self.save();
        }
    }

    pub fn symbol_count(&self) -> usize {
        self.files.values().map(|f| f.symbols.len()).sum()
    }

    fn defs_index(&self) -> HashMap<&str, Vec<(&str, &Symbol)>> {
        let mut m: HashMap<&str, Vec<(&str, &Symbol)>> = HashMap::new();
        for (rel, f) in &self.files {
            for s in &f.symbols {
                m.entry(s.name.as_str()).or_default().push((rel.as_str(), s));
            }
        }
        m
    }

    /// For each name: how many other files use it.
    fn usage(&self) -> HashMap<&str, usize> {
        let mut m: HashMap<&str, usize> = HashMap::new();
        for f in self.files.values() {
            let mut names: Vec<&str> = f.refs.iter().map(|(n, _)| n.as_str()).collect();
            names.sort();
            names.dedup();
            for n in names {
                *m.entry(n).or_default() += 1;
            }
        }
        m
    }

    /// Files ordered by importance: PageRank over "file A uses a name defined in file B",
    /// tilted toward files and names mentioned in `focus`.
    pub fn rank_files(&self, focus: &str) -> Vec<(&str, f64)> {
        let rels: Vec<&str> = self.files.keys().map(String::as_str).collect();
        let n = rels.len();
        if n == 0 {
            return vec![];
        }
        let idx: HashMap<&str, usize> = rels.iter().enumerate().map(|(i, r)| (*r, i)).collect();
        let defs = self.defs_index();
        let mut def_files: HashMap<&str, Vec<usize>> = HashMap::new();
        for (name, v) in &defs {
            let mut fs: Vec<usize> = v.iter().map(|(r, _)| idx[r]).collect();
            fs.sort_unstable();
            fs.dedup();
            def_files.insert(*name, fs);
        }
        // weighted edges
        let mut out: Vec<HashMap<usize, f64>> = vec![HashMap::new(); n];
        for (a, f) in self.files.values().enumerate() {
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for (name, _) in &f.refs {
                *counts.entry(name.as_str()).or_default() += 1;
            }
            for (name, c) in counts {
                let Some(targets) = def_files.get(name) else { continue };
                let targets: Vec<usize> = targets.iter().copied().filter(|&b| b != a).collect();
                // names defined everywhere (new, get, init…) say little about structure
                if targets.is_empty() || targets.len() > 8 {
                    continue;
                }
                let w = (c as f64).sqrt() / targets.len() as f64;
                for b in targets {
                    *out[a].entry(b).or_default() += w;
                }
            }
        }
        // personalisation
        let mut p = vec![1.0f64; n];
        let words: HashSet<String> = focus.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| w.len() >= 3).map(|w| w.to_lowercase()).collect();
        if !words.is_empty() {
            for (i, rel) in rels.iter().enumerate() {
                let stem = Path::new(rel).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                if words.contains(&stem) || focus.to_lowercase().contains(&rel.to_lowercase()) {
                    p[i] += 20.0;
                }
            }
            for (name, fs) in &def_files {
                if words.contains(&name.to_lowercase()) {
                    for &i in fs {
                        p[i] += 10.0;
                    }
                }
            }
        }
        let total: f64 = p.iter().sum();
        p.iter_mut().for_each(|x| *x /= total);
        let sums: Vec<f64> = out.iter().map(|m| m.values().sum()).collect();
        let mut r = p.clone();
        const D: f64 = 0.85;
        for _ in 0..30 {
            let dangling: f64 = (0..n).filter(|&i| sums[i] == 0.0).map(|i| r[i]).sum();
            let mut next: Vec<f64> = p.iter().map(|pi| (1.0 - D) * pi + D * dangling * pi).collect();
            for a in 0..n {
                if sums[a] > 0.0 {
                    for (&b, &w) in &out[a] {
                        next[b] += D * r[a] * w / sums[a];
                    }
                }
            }
            r = next;
        }
        let mut v: Vec<(&str, f64)> = rels.into_iter().zip(r).collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        v
    }

    /// Ranked overview: each file with its most-used definitions, within `budget` characters.
    pub fn render(&self, budget: usize, focus: &str, under: Option<&str>) -> String {
        let usage = self.usage();
        let under = under.map(|u| u.trim_matches('/').replace('\\', "/").to_lowercase()).filter(|u| !u.is_empty() && u != ".");
        // tests only when asked for a folder explicitly; local helpers never
        let wanted = |s: &Symbol| !s.local && (under.is_some() || !is_test_symbol(s));
        let ranked: Vec<&str> = self
            .rank_files(focus)
            .into_iter()
            .map(|(r, _)| r)
            .filter(|r| self.files[*r].symbols.iter().any(wanted))
            .filter(|r| match &under {
                Some(u) => r.to_lowercase().starts_with(&format!("{u}/")) || r.to_lowercase() == *u,
                None => !is_test_path(r),
            })
            .collect();
        let mut out = String::new();
        let mut shown = 0;
        for rel in &ranked {
            let f = &self.files[*rel];
            let mut syms: Vec<&Symbol> = f.symbols.iter().filter(|s| wanted(s)).collect();
            // public API first: common private names (find, from, load…) collect "uses" from unrelated calls
            syms.sort_by_key(|s| (visibility_rank(s), std::cmp::Reverse(usage.get(s.name.as_str()).copied().unwrap_or(0)), kind_rank(&s.kind), s.line));
            let keep = syms.len().min(12);
            let mut chosen: Vec<&Symbol> = syms[..keep].to_vec();
            chosen.sort_by_key(|s| s.line);
            let mut block = format!("{rel}\n");
            for s in &chosen {
                let indent = if s.parent.is_some() { "    " } else { "  " };
                block.push_str(&format!("{indent}{}  :{}\n", s.sig, s.line));
            }
            if syms.len() > keep {
                block.push_str(&format!("  … {} more\n", syms.len() - keep));
            }
            if out.len() + block.len() + 80 > budget {
                if shown == 0 {
                    // the top file alone is too big: show as many of its lines as fit
                    for l in block.lines() {
                        if out.len() + l.len() + 81 > budget {
                            break;
                        }
                        out.push_str(l);
                        out.push('\n');
                    }
                    shown = 1;
                }
                break;
            }
            out.push_str(&block);
            shown += 1;
        }
        if shown < ranked.len() {
            out.push_str(&format!("… {} more files (code_map action=map with a path or query)\n", ranked.len() - shown));
        }
        out
    }

    fn find(&self, name: &str) -> String {
        let usage = self.usage();
        let mut hits: Vec<(&str, &Symbol)> = vec![];
        let mut how = "";
        for pass in 0..3 {
            for (rel, f) in &self.files {
                for s in &f.symbols {
                    let m = match pass {
                        0 => s.name == name,
                        1 => s.name.eq_ignore_ascii_case(name),
                        _ => s.name.to_lowercase().contains(&name.to_lowercase()),
                    };
                    if m {
                        hits.push((rel.as_str(), s));
                    }
                }
            }
            if !hits.is_empty() {
                how = ["", " (case-insensitive match)", " (names containing it)"][pass];
                break;
            }
        }
        if hits.is_empty() {
            return format!(
                "No definition named `{name}` in {} indexed files. Try grep (it may be defined in a language the code map doesn't parse, or not exist).",
                self.files.len()
            );
        }
        let total = hits.len();
        let mut s = format!("Definitions of `{name}`{how}: {total}\n");
        for (rel, d) in hits.into_iter().take(40) {
            let used = usage.get(d.name.as_str()).copied().unwrap_or(0);
            let parent = d.parent.as_ref().map(|p| format!(" in {p}")).unwrap_or_default();
            s.push_str(&format!("{rel}:{}  {}{parent}  {}", d.line, d.kind, d.sig));
            if used > 0 {
                s.push_str(&format!("  · used in {used} file{}", if used == 1 { "" } else { "s" }));
            }
            s.push('\n');
        }
        if total > 40 {
            s.push_str(&format!("… {} more\n", total - 40));
        }
        s
    }

    fn refs(&self, name: &str) -> String {
        let mut s = String::new();
        let defs: Vec<String> =
            self.files.iter().flat_map(|(rel, f)| f.symbols.iter().filter(|d| d.name == name).map(move |d| format!("{rel}:{} ({})", d.line, d.kind))).collect();
        if !defs.is_empty() {
            s.push_str(&format!("`{name}` is defined at {}\n", defs.join(", ")));
        }
        let hits: Vec<(&str, u32)> =
            self.files.iter().flat_map(|(rel, f)| f.refs.iter().filter(|(n, _)| n == name).map(move |(_, l)| (rel.as_str(), *l))).collect();
        if hits.is_empty() {
            s.push_str(&format!("No calls or type uses of `{name}` found. grep finds other mentions (imports, strings, comments)."));
            return s;
        }
        let nfiles = hits.iter().map(|h| h.0).collect::<HashSet<_>>().len();
        s.push_str(&format!("Used {} times in {nfiles} file{}:\n", hits.len(), if nfiles == 1 { "" } else { "s" }));
        let mut cache: HashMap<&str, Vec<String>> = HashMap::new();
        for (rel, line) in hits.iter().take(60) {
            let lines = cache.entry(*rel).or_insert_with(|| {
                std::fs::read(self.root.join(rel)).map(|b| crate::textfile::decode(&b).text.split('\n').map(String::from).collect()).unwrap_or_default()
            });
            let text = lines.get(*line as usize - 1).map(|l| l.trim()).unwrap_or("");
            let text = if text.len() > 160 { &text[..text.floor_char_boundary(160)] } else { text };
            s.push_str(&format!("{rel}:{line}: {text}\n"));
        }
        if hits.len() > 60 {
            s.push_str(&format!("… {} more\n", hits.len() - 60));
        }
        s.push_str("(calls and type uses found by the parser; grep for other mentions)");
        s
    }

    /// Where `name` is defined, for the editor's Go to Definition: exact name only, top-level definitions first.
    pub fn locate_defs(&self, name: &str) -> Vec<CodeLoc> {
        let mut out: Vec<(bool, CodeLoc)> = vec![];
        for (rel, f) in &self.files {
            for d in f.symbols.iter().filter(|d| d.name == name) {
                out.push((
                    d.local,
                    CodeLoc {
                        path: self.root.join(rel).to_string_lossy().into_owned(),
                        rel: rel.clone(),
                        line: d.line,
                        kind: d.kind.clone(),
                        name: d.name.clone(),
                        text: d.sig.clone(),
                        parent: d.parent.clone(),
                    },
                ));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.rel.cmp(&b.1.rel)).then(a.1.line.cmp(&b.1.line)));
        out.into_iter().map(|(_, l)| l).take(MAX_LOCS).collect()
    }

    /// Where `name` is called or used as a type, with the line's text, for the editor's Find All References.
    pub fn locate_refs(&self, name: &str) -> Vec<CodeLoc> {
        let mut hits: Vec<(&str, u32)> =
            self.files.iter().flat_map(|(rel, f)| f.refs.iter().filter(|(n, _)| n == name).map(move |(_, l)| (rel.as_str(), *l))).collect();
        hits.sort();
        hits.dedup();
        let mut cache: HashMap<&str, Vec<String>> = HashMap::new();
        let mut out = vec![];
        for (rel, line) in hits.into_iter().take(MAX_LOCS) {
            let lines = cache.entry(rel).or_insert_with(|| {
                std::fs::read(self.root.join(rel)).map(|b| crate::textfile::decode(&b).text.split('\n').map(String::from).collect()).unwrap_or_default()
            });
            let text = lines.get((line as usize).saturating_sub(1)).map(|l| l.trim()).unwrap_or("");
            let text = if text.len() > 160 { &text[..text.floor_char_boundary(160)] } else { text };
            out.push(CodeLoc {
                path: self.root.join(rel).to_string_lossy().into_owned(),
                rel: rel.to_string(),
                line,
                kind: "reference".into(),
                name: name.to_string(),
                text: text.to_string(),
                parent: None,
            });
        }
        out
    }

    fn outline(&self, rel: &str) -> Option<String> {
        let f = self.files.get(rel)?;
        if f.symbols.is_empty() {
            return Some(format!("{rel}: no definitions found"));
        }
        let mut s = format!("{rel} · {} definitions\n", f.symbols.len());
        for d in &f.symbols {
            let indent = if d.parent.is_some() { "    " } else { "  " };
            s.push_str(&format!("{:>5}{indent}{}  ({})\n", d.line, d.sig, d.kind));
        }
        Some(s)
    }
}

// ---------------------------------------------------------------------------------------------
// Registry: one index per workspace, shared by runs, tools and the watcher

static MAPS: LazyLock<Mutex<HashMap<String, Arc<Mutex<CodeMap>>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// The workspace the file watcher covers (its changes arrive through `invalidate`).
static WATCHED: Mutex<Option<String>> = Mutex::new(None);

/// The up-to-date index for `ws`. Blocking: call from a blocking thread.
pub fn fresh(ws: &Path) -> Result<Arc<Mutex<CodeMap>>, String> {
    let root = crate::util::canon(ws).map_err(|e| format!("workspace unavailable: {e}"))?;
    let m = MAPS.lk().entry(norm_key(&root)).or_insert_with(|| Arc::new(Mutex::new(CodeMap::load(root.clone())))).clone();
    m.lk().refresh();
    Ok(m)
}

/// Files changed on disk (watcher batch or an agent edit): re-parse them on the next query.
pub fn invalidate(paths: &[PathBuf]) {
    let maps: Vec<Arc<Mutex<CodeMap>>> = MAPS.lk().values().cloned().collect();
    for m in maps {
        let mut g = m.lk();
        for p in paths {
            if let Some(rel) = g.rel(p) {
                g.dirty.insert(rel);
            }
        }
    }
}

/// The watcher now covers `ws` (None: nothing is watched); other workspaces fall back to rescans.
pub fn set_watched(ws: Option<&Path>) {
    *WATCHED.lk() = ws.map(|w| norm_key(&crate::util::canon(w).unwrap_or_else(|_| w.to_path_buf())));
}

/// Drop a workspace's index (e.g. a temporary eval folder that was deleted).
pub fn forget(ws: &Path) {
    let key = norm_key(&crate::util::canon(ws).unwrap_or_else(|_| ws.to_path_buf()));
    MAPS.lk().remove(&key);
}

/// The most places one lookup returns.
const MAX_LOCS: usize = 200;

/// A place in the workspace the editor can jump to.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CodeLoc {
    /// absolute path
    pub path: String,
    /// path from the workspace folder, with `/`
    pub rel: String,
    /// 1-based
    pub line: u32,
    /// function, method, class… or "reference"
    pub kind: String,
    pub name: String,
    /// a definition's first line, or the line a reference is on
    pub text: String,
    pub parent: Option<String>,
}

/// Run a lookup in the open folder's code map on a blocking thread (the first one may index the folder).
async fn lookup(name: String, f: fn(&CodeMap, &str) -> Vec<CodeLoc>) -> Result<Vec<CodeLoc>, String> {
    let ok = !name.is_empty() && name.len() <= 100 && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    if !ok {
        return Err("that is not a name the code map can look up".into());
    }
    let ws = crate::store::load_settings().workspace;
    if ws.trim().is_empty() {
        return Err("open a folder first".into());
    }
    tokio::task::spawn_blocking(move || {
        let m = fresh(Path::new(&ws))?;
        let g = m.lk();
        Ok(f(&g, &name))
    })
    .await
    .map_err(|e| format!("the code map stopped: {e}"))?
}

/// Where a function, class or type is defined, in the open folder (the editor's Go to Definition).
#[tauri::command]
pub async fn code_defs(name: String) -> Result<Vec<CodeLoc>, String> {
    lookup(name, CodeMap::locate_defs).await
}

/// Where it is called or used (the editor's Find All References).
#[tauri::command]
pub async fn code_refs(name: String) -> Result<Vec<CodeLoc>, String> {
    lookup(name, CodeMap::locate_refs).await
}

/// Overview frozen per chat: later runs in the same chat reuse the exact same text so the system
/// prompt (and the local server's KV cache for it) stays valid. Fresh details come from the tool.
static PROMPT_MAPS: LazyLock<Mutex<HashMap<String, PromptMap>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Debug)]
pub struct PromptMap {
    pub text: String,
    pub files: usize,
    pub symbols: usize,
}

/// Prompt budget in characters for a model tier and context size (0 = unknown).
pub fn prompt_budget(tier: crate::tools::Tier, ctx: u32) -> usize {
    let by_tier = match tier {
        crate::tools::Tier::Small => 4_000,
        crate::tools::Tier::Medium => 10_000,
        crate::tools::Tier::Large => 20_000,
    };
    // at most ~10% of the window (≈3.5 characters per token)
    if ctx > 0 {
        by_tier.min(ctx as usize * 35 / 100)
    } else {
        by_tier
    }
}

/// The overview for this chat's system prompt, built on first use. Blocking.
pub fn prompt_map(ws: &Path, chat_id: &str, budget: usize, focus: &str) -> Option<PromptMap> {
    let key = format!("{chat_id}|{}", norm_key(ws));
    if let Some(pm) = PROMPT_MAPS.lk().get(&key) {
        return Some(pm.clone());
    }
    let m = fresh(ws).ok()?;
    let g = m.lk();
    if g.too_big || g.files.is_empty() {
        return None;
    }
    let text = g.render(budget, focus, None);
    if text.trim().is_empty() {
        return None;
    }
    let pm = PromptMap { text, files: g.files.len(), symbols: g.symbol_count() };
    drop(g);
    let mut all = PROMPT_MAPS.lk();
    if all.len() > 200 {
        all.clear();
    }
    all.insert(key, pm.clone());
    Some(pm)
}

pub fn schema() -> Value {
    serde_json::json!({"type":"function","function":{"name":"code_map",
        "description":"Navigate the code by symbol instead of reading files to search. action=find: where a function/class/type is defined. action=refs: where it is called or used. action=outline: definitions in one file with line numbers. action=map: the most important files and their definitions (optionally under path, or related to query).",
        "parameters":{"type":"object","properties":{
            "action":{"type":"string","enum":["find","refs","outline","map"]},
            "name":{"type":"string","description":"symbol name, for find/refs"},
            "path":{"type":"string","description":"file for outline; folder for map"},
            "query":{"type":"string","description":"words to focus the map on"}},
        "required":["action"]}}})
}

/// Run the `code_map` tool. Blocking (may index the workspace on first use).
pub fn tool(ws: &Path, args: &Value, max: usize) -> Result<String, String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
    let name = s("name").or_else(|| s("symbol"));
    // small models drop or misspell the action: infer it from what they did pass
    let action = match s("action").map(|a| a.to_lowercase()) {
        Some(a) => a,
        None if name.is_some() => "find".into(),
        None if s("path").is_some() => "outline".into(),
        None => "map".into(),
    };
    let m = fresh(ws)?;
    let g = m.lk();
    let out = match action.as_str() {
        "find" | "definition" | "def" | "search" => g.find(name.or_else(|| s("query")).ok_or("find needs name: the symbol to look up")?),
        "refs" | "references" | "uses" | "usages" | "callers" => g.refs(name.or_else(|| s("query")).ok_or("refs needs name: the symbol to look up")?),
        "outline" | "file" | "symbols" => {
            let p = crate::tools::resolve(ws, s("path").ok_or("outline needs path: the file")?)?;
            let rel = g.rel(&p).ok_or("path is outside the workspace")?;
            if !supported(&p) {
                return Err(format!("{rel}: the code map doesn't parse this file type; use read_file with outline=true"));
            }
            g.outline(&rel).ok_or_else(|| format!("{rel} is not indexed (missing, too large or ignored); use read_file"))?
        }
        "map" | "overview" => {
            let under = s("path");
            let text = g.render(max.saturating_sub(200).max(1000), s("query").or(name).unwrap_or(""), under);
            if text.trim().is_empty() {
                format!("No indexed definitions{}.", under.map(|u| format!(" under {u}")).unwrap_or_default())
            } else {
                text
            }
        }
        other => return Err(format!("unknown action '{other}': use find, refs, outline or map")),
    };
    Ok(if out.len() > max { format!("{}\n...[output truncated]", &out[..out.floor_char_boundary(max)]) } else { out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(ext: &str, src: &str) -> (Vec<Symbol>, Vec<(String, u32)>) {
        let li = lang_index(Path::new(&format!("x.{ext}"))).unwrap_or_else(|| panic!("no language for .{ext}"));
        parse_text(&langs()[li], &mut Parser::new(), src)
    }

    fn names(defs: &[Symbol]) -> Vec<String> {
        defs.iter().map(|d| format!("{}:{}", d.kind, d.name)).collect()
    }

    fn has_ref(refs: &[(String, u32)], name: &str) -> bool {
        refs.iter().any(|(n, _)| n == name)
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("harness_cm_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        crate::util::canon(&d).unwrap()
    }

    #[test]
    fn locates_definitions_and_references_for_the_editor() {
        let d = tmp("locate");
        std::fs::write(d.join("a.rs"), "pub fn price(x: u32) -> u32 { x }\nfn total() -> u32 {\n    price(1) + price(2)\n}\n").unwrap();
        std::fs::write(d.join("b.py"), "def price(x):\n    return x\n\nprice(3)\n").unwrap();
        let m = fresh(&d).unwrap();
        let g = m.lk();
        let defs = g.locate_defs("price");
        assert_eq!(defs.iter().map(|l| (l.rel.as_str(), l.line)).collect::<Vec<_>>(), vec![("a.rs", 1), ("b.py", 1)]);
        assert!(defs[0].path.ends_with("a.rs") && std::path::Path::new(&defs[0].path).is_absolute());
        assert_eq!(defs[0].kind, "function");
        let refs = g.locate_refs("price");
        assert!(refs.iter().any(|r| r.rel == "a.rs" && r.line == 3 && r.text.contains("price(1)")), "{refs:?}");
        assert!(refs.iter().any(|r| r.rel == "b.py" && r.line == 4));
        assert!(g.locate_defs("nothing").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn all_languages_load() {
        let ids: Vec<&str> = langs().iter().map(|l| l.id).collect();
        assert_eq!(ids, ["python", "javascript", "typescript", "tsx", "rust", "go", "java", "c", "cpp", "csharp"]);
    }

    #[test]
    fn parses_each_language() {
        let cases: &[(&str, &str, &[&str], &[&str])] = &[
            ("py", "MAX = 3\n\nclass Cart:\n    def total(self):\n        return price(self.items)\n\ndef price(x):\n    return helper(x)\n", &["class:Cart", "function:total", "function:price"], &["price", "helper"]),
            ("js", "export const LIMIT = 5;\nfunction load(a) { return parse(a); }\nclass Store { save() { this.write(1); } }\nconst go = () => load(1);\n", &["constant:LIMIT", "function:load", "class:Store", "method:save", "function:go"], &["parse", "write", "load"]),
            ("ts", "export interface User { name: string }\nexport type Id = string;\nenum Color { Red }\nexport function getUser(id: Id): User { return fetchUser(id); }\nclass Repo { find(): User { return getUser('1'); } }\n", &["interface:User", "type:Id", "enum:Color", "function:getUser", "class:Repo", "method:find"], &["fetchUser", "getUser"]),
            ("tsx", "export function App() { return <div>{render()}</div>; }\n", &["function:App"], &["render"]),
            ("rs", "const N: u32 = 1;\npub struct Cart;\nimpl Cart {\n    pub fn total(&self) -> u32 { price(1) + Cart::tax() }\n}\nfn price(x: u32) -> u32 { x }\ntrait Pay {}\n", &["constant:N", "class:Cart", "method:total", "function:price", "interface:Pay"], &["price", "tax"]),
            ("go", "package m\ntype Cart struct{}\nfunc (c Cart) Total() int { return price(1) }\nfunc price(x int) int { return x }\n", &["type:Cart", "method:Total", "function:price"], &["price"]),
            ("java", "class Cart {\n  int total() { return price(1); }\n  static int price(int x) { return x; }\n}\nenum Kind { A }\n", &["class:Cart", "method:total", "method:price", "enum:Kind"], &["price"]),
            ("c", "struct cart { int n; };\nint price(int x) { return x; }\nint total(void) { return price(1); }\n", &["class:cart", "function:price", "function:total"], &["price"]),
            ("cpp", "class Cart {\n public:\n  int total();\n};\nint Cart::total() { return price(1); }\nint price(int x) { return x; }\n", &["class:Cart", "function:total", "method:total", "function:price"], &["price"]),
            ("cs", "namespace Shop {\n  class Cart {\n    int Total() { return Price(1); }\n    static int Price(int x) { return x; }\n  }\n  struct Point {}\n  enum Kind { A }\n}\n", &["module:Shop", "class:Cart", "method:Total", "method:Price", "class:Point", "enum:Kind"], &["Price"]),
        ];
        for (ext, src, want_defs, want_refs) in cases {
            let (defs, refs) = parse(ext, src);
            let got = names(&defs);
            for w in *want_defs {
                assert!(got.iter().any(|g| g == w), ".{ext}: missing definition {w}; got {got:?}");
            }
            for r in *want_refs {
                assert!(has_ref(&refs, r), ".{ext}: missing reference {r}; got {refs:?}");
            }
        }
    }

    #[test]
    fn nesting_signatures_and_dedup() {
        let (defs, _) = parse("rs", "pub struct B;\nimpl B {\n    pub fn c(&self) {\n    }\n}\n");
        let c = defs.iter().find(|d| d.name == "c").unwrap();
        assert_eq!((c.kind.as_str(), c.line, c.sig.as_str()), ("method", 3, "pub fn c(&self)"));
        assert_eq!(defs.iter().filter(|d| d.name == "c").count(), 1, "{defs:?}");
        let (defs, _) = parse("py", "class A:\n    def m(self):\n        pass\n\ndef f():\n    pass\n");
        assert_eq!(defs.iter().find(|d| d.name == "m").unwrap().parent.as_deref(), Some("A"));
        assert_eq!(defs.iter().find(|d| d.name == "f").unwrap().parent, None);
        let (defs, _) = parse("rs", "fn outer() {\n    fn inner() {}\n}\nfn after() {}\n");
        let local = |n: &str| defs.iter().find(|d| d.name == n).unwrap().local;
        assert!(!local("outer") && local("inner") && !local("after"));
        assert!(is_test_path("tests/a.py") && is_test_path("src/x.test.ts") && is_test_path("pkg/db_test.go") && !is_test_path("src/latest.py"));
        assert_eq!(clean_name("List<T>").as_deref(), Some("List"));
        assert_eq!(clean_name("System.IDisposable").as_deref(), Some("IDisposable"));
        assert_eq!(clean_name("a b"), None);
    }

    fn project(ws: &Path) {
        let w = |p: &str, s: &str| {
            let f = ws.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, s).unwrap();
        };
        w("core/db.py", "def connect(url):\n    return url\n\ndef query(sql):\n    return connect('x')\n");
        w("api/users.py", "from core.db import query\n\ndef get_user(i):\n    return query('select')\n");
        w("api/orders.py", "from core.db import query\n\ndef get_order(i):\n    return query('select')\n");
        w("cli.py", "def main():\n    get_user(1)\n    get_order(2)\n    query('x')\n");
        w("tests/test_db.py", "def test_connect():\n    connect('x')\n");
        w("node_modules/dep/index.js", "function hidden() {}\n");
        w("README.md", "# hi\n");
    }

    #[test]
    fn ranking_find_refs_and_map() {
        let ws = tmp("rank");
        project(&ws);
        let m = fresh(&ws).unwrap();
        let g = m.lk();
        assert_eq!(g.files.len(), 5, "{:?}", g.files.keys().collect::<Vec<_>>());
        // the shared helper module is the most important file
        assert_eq!(g.rank_files("")[0].0, "core/db.py");
        // focus moves a file up
        let focused = g.rank_files("please fix get_order");
        assert!(focused.iter().position(|r| r.0 == "api/orders.py") < focused.iter().position(|r| r.0 == "api/users.py"));
        let f = g.find("query");
        assert!(f.contains("core/db.py:4  function") && f.contains("used in 3 files"), "{f}");
        assert!(g.find("QUERY").contains("case-insensitive"));
        assert!(g.find("get_").contains("api/users.py") && g.find("nothing_here").starts_with("No definition"));
        let r = g.refs("query");
        assert!(r.contains("api/users.py:4: return query('select')") && r.contains("Used 3 times in 3 files"), "{r}");
        let map = g.render(10_000, "", None);
        assert!(map.starts_with("core/db.py\n  def connect(url):  :1\n"), "{map}");
        assert!(!map.contains("hidden"));
        // tests stay out of the overview but the tool still finds them
        assert!(!map.contains("test_connect") && g.find("test_connect").contains("tests/test_db.py:1"));
        assert!(g.render(10_000, "", Some("tests")).contains("test_connect"));
        let small = g.render(120, "", None);
        assert!(small.len() <= 120 + 80, "{small}");
        assert!(small.contains("more files"), "{small}");
        let api_only = g.render(10_000, "", Some("api"));
        assert!(api_only.contains("api/users.py") && !api_only.contains("core/db.py"), "{api_only}");
    }

    #[test]
    fn edits_are_picked_up_and_cache_reloads() {
        let ws = tmp("fresh");
        project(&ws);
        for i in 0..CACHE_MIN_FILES {
            std::fs::write(ws.join(format!("m{i}.py")), format!("def f{i}():\n    pass\n")).unwrap();
        }
        fresh(&ws).unwrap();
        // a watched workspace only re-parses what the watcher reports
        set_watched(Some(&ws));
        std::fs::write(ws.join("core/db.py"), "def connect2(url):\n    return url\n").unwrap();
        assert!(fresh(&ws).unwrap().lk().find("connect2").starts_with("No definition"));
        invalidate(&[ws.join("core/db.py")]);
        assert!(fresh(&ws).unwrap().lk().find("connect2").contains("core/db.py:1"));
        std::fs::remove_file(ws.join("cli.py")).unwrap();
        invalidate(&[ws.join("cli.py")]);
        assert!(!fresh(&ws).unwrap().lk().files.contains_key("cli.py"));
        set_watched(None);
        // a fresh process loads the cache and keeps entries whose files didn't change
        assert!(cache_path(&ws).exists());
        forget(&ws);
        let reloaded = CodeMap::load(ws.clone());
        assert!(reloaded.files.contains_key("m0.py") && reloaded.files.contains_key("core/db.py"));
        let m = fresh(&ws).unwrap();
        assert!(m.lk().find("connect2").contains("core/db.py:1"));
    }

    #[test]
    fn tool_actions_and_budget() {
        let ws = tmp("tool");
        project(&ws);
        let t = |a: Value| tool(&ws, &a, 20_000);
        assert!(t(serde_json::json!({"action":"find","name":"get_user"})).unwrap().contains("api/users.py:3"));
        assert!(t(serde_json::json!({"name":"get_user"})).unwrap().contains("api/users.py:3"), "action inferred from name");
        assert!(t(serde_json::json!({"action":"refs","name":"get_order"})).unwrap().contains("cli.py:3: get_order(2)"));
        let o = t(serde_json::json!({"action":"outline","path":"core/db.py"})).unwrap();
        assert!(o.contains("    1  def connect(url):  (function)") && o.contains("    4  def query(sql):"), "{o}");
        assert!(t(serde_json::json!({"action":"outline","path":"README.md"})).unwrap_err().contains("read_file"));
        assert!(t(serde_json::json!({"action":"map","path":"api"})).unwrap().contains("api/orders.py"));
        assert!(t(serde_json::json!({"action":"zap"})).is_err());
        assert!(t(serde_json::json!({"action":"outline","path":"../x.py"})).is_err());
        assert_eq!(prompt_budget(crate::tools::Tier::Small, 8192), 2867);
        assert_eq!(prompt_budget(crate::tools::Tier::Large, 0), 20_000);
        // frozen per chat even after the code changes
        let a = prompt_map(&ws, "chat1", 4000, "").unwrap();
        std::fs::write(ws.join("new.py"), "def brand_new():\n    pass\n").unwrap();
        invalidate(&[ws.join("new.py")]);
        assert_eq!(prompt_map(&ws, "chat1", 4000, "").unwrap().text, a.text);
        assert!(prompt_map(&ws, "chat2", 4000, "").unwrap().text.contains("brand_new"));
    }

    /// Manual check on a real project: `CODEMAP_WS=D:\some\repo cargo test real_workspace -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_workspace() {
        let Some(ws) = std::env::var_os("CODEMAP_WS").map(PathBuf::from) else { return };
        let t = Instant::now();
        langs();
        println!("grammars and queries loaded in {:?}", t.elapsed());
        let t0 = Instant::now();
        let m = fresh(&ws).unwrap();
        let g = m.lk();
        println!("indexed {} files, {} symbols in {:?}", g.files.len(), g.symbol_count(), t0.elapsed());
        let t1 = Instant::now();
        let map = g.render(prompt_budget(crate::tools::Tier::Small, 16_384), "", None);
        println!("rendered in {:?}, {} chars:\n{map}", t1.elapsed(), map.len());
        if let Ok(q) = std::env::var("CODEMAP_FIND") {
            println!("{}\n{}", g.find(&q), g.refs(&q));
        }
    }

    fn report(path: &str, before: Option<&str>, after: &str, kind: &str) -> Option<String> {
        syntax_report(Path::new(path), path, before, after, kind, 5)
    }

    #[test]
    fn valid_code_in_each_checked_language_is_silent() {
        let ok = [
            ("a.py", "import os\n\nclass A:\n    def f(self, x):\n        return [i for i in range(x)]\n\nasync def g():\n    await h()\n"),
            ("a.js", "const a = (x) => ({ x });\nexport default class B { m() { return `${a(1).x}`; } }\n"),
            ("a.ts", "interface I { a: number }\nexport function f<T extends I>(x: T): T { return x; }\ntype U = 'a' | 'b';\n"),
            ("a.tsx", "export const C = ({ n }: { n: number }) => <div class=\"x\">{n > 1 && <b>{n}</b>}</div>;\n"),
            ("a.rs", "use std::fmt;\nstruct S<'a> { r: &'a str }\nimpl<'a> S<'a> {\n    fn f(&self) -> Option<&'a str> { Some(self.r) }\n}\nfn main() { let v: Vec<i32> = (0..3).collect(); println!(\"{v:?}\"); }\n"),
        ];
        for (p, text) in ok {
            let c = syntax_check(Path::new(p), text).unwrap_or_else(|| panic!("{p} is checked"));
            assert_eq!(c.count, 0, "{p}: {:?}", c.problems);
            assert!(report(p, Some(text), text, "edit").is_none() && report(p, None, text, "create").is_none(), "{p}");
        }
    }

    #[test]
    fn an_edit_that_breaks_a_file_is_reported_with_its_line() {
        let cases = [
            ("a.py", "def f(x):\n    return x\n\ndef g(y):\n    return y\n", "def f(x):\n    return x\n\ndef g(y:\n    return y\n", 4),
            ("a.js", "function f() {\n  return 1;\n}\nconst x = 2;\n", "function f() {\n  return 1;\n\nconst x = 2;\n", 0),
            (
                "a.ts",
                "export const a = 1;\nexport function f(): number {\n  return 2;\n}\n",
                "export const a = 1;\nexport function f(): number {\n  return 2 +;\n}\n",
                3,
            ),
            ("a.rs", "fn a() {\n    let x = 1;\n}\nfn b() {}\n", "fn a() {\n    let x = ;\n}\nfn b() {}\n", 2),
        ];
        for (p, before, after, line) in cases {
            let r = report(p, Some(before), after, "edit").unwrap_or_else(|| panic!("{p}: the break is reported"));
            assert!(r.starts_with("Syntax check (") && r.contains(p) && r.contains("syntax problem"), "{r}");
            if line > 0 {
                assert!(r.contains(&format!("line {line}:")), "{p}: {r}");
            }
            assert!(r.contains("can be wrong"), "the report says it may be wrong: {r}");
        }
    }

    #[test]
    fn a_file_that_was_already_broken_says_nothing_new() {
        let broken = "def f(:\n    pass\n";
        assert!(syntax_check(Path::new("a.py"), broken).unwrap().count > 0);
        // an edit elsewhere in it, or one that happens to leave the count where it was
        assert!(report("a.py", Some(broken), "def f(:\n    pass\n\nx = 1\n", "edit").is_none());
        // the edit that adds another one is still told
        let worse = report("a.py", Some(broken), "def f(:\n    pass\n\ndef g(:\n    pass\n", "edit").expect("a second break");
        assert!(worse.contains("before this change"), "{worse}");
    }

    #[test]
    fn a_file_written_in_parts_is_not_judged_until_it_is_whole() {
        let part = "fn a() {\n    let x = 1;\n    println!(\"{x}\");\n";
        assert!(syntax_check(Path::new("a.rs"), part).unwrap().count > 0, "the unfinished part does not parse");
        // appended parts are never checked
        assert!(report("a.rs", Some(part), "fn a() {\n    let x = ;\n", "append").is_none());
        // a new file that stops mid-function: only its end is wrong, which a later part will fix
        assert!(report("a.rs", None, part, "create").is_none(), "{:?}", report("a.rs", None, part, "create"));
        // but a mistake in the middle of a new file is real
        let mid = "fn a() {\n    let x = ;\n}\nfn b() {\n    let y = 2;\n}\n";
        assert!(report("a.rs", None, mid, "create").is_some());
        // and an edit that cuts a function in half is told, whatever is at the end
        assert!(report("a.rs", Some("fn a() {}\n"), part, "edit").is_some());
    }

    #[test]
    fn languages_that_were_not_measured_are_not_checked() {
        // C++ headers full of macros and `namespace` blocks fail without a preprocessor: no verdict at all
        let h = "#ifdef X\nnamespace a {\nstd::string f(const std::string& s);\n}\n#endif\n";
        assert!(syntax_check(Path::new("a.h"), h).is_none() && syntax_check(Path::new("a.cpp"), h).is_none());
        assert!(report("a.cpp", Some(h), "int main( {", "edit").is_none());
        assert!(syntax_check(Path::new("a.md"), "# x").is_none() && syntax_check(Path::new("noext"), "x").is_none());
    }

    #[test]
    fn json_is_judged_only_when_it_was_valid_before() {
        let r = report("a.json", Some("{\"a\": 1}"), "{\"a\": 1,}", "edit").expect("trailing comma");
        assert!(r.contains("json") && r.contains("was valid JSON"), "{r}");
        assert!(report("a.json", Some("{\"a\": 1}"), "{\"a\": 2}", "edit").is_none());
        // JSON with comments (tsconfig, VS Code settings) is not valid JSON and is left alone
        assert!(report("tsconfig.json", Some("{ // c\n \"a\": 1 }"), "{ // c\n \"a\": 2 }", "edit").is_none());
        assert!(report("a.json", None, "{oops", "create").is_none(), "no before: no verdict");
    }

    #[test]
    fn a_long_list_of_problems_is_cut_short() {
        let after = (0..12).map(|i| format!("let v{i} = ;\n")).collect::<String>();
        let after = format!("fn a() {{\n{after}}}\n");
        let r = syntax_report(Path::new("a.rs"), "a.rs", Some("fn a() {}\n"), &after, "edit", 3).expect("reported");
        assert_eq!(r.matches("\n  line ").count(), 3, "{r}");
        assert!(r.contains("… and "), "{r}");
    }

    /// How often the syntax check cries wolf: every supported file of a real project should parse clean.
    /// `CODEMAP_WS=D:\some\repo cargo test real_syntax -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_syntax_has_no_false_alarms() {
        let Some(ws) = std::env::var_os("CODEMAP_WS").map(PathBuf::from) else { return };
        let (mut files, mut bad) = (0, vec![]);
        let mut per_lang: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for e in ignore::WalkBuilder::new(&ws).build().flatten() {
            let p = e.path();
            if !p.is_file() || !supported(p) {
                continue;
            }
            let Ok(bytes) = std::fs::read(p) else { continue };
            if crate::textfile::looks_binary(&bytes) {
                continue;
            }
            let text = crate::textfile::decode(&bytes).text;
            let Some(c) = syntax_check(p, &text) else { continue };
            files += 1;
            let e = per_lang.entry(c.lang).or_default();
            e.0 += 1;
            if c.count > 0 {
                e.1 += 1;
                bad.push((p.display().to_string(), c.count, c.problems.first().map(|x| format!("line {}: {}", x.line, x.what)).unwrap_or_default()));
            }
        }
        println!("{files} files checked; {} with problems", bad.len());
        for (l, (n, b)) in &per_lang {
            println!("  {l}: {n} files, {b} with problems");
        }
        for (p, n, first) in bad.iter().take(40) {
            println!("  {p}: {n} problem(s), first {first}");
        }
    }

    #[test]
    fn outline_lines_for_read_file() {
        let v = outline_lines(Path::new("a.rs"), "use x;\npub fn alpha() {}\nstruct B;\nimpl B {\n    fn c(&self) {}\n}\n").unwrap();
        assert_eq!(v, vec![2, 3, 5]);
        assert!(outline_lines(Path::new("a.md"), "# x").is_none());
    }
}
