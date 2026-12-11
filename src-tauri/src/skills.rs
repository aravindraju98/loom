//! Agent skills (the open Agent Skills format, agentskills.io): a folder with a SKILL.md whose front matter gives a
//! `name` and a `description`, plus any reference files, templates and scripts it points to.
//!
//! The agent sees one line per skill in its system prompt and loads a skill's instructions with the `use_skill`
//! tool only when a task calls for it, so skills cost little context until used.
//!
//! Where skills come from, first match of a name wins:
//! - the workspace: `.agents/skills/` and `.claude/skills/`
//! - installed from GitHub in Settings → Skills: `%APPDATA%\harness\skills\installed\`
//! - your own, for every agent: `~/.agents/skills/`
//! - built into Harness (see BUNDLED), unpacked to `%APPDATA%\harness\skills\built-in\`

use serde::Serialize;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

#[derive(Serialize, Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub dir: String,
    /// built-in, installed, personal or project
    pub source: String,
    pub enabled: bool,
}

/// Skills that ship with Harness: (skill, file, contents).
const BUNDLED: &[(&str, &str, &str)] = &[
    ("icm-architect", "SKILL.md", include_str!("../skills/icm-architect/SKILL.md")),
    ("icm-architect", "LICENSE", include_str!("../skills/icm-architect/LICENSE")),
    ("icm-architect", "README.md", include_str!("../skills/icm-architect/README.md")),
    ("icm-architect", "references/core.md", include_str!("../skills/icm-architect/references/core.md")),
    ("icm-architect", "references/forms.md", include_str!("../skills/icm-architect/references/forms.md")),
    ("icm-architect", "references/system-map.md", include_str!("../skills/icm-architect/references/system-map.md")),
    ("icm-architect", "references/bundle-from-sources.md", include_str!("../skills/icm-architect/references/bundle-from-sources.md")),
    ("icm-architect", "assets/templates/CONTEXT.md", include_str!("../skills/icm-architect/assets/templates/CONTEXT.md")),
    ("icm-architect", "assets/templates/bundle-schema.md", include_str!("../skills/icm-architect/assets/templates/bundle-schema.md")),
    ("icm-architect", "assets/templates/claim.md", include_str!("../skills/icm-architect/assets/templates/claim.md")),
    ("icm-architect", "assets/templates/concept.md", include_str!("../skills/icm-architect/assets/templates/concept.md")),
    ("icm-architect", "assets/templates/context-map-node.md", include_str!("../skills/icm-architect/assets/templates/context-map-node.md")),
    ("icm-architect", "assets/templates/context-map-schema.md", include_str!("../skills/icm-architect/assets/templates/context-map-schema.md")),
    ("icm-architect", "assets/templates/entry.md", include_str!("../skills/icm-architect/assets/templates/entry.md")),
    ("icm-architect", "assets/templates/keep-out.txt", include_str!("../skills/icm-architect/assets/templates/keep-out.txt")),
    ("icm-architect", "assets/templates/object.md", include_str!("../skills/icm-architect/assets/templates/object.md")),
    ("icm-architect", "assets/templates/plan.md", include_str!("../skills/icm-architect/assets/templates/plan.md")),
    ("icm-architect", "assets/templates/process.md", include_str!("../skills/icm-architect/assets/templates/process.md")),
    ("icm-architect", "assets/templates/questionnaire.md", include_str!("../skills/icm-architect/assets/templates/questionnaire.md")),
    ("icm-architect", "assets/templates/source.md", include_str!("../skills/icm-architect/assets/templates/source.md")),
    ("icm-architect", "assets/templates/stage-CONTEXT.md", include_str!("../skills/icm-architect/assets/templates/stage-CONTEXT.md")),
    ("icm-architect", "scripts/index.py", include_str!("../skills/icm-architect/scripts/index.py")),
    ("icm-architect", "scripts/links.py", include_str!("../skills/icm-architect/scripts/links.py")),
    ("icm-architect", "scripts/quotes.py", include_str!("../skills/icm-architect/scripts/quotes.py")),
    ("icm-architect", "scripts/viz.py", include_str!("../skills/icm-architect/scripts/viz.py")),
];

