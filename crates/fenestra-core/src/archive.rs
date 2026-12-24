//! Zip, 7z, RAR and tar archives on the server.
//!
//! Fenestra never copies an archive to the client to open it. It asks the
//! server's own tools (`unzip`, `7z`, `unrar`, `tar` ...) to list, extract and
//! build archives, and this module knows their commands and how to read what
//! they print.

use crate::quote::sh_quote;

/// The archive formats Fenestra can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZip,
    Rar,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    /// One compressed file, not a folder of files.
    Gz,
    Bz2,
    Xz,
    Zst,
}

impl Format {
    /// The formats offered under "Compress to".
    pub const CREATE: [Format; 4] = [Format::Zip, Format::SevenZip, Format::TarGz, Format::TarXz];

    /// Works out the format from a file name.
    pub fn detect(name: &str) -> Option<Format> {
        let n = name.to_ascii_lowercase();
        let ends = |s: &str| n.ends_with(s);
        Some(
            if ends(".zip") || ends(".jar") || ends(".apk") || ends(".whl") {
                Format::Zip
            } else if ends(".7z") {
                Format::SevenZip
            } else if ends(".rar") {
                Format::Rar
            } else if ends(".tar.gz") || ends(".tgz") {
                Format::TarGz
            } else if ends(".tar.bz2") || ends(".tbz2") || ends(".tbz") {
                Format::TarBz2
            } else if ends(".tar.xz") || ends(".txz") {
                Format::TarXz
            } else if ends(".tar.zst") || ends(".tzst") {
                Format::TarZst
            } else if ends(".tar") {
                Format::Tar
            } else if ends(".gz") {
                Format::Gz
            } else if ends(".bz2") {
                Format::Bz2
            } else if ends(".xz") {
                Format::Xz
            } else if ends(".zst") {
                Format::Zst
            } else {
                return None;
            },
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Zip => "ZIP archive",
            Format::SevenZip => "7-Zip archive",
            Format::Rar => "RAR archive",
            Format::Tar => "TAR archive",
            Format::TarGz => "TAR.GZ archive",
            Format::TarBz2 => "TAR.BZ2 archive",
            Format::TarXz => "TAR.XZ archive",
            Format::TarZst => "TAR.ZST archive",
            Format::Gz => "GZ compressed file",
            Format::Bz2 => "BZ2 compressed file",
            Format::Xz => "XZ compressed file",
            Format::Zst => "ZST compressed file",
        }
    }

    /// The name used in "Compress to ... file".
    pub fn short(self) -> &'static str {
        match self {
            Format::Zip => "ZIP",
            Format::SevenZip => "7z",
            Format::Rar => "RAR",
            Format::Tar => "TAR",
            Format::TarGz => "TAR.GZ",
            Format::TarBz2 => "TAR.BZ2",
            Format::TarXz => "TAR.XZ",
            Format::TarZst => "TAR.ZST",
            Format::Gz => "GZ",
            Format::Bz2 => "BZ2",
            Format::Xz => "XZ",
            Format::Zst => "ZST",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Zip => ".zip",
            Format::SevenZip => ".7z",
            Format::Rar => ".rar",
            Format::Tar => ".tar",
            Format::TarGz => ".tar.gz",
            Format::TarBz2 => ".tar.bz2",
            Format::TarXz => ".tar.xz",
            Format::TarZst => ".tar.zst",
            Format::Gz => ".gz",
            Format::Bz2 => ".bz2",
            Format::Xz => ".xz",
            Format::Zst => ".zst",
        }
    }

    /// True for a single compressed file (`notes.txt.gz`), which opens to one
    /// file rather than a folder.
    pub fn is_single(self) -> bool {
        matches!(self, Format::Gz | Format::Bz2 | Format::Xz | Format::Zst)
    }

    /// The file name without the archive's extension, for "Extract to".
    pub fn stem(self, name: &str) -> String {
        let lower = name.to_ascii_lowercase();
        let exts: &[&str] = match self {
            Format::Zip => &[".zip", ".jar", ".apk", ".whl"],
            Format::TarGz => &[".tar.gz", ".tgz"],
            Format::TarBz2 => &[".tar.bz2", ".tbz2", ".tbz"],
            Format::TarXz => &[".tar.xz", ".txz"],
            Format::TarZst => &[".tar.zst", ".tzst"],
            _ => &[],
        };
        for e in exts {
            if lower.ends_with(e) {
                return name[..name.len() - e.len()].to_string();
            }
        }
        let e = self.extension();
        if lower.ends_with(e) {
            name[..name.len() - e.len()].to_string()
        } else {
            format!("{name} (extracted)")
        }
    }
}

