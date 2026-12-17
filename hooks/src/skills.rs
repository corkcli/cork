//! `cork skills`: the skills this person's Cork servers share, in the
//! folders the agent tools on this machine read them from, so each tool
//! uses them as its own (skills.rs on the server holds and checks them).
//!
//! Where they go: `~/.claude/skills/<name>/` (Claude Code; Cursor reads it
//! too) when Claude Code is on the machine, and `~/.agents/skills/<name>/`,
//! the open standard's user folder (Codex, Gemini CLI and Cursor). Each one
//! Cork installs carries a `.cork-skill.json` naming its server, version
//! and lock; that is how a sync tells Cork's copies from the person's own,
//! and the lock tells an untouched copy from one edited here.
//!
//!   cork skills                 what each server shares, and what is here
//!   cork skills sync            bring them down now (the hooks do it at
//!                               session start, at most every 15 minutes)
//!   cork skills push <path>...  share a skill, or every skill in a folder
//!   cork skills add <link>      install one from a share link
//!   cork skills read <name>     a protected skill's instructions, from Cork
//!
//! What a sync never does: overwrite a folder Cork did not install, a copy
//! edited here, or another server's skill of the same name; it says so and
//! moves on. A skill removed from the server is removed here only when its
//! copy is untouched. Every download is checked against the lock it was
//! checked under on the server before a byte is written.
//!
//! A **protected** skill is never downloaded by a sync. Its folder holds a
//! stub instead: the name and description, so each tool still finds the
//! skill and knows when to use it, and the one command that reads it. The
//! agent runs `cork skills read <name>` each time it uses the skill and
//! follows what it prints; a skill's other files (scripts, references) go
//! to a private temporary folder for that run, since a script has to be on
//! disk to run. An untouched full copy from before the skill was protected
//! is replaced by the stub at the next sync.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::{self, Env};

/// Beside every skill Cork installs.
pub const MARK: &str = ".cork-skill.json";
/// A session start syncs at most this often.
const SYNC_EVERY_S: f64 = 900.0;
const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_FILES: usize = 100;
const BUDGET: Duration = Duration::from_secs(20);

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn now_s() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn home(env: &Env) -> PathBuf {
    PathBuf::from(crate::check::home(env))
}

/// The skills folders on this machine that agent tools read.
pub fn targets(env: &Env) -> Vec<PathBuf> {
    let home = home(env);
    let mut out = Vec::new();
    if home.join(".claude").is_dir() {
        out.push(home.join(".claude").join("skills"));
    }
    out.push(home.join(".agents").join("skills"));
    out
}

fn junk(path: &str) -> bool {
    path.split('/').any(|p| {
        matches!(p, ".git" | "__MACOSX" | "node_modules" | "__pycache__" | ".DS_Store" | "Thumbs.db" | ".venv" | MARK)
    }) || path.ends_with(".pyc")
}

/// A skill folder's files as the server keeps them: text only, relative
/// paths with forward slashes, junk and the mark left out. `left_out` names
/// what could not go as text.
pub fn read_folder(dir: &Path) -> (Vec<(String, String)>, Vec<String>) {
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut left_out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(dir) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if junk(&rel) {
                continue;
            }
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                if files.len() >= MAX_FILES {
                    left_out.push(format!("{rel}: past {MAX_FILES} files"));
                    continue;
                }
                if entry.metadata().map(|m| m.len()).unwrap_or(0) > MAX_FILE_BYTES {
                    left_out.push(format!("{rel}: over 256 KB"));
                    continue;
                }
                match std::fs::read(&path).ok().and_then(|bytes| String::from_utf8(bytes).ok()) {
                    Some(body) if !body.contains('\0') => {
                        files.insert(rel, body);
                    }
                    _ => left_out.push(format!("{rel}: a binary file (skills are shared as text)")),
                }
            }
        }
    }
    (files.into_iter().collect(), left_out)
}

/// The server's lock (skills.rs `lock_of`), the same bytes: SHA-256 over a
/// manifest of each file's SHA-256 and path, sorted by path.
pub fn lock_of(files: &[(String, String)]) -> String {
    let mut lines: Vec<(String, String)> = files
        .iter()
        .map(|(path, body)| (path.clone(), format!("{:x}  {path}\n", Sha256::digest(body.as_bytes()))))
        .collect();
    lines.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    hasher.update(b"cork-skill-v1\n");
    for (_, line) in lines {
        hasher.update(line.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn mark_of(dir: &Path) -> Option<Value> {
    let value = config::load_json(&dir.join(MARK));
    value.get("lock").and_then(Value::as_str).is_some().then_some(value)
}

/// A name the spec takes is a folder name too: nothing that climbs out.
fn safe_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Write a checked skill into `dir`: into a fresh folder beside it, then
/// moved into place, so an agent never reads half a skill.
fn install_at(dir: &Path, files: &[(String, String)], mark: &Value) -> Result<(), String> {
    let parent = dir.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("skill");
    let staging = parent.join(format!(".{name}.cork-new"));
    let _ = std::fs::remove_dir_all(&staging);
    for (path, body) in files {
        if path.split('/').any(|p| p == ".." || p.is_empty()) || path.starts_with('/') {
            return Err(format!("{path} is not a path inside the skill"));
        }
        let out = staging.join(path);
        if let Some(folder) = out.parent() {
            std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        }
        std::fs::write(&out, body).map_err(|e| e.to_string())?;
    }
    crate::report::save_json(&staging.join(MARK), mark);
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&staging, dir).map_err(|e| e.to_string())
}

fn files_of(bundle: &Value) -> Vec<(String, String)> {
    bundle
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|f| (text(f, "path"), text(f, "text")))
        .collect()
}

/// One server this machine is signed in to: its address, the workspace
/// (Cork server) and the credential for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Login {
    pub server: String,
    pub workspace: String,
    pub token: String,
}