/// Most skills listed in the system prompt.
const MAX_LISTED: usize = 24;
/// Largest skill file handed to the model.
const MAX_FILE: usize = 60_000;
/// Install limits: a skill is text, not a project.
const MAX_INSTALL_FILES: usize = 300;
const MAX_INSTALL_BYTES: usize = 8 * 1024 * 1024;

fn skills_home() -> PathBuf {
    crate::store::data_dir().join("skills")
}

fn installed_dir() -> PathBuf {
    skills_home().join("installed")
}

/// Write the bundled skills to disk (only files whose contents changed), so the agent can copy their templates
/// and run their scripts like any other skill's.
fn unpack_bundled() -> PathBuf {
    let root = skills_home().join("built-in");
    // tests read skills but never write to the real app folder
    if cfg!(test) {
        return root;
    }
    for (skill, file, text) in BUNDLED {
        let p = root.join(skill).join(file);
        if std::fs::read_to_string(&p).ok().as_deref() != Some(*text) {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = crate::util::write_atomic(&p, text.as_bytes());
        }
    }
    root
}

/// Folders that hold skills, in priority order.
fn roots(ws: Option<&Path>) -> Vec<(PathBuf, &'static str)> {
    let mut v = vec![];
    if let Some(w) = ws {
        v.push((w.join(".agents").join("skills"), "project"));
        v.push((w.join(".claude").join("skills"), "project"));
    }
    v.push((installed_dir(), "installed"));
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        v.push((PathBuf::from(home).join(".agents").join("skills"), "personal"));
    }
    v.push((unpack_bundled(), "built-in"));
    v
}

/// `name` and `description` from SKILL.md's front matter (single-line values, quoted or not, or a `>`/`|` block).
pub fn front_matter(text: &str) -> (Option<String>, Option<String>) {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let body: Vec<&str> = lines.take_while(|l| l.trim() != "---").collect();
    let get = |key: &str| -> Option<String> {
        let i = body.iter().position(|l| l.strip_prefix(key).is_some_and(|r| r.trim_start().starts_with(':')))?;
        let v = body[i][key.len()..].trim_start()[1..].trim();
        let v = if v.is_empty() || v.starts_with('>') || v.starts_with('|') {
            body[i + 1..]
                .iter()
                .take_while(|l| l.starts_with(' ') || l.starts_with('\t') || l.trim().is_empty())
                .map(|l| l.trim())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            v.to_string()
        };
        let v = v.trim();
        let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\''))).unwrap_or(v);
        (!v.is_empty()).then(|| v.trim().to_string())
    };
    (get("name"), get("description"))
}

/// Every skill found, first of each name only. `enabled` follows Settings (skills_off).
pub fn list(ws: Option<&Path>) -> Vec<Skill> {
    let off = crate::store::load_settings().skills_off;
    let mut out: Vec<Skill> = vec![];
    for (root, source) in roots(ws) {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
        dirs.sort();
        for dir in dirs {
            let Ok(text) = std::fs::read_to_string(dir.join("SKILL.md")) else { continue };
            let (name, description) = front_matter(&text);
            let name = name.unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().to_string());
            if out.iter().any(|s| s.name == name) {
                continue;
            }
            out.push(Skill {
                enabled: !off.contains(&name),
                description: description.unwrap_or_default(),
                dir: dir.to_string_lossy().to_string(),
                source: source.to_string(),
                name,
            });
        }
    }
    out
}