/// One file or folder inside an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// The path inside the archive, with `/` between parts and no trailing `/`.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// When the archive records it, as the tool printed it.
    pub modified: Option<String>,
}

impl ArchiveEntry {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// Which archive programs the server has.
#[derive(Clone, Debug, Default)]
pub struct Tools {
    pub zip: bool,
    pub unzip: bool,
    /// The 7-Zip command, if any (`7z`, `7za` or `7zz`).
    pub seven: Option<String>,
    pub unrar: bool,
    pub tar: bool,
    pub gzip: bool,
    pub bzip2: bool,
    pub xz: bool,
    pub zstd: bool,
}

pub const TOOLS_COMMAND: &str = "for t in zip unzip 7z 7za 7zz unrar tar gzip bzip2 xz zstd; do command -v \"$t\" >/dev/null 2>&1 && echo \"$t\"; done; true";

pub fn parse_tools(text: &str) -> Tools {
    let mut t = Tools::default();
    for line in text.lines().map(str::trim) {
        match line {
            "zip" => t.zip = true,
            "unzip" => t.unzip = true,
            "7z" | "7za" | "7zz" => {
                if t.seven.is_none() {
                    t.seven = Some(line.to_string())
                }
            }
            "unrar" => t.unrar = true,
            "tar" => t.tar = true,
            "gzip" => t.gzip = true,
            "bzip2" => t.bzip2 = true,
            "xz" => t.xz = true,
            "zstd" => t.zstd = true,
            _ => {}
        }
    }
    t
}

/// A program the server lacks, and the Ubuntu package that brings it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{program} isn't installed on the server")]
pub struct MissingTool {
    pub program: &'static str,
    /// What to tell the person: "the zip package".
    pub package: &'static str,
    /// The apt command that installs it, tried in order.
    pub install: &'static str,
}

const ZIP: MissingTool = MissingTool {
    program: "zip",
    package: "zip",
    install: "apt-get install -y zip",
};
const UNZIP: MissingTool = MissingTool {
    program: "unzip",
    package: "unzip",
    install: "apt-get install -y unzip",
};
const SEVEN: MissingTool = MissingTool {
    program: "7-Zip",
    package: "7zip",
    install: "apt-get install -y 7zip || apt-get install -y p7zip-full",
};
const UNRAR: MissingTool = MissingTool {
    program: "unrar",
    package: "unrar",
    install: "apt-get install -y unrar || apt-get install -y unrar-free || apt-get install -y 7zip || apt-get install -y p7zip-full p7zip-rar",
};
const TAR: MissingTool = MissingTool {
    program: "tar",
    package: "tar",
    install: "apt-get install -y tar",
};
const ZSTD: MissingTool = MissingTool {
    program: "zstd",
    package: "zstd",
    install: "apt-get install -y zstd",
};
const XZ: MissingTool = MissingTool {
    program: "xz",
    package: "xz-utils",
    install: "apt-get install -y xz-utils",
};
const BZIP2: MissingTool = MissingTool {
    program: "bzip2",
    package: "bzip2",
    install: "apt-get install -y bzip2",
};
const GZIP: MissingTool = MissingTool {
    program: "gzip",
    package: "gzip",
    install: "apt-get install -y gzip",
};

/// How to read a listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    SevenSlt,
    Unzip,
    Tar,
    UnrarTechnical,
}

impl Tools {
    fn needs_tar_codec(&self, f: Format) -> Result<(), MissingTool> {
        if !self.tar {
            return Err(TAR);
        }
        match f {
            Format::TarZst if !self.zstd => Err(ZSTD),
            Format::TarXz if !self.xz => Err(XZ),
            Format::TarBz2 if !self.bzip2 => Err(BZIP2),
            _ => Ok(()),
        }
    }