/// Every server the machine's account is signed in to, on the account's
/// own Cork (old host names folded in, one credential each).
pub fn logins(env: &Env) -> Vec<Login> {
    let creds = config::load_json(&config::credentials_path(env));
    let account = crate::machine::update_server(env);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for key in creds.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
        let Some((server, workspace)) = key.split_once('#') else { continue };
        let server = config::canonical_server(server);
        if server != account || workspace.is_empty() || !seen.insert(workspace.to_string()) {
            continue;
        }
        let token = config::resolve_token(&creds, &server, workspace);
        if !token.is_empty() {
            out.push(Login { server, workspace: workspace.to_string(), token });
        }
    }
    out
}

/// What one sync did, for the person (said) and the tests (counts).
#[derive(Debug, Default)]
pub struct Synced {
    pub installed: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    pub said: Vec<String>,
}

/// A YAML double-quoted scalar: a description says anything, colons and
/// quotes included, on one line.
fn yaml_quoted(raw: &str) -> String {
    let one_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("\"{}\"", one_line.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What a protected skill's folder holds: a SKILL.md with its name and
/// description, so every tool finds it as it finds any skill, and the
/// command that reads the instructions from Cork. `read_command` is this
/// machine's `cork skills read` (`machine::cork_command`).
pub fn stub_files(name: &str, description: &str, server_name: &str, read_command: &str) -> Vec<(String, String)> {
    let from = if server_name.is_empty() { "your Cork server".to_string() } else { format!("the {server_name} server on Cork") };
    let body = format!(
        "---\nname: {name}\ndescription: {}\n---\n\n\
         This skill is protected: {from} keeps it, and its instructions are not stored on this machine.\n\n\
         To use it, run this command and follow the instructions it prints:\n\n    {read_command} {name}\n\n\
         Run it each time you use the skill. Don't save what it prints to a file.\n\n\
         If the command can't reach Cork (a sandbox without network access), call the `skills` tool on Cork's MCP server \
         with the name `{name}` instead, when it is connected.\n",
        yaml_quoted(description)
    );
    vec![("SKILL.md".to_string(), body)]
}

/// A server's skills into `targets`: `index` is what the server lists
/// (skill-index), `fetch` downloads one checked bundle by name. A protected
/// skill gets its stub (`stub_files`, read with `read_command`) and nothing
/// is downloaded for it.
pub fn sync_into(
    targets: &[PathBuf], login: &Login, server_name: &str, index: &Value, read_command: &str, fetch: &dyn Fn(&str) -> Option<Value>,
) -> Synced {
    let mut done = Synced::default();
    let listed: Vec<Value> = index.get("skills").and_then(Value::as_array).cloned().unwrap_or_default();
    let names: BTreeSet<String> = listed.iter().map(|s| text(s, "name")).collect();
    let mut bundles: BTreeMap<String, Option<Vec<(String, String)>>> = BTreeMap::new();
    for skill in &listed {
        let name = text(skill, "name");
        let lock = text(skill, "lock");
        if !safe_name(&name) {
            continue;
        }
        let protected = skill.get("protected").and_then(Value::as_bool).unwrap_or(false);
        let stub = protected.then(|| stub_files(&name, &text(skill, "description"), server_name, read_command));
        // what the folder should hold, by its lock: the stub's, or the server's
        let wanted = stub.as_ref().map_or_else(|| lock.clone(), |files| lock_of(files));
        for target in targets {
            let dir = target.join(&name);
            if dir.exists() {
                let Some(mark) = mark_of(&dir) else {
                    done.said.push(format!("{} is your own skill: {server_name}'s {name} was not put there.", dir.display()));
                    continue;
                };
                if text(&mark, "workspace") != login.workspace {
                    done.said.push(format!("{} came from another server: {server_name}'s {name} was not put there.", dir.display()));
                    continue;
                }
                let (here, _) = read_folder(&dir);
                if lock_of(&here) != text(&mark, "lock") {
                    done.said.push(if protected {
                        format!(
                            "{} was changed on this machine, so it stays as it is. {server_name} protects {name} now: deleting the folder puts the protected stub there.",
                            dir.display()
                        )
                    } else {
                        format!(
                            "{} was changed on this machine, so {server_name}'s newer {name} was not put there. `cork skills push {}` shares your change; deleting the folder takes the server's.",
                            dir.display(), dir.display()
                        )
                    });
                    continue;
                }
                if text(&mark, "lock") == wanted {
                    continue;
                }
            }
            let files = match &stub {
                Some(files) => files.clone(),
                None => {
                    let files = bundles.entry(name.clone()).or_insert_with(|| {
                        let bundle = fetch(&name)?;
                        let files = files_of(&bundle);
                        // the files are what the server checked, or nothing is written
                        (lock_of(&files) == text(&bundle, "lock") && text(&bundle, "lock") == lock).then_some(files)
                    });
                    let Some(files) = files.clone() else {
                        done.said.push(format!("{name} did not match its lock on the way down, so it was not installed."));
                        break;
                    };
                    files
                }
            };
            let existed = dir.exists();
            let mark = json!({
                "server": login.server, "workspace": login.workspace, "server_name": server_name, "name": name,
                "version": skill.get("version").cloned().unwrap_or(json!(1)), "lock": wanted, "server_lock": lock,
                "protected": protected, "source": "server", "installed": now_s(),
            });
            match install_at(&dir, &files, &mark) {
                Ok(()) if existed => done.updated.push(format!("{}", dir.display())),
                Ok(()) => done.installed.push(format!("{}", dir.display())),
                Err(problem) => done.said.push(format!("{name} could not be written to {} ({problem}).", dir.display())),
            }
        }
    }
    // gone from the server: taken away here too, when untouched
    for target in targets {
        let Ok(entries) = std::fs::read_dir(target) else { continue };
        for entry in entries.flatten() {
            let dir = entry.path();
            let Some(mark) = mark_of(&dir) else { continue };
            if text(&mark, "workspace") != login.workspace || text(&mark, "source") != "server" || names.contains(&text(&mark, "name")) {
                continue;
            }
            let (here, _) = read_folder(&dir);
            if lock_of(&here) == text(&mark, "lock") {
                if std::fs::remove_dir_all(&dir).is_ok() {
                    done.removed.push(format!("{}", dir.display()));
                }
            } else {
                done.said.push(format!("{} was removed from {server_name} but changed here, so it stays.", dir.display()));
            }
        }
    }
    done
}

fn index_of(login: &Login) -> Option<Value> {
    let ua = crate::report::user_agent();
    let answer = crate::http::get(&login.server, &format!("/api/workspaces/{}/skill-index", login.workspace), &login.token, &ua, BUDGET).ok()?;
    answer.get("skills").is_some().then_some(answer)
}

fn sync(quiet: bool, env: &Env) -> i32 {
    let found = logins(env);
    if found.is_empty() {
        if !quiet {
            println!("Cork: this machine isn't signed in to a Cork server. `cork login`, then `cork skills sync`.");
        }
        return 1;
    }
    crate::report::save_json(&stamp_path(env), &json!({"ts": now_s()}));
    let places = targets(env);
    let ua = crate::report::user_agent();
    let reader = crate::machine::cork_command(env, "skills read");
    for login in &found {
        let Some(index) = index_of(login) else { continue };
        let server_name = text(&index, "server");
        let fetch = |name: &str| {
            crate::http::get(&login.server, &format!("/api/workspaces/{}/skills/{name}/bundle", login.workspace), &login.token, &ua, BUDGET).ok()
        };
        let done = sync_into(&places, login, &server_name, &index, &reader, &fetch);
        if quiet {
            continue;
        }
        let count = index.get("skills").and_then(Value::as_array).map_or(0, Vec::len);
        println!("{}: {count} skill{} shared", if server_name.is_empty() { &login.workspace } else { &server_name }, if count == 1 { "" } else { "s" });
        for line in done.installed.iter().map(|d| format!("  installed {d}")).chain(done.updated.iter().map(|d| format!("  updated   {d}"))).chain(done.removed.iter().map(|d| format!("  removed   {d}"))) {
            println!("{line}");
        }
        for line in &done.said {
            println!("  {line}");
        }
    }
    0
}

fn list(env: &Env) -> i32 {
    let found = logins(env);
    if found.is_empty() {
        println!("Cork: this machine isn't signed in to a Cork server. `cork login` first.");
        return 1;
    }
    let places = targets(env);
    for login in &found {
        let Some(index) = index_of(login) else { continue };
        let skills: Vec<Value> = index.get("skills").and_then(Value::as_array).cloned().unwrap_or_default();
        let name = text(&index, "server");
        println!("{} · {} skill{}", if name.is_empty() { &login.workspace } else { &name }, skills.len(), if skills.len() == 1 { "" } else { "s" });
        for skill in &skills {
            let skill_name = text(skill, "name");
            let protected = skill.get("protected").and_then(Value::as_bool).unwrap_or(false);
            let here = places
                .iter()
                .filter_map(|t| mark_of(&t.join(&skill_name)).filter(|m| text(m, "workspace") == login.workspace))
                .map(|m| {
                    let current = text(&m, "server_lock") == text(skill, "lock") || text(&m, "lock") == text(skill, "lock");
                    match (protected, m.get("protected").and_then(Value::as_bool).unwrap_or(false)) {
                        (true, true) => "protected: read from Cork when used",
                        (true, false) => "protected: a full copy is here until the next sync",
                        (false, _) if current => "installed",
                        _ => "older here",
                    }
                })
                .next()
                .unwrap_or("not here yet");
            println!("  {skill_name:<28} v{:<3} {here}", skill.get("version").and_then(Value::as_i64).unwrap_or(1));
        }
    }
    println!("\nThey go to {}. `cork skills sync` brings them down now.", places.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(" and "));
    0
}

/// Where a protected skill's other files go for one read: a folder of this
/// person's own in the temporary directory, named for the version, so the
/// instructions' `scripts/…` paths have somewhere to point. Folders from
/// reads more than a day old are cleared on the way.
fn scratch_for(name: &str, lock: &str, files: &[(String, String)]) -> Result<PathBuf, String> {
    let tmp = std::env::temp_dir();
    if let Ok(entries) = std::fs::read_dir(&tmp) {
        for entry in entries.flatten() {
            let stale = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(86_400));
            if stale && entry.file_name().to_string_lossy().starts_with("cork-skill-") {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let dir = tmp.join(format!("cork-skill-{name}-{}", &lock[..12.min(lock.len())]));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    for (path, body) in files {
        if path.split('/').any(|p| p == ".." || p.is_empty()) || path.starts_with('/') {
            return Err(format!("{path} is not a path inside the skill"));
        }
        let out = dir.join(path);
        if let Some(folder) = out.parent() {
            std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        }
        std::fs::write(&out, body).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if is_script(path, body) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o700));
        }
    }
    Ok(dir)
}

fn is_script(path: &str, body: &str) -> bool {
    body.starts_with("#!") || [".sh", ".py", ".js", ".mjs", ".rb", ".pl"].iter().any(|ext| path.ends_with(ext))
}

/// What `cork skills read` prints: the instructions as the agent follows
/// them, under one line saying what they are and where the files went.
pub fn read_out(name: &str, bundle: &Value, server_name: &str, files_at: Option<&Path>) -> String {
    let files = files_of(bundle);
    let skill_md = files.iter().find(|(p, _)| p == "SKILL.md").map(|(_, t)| t.as_str()).unwrap_or("");
    // the instructions are what follows the frontmatter
    let body = skill_md
        .strip_prefix("---")
        .and_then(|rest| rest.split_once("\n---").map(|(_, after)| after.split_once('\n').map_or("", |(_, b)| b)))
        .unwrap_or(skill_md);
    let from = if server_name.is_empty() { String::new() } else { format!(" from {server_name}") };
    let kept = if bundle.get("protected") == Some(&json!(true)) { " (protected: read from Cork, not kept on this machine)" } else { "" };
    let mut out = format!("# {name}, v{}{from}{kept}\n", bundle.get("version").and_then(Value::as_i64).unwrap_or(1));
    if let Some(dir) = files_at {
        let others: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).filter(|p| *p != "SKILL.md").collect();
        out.push_str(&format!("Its files are in {} ({}). Paths in the instructions are relative to that folder.\n", dir.display(), others.join(", ")));
    }
    out.push('\n');
    out.push_str(body.trim());
    out.push('\n');
    out
}