/// The system prompt's skills section, or None when there are no enabled skills.
pub fn prompt(skills: &[Skill], tier: crate::tools::Tier) -> Option<String> {
    let max_desc = if tier == crate::tools::Tier::Small { 220 } else { 500 };
    let on: Vec<&Skill> = skills.iter().filter(|s| s.enabled).take(MAX_LISTED).collect();
    if on.is_empty() {
        return None;
    }
    let mut s = String::from(
        "Skills: packaged instructions for particular kinds of task. When the user's request matches a skill below, call use_skill with its name first and follow what it says; it may point you to more of its files (use_skill with file=...).",
    );
    for k in on {
        let d: String = k.description.chars().take(max_desc).collect();
        let more = if k.description.chars().count() > max_desc { "…" } else { "" };
        s.push_str(&format!("\n- {}: {d}{more}", k.name));
    }
    Some(s)
}

/// A path inside the skill folder; refuses `..`, absolute paths and other drives.
fn inside(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = rel.trim().trim_matches('"').replace('\\', "/");
    let p = Path::new(&rel);
    if rel.is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("'{rel}' is not a file of this skill: give a path relative to the skill folder, like references/core.md"));
    }
    Ok(dir.join(p))
}

/// The files of a skill, relative, at most `max`.
fn files_of(dir: &Path, max: usize) -> Vec<String> {
    let mut out = vec![];
    for e in ignore::WalkBuilder::new(dir).hidden(true).build().flatten() {
        if e.file_type().is_some_and(|t| t.is_file()) {
            if let Ok(r) = e.path().strip_prefix(dir) {
                out.push(r.to_string_lossy().replace('\\', "/"));
            }
        }
        if out.len() >= max {
            break;
        }
    }
    out.sort();
    out
}

/// The `use_skill` tool: a skill's instructions, or one of its files.
pub fn tool(ws: &Path, args: &Value) -> Result<String, String> {
    let name = args.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let all = list(Some(ws));
    let Some(skill) = all.iter().find(|s| s.enabled && s.name.eq_ignore_ascii_case(name)) else {
        let names: Vec<&str> = all.iter().filter(|s| s.enabled).map(|s| s.name.as_str()).collect();
        return Err(format!("no skill named '{name}'. Skills: {}", if names.is_empty() { "none".into() } else { names.join(", ") }));
    };
    let dir = PathBuf::from(&skill.dir);
    let file = args.get("file").and_then(Value::as_str).map(str::trim).filter(|f| !f.is_empty());
    let read = |p: &Path| -> Result<String, String> {
        let bytes = std::fs::read(p).map_err(|_| format!("no file {} in skill {}", p.strip_prefix(&dir).unwrap_or(p).display(), skill.name))?;
        let text = crate::textfile::decode(&bytes).text;
        Ok(if text.len() > MAX_FILE { format!("{}\n…[truncated]", &text[..text.floor_char_boundary(MAX_FILE)]) } else { text })
    };
    match file {
        Some(f) if f != "SKILL.md" => {
            let p = inside(&dir, f)?;
            if p.is_dir() {
                return Ok(format!("{f}/ holds:\n{}", files_of(&p, 80).join("\n")));
            }
            read(&p)
        }
        _ => {
            let text = read(&dir.join("SKILL.md"))?;
            let files = files_of(&dir, 80);
            Ok(format!(
                "{text}\n\n---\nSkill folder: {}\nIts files (read one with use_skill name={} file=<path>; to copy a template or script into the workspace, read it and write it with write_file, or copy it with run_shell from the folder above):\n{}",
                dir.display(),
                skill.name,
                files.join("\n")
            ))
        }
    }
}

#[tauri::command]
pub async fn skills_list(workspace: String) -> Result<Vec<Skill>, String> {
    let ws = (!workspace.is_empty()).then(|| PathBuf::from(workspace));
    tokio::task::spawn_blocking(move || list(ws.as_deref())).await.map_err(|e| e.to_string())
}

