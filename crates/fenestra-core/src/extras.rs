//! Server work beyond the basics: archives, the recycle bin and the
//! software store. Each is a command or two plus a parser.

use std::sync::{Arc, Mutex};

use crate::archive::{self, ArchiveEntry, Format, MissingTool, Tools};
use crate::paths;
use crate::quote::sh_quote;
use crate::server::Server;

/// Archive tools, read once per connection and again after an install.
#[derive(Clone, Default)]
pub struct ToolCache(Arc<Mutex<Option<Tools>>>);

/// Something in the recycle bin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashItem {
    /// Its name inside the bin.
    pub id: String,
    /// Where it was before it was deleted.
    pub original: String,
    /// When, as the server wrote it (`2026-12-24T07:00:00`).
    pub deleted: String,
    pub size: u64,
    pub is_dir: bool,
}

impl TrashItem {
    pub fn name(&self) -> String {
        paths::file_name(&self.original).to_string()
    }
}

/// A package in the software store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorePackage {
    pub name: String,
    pub summary: String,
    pub installed: bool,
}

/// The details page of a package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageDetails {
    pub name: String,
    pub version: String,
    pub installed_version: Option<String>,
    pub section: String,
    pub size_kb: u64,
    pub homepage: String,
    pub summary: String,
    pub description: String,
}

const TRASH: &str = "${XDG_DATA_HOME:-$HOME/.local/share}/Trash";

/// A package name apt accepts, and nothing that could be read as an option.
pub fn is_package_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))
}

fn percent_encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_trash(text: &str) -> Vec<TrashItem> {
    let mut v: Vec<TrashItem> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 5 || f[0].is_empty() {
                return None;
            }
            Some(TrashItem {
                id: f[0].to_string(),
                original: percent_decode(f[1]),
                deleted: f[2].to_string(),
                size: f[3].trim().parse().unwrap_or(0),
                is_dir: f[4].trim() == "d",
            })
        })
        .collect();
    v.sort_by(|a, b| b.deleted.cmp(&a.deleted));
    v
}

/// Reads `P name` / `D summary` line pairs, keeping the first summary per name.
pub fn parse_show_pairs(out: &str) -> Vec<(String, String)> {
    let mut hits: Vec<(String, String)> = Vec::new();
    let mut current: Option<String> = None;
    for line in out.lines() {
        if let Some(n) = line.strip_prefix("P ") {
            current = Some(n.trim().to_string());
        } else if let (Some(d), Some(n)) = (line.strip_prefix("D "), current.take()) {
            if !hits.iter().any(|(h, _)| *h == n) {
                hits.push((n, d.trim().to_string()));
            }
        }
    }
    hits
}

pub fn parse_search(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let (n, s) = l.split_once(" - ")?;
            let n = n.trim();
            is_package_name(n).then(|| (n.to_string(), s.trim().to_string()))
        })
        .collect()
}

pub fn parse_installed(text: &str) -> std::collections::HashSet<String> {
    text.lines()
        .filter_map(|l| {
            let (st, name) = l.split_once('\t')?;
            st.starts_with("ii").then(|| name.trim().to_string())
        })
        .collect()
}