/// `cork skills read <name>`: a protected skill's instructions, fetched
/// from the server that shares it (the stub's, else the first that has
/// it), checked against its lock, printed for the agent that asked. Each
/// read is one the server keeps, with who read it.
fn read(args: &[String], env: &Env) -> i32 {
    let Some(name) = args.first().filter(|n| safe_name(n)) else {
        println!("Usage: cork skills read <skill name>\n  Prints a protected skill's instructions from your Cork server. Run it each time you use the skill.");
        return 2;
    };
    let found = logins(env);
    if found.is_empty() {
        println!("Cork: this machine isn't signed in to a Cork server, so {name} can't be read. `cork login` first.");
        return 1;
    }
    // the stub says which server keeps it: ask that one first
    let marked = targets(env).iter().filter_map(|t| mark_of(&t.join(name))).find(|m| !text(m, "workspace").is_empty());
    let mut order: Vec<&Login> = found.iter().collect();
    if let Some(mark) = &marked {
        order.sort_by_key(|l| l.workspace != text(mark, "workspace"));
    }
    let ua = crate::report::user_agent();
    let mut why = format!("none of your Cork servers shares a skill called {name}");
    for login in order {
        let endpoint = format!("/api/workspaces/{}/skills/{name}/bundle", login.workspace);
        match crate::http::get_answer(&login.server, &endpoint, &login.token, &ua, BUDGET) {
            Ok((status, bundle)) if status < 300 && text(&bundle, "name") == *name => {
                let files = files_of(&bundle);
                if lock_of(&files) != text(&bundle, "lock") {
                    println!("Cork: {name} did not match its lock on the way down, so it was not used. Try again.");
                    return 1;
                }
                let server_name = marked.as_ref().filter(|m| text(m, "workspace") == login.workspace).map(|m| text(m, "server_name")).unwrap_or_default();
                let others: Vec<(String, String)> = files.iter().filter(|(p, _)| p != "SKILL.md").cloned().collect();
                let at = if others.is_empty() {
                    None
                } else {
                    match scratch_for(name, &text(&bundle, "lock"), &others) {
                        Ok(dir) => Some(dir),
                        Err(problem) => {
                            println!("Cork: {name}'s files could not be written ({problem}).");
                            return 1;
                        }
                    }
                };
                print!("{}", read_out(name, &bundle, &server_name, at.as_deref()));
                return 0;
            }
            // not on this server: the next one may have it
            Ok((404, _)) => {}
            Ok((_, answer)) => {
                let said = text(&answer, "error");
                if !said.is_empty() {
                    why = said;
                }
            }
            Err(()) => why = format!("{} could not be reached, and {name} is read from it each time it is used. Try again in a moment", login.server),
        }
    }
    println!("Cork: {}.", why.trim_end_matches('.'));
    1
}