/// owner/repo, git ref and sub folder from a GitHub link: github.com/o/r, .../tree/<ref>/<path>, .../blob/<ref>/<path>/SKILL.md
pub fn parse_github(url: &str) -> Option<(String, String, Option<String>, String)> {
    let u = url.trim().trim_end_matches('/').trim_end_matches(".git");
    let rest = u.strip_prefix("https://github.com/").or_else(|| u.strip_prefix("http://github.com/")).or_else(|| u.strip_prefix("github.com/"))?;
    let parts: Vec<&str> = rest.split('/').collect();
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && s != ".." && s != ".";
    if parts.len() < 2 || !ok(parts[0]) || !ok(parts[1]) {
        return None;
    }
    let (git_ref, path) = if parts.len() >= 4 && (parts[2] == "tree" || parts[2] == "blob") {
        let mut p = parts[4..].join("/");
        if p.ends_with("SKILL.md") {
            p = p.trim_end_matches("SKILL.md").trim_end_matches('/').to_string();
        }
        (Some(parts[3].to_string()), p)
    } else {
        (None, String::new())
    };
    Some((parts[0].to_string(), parts[1].to_string(), git_ref, path))
}

/// Folders (relative to the repo) that hold a SKILL.md, under `base`, from a recursive git tree listing.
pub fn skill_dirs(paths: &[String], base: &str) -> Vec<String> {
    let base = base.trim_matches('/');
    let mut v: Vec<String> = paths
        .iter()
        .filter_map(|p| p.strip_suffix("SKILL.md").map(|d| d.trim_end_matches('/').to_string()))
        .filter(|d| base.is_empty() || d == base || d.starts_with(&format!("{base}/")))
        .collect();
    v.sort();
    v
}

/// Install the skills in a GitHub repository (or one folder of it) into the installed skills folder.
/// Returns the names installed. Replaces an installed skill of the same folder name.
#[tauri::command]
pub async fn skill_install(url: String) -> Result<Vec<String>, String> {
    let (owner, repo, git_ref, path) = parse_github(&url).ok_or("Give a GitHub link, like https://github.com/owner/repo")?;
    let client = reqwest::Client::builder()
        .user_agent("harness-app")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let get = |u: String| {
        let c = client.clone();
        async move {
            let r = c.get(&u).send().await.map_err(|e| format!("Could not reach GitHub: {e}"))?;
            if r.status() == reqwest::StatusCode::NOT_FOUND {
                return Err("Not found on GitHub (is the repository public?)".to_string());
            }
            if !r.status().is_success() {
                return Err(format!("GitHub answered {}", r.status()));
            }
            r.bytes().await.map_err(|e| e.to_string())
        }
    };
    // a fixed commit, so every file comes from the same version
    let rf = git_ref.unwrap_or_else(|| "HEAD".into());
    let commit: Value = serde_json::from_slice(&get(format!("https://api.github.com/repos/{owner}/{repo}/commits/{rf}")).await?).map_err(|e| e.to_string())?;
    let sha = commit["sha"].as_str().ok_or("GitHub gave no commit")?.to_string();
    let tree: Value =
        serde_json::from_slice(&get(format!("https://api.github.com/repos/{owner}/{repo}/git/trees/{sha}?recursive=1")).await?).map_err(|e| e.to_string())?;
    let blobs: Vec<(String, u64)> = tree["tree"]
        .as_array()
        .map(|a| a.iter().filter(|e| e["type"] == "blob").filter_map(|e| Some((e["path"].as_str()?.to_string(), e["size"].as_u64().unwrap_or(0)))).collect())
        .unwrap_or_default();
    let paths: Vec<String> = blobs.iter().map(|(p, _)| p.clone()).collect();
    let dirs = skill_dirs(&paths, &path);
    if dirs.is_empty() {
        return Err("No SKILL.md found there: a skill is a folder with a SKILL.md file.".into());
    }
    // a skill inside another skill's folder belongs to it
    let tops: Vec<&String> = dirs.iter().filter(|d| !dirs.iter().any(|o| o != *d && (o.is_empty() || d.starts_with(&format!("{o}/"))))).collect();
    let mut installed = vec![];
    for d in tops {
        let prefix = if d.is_empty() { String::new() } else { format!("{d}/") };
        let files: Vec<&(String, u64)> = blobs.iter().filter(|(p, _)| p.starts_with(&prefix) && !p.starts_with(&format!("{prefix}.git"))).collect();
        if files.len() > MAX_INSTALL_FILES || files.iter().map(|(_, s)| *s as usize).sum::<usize>() > MAX_INSTALL_BYTES {
            return Err(format!("{} is too large to be a skill ({} files).", if d.is_empty() { repo.as_str() } else { d.as_str() }, files.len()));
        }
        let folder = if d.is_empty() { repo.clone() } else { d.rsplit('/').next().unwrap_or(d).to_string() };
        if folder.is_empty() || folder.starts_with('.') || folder.contains(['\\', ':']) {
            continue;
        }
        // download into a new folder, then swap it in, so a failed download leaves the old copy alone
        let tmp = installed_dir().join(format!(".{folder}.part"));
        let _ = std::fs::remove_dir_all(&tmp);
        for (p, _) in &files {
            let rel = &p[prefix.len()..];
            let dest = inside(&tmp, rel)?;
            let bytes = get(format!("https://raw.githubusercontent.com/{owner}/{repo}/{sha}/{p}")).await?;
            if let Some(par) = dest.parent() {
                std::fs::create_dir_all(par).map_err(|e| e.to_string())?;
            }
            std::fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
        }
        std::fs::write(tmp.join(".source"), format!("https://github.com/{owner}/{repo}/tree/{sha}/{d}\n")).map_err(|e| e.to_string())?;
        let dest = installed_dir().join(&folder);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
        let name = std::fs::read_to_string(dest.join("SKILL.md")).ok().and_then(|t| front_matter(&t).0).unwrap_or(folder);
        installed.push(name);
    }
    Ok(installed)
}