    /// The command that lists `archive`, and how to read its output.
    pub fn list_command(&self, f: Format, archive: &str) -> Result<(String, Listing), MissingTool> {
        let a = sh_quote(archive);
        match f {
            Format::Zip => {
                if self.unzip {
                    Ok((format!("unzip -l {a}"), Listing::Unzip))
                } else if let Some(s) = &self.seven {
                    Ok((format!("{s} l -slt -ba {a}"), Listing::SevenSlt))
                } else {
                    Err(UNZIP)
                }
            }
            Format::SevenZip => match &self.seven {
                Some(s) => Ok((format!("{s} l -slt -ba {a}"), Listing::SevenSlt)),
                None => Err(SEVEN),
            },
            Format::Rar => {
                if self.unrar {
                    Ok((format!("unrar lta {a}"), Listing::UnrarTechnical))
                } else if let Some(s) = &self.seven {
                    Ok((format!("{s} l -slt -ba {a}"), Listing::SevenSlt))
                } else {
                    Err(UNRAR)
                }
            }
            Format::Tar | Format::TarGz | Format::TarBz2 | Format::TarXz | Format::TarZst => {
                self.needs_tar_codec(f)?;
                Ok((format!("tar -tvf {a}"), Listing::Tar))
            }
            Format::Gz | Format::Bz2 | Format::Xz | Format::Zst => {
                // One file: its name is the archive's name without the extension.
                Ok(("true".into(), Listing::Tar))
            }
        }
    }

