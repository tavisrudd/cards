//! Scoped related commits, current files and observed indexed sessions.
use crate::{
    model::{CardId, load_card},
    project::{Project, expand_home, resolve},
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
};
fn git(root: &Path, args: &[&str]) -> Result<String> {
    crate::git::run(root, args)
}
fn repo(path: &Path) -> Option<PathBuf> {
    let base = if path.is_file() { path.parent()? } else { path };
    git(base, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|s| PathBuf::from(s.trim()))
}
fn commits(project: &Project, id: CardId) -> Result<Vec<Value>> {
    let mut repos = Vec::new();
    let mut seen = HashSet::new();
    for base in std::iter::once(&project.root)
        .chain(std::iter::once(&project.notes))
        .chain(&project.related_roots)
    {
        if let Some(repository) = repo(base) {
            let common = git(&repository, &["rev-parse", "--git-common-dir"]).unwrap_or_default();
            let key = resolve(&repository.join(common.trim()))?;
            if seen.insert(key) {
                repos.push(repository);
            }
        }
    }
    let pattern = format!("(^|[^[:alnum:]]){id}([^[:digit:]]|$)");
    let mut rows: BTreeMap<(PathBuf, String), Value> = BTreeMap::new();
    for repository in repos {
        let mut sources = vec![(
            "message",
            vec![
                "log".to_owned(),
                "--all".into(),
                "--extended-regexp".into(),
                format!("--grep={pattern}"),
                "--max-count=120".into(),
                "--format=%H%x09%ct%x09%ad%x09%s".into(),
                "--date=short".into(),
            ],
        )];
        if repo(&project.notes).as_ref() == Some(&repository) {
            let path = project
                .notes
                .join(id.to_string())
                .strip_prefix(&repository)?
                .to_string_lossy()
                .into_owned();
            sources.push((
                "card-path",
                vec![
                    "log".into(),
                    "--all".into(),
                    "--max-count=120".into(),
                    "--format=%H%x09%ct%x09%ad%x09%s".into(),
                    "--date=short".into(),
                    "--".into(),
                    path,
                ],
            ));
        }
        for (source, args) in sources {
            for line in git(
                &repository,
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
            )?
            .lines()
            {
                let values = line.splitn(4, '\t').collect::<Vec<_>>();
                if values.len() != 4
                    || !(7..=40).contains(&values[0].len())
                    || !values[0].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    continue;
                }
                let key = (repository.clone(), values[0].to_owned());
                if let Some(row) = rows.get_mut(&key) {
                    row["source"] =
                        json!(format!("{},{source}", row["source"].as_str().unwrap_or("")));
                } else {
                    rows.insert(
                        key,
                        json!({
                            "sha": values[0],
                            "epoch": values[1],
                            "date": values[2],
                            "subject": values[3],
                            "source": source,
                            "repository": repository,
                        }),
                    );
                }
            }
        }
    }
    let mut result = rows.into_values().collect::<Vec<_>>();
    result.sort_by_key(|v| {
        (
            !v["source"]
                .as_str()
                .unwrap_or("")
                .split(',')
                .any(|s| s == "message"),
            -v["epoch"]
                .as_str()
                .unwrap_or("0")
                .parse::<i64>()
                .unwrap_or(0),
        )
    });
    Ok(result)
}
fn files(project: &Project, id: CardId) -> Result<Vec<Value>> {
    let mut result: BTreeMap<(PathBuf, String), Value> = BTreeMap::new();
    let mut add = |path: PathBuf, source: &str, via: &str| -> Result<()> {
        let path = resolve(&path)?;
        if !path.is_file()
            || !project
                .context_roots
                .iter()
                .chain(&project.related_roots)
                .any(|r| path.starts_with(r))
        {
            return Ok(());
        }
        let repository = repo(&path).unwrap_or_else(|| project.root.clone());
        let relative = path
            .strip_prefix(&repository)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        result
            .entry((repository.clone(), relative.clone()))
            .or_insert(json!({"path":relative,"source":source,"via":via,"repository":repository}));
        Ok(())
    };
    let folder = project.notes.join(id.to_string());
    if folder.is_dir() {
        for entry in walkdir::WalkDir::new(&folder).follow_links(false) {
            let entry = entry?;
            if entry.file_type().is_file() {
                add(entry.path().to_owned(), "card", "")?;
            }
        }
        let text = std::fs::read_to_string(folder.join("index.org"))?;
        let links = regex::Regex::new(r"\[\[file:([^\]\n]+)")?;
        for cap in links.captures_iter(&text) {
            add(
                folder.join(expand_home(Path::new(
                    cap[1].split("::").next().unwrap_or(""),
                ))),
                "card-link",
                "",
            )?;
        }
        let pinned = regex::Regex::new(r"\[\[file-rev:([0-9a-fA-F]+):([^\]\n]+)")?;
        for cap in pinned.captures_iter(&text) {
            let filename = cap[2].split("::").next().unwrap_or("");
            if let Ok((path, _)) =
                project.pinned_source(&folder.join("index.org"), Path::new(filename), &cap[1])
            {
                add(path, "card-link", "")?;
            } else if !project.mode.is_shared() {
                add(project.root.join(filename), "card-link", "")?;
            }
        }
    }
    drop(add);
    for commit in commits(project, id)?
        .iter()
        .filter(|r| {
            r["source"]
                .as_str()
                .unwrap_or("")
                .split(',')
                .any(|s| s == "message")
        })
        .take(120)
    {
        let repository = PathBuf::from(commit["repository"].as_str().unwrap_or(""));
        let sha = commit["sha"].as_str().unwrap_or("");
        for name in git(&repository, &["show", "--format=", "--name-only", sha])?.lines() {
            let relative = Path::new(name);
            if name.is_empty()
                || relative.is_absolute()
                || relative
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                continue;
            }
            let path = resolve(&repository.join(relative))?;
            if path.is_file()
                && project
                    .context_roots
                    .iter()
                    .chain(&project.related_roots)
                    .any(|p| path.starts_with(p))
            {
                let relative = path
                    .strip_prefix(&repository)?
                    .to_string_lossy()
                    .into_owned();
                result
                    .entry((repository.clone(), relative.clone()))
                    .or_insert(json!({
                        "path": relative,
                        "source": "commit",
                        "via": &sha[..sha.len().min(10)],
                        "repository": repository,
                    }));
            }
            if result.len() >= 300 {
                break;
            }
        }
        if result.len() >= 300 {
            break;
        }
    }
    let mut rows = result.into_values().collect::<Vec<_>>();
    rows.sort_by_key(|r| {
        (
            match r["source"].as_str() {
                Some("card") => 0,
                Some("card-link") => 1,
                _ => 2,
            },
            r["repository"].as_str().unwrap_or("").to_owned(),
            r["path"].as_str().unwrap_or("").to_owned(),
        )
    });
    Ok(rows)
}
fn asg(args: &[&str]) -> Result<Option<Value>> {
    let output = match Command::new("asg").args(args).output() {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(Some(serde_json::from_slice(&output.stdout)?))
}
fn sessions(project: &Project, id: CardId) -> Result<Vec<Value>> {
    let Some(index) = asg(&["+projects", "--json"])? else {
        return Ok(vec![]);
    };
    let names = index
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some((
                r["path"].as_str()?.to_owned(),
                r["name"].as_str()?.to_owned(),
            ))
        })
        .collect::<BTreeMap<_, _>>();
    let mut projects = vec![
        names
            .get(&project.root.to_string_lossy().into_owned())
            .cloned()
            .unwrap_or_else(|| project.root.to_string_lossy().into_owned()),
    ];
    let card = load_card(&project.notes.join(id.to_string()).join("index.org"))?;
    let lane = project.notes.join(&card.lane).join("index.org");
    if lane.is_file() {
        let text = std::fs::read_to_string(lane)?;
        if let Some(line) = text
            .lines()
            .find(|l| l.trim_start().starts_with(":ASG_IMPORTED_PROJECTS:"))
        {
            for source in line
                .trim_start()
                .trim_start_matches(":ASG_IMPORTED_PROJECTS:")
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let source = if source.starts_with(['~', '/']) {
                    resolve(&expand_home(Path::new(source)))?
                        .to_string_lossy()
                        .into_owned()
                } else {
                    source.to_owned()
                };
                projects.push(names.get(&source).cloned().unwrap_or(source));
            }
        }
    }
    let mut rows = BTreeMap::new();
    let query = format!(r"/\b{id}\b/");
    let mut seen = HashSet::new();
    for project in projects {
        if !seen.insert(project.clone()) {
            continue;
        }
        let Some(result) = asg(&[
            "+search",
            "--project",
            &project,
            "--limit",
            "100",
            "--max-per-session",
            "1",
            "--json",
            &query,
        ])?
        else {
            continue;
        };
        for row in result["matches"].as_array().into_iter().flatten() {
            if row["project"].as_str() != Some(&project) {
                continue;
            }
            let short = row["short_id"].as_str().unwrap_or("");
            if short.is_empty()
                || !short
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b))
            {
                continue;
            }
            let Some(ordinal) = row["ordinal"].as_i64() else {
                continue;
            };
            let key = (project.clone(), short.to_owned());
            if rows.contains_key(&key) {
                continue;
            }
            let timestamp = row["msg_timestamp"]
                .as_i64()
                .filter(|v| *v != 0)
                .or_else(|| row["session_started_at"].as_i64())
                .unwrap_or(0);
            let date = chrono::DateTime::from_timestamp(timestamp, 0)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            let snippet = row["snippet"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| row["display_name"].as_str())
                .unwrap_or("");
            let summary = snippet
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(200)
                .collect::<String>();
            rows.insert(
                key,
                json!({
                    "locator": format!("{short}:{ordinal}"),
                    "project": project,
                    "agent": row["agent"].as_str().unwrap_or(""),
                    "date": if timestamp == 0 { "" } else { &date },
                    "summary": summary,
                    "timestamp": timestamp.to_string(),
                }),
            );
        }
    }
    let mut result = rows.into_values().collect::<Vec<_>>();
    result.sort_by_key(|r| {
        -r["timestamp"]
            .as_str()
            .unwrap_or("0")
            .parse::<i64>()
            .unwrap_or(0)
    });
    Ok(result)
}
pub fn query(project: &Project, id: CardId, kind: &str) -> Result<Vec<Value>> {
    match kind {
        "commits" => commits(project, id),
        "files" => files(project, id),
        "sessions" => sessions(project, id),
        _ => bail!("unknown relation kind: {kind}"),
    }
}