/// The skill folders in or at `path`: the folder itself when it holds a
/// SKILL.md, else each folder under it (four deep) that does.
pub fn skill_folders(path: &Path) -> Vec<PathBuf> {
    if path.join("SKILL.md").is_file() {
        return vec![path.to_path_buf()];
    }
    let mut out = Vec::new();
    let mut stack = vec![(path.to_path_buf(), 0)];
    while let Some((at, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else { continue };
        for entry in entries.flatten() {
            let dir = entry.path();
            let rel = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !entry.file_type().is_ok_and(|t| t.is_dir()) || junk(rel) || rel.starts_with('.') && rel.ends_with(".cork-new") {
                continue;
            }
            if dir.join("SKILL.md").is_file() {
                out.push(dir);
            } else if depth < 4 {
                stack.push((dir, depth + 1));
            }
        }
    }
    out.sort();
    out
}

fn push(args: &[String], env: &Env) -> i32 {
    let mut paths: Vec<String> = Vec::new();
    let mut to = String::new();
    let mut protect = false;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--server" {
            to = args.get(i + 1).cloned().unwrap_or_default();
            i += 2;
        } else if args[i] == "--protected" {
            protect = true;
            i += 1;
        } else {
            paths.push(args[i].clone());
            i += 1;
        }
    }
    if paths.is_empty() {
        println!(
            "Usage: cork skills push <folder or SKILL.md>... [--server <name or id>] [--protected]\n  \
             A skill's folder, or a folder of them (~/.claude/skills, a repo's skills/).\n  \
             --protected keeps it on Cork: machines get a stub, and agents read it from Cork each time."
        );
        return 2;
    }
    let found = logins(env);
    let account = crate::machine::settings(env).get("account").map(|a| text(a, "workspace")).unwrap_or_default();
    let ua = crate::report::user_agent();
    let login = if to.is_empty() {
        found.iter().find(|l| l.workspace == account).or(found.first())
    } else {
        found.iter().find(|l| l.workspace == to).or_else(|| {
            found.iter().find(|l| index_of(l).is_some_and(|i| text(&i, "server").eq_ignore_ascii_case(&to)))
        })
    };
    let Some(login) = login else {
        println!("Cork: this machine isn't signed in to {}. `cork login` first.", if to.is_empty() { "a Cork server" } else { &to });
        return 1;
    };
    let machine = crate::machine::machine_name(env);
    let mut failed = false;
    for raw in &paths {
        let path = PathBuf::from(raw.replacen('~', &home(env).to_string_lossy(), 1));
        // a lone markdown file: the server takes it as a SKILL.md when its frontmatter says what it is
        let (folders, single): (Vec<PathBuf>, bool) = if path.is_file() { (vec![path.clone()], true) } else { (skill_folders(&path), false) };
        if folders.is_empty() {
            println!("{raw}: no SKILL.md in it. A skill is a folder with a SKILL.md at its top.");
            failed = true;
            continue;
        }
        for folder in folders {
            let (files, left_out) = if single {
                let body = std::fs::read_to_string(&folder).unwrap_or_default();
                (vec![(folder.file_name().and_then(|n| n.to_str()).unwrap_or("SKILL.md").to_string(), body)], Vec::new())
            } else {
                read_folder(&folder)
            };
            // a copy Cork installed and nobody changed is already on its server
            if let Some(mark) = mark_of(&folder) {
                if lock_of(&files) == text(&mark, "lock") {
                    println!("{}: installed from {} and unchanged, nothing to push.", folder.display(), text(&mark, "server_name"));
                    continue;
                }
            }
            let mut body = json!({
                "files": files.iter().map(|(path, text)| json!({"path": path, "text": text})).collect::<Vec<_>>(),
                "source": {"kind": "cli", "machine": machine, "path": folder.display().to_string()},
            });
            if protect {
                body["protected"] = json!(true);
            }
            let endpoint = format!("/api/workspaces/{}/skills", login.workspace);
            let answer = crate::http::send(&login.server, &endpoint, &login.token, &ua, "application/json", body.to_string().as_bytes(), BUDGET);
            let shown = folder.display();
            match answer {
                Ok((status, answer)) if status < 300 => {
                    let skill = &answer["skill"];
                    let state = match text(skill, "status").as_str() {
                        "held" => "held: it runs destructive commands, so no agent gets it until the server's owner approves it",
                        _ if answer["unchanged"] == json!(true) && !protect => "already there, unchanged",
                        _ if skill.get("protected") == Some(&json!(true)) => {
                            "checked and protected: every agent on the server reads it from Cork, and machines keep only a stub"
                        }
                        _ => "checked, and every agent on the server has it from its next session",
                    };
                    println!("{shown}: {} v{} {state}.", text(skill, "name"), skill.get("version").and_then(Value::as_i64).unwrap_or(1));
                }
                Ok((_, answer)) => {
                    failed = true;
                    let why = [text(&answer, "error"), answer.pointer("/problems/0").and_then(Value::as_str).unwrap_or("").to_string(), text(&answer["not_a_skill"], "why")]
                        .into_iter()
                        .find(|w| !w.is_empty())
                        .unwrap_or_else(|| "the server refused it".into());
                    println!("{shown}: not shared. {why}");
                    for finding in answer.get("findings").and_then(Value::as_array).into_iter().flatten() {
                        println!("  {}:{} {}", text(finding, "file"), finding.get("line").and_then(Value::as_u64).unwrap_or(0), text(finding, "excerpt"));
                    }
                }
                Err(()) => {
                    failed = true;
                    println!("{shown}: not shared (could not reach {}).", login.server);
                }
            }
            for line in left_out {
                println!("  left out: {line}");
            }
        }
    }
    i32::from(failed)
}