    fn single_tool(&self, f: Format) -> Result<&'static str, MissingTool> {
        match f {
            Format::Gz if self.gzip => Ok("gzip"),
            Format::Gz => Err(GZIP),
            Format::Bz2 if self.bzip2 => Ok("bzip2"),
            Format::Bz2 => Err(BZIP2),
            Format::Xz if self.xz => Ok("xz"),
            Format::Xz => Err(XZ),
            Format::Zst if self.zstd => Ok("zstd"),
            _ => Err(ZSTD),
        }
    }

    /// A command that extracts `archive` into the folder `dest` (which must
    /// exist). With `members`, only those paths (and what is inside them) come
    /// out, each placed straight into `dest` the way Windows copies out of a
    /// zip. `dirs` says which members are folders.
    pub fn extract_command(
        &self,
        f: Format,
        archive: &str,
        dest: &str,
        members: &[(String, bool)],
    ) -> Result<String, MissingTool> {
        let a = sh_quote(archive);
        if f.is_single() {
            let tool = self.single_tool(f)?;
            let name = file_name(archive);
            let out = crate::paths::join(dest, &f.stem(&name));
            return Ok(format!("{tool} -dc {a} > {}", sh_quote(&out)));
        }
        // With members, extract into a scratch folder first, then move the
        // chosen items up into dest without their folders from the archive.
        let target = if members.is_empty() {
            dest.to_string()
        } else {
            crate::paths::join(dest, ".fenestra-extract")
        };
        let t = sh_quote(&target);
        let names = |dir_suffix: &str| -> String {
            if members.is_empty() {
                return String::new();
            }
            let list = members
                .iter()
                .map(|(p, is_dir)| {
                    if *is_dir {
                        sh_quote(&format!("{p}{dir_suffix}"))
                    } else {
                        sh_quote(p)
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            format!(" {list}")
        };
        let run = match f {
            Format::Zip => {
                if self.unzip {
                    format!("unzip -o -qq {a}{} -d {t}", names("/*"))
                } else if let Some(s) = &self.seven {
                    format!("{s} x -y -bd -bb0 -o{t} {a}{}", names(""))
                } else {
                    return Err(UNZIP);
                }
            }
            Format::SevenZip => match &self.seven {
                Some(s) => format!("{s} x -y -bd -bb0 -o{t} {a}{}", names("")),
                None => return Err(SEVEN),
            },
            Format::Rar => {
                if self.unrar {
                    format!("unrar x -o+ -y -idq {a}{} {}/", names("/*"), t)
                } else if let Some(s) = &self.seven {
                    format!("{s} x -y -bd -bb0 -o{t} {a}{}", names(""))
                } else {
                    return Err(UNRAR);
                }
            }
            _ => {
                self.needs_tar_codec(f)?;
                format!("tar -xf {a} -C {t}{}", names(""))
            }
        };
        if members.is_empty() {
            return Ok(run);
        }
        let moves = members
            .iter()
            .map(|(p, _)| {
                let from = crate::paths::join(&target, p);
                let to = crate::paths::join(dest, &file_name(p));
                format!(
                    "rm -rf {to} && mv {from} {to}",
                    to = sh_quote(&to),
                    from = sh_quote(&from)
                )
            })
            .collect::<Vec<_>>()
            .join(" && ");
        Ok(format!(
            "rm -rf {t} && mkdir -p {t} && {} && {moves}; s=$?; rm -rf {t}; exit $s",
            run
        ))
    }

    /// A command that packs `names` (inside the folder `dir`) into a new
    /// archive at `out`.
    pub fn compress_command(
        &self,
        f: Format,
        dir: &str,
        names: &[String],
        out: &str,
    ) -> Result<String, MissingTool> {
        let d = sh_quote(dir);
        let o = sh_quote(out);
        let n = names
            .iter()
            .map(|x| sh_quote(x))
            .collect::<Vec<_>>()
            .join(" ");
        Ok(match f {
            Format::Zip => {
                if self.zip {
                    format!("cd {d} && zip -r -q -y {o} -- {n}")
                } else if let Some(s) = &self.seven {
                    format!("cd {d} && {s} a -tzip -y -bd -bb0 {o} -- {n}")
                } else {
                    return Err(ZIP);
                }
            }
            Format::SevenZip => match &self.seven {
                Some(s) => format!("cd {d} && {s} a -t7z -y -bd -bb0 {o} -- {n}"),
                None => return Err(SEVEN),
            },
            Format::Rar => return Err(UNRAR),
            Format::Tar => {
                self.needs_tar_codec(f)?;
                format!("tar -cf {o} -C {d} -- {n}")
            }
            Format::TarGz => {
                self.needs_tar_codec(f)?;
                format!("tar -czf {o} -C {d} -- {n}")
            }
            Format::TarBz2 => {
                self.needs_tar_codec(f)?;
                format!("tar -cjf {o} -C {d} -- {n}")
            }
            Format::TarXz => {
                self.needs_tar_codec(f)?;
                format!("tar -cJf {o} -C {d} -- {n}")
            }
            Format::TarZst => {
                self.needs_tar_codec(f)?;
                format!("tar --zstd -cf {o} -C {d} -- {n}")
            }
            Format::Gz | Format::Bz2 | Format::Xz | Format::Zst => {
                let tool = self.single_tool(f)?;
                let one = names.first().map(|x| sh_quote(x)).unwrap_or_default();
                format!("cd {d} && {tool} -c -- {one} > {o}")
            }
        })
    }
}

fn file_name(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_string()
}

/// Reads what a list command printed.
pub fn parse_listing(kind: Listing, text: &str) -> Vec<ArchiveEntry> {
    let mut v = match kind {
        Listing::SevenSlt => parse_7z_slt(text),
        Listing::Unzip => parse_unzip(text),
        Listing::Tar => parse_tar(text),
        Listing::UnrarTechnical => parse_unrar(text),
    };
    for e in &mut v {
        e.path = clean_path(&e.path);
    }
    v.retain(|e| !e.path.is_empty());
    v
}

fn clean_path(p: &str) -> String {
    p.replace('\\', "/")
        .trim_start_matches("./")
        .trim_start_matches('/')
        .trim_end_matches('/')
        .to_string()
}

fn parse_7z_slt(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    // With -ba the archive's own header block is left out; without it, the
    // entries start after a line of dashes.
    let body = match text.find("\n----------\n") {
        Some(i) => &text[i + 12..],
        None => text,
    };
    for block in body.split("\n\n") {
        let mut e = ArchiveEntry {
            path: String::new(),
            is_dir: false,
            size: 0,
            modified: None,
        };
        for line in block.lines() {
            let Some((k, v)) = line.split_once(" = ") else {
                if let Some(k) = line.strip_suffix(" =") {
                    if k == "Path" {
                        e.path.clear();
                    }
                }
                continue;
            };
            match k.trim() {
                "Path" => e.path = v.to_string(),
                "Folder" => e.is_dir = v.trim() == "+",
                "Size" => e.size = v.trim().parse().unwrap_or(0),
                "Modified" => {
                    let m = v.trim();
                    if !m.is_empty() {
                        e.modified = Some(m.chars().take(19).collect())
                    }
                }
                "Attributes" if v.trim_start().starts_with('D') => e.is_dir = true,
                _ => {}
            }
        }
        if !e.path.is_empty() {
            out.push(e);
        }
    }
    out
}

fn parse_unzip(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim_start().starts_with("---------") {
            if inside {
                break;
            }
            inside = true;
            continue;
        }
        if !inside {
            continue;
        }
        let mut rest = line.trim_start();
        let mut fields = Vec::new();
        for _ in 0..3 {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            fields.push(&rest[..end]);
            rest = rest[end..].trim_start();
        }
        if fields.len() < 3 || rest.is_empty() {
            continue;
        }
        let Ok(size) = fields[0].parse::<u64>() else {
            continue;
        };
        out.push(ArchiveEntry {
            path: rest.to_string(),
            is_dir: rest.ends_with('/'),
            size,
            modified: Some(format!("{} {}", fields[1], fields[2])),
        });
    }
    out
}

fn parse_tar(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim_start();
        let mut fields = Vec::new();
        for _ in 0..5 {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            fields.push(&rest[..end]);
            rest = rest[end..].trim_start();
        }
        if fields.len() < 5 || rest.is_empty() {
            continue;
        }
        let perms = fields[0];
        let Ok(size) = fields[2].parse::<u64>() else {
            continue;
        };
        let mut name = rest.to_string();
        if perms.starts_with('l') || perms.starts_with('h') {
            if let Some(i) = name.find(" -> ").or_else(|| name.find(" link to ")) {
                name.truncate(i);
            }
        }
        out.push(ArchiveEntry {
            is_dir: perms.starts_with('d') || name.ends_with('/'),
            path: name,
            size,
            modified: Some(format!("{} {}", fields[3], fields[4])),
        });
    }
    out
}