/// Open a skill's folder in File Explorer (only folders of skills that are listed).
#[tauri::command]
pub async fn skill_reveal(workspace: String, dir: String) -> Result<(), String> {
    let ws = (!workspace.is_empty()).then(|| PathBuf::from(workspace));
    let known = tokio::task::spawn_blocking(move || list(ws.as_deref())).await.map_err(|e| e.to_string())?;
    if !known.iter().any(|s| s.dir == dir) {
        return Err("not a skill folder".into());
    }
    std::process::Command::new("explorer").arg(&dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Remove an installed skill. Built-in, personal and project skills are not removed here (turn them off instead).
#[tauri::command]
pub async fn skill_remove(dir: String) -> Result<(), String> {
    let p = PathBuf::from(&dir);
    let root = crate::util::canon(&installed_dir()).map_err(|e| e.to_string())?;
    let p = crate::util::canon(&p).map_err(|e| e.to_string())?;
    if p.parent() != Some(root.as_path()) {
        return Err("Only skills installed from Settings can be removed here.".into());
    }
    std::fs::remove_dir_all(&p).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_front_matter() {
        let (n, d) = front_matter("---\nname: icm-architect\ndescription: Design a process into a workspace.\nlicense: MIT\n---\n# Body");
        assert_eq!((n.as_deref(), d.as_deref()), (Some("icm-architect"), Some("Design a process into a workspace.")));
        let (n, d) = front_matter("---\nname: \"quoted\"\ndescription: >\n  folded over\n  two lines\n---\n");
        assert_eq!((n.as_deref(), d.as_deref()), (Some("quoted"), Some("folded over two lines")));
        assert_eq!(front_matter("# no front matter"), (None, None));
    }

    #[test]
    fn bundled_skill_is_complete() {
        let (n, d) = front_matter(BUNDLED[0].2);
        assert_eq!(n.as_deref(), Some("icm-architect"));
        assert!(d.unwrap().contains("ICM"));
        // every file SKILL.md links to ships with it
        for link in
            ["references/core.md", "references/forms.md", "references/system-map.md", "references/bundle-from-sources.md", "assets/templates/stage-CONTEXT.md"]
        {
            assert!(BUNDLED.iter().any(|(_, f, _)| *f == link), "{link} missing");
        }
    }

    #[test]
    fn skill_files_stay_inside_the_skill() {
        let d = Path::new("C:/skills/x");
        assert!(inside(d, "references/core.md").is_ok());
        assert!(inside(d, "../y/SKILL.md").is_err());
        assert!(inside(d, "C:/Windows/win.ini").is_err());
        assert!(inside(d, "/etc/passwd").is_err());
        assert!(inside(d, "a/../../b").is_err());
    }

    #[test]
    fn reads_github_links() {
        assert_eq!(parse_github("https://github.com/RinDig/icm-architect"), Some(("RinDig".into(), "icm-architect".into(), None, String::new())));
        assert_eq!(parse_github("github.com/o/r.git"), Some(("o".into(), "r".into(), None, String::new())));
        assert_eq!(parse_github("https://github.com/o/r/tree/main/skills/pdf"), Some(("o".into(), "r".into(), Some("main".into()), "skills/pdf".into())));
        assert_eq!(parse_github("https://github.com/o/r/blob/v1/skills/pdf/SKILL.md"), Some(("o".into(), "r".into(), Some("v1".into()), "skills/pdf".into())));
        assert_eq!(parse_github("https://gitlab.com/o/r"), None);
        assert_eq!(parse_github("https://github.com/../r"), None);
    }

    #[test]
    fn finds_skill_folders_in_a_repo() {
        let paths: Vec<String> =
            ["SKILL.md", "references/a.md", "skills/pdf/SKILL.md", "skills/docx/SKILL.md", "README.md"].iter().map(|s| s.to_string()).collect();
        assert_eq!(skill_dirs(&paths, ""), vec!["", "skills/docx", "skills/pdf"]);
        assert_eq!(skill_dirs(&paths, "skills/pdf"), vec!["skills/pdf"]);
        assert!(skill_dirs(&paths, "nope").is_empty());
    }

    #[test]
    fn use_skill_reads_instructions_and_files_of_a_project_skill() {
        let ws = std::env::temp_dir().join(format!("harness-skill-{}", std::process::id()));
        let dir = ws.join(".agents/skills/demo-skill-xyz");
        std::fs::create_dir_all(dir.join("references")).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: demo-skill-xyz\ndescription: Does demo things.\n---\n# Demo\nRead references/more.md.").unwrap();
        std::fs::write(dir.join("references/more.md"), "the details").unwrap();
        let found = list(Some(&ws));
        let s = found.iter().find(|s| s.name == "demo-skill-xyz").unwrap();
        assert_eq!(s.source, "project");
        let main = tool(&ws, &serde_json::json!({"name": "demo-skill-xyz"})).unwrap();
        assert!(main.contains("# Demo") && main.contains("references/more.md") && main.contains("Skill folder:"));
        assert_eq!(tool(&ws, &serde_json::json!({"name": "Demo-Skill-XYZ", "file": "references/more.md"})).unwrap(), "the details");
        assert!(tool(&ws, &serde_json::json!({"name": "demo-skill-xyz", "file": "../../../secret"})).is_err());
        assert!(tool(&ws, &serde_json::json!({"name": "nope"})).unwrap_err().contains("demo-skill-xyz"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn prompt_lists_enabled_skills_only() {
        let s = |n: &str, on: bool| Skill { name: n.into(), description: "does x".into(), dir: String::new(), source: "built-in".into(), enabled: on };
        let p = prompt(&[s("a", true), s("b", false)], crate::tools::Tier::Medium).unwrap();
        assert!(p.contains("- a: does x") && !p.contains("- b"));
        assert!(prompt(&[s("b", false)], crate::tools::Tier::Small).is_none());
    }
}