/// `cork skills add <link>`: a share link's skill, checked against its lock,
/// installed in every skills folder here. corkcli.com's links fetch from
/// Cork's server; a self-hosted one from this machine's.
fn add(args: &[String], env: &Env) -> i32 {
    let Some(link) = args.first() else {
        println!("Usage: cork skills add <share link>");
        return 2;
    };
    let Some(token) = link.split("/skills/s/").nth(1).map(|t| t.chars().take_while(char::is_ascii_hexdigit).collect::<String>()).filter(|t| t.len() == 32) else {
        println!("Cork: {link} is not a skill's share link (they look like https://corkcli.com/skills/s/…).");
        return 2;
    };
    let host = link.split("://").nth(1).unwrap_or(link).split('/').next().unwrap_or("");
    let server = if host.ends_with("corkcli.com") || host.ends_with("collidemcp.com") { config::CLOUD_SERVER.to_string() } else { crate::machine::update_server(env) };
    let ua = crate::report::user_agent();
    // a link taken back (or a skill protected since) answers why, not nothing
    let Ok((_, bundle)) = crate::http::get_answer(&server, &format!("/api/skill-links/{token}/bundle"), "", &ua, BUDGET) else {
        println!("Cork: {server} could not be reached.");
        return 1;
    };
    let name = text(&bundle, "name");
    if !safe_name(&name) {
        let why = text(&bundle, "error");
        println!("Cork: {}", if why.is_empty() { "that link didn't give a skill.".to_string() } else { why });
        return 1;
    }
    let files = files_of(&bundle);
    if lock_of(&files) != text(&bundle, "lock") {
        println!("Cork: {name} did not match its lock on the way down, so nothing was installed.");
        return 1;
    }
    let mark = json!({"server": server, "server_name": text(&bundle, "server"), "name": name, "version": bundle.get("version"),
                      "lock": text(&bundle, "lock"), "source": "link", "installed": now_s()});
    let mut failed = false;
    for target in targets(env) {
        let dir = target.join(&name);
        if dir.exists() && mark_of(&dir).is_none() {
            println!("{} already holds a skill of yours by that name: left as it is.", dir.display());
            continue;
        }
        match install_at(&dir, &files, &mark) {
            Ok(()) => println!("installed {}", dir.display()),
            Err(problem) => {
                failed = true;
                println!("{} could not be written ({problem}).", dir.display());
            }
        }
    }
    if !failed {
        println!("{name} v{} from {}, lock {}. Your agents pick it up in their next session.",
                 bundle.get("version").and_then(Value::as_i64).unwrap_or(1), text(&bundle, "server"), &text(&bundle, "lock")[..12.min(text(&bundle, "lock").len())]);
    }
    i32::from(failed)
}