fn parse_unrar(text: &str) -> Vec<ArchiveEntry> {
    let mut out: Vec<ArchiveEntry> = Vec::new();
    let mut cur: Option<ArchiveEntry> = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Name" => {
                if let Some(e) = cur.take() {
                    out.push(e);
                }
                cur = Some(ArchiveEntry {
                    path: v.to_string(),
                    is_dir: false,
                    size: 0,
                    modified: None,
                });
            }
            "Type" => {
                if let Some(e) = &mut cur {
                    e.is_dir = v.eq_ignore_ascii_case("directory");
                }
            }
            "Size" => {
                if let Some(e) = &mut cur {
                    e.size = v.parse().unwrap_or(0);
                }
            }
            "Modified" | "mtime" => {
                if let Some(e) = &mut cur {
                    e.modified = Some(v.chars().take(19).collect());
                }
            }
            _ => {}
        }
    }
    if let Some(e) = cur {
        out.push(e);
    }
    out
}

/// The files and folders directly inside `folder` (a path inside the
/// archive, `""` for the top). Folders the archive only implies, by having
/// files inside them, are listed too, with the size of everything in them.
pub fn children(entries: &[ArchiveEntry], folder: &str) -> Vec<ArchiveEntry> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{}/", folder.trim_end_matches('/'))
    };
    let mut out: Vec<ArchiveEntry> = Vec::new();
    let mut index = std::collections::HashMap::<String, usize>::new();
    for e in entries {
        let Some(rest) = e.path.strip_prefix(&prefix) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let (head, deeper) = match rest.split_once('/') {
            Some((h, _)) => (h, true),
            None => (rest, false),
        };
        let path = format!("{prefix}{head}");
        let is_dir = deeper || e.is_dir;
        match index.get(&path) {
            Some(&i) => {
                let item = &mut out[i];
                if deeper {
                    item.size += e.size;
                    item.is_dir = true;
                } else if !e.is_dir {
                    item.size = e.size;
                }
                if item.modified.is_none() {
                    item.modified = e.modified.clone();
                }
            }
            None => {
                index.insert(path.clone(), out.len());
                out.push(ArchiveEntry {
                    path,
                    is_dir,
                    size: e.size,
                    modified: e.modified.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name().to_lowercase().cmp(&b.name().to_lowercase()))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_formats() {
        assert_eq!(Format::detect("a.ZIP"), Some(Format::Zip));
        assert_eq!(Format::detect("site.tar.gz"), Some(Format::TarGz));
        assert_eq!(Format::detect("x.tgz"), Some(Format::TarGz));
        assert_eq!(Format::detect("movie.rar"), Some(Format::Rar));
        assert_eq!(Format::detect("log.txt.gz"), Some(Format::Gz));
        assert_eq!(Format::detect("notes.txt"), None);
        assert_eq!(Format::TarGz.stem("site.tar.gz"), "site");
        assert_eq!(Format::Gz.stem("log.txt.gz"), "log.txt");
        assert_eq!(Format::Zip.stem("Photos.Zip"), "Photos");
    }

    #[test]
    fn reads_unzip() {
        let t = "Archive:  site.zip\n  Length      Date    Time    Name\n---------  ---------- -----   ----\n        0  2026-12-24 07:00   site/\n       12  2026-12-24 07:00   site/index.html\n     2048  2026-12-24 07:01   site/my photo.jpg\n---------                     -------\n     2060                     3 files\n";
        let v = parse_listing(Listing::Unzip, t);
        assert_eq!(v.len(), 3);
        assert!(v[0].is_dir);
        assert_eq!(v[0].path, "site");
        assert_eq!(v[2].path, "site/my photo.jpg");
        assert_eq!(v[2].size, 2048);
    }

    #[test]
    fn reads_tar() {
        let t = "drwxr-xr-x dev/dev         0 2026-12-24 07:00 site/\n-rw-r--r-- dev/dev        12 2026-12-24 07:00 site/index.html\nlrwxrwxrwx dev/dev         0 2026-12-24 07:00 site/latest -> index.html\n";
        let v = parse_listing(Listing::Tar, t);
        assert_eq!(v.len(), 3);
        assert!(v[0].is_dir);
        assert_eq!(v[1].size, 12);
        assert_eq!(v[2].path, "site/latest");
    }

    #[test]
    fn reads_7z() {
        let t = "Path = docs\nFolder = +\nSize = 0\nModified = 2026-12-24 07:00:00.0000000\n\nPath = docs/a.txt\nFolder = -\nSize = 5\nModified = 2026-12-24 07:00:01.0000000\n\n";
        let v = parse_listing(Listing::SevenSlt, t);
        assert_eq!(v.len(), 2);
        assert!(v[0].is_dir);
        assert_eq!(v[1].modified.as_deref(), Some("2026-12-24 07:00:01"));
    }

    #[test]
    fn reads_unrar() {
        let t = "Archive: a.rar\nDetails: RAR 5\n\n        Name: music/song.mp3\n        Type: File\n        Size: 3000\n    Modified: 2026-12-24 07:00:00,000\n\n        Name: music\n        Type: Directory\n        Size: 0\n";
        let v = parse_listing(Listing::UnrarTechnical, t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].size, 3000);
        assert!(v[1].is_dir);
    }

    #[test]
    fn lists_children_with_implied_folders() {
        let v = vec![
            ArchiveEntry {
                path: "a/b/c.txt".into(),
                is_dir: false,
                size: 5,
                modified: None,
            },
            ArchiveEntry {
                path: "a/d.txt".into(),
                is_dir: false,
                size: 7,
                modified: None,
            },
            ArchiveEntry {
                path: "top.txt".into(),
                is_dir: false,
                size: 1,
                modified: None,
            },
        ];
        let top = children(&v, "");
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].path, "a");
        assert!(top[0].is_dir);
        assert_eq!(top[0].size, 12);
        let inner = children(&v, "a");
        assert_eq!(inner[0].path, "a/b");
        assert_eq!(inner[1].path, "a/d.txt");
    }

    #[test]
    fn builds_commands() {
        let t = parse_tools("zip\nunzip\ntar\ngzip\n");
        let c = t
            .extract_command(Format::Zip, "/srv/a.zip", "/srv/a", &[])
            .unwrap();
        assert_eq!(c, "unzip -o -qq /srv/a.zip -d /srv/a");
        let c = t
            .extract_command(
                Format::TarGz,
                "/srv/s.tgz",
                "/home/dev",
                &[("site/index.html".into(), false)],
            )
            .unwrap();
        assert!(c.contains("tar -xf /srv/s.tgz -C /home/dev/.fenestra-extract site/index.html"));
        assert!(c.contains("mv /home/dev/.fenestra-extract/site/index.html /home/dev/index.html"));
        assert_eq!(
            t.extract_command(Format::SevenZip, "/a.7z", "/", &[]),
            Err(SEVEN)
        );
        let c = t
            .compress_command(Format::Zip, "/srv", &["a b".into()], "/srv/a b.zip")
            .unwrap();
        assert_eq!(c, "cd /srv && zip -r -q -y '/srv/a b.zip' -- 'a b'");
        assert!(t
            .compress_command(Format::TarXz, "/srv", &["x".into()], "/srv/x.tar.xz")
            .is_err());
    }
}