pub fn parse_show(text: &str) -> PackageDetails {
    let mut d = PackageDetails::default();
    let mut in_desc = false;
    for line in text.lines() {
        if in_desc {
            if let Some(rest) = line.strip_prefix(' ') {
                let rest = if rest.trim() == "." { "" } else { rest };
                if !d.description.is_empty() {
                    d.description.push('\n');
                }
                d.description.push_str(rest);
                continue;
            }
            in_desc = false;
        }
        if line.is_empty() {
            if !d.name.is_empty() {
                break;
            }
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k {
            "Package" => d.name = v.into(),
            "Version" => d.version = v.into(),
            "Section" => d.section = v.into(),
            "Installed-Size" => d.size_kb = v.parse().unwrap_or(0),
            "Homepage" => d.homepage = v.into(),
            "Description" | "Description-en" => {
                d.summary = v.into();
                in_desc = true;
            }
            _ => {}
        }
    }
    d
}

impl Server {
    // ----- archives -----

    pub async fn archive_tools(&self, cache: &ToolCache) -> anyhow::Result<Tools> {
        if let Some(t) = cache.0.lock().unwrap().clone() {
            return Ok(t);
        }
        let out = self.session.exec(archive::TOOLS_COMMAND).await?;
        let t = archive::parse_tools(&out.stdout);
        *cache.0.lock().unwrap() = Some(t.clone());
        Ok(t)
    }

    /// Everything inside an archive. Fails with [`MissingTool`] when the
    /// server has no program that can read it.
    pub async fn list_archive(
        &self,
        cache: &ToolCache,
        path: &str,
    ) -> anyhow::Result<Vec<ArchiveEntry>> {
        let name = paths::file_name(path).to_string();
        let format = Format::detect(&name)
            .ok_or_else(|| anyhow::anyhow!("{name} isn't an archive Fenestra can open."))?;
        if format.is_single() {
            let size = self.session.stat(path).await.map(|e| e.size).unwrap_or(0);
            return Ok(vec![ArchiveEntry {
                path: format.stem(&name),
                is_dir: false,
                size,
                modified: None,
            }]);
        }
        let tools = self.archive_tools(cache).await?;
        let (cmd, kind) = tools.list_command(format, path)?;
        let out = self.session.exec(&format!("LC_ALL=C {cmd}")).await?;
        if !out.ok() && out.stdout.trim().is_empty() {
            let msg = out.stderr.trim();
            anyhow::bail!(
                "{name} couldn't be opened{}",
                if msg.is_empty() {
                    ". It may be damaged.".to_string()
                } else {
                    format!(": {msg}")
                }
            );
        }
        Ok(archive::parse_listing(kind, &out.stdout))
    }

    /// Extracts a whole archive into a new folder next to it, named like the
    /// archive ("site.zip" -> "site", or "site (2)" when that's taken).
    /// Returns the folder.
    pub async fn extract_all(&self, cache: &ToolCache, path: &str) -> anyhow::Result<String> {
        let name = paths::file_name(path).to_string();
        let format =
            Format::detect(&name).ok_or_else(|| anyhow::anyhow!("{name} isn't an archive."))?;
        let dir = paths::parent(path).unwrap_or_else(|| "/".into());
        let tools = self.archive_tools(cache).await?;
        if format.is_single() {
            let cmd = tools.extract_command(format, path, &dir, &[])?;
            self.session.exec(&cmd).await?.into_result()?;
            return Ok(dir);
        }
        let dest = self.unique_path(&dir, &format.stem(&name), "").await?;
        let cmd = tools.extract_command(format, path, &dest, &[])?;
        self.session
            .exec(&format!("mkdir -p {} && {cmd}", sh_quote(&dest)))
            .await?
            .into_result()?;
        Ok(dest)
    }

    /// Copies chosen items out of an archive into the folder `dest`.
    pub async fn extract_items(
        &self,
        cache: &ToolCache,
        path: &str,
        items: &[(String, bool)],
        dest: &str,
    ) -> anyhow::Result<()> {
        let name = paths::file_name(path).to_string();
        let format =
            Format::detect(&name).ok_or_else(|| anyhow::anyhow!("{name} isn't an archive."))?;
        let tools = self.archive_tools(cache).await?;
        let members: &[(String, bool)] = if format.is_single() { &[] } else { items };
        let cmd = tools.extract_command(format, path, dest, members)?;
        self.session.exec(&cmd).await?.into_result()?;
        Ok(())
    }

    /// Packs items from one folder into a new archive there and returns its
    /// path. `base` is the name without the extension.
    pub async fn compress(
        &self,
        cache: &ToolCache,
        dir: &str,
        names: &[String],
        base: &str,
        format: Format,
    ) -> anyhow::Result<String> {
        let tools = self.archive_tools(cache).await?;
        let out = self.unique_path(dir, base, format.extension()).await?;
        let cmd = tools.compress_command(format, dir, names, &out)?;
        let res = self.session.exec(&cmd).await?;
        if !res.ok() {
            let _ = self
                .session
                .exec(&format!("rm -f -- {}", sh_quote(&out)))
                .await;
            res.into_result()?;
        }
        Ok(out)
    }

    /// Installs a missing archive program with apt (needs admin rights).
    pub async fn install_tool(&self, cache: &ToolCache, tool: &MissingTool) -> anyhow::Result<()> {
        let cmd = format!(
            "export DEBIAN_FRONTEND=noninteractive; ({i}) || (apt-get update -q && ({i}))",
            i = tool.install
        );
        self.session
            .exec_admin(&cmd, self.is_root())
            .await?
            .into_result()?;
        *cache.0.lock().unwrap() = None;
        Ok(())
    }

    /// `dir/base.ext`, or `dir/base (2).ext` and so on when that exists.
    pub async fn unique_path(&self, dir: &str, base: &str, ext: &str) -> anyhow::Result<String> {
        for i in 1..1000 {
            let name = if i == 1 {
                format!("{base}{ext}")
            } else {
                format!("{base} ({i}){ext}")
            };
            let p = paths::join(dir, &name);
            if !self.session.exists(&p).await? {
                return Ok(p);
            }
        }
        anyhow::bail!("couldn't find a free name for {base}{ext}")
    }

    // ----- recycle bin -----

    /// Moves items to the recycle bin (the freedesktop trash, so the
    /// server's own desktop tools see the same bin).
    pub async fn trash(&self, items: &[String]) -> anyhow::Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let mut script = format!(
            "T=\"{TRASH}\"; mkdir -p \"$T/files\" \"$T/info\" || exit 1; d=$(date +%Y-%m-%dT%H:%M:%S); "
        );
        for p in items {
            paths::check_safe_to_delete(p)?;
            script.push_str(&format!(
                "p={}; e={}; b=$(basename -- \"$p\"); n=\"$b\"; i=1; \
                 while [ -e \"$T/files/$n\" ] || [ -e \"$T/info/$n.trashinfo\" ]; do i=$((i+1)); n=\"$b.$i\"; done; \
                 printf '[Trash Info]\\nPath=%s\\nDeletionDate=%s\\n' \"$e\" \"$d\" > \"$T/info/$n.trashinfo\" && mv -- \"$p\" \"$T/files/$n\" || {{ rm -f \"$T/info/$n.trashinfo\"; exit 1; }}; ",
                sh_quote(p),
                sh_quote(&percent_encode(p)),
            ));
        }
        self.session.exec(&script).await?.into_result()?;
        Ok(())
    }

    pub async fn list_trash(&self) -> anyhow::Result<Vec<TrashItem>> {
        let script = format!(
            "T=\"{TRASH}\"; for f in \"$T\"/info/*.trashinfo; do [ -e \"$f\" ] || continue; \
             n=$(basename \"$f\" .trashinfo); [ -e \"$T/files/$n\" ] || [ -L \"$T/files/$n\" ] || continue; \
             p=$(sed -n 's/^Path=//p' \"$f\" | head -1); dd=$(sed -n 's/^DeletionDate=//p' \"$f\" | head -1); \
             s=$(du -sb -- \"$T/files/$n\" 2>/dev/null | cut -f1); k=f; [ -d \"$T/files/$n\" ] && k=d; \
             printf '%s\\t%s\\t%s\\t%s\\t%s\\n' \"$n\" \"$p\" \"$dd\" \"${{s:-0}}\" \"$k\"; done; true"
        );
        Ok(parse_trash(&self.session.exec(&script).await?.stdout))
    }

    /// Whether the bin has anything in it, for the desktop icon.
    pub async fn trash_has_items(&self) -> bool {
        let script = format!("ls -A \"{TRASH}/files\" 2>/dev/null | head -1");
        self.session
            .exec(&script)
            .await
            .map(|o| !o.stdout.trim().is_empty())
            .unwrap_or(false)
    }

    /// Puts items back where they were. An item whose old place is taken
    /// comes back as "name (restored)".
    pub async fn restore(&self, items: &[TrashItem]) -> anyhow::Result<()> {
        let mut script = format!("T=\"{TRASH}\"; ");
        for it in items {
            if it.id.is_empty() || it.id.contains('/') || it.id == "." || it.id == ".." {
                anyhow::bail!("{} isn't in the recycle bin.", it.id);
            }
            let dest = &it.original;
            let parent = paths::parent(dest).unwrap_or_else(|| "/".into());
            script.push_str(&format!(
                "n={}; to={}; mkdir -p -- {} && {{ [ -e \"$to\" ] && to=\"$to (restored)\"; mv -- \"$T/files/$n\" \"$to\" && rm -f \"$T/info/$n.trashinfo\"; }} || exit 1; ",
                sh_quote(&it.id),
                sh_quote(dest),
                sh_quote(&parent),
            ));
        }
        self.session.exec(&script).await?.into_result()?;
        Ok(())
    }

    /// Deletes items from the bin for good. With no items, empties it.
    pub async fn delete_from_trash(&self, ids: &[String]) -> anyhow::Result<()> {
        let script = if ids.is_empty() {
            format!("T=\"{TRASH}\"; rm -rf -- \"$T/files\" \"$T/info\" && mkdir -p \"$T/files\" \"$T/info\"")
        } else {
            let mut s = format!("T=\"{TRASH}\"; ");
            for id in ids {
                if id.is_empty() || id.contains('/') || id == "." || id == ".." {
                    anyhow::bail!("{id} isn't in the recycle bin.");
                }
                s.push_str(&format!(
                    "n={}; rm -rf -- \"$T/files/$n\" \"$T/info/$n.trashinfo\"; ",
                    sh_quote(id)
                ));
            }
            s
        };
        self.session.exec(&script).await?.into_result()?;
        Ok(())
    }

    // ----- software store -----

    /// Searches the package lists. Installed packages are marked.
    pub async fn search_store(&self, query: &str) -> anyhow::Result<Vec<StorePackage>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let out = self
            .session
            .exec(&format!(
                "LC_ALL=C apt-cache search --names-only -- {} | head -60",
                sh_quote(q)
            ))
            .await?;
        let mut hits = parse_search(&out.stdout);
        // Exact name first, then names that start with the query.
        let ql = q.to_lowercase();
        hits.sort_by_key(|(n, _)| (n != &ql, !n.starts_with(&ql), n.len()));
        self.mark_installed(hits).await
    }

    /// Looks up named packages, for the featured shelf.
    pub async fn store_packages(&self, names: &[&str]) -> anyhow::Result<Vec<StorePackage>> {
        let list = names
            .iter()
            .filter(|n| is_package_name(n))
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        if list.is_empty() {
            return Ok(Vec::new());
        }
        // One apt-cache call for every name: once per name takes seconds each.
        let out = self
            .session
            .exec(&format!(
                "LC_ALL=C apt-cache show --no-all-versions {list} 2>/dev/null | sed -n -e 's/^Package: /P /p' -e 's/^Description\\(-en\\)\\?: /D /p'"
            ))
            .await?;
        self.mark_installed(parse_show_pairs(&out.stdout)).await
    }

    async fn mark_installed(
        &self,
        hits: Vec<(String, String)>,
    ) -> anyhow::Result<Vec<StorePackage>> {
        if hits.is_empty() {
            return Ok(Vec::new());
        }
        let names = hits
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let out = self
            .session
            .exec(&format!(
                "dpkg-query -W -f='${{db:Status-Abbrev}}\\t${{Package}}\\n' {names} 2>/dev/null; true"
            ))
            .await?;
        let installed = parse_installed(&out.stdout);
        Ok(hits
            .into_iter()
            .map(|(name, summary)| StorePackage {
                installed: installed.contains(&name),
                name,
                summary,
            })
            .collect())
    }

    pub async fn package_details(&self, name: &str) -> anyhow::Result<PackageDetails> {
        if !is_package_name(name) {
            anyhow::bail!("{name} isn't a package name.");
        }
        let out = self
            .session
            .exec(&format!(
                "LC_ALL=C apt-cache show --no-all-versions {name}; echo; echo Installed-Version: $(dpkg-query -W -f='${{Version}}' {name} 2>/dev/null)"
            ))
            .await?;
        let mut d = parse_show(&out.stdout);
        if d.name.is_empty() {
            anyhow::bail!("{name} wasn't found in the package lists.");
        }
        d.installed_version = out
            .stdout
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix("Installed-Version:"))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Ok(d)
    }

    /// Installs or removes a package (needs admin rights).
    pub async fn set_package_installed(&self, name: &str, install: bool) -> anyhow::Result<()> {
        if !is_package_name(name) {
            anyhow::bail!("{name} isn't a package name.");
        }
        let cmd = if install {
            format!("export DEBIAN_FRONTEND=noninteractive; apt-get install -y -q -- {name} || (apt-get update -q && apt-get install -y -q -- {name})")
        } else {
            format!("export DEBIAN_FRONTEND=noninteractive; apt-get remove -y -q -- {name}")
        };
        let out = self.session.exec_admin(&cmd, self.is_root()).await?;
        if !out.ok() {
            let err = out
                .stderr
                .lines()
                .rev()
                .find(|l| l.starts_with("E:"))
                .map(str::to_string);
            match err {
                Some(e) => anyhow::bail!("{}", e.trim_start_matches("E:").trim()),
                None => {
                    out.into_result()?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_pairs_keep_one_summary_each() {
        let out = "P nginx\nD small web server\nP git\nD version control\nP git\nD again\n";
        assert_eq!(
            parse_show_pairs(out),
            vec![
                ("nginx".to_string(), "small web server".to_string()),
                ("git".to_string(), "version control".to_string())
            ]
        );
    }

    #[test]
    fn encodes_paths() {
        assert_eq!(
            percent_encode("/home/dev/my file.txt"),
            "/home/dev/my%20file.txt"
        );
        assert_eq!(
            percent_decode("/home/dev/my%20file.txt"),
            "/home/dev/my file.txt"
        );
        assert_eq!(percent_decode("/a%2"), "/a%2");
    }

    #[test]
    fn reads_trash() {
        let v = parse_trash("a.txt\t/home/dev/a.txt\t2026-12-24T07:00:00\t12\tf\nold\t/srv/old%20site\t2026-12-24T08:00:00\t4096\td\n");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].original, "/srv/old site");
        assert!(v[0].is_dir);
        assert_eq!(v[0].name(), "old site");
    }

    #[test]
    fn reads_store() {
        let s = parse_search("nginx - small, powerful, scalable web/proxy server\nbad name - x\nnginx-core - nginx web/proxy server (standard version)\n");
        assert_eq!(s.len(), 2);
        let i = parse_installed("ii \tnginx\nun \tnginx-core\n");
        assert!(i.contains("nginx") && !i.contains("nginx-core"));
        let d = parse_show("Package: htop\nVersion: 3.3.0-4\nInstalled-Size: 434\nSection: utils\nHomepage: https://htop.dev/\nDescription: interactive processes viewer\n Htop is an ncursed-based process viewer.\n .\n It is aimed to be better.\nMD5sum: x\n\nPackage: other\n");
        assert_eq!(d.name, "htop");
        assert_eq!(d.size_kb, 434);
        assert_eq!(d.summary, "interactive processes viewer");
        assert_eq!(
            d.description,
            "Htop is an ncursed-based process viewer.\n\nIt is aimed to be better."
        );
        assert!(is_package_name("g++-12"));
        assert!(!is_package_name("-y"));
        assert!(!is_package_name("a;b"));
    }
}