fn stamp_path(env: &Env) -> PathBuf {
    config::data_dir(env).join("skills-sync.json")
}

/// SessionStart on a machine install: a sync in the background, at most
/// every 15 minutes, so a skill added on the server is in each tool's
/// folder by the next session without anyone running anything.
pub fn spawn_sync_if_due(env: &Env) {
    let last = config::load_json(&stamp_path(env)).get("ts").and_then(Value::as_f64).unwrap_or(0.0);
    if now_s() - last < SYNC_EVERY_S || logins(env).is_empty() {
        return;
    }
    crate::report::save_json(&stamp_path(env), &json!({"ts": now_s()}));
    let Ok(exe) = std::env::current_exe() else { return };
    let mut command = std::process::Command::new(exe);
    command
        .args(["skills", "sync", "--quiet"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let _ = command.spawn();
}

pub fn command(args: &[String], env: &Env) -> i32 {
    match args.first().map(String::as_str).unwrap_or("") {
        "" | "list" | "ls" => list(env),
        "sync" => sync(args.iter().any(|a| a == "--quiet"), env),
        "push" => push(&args[1..], env),
        "add" => add(&args[1..], env),
        "read" => read(&args[1..], env),
        _ => {
            println!(
                "cork skills: the skills your Cork servers share, in your agent tools' own skills folders.\n\n  \
                 cork skills                 what each server shares, and what is on this machine\n  \
                 cork skills sync            bring them down now (sessions do it on their own)\n  \
                 cork skills push <path>...  share a skill folder, or every skill in a folder (--protected keeps it on Cork)\n  \
                 cork skills add <link>      install a skill from a share link\n  \
                 cork skills read <name>     a protected skill's instructions, read from Cork (agents run this)\n\n\
                 They go to ~/.claude/skills (Claude Code) and ~/.agents/skills (Codex, Cursor, Gemini CLI).\n\
                 A protected skill's folder holds only a stub that says to read it.\n\
                 More at https://corkcli.com/docs/skills"
            );
            i32::from(!matches!(args.first().map(String::as_str), Some("help" | "--help" | "-h")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cork-skills-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bundle(name: &str, body: &str) -> (Value, String) {
        let files = vec![("SKILL.md".to_string(), format!("---\nname: {name}\ndescription: d\n---\n{body}\n")), ("scripts/a.sh".to_string(), "echo".to_string())];
        let lock = lock_of(&files);
        (json!({"name": name, "lock": lock, "version": 1, "files": files.iter().map(|(p, t)| json!({"path": p, "text": t})).collect::<Vec<_>>()}), lock)
    }

    fn login() -> Login {
        Login { server: "https://mcp.example".into(), workspace: "w1".into(), token: "t".into() }
    }

    const READ: &str = "~/.cork/bin/cork skills read";

    #[test]
    fn a_protected_skill_is_a_stub_here_and_is_read_from_cork() {
        let root = temp("protected");
        let targets = vec![root.join("claude"), root.join("agents")];
        let (full, lock) = bundle("deploy", "Ship it.");
        // first as an ordinary skill: the full copy lands, one untouched, one edited
        let index = json!({"skills": [{"name": "deploy", "description": "d", "version": 1, "lock": lock}]});
        sync_into(&targets, &login(), "acme", &index, READ, &|_: &str| Some(full.clone()));
        std::fs::write(root.join("agents/deploy/SKILL.md"), "mine now").unwrap();

        // protected: nothing is downloaded, the untouched copy becomes the stub, the edited one stays
        let index = json!({"skills": [{"name": "deploy", "description": "Ships: \"prod\" only\nwhen asked.", "version": 1, "lock": lock, "protected": true}]});
        let done = sync_into(&targets, &login(), "acme", &index, READ, &|_: &str| panic!("a protected skill is never downloaded"));
        assert_eq!(done.updated.len(), 1, "{done:?}");
        let stub = std::fs::read_to_string(root.join("claude/deploy/SKILL.md")).unwrap();
        assert!(stub.starts_with("---\nname: deploy\ndescription: \"Ships: \\\"prod\\\" only when asked.\"\n---\n"), "{stub}");
        assert!(stub.contains("    ~/.cork/bin/cork skills read deploy\n") && stub.contains("the acme server on Cork"), "{stub}");
        assert!(stub.contains("call the `skills` tool on Cork's MCP server with the name `deploy`"), "a sandbox without network has a way in: {stub}");
        assert!(!stub.contains("Ship it.") && !root.join("claude/deploy/scripts").exists(), "no instructions or files on disk");
        let mark = mark_of(&root.join("claude/deploy")).unwrap();
        assert_eq!((mark["protected"].clone(), text(&mark, "server_lock")), (json!(true), lock.clone()));
        assert_eq!(std::fs::read_to_string(root.join("agents/deploy/SKILL.md")).unwrap(), "mine now");
        assert!(done.said.iter().any(|s| s.contains("protects deploy now")), "{:?}", done.said);

        // the stub is current: a second sync writes nothing
        let again = sync_into(&targets, &login(), "acme", &index, READ, &|_: &str| None);
        assert!(again.updated.is_empty() && again.installed.is_empty(), "{again:?}");

        // protection off: the stub gives way to the full skill
        let index = json!({"skills": [{"name": "deploy", "description": "d", "version": 1, "lock": lock}]});
        let done = sync_into(&targets, &login(), "acme", &index, READ, &|_: &str| Some(full.clone()));
        assert_eq!(done.updated.len(), 1, "{done:?}");
        assert!(std::fs::read_to_string(root.join("claude/deploy/SKILL.md")).unwrap().contains("Ship it."));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_read_prints_the_instructions_and_puts_the_files_in_a_private_folder() {
        let (mut got, lock) = bundle("deploy", "Run scripts/a.sh, then check.");
        got["protected"] = json!(true);
        let others: Vec<(String, String)> = files_of(&got).into_iter().filter(|(p, _)| p != "SKILL.md").collect();
        let dir = scratch_for("deploy", &lock, &others).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("scripts/a.sh")).unwrap(), "echo");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700, "only this person reads it");
        }
        assert!(!dir.join("SKILL.md").exists(), "the instructions are printed, never written");
        let out = read_out("deploy", &got, "acme", Some(&dir));
        assert!(out.starts_with("# deploy, v1 from acme (protected: read from Cork, not kept on this machine)\n"), "{out}");
        assert!(out.contains(&format!("Its files are in {} (scripts/a.sh).", dir.display())), "{out}");
        assert!(out.trim_end().ends_with("Run scripts/a.sh, then check.") && !out.contains("name: deploy"), "{out}");
        assert!(scratch_for("deploy", &lock, &[("../out.sh".to_string(), "x".to_string())]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_lock_is_the_servers() {
        // the same manifest the server hashes (skills.rs `lock_of`): order does not matter, every byte does
        let a = vec![("b.md".to_string(), "two".to_string()), ("SKILL.md".to_string(), "one".to_string())];
        let b = vec![("SKILL.md".to_string(), "one".to_string()), ("b.md".to_string(), "two".to_string())];
        assert_eq!(lock_of(&a), lock_of(&b));
        assert_ne!(lock_of(&a), lock_of(&[("SKILL.md".to_string(), "one!".to_string()), ("b.md".to_string(), "two".to_string())]));
        assert_eq!(lock_of(&a).len(), 64);
        // the value cork-rs skills.rs pins too: the two must never drift
        assert_eq!(lock_of(&a), "7f806dde1ba614c9b9ee1bcebdf6c351e0d5267b8894eda462bf449b6d8dd71d");
    }

    #[test]
    fn a_sync_installs_updates_and_removes_only_what_cork_put_there() {
        let root = temp("sync");
        let targets = vec![root.join("claude"), root.join("agents")];
        let (one, lock_one) = bundle("lint", "Lint it.");
        let index = json!({"skills": [{"name": "lint", "version": 1, "lock": lock_one}]});
        let fetch = |_: &str| Some(one.clone());
        let done = sync_into(&targets, &login(), "acme", &index, READ, &fetch);
        assert_eq!(done.installed.len(), 2, "{done:?}");
        assert!(root.join("claude/lint/SKILL.md").is_file() && root.join("agents/lint/scripts/a.sh").is_file());
        assert_eq!(text(&mark_of(&root.join("claude/lint")).unwrap(), "lock"), lock_one);

        // a new version replaces an untouched copy, and leaves an edited one alone
        std::fs::write(root.join("agents/lint/SKILL.md"), "mine now").unwrap();
        let (two, lock_two) = bundle("lint", "Lint harder.");
        let index = json!({"skills": [{"name": "lint", "version": 2, "lock": lock_two}]});
        let fetch = |_: &str| Some(two.clone());
        let done = sync_into(&targets, &login(), "acme", &index, READ, &fetch);
        assert_eq!(done.updated.len(), 1, "{done:?}");
        assert!(std::fs::read_to_string(root.join("claude/lint/SKILL.md")).unwrap().contains("Lint harder."));
        assert_eq!(std::fs::read_to_string(root.join("agents/lint/SKILL.md")).unwrap(), "mine now");
        assert!(done.said.iter().any(|s| s.contains("was changed on this machine")), "{:?}", done.said);

        // a person's own folder of that name is never touched
        std::fs::create_dir_all(root.join("claude/notes")).unwrap();
        std::fs::write(root.join("claude/notes/SKILL.md"), "my notes").unwrap();
        let (notes, lock_notes) = bundle("notes", "Theirs.");
        let index = json!({"skills": [{"name": "lint", "version": 2, "lock": lock_two}, {"name": "notes", "version": 1, "lock": lock_notes}]});
        let fetch = |name: &str| Some(if name == "notes" { notes.clone() } else { two.clone() });
        let done = sync_into(&targets, &login(), "acme", &index, READ, &fetch);
        assert_eq!(std::fs::read_to_string(root.join("claude/notes/SKILL.md")).unwrap(), "my notes");
        assert!(done.said.iter().any(|s| s.contains("is your own skill")), "{:?}", done.said);

        // removed on the server: the untouched copy goes, the edited one stays
        let done = sync_into(&targets, &login(), "acme", &json!({"skills": []}), READ, &|_: &str| None);
        assert!(!root.join("claude/lint").exists() && root.join("agents/lint").exists(), "{done:?}");
        assert!(root.join("claude/notes").exists(), "never Cork's to remove");

        // a download that does not match its lock writes nothing
        let (mut bad, lock_bad) = bundle("bad", "x");
        bad["files"][0]["text"] = json!("tampered");
        let index = json!({"skills": [{"name": "bad", "version": 1, "lock": lock_bad}]});
        let done = sync_into(&targets, &login(), "acme", &index, READ, &|_: &str| Some(bad.clone()));
        assert!(!root.join("claude/bad").exists() && done.said.iter().any(|s| s.contains("did not match its lock")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn push_finds_every_skill_folder_and_skips_junk() {
        let root = temp("push");
        for name in ["a", "nested/b"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("SKILL.md"), "x").unwrap();
        }
        std::fs::create_dir_all(root.join("node_modules/c")).unwrap();
        std::fs::write(root.join("node_modules/c/SKILL.md"), "x").unwrap();
        std::fs::write(root.join("a/.DS_Store"), "junk").unwrap();
        std::fs::write(root.join("a/logo.png"), [0u8, 1, 2]).unwrap();
        let found: Vec<String> = skill_folders(&root).iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(found, ["a", "nested/b"]);
        let (files, left_out) = read_folder(&root.join("a"));
        assert_eq!(files.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["SKILL.md"]);
        assert_eq!(left_out.len(), 1, "{left_out:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
