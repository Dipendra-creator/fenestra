//! The web apps and admin panels that live on a server.
//!
//! Fenestra finds them itself rather than asking for names: it reads which
//! ports are listening, nginx's sites, a Cloudflare Tunnel's routes and
//! Docker's published ports, then asks each one for its page title. It reads
//! configuration only: never a tunnel's credentials file, and never a
//! password from anywhere.
//!
//! Each app opens in the page viewer (see [`crate::stream`]) at the address
//! the person would use in a browser, so links, sign-ins and redirects work
//! as they expect. An app with no public address opens at its local port.

use std::collections::{BTreeMap, BTreeSet};

use crate::quote::sh_quote;

/// Where Fenestra found an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Nginx,
    Tunnel,
    Docker,
    Port,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Nginx => "nginx",
            Source::Tunnel => "Cloudflare Tunnel",
            Source::Docker => "Docker",
            Source::Port => "Open port",
        }
    }
}

/// One app, ready to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebApp {
    /// Stays the same between visits, for remembering the last page.
    pub id: String,
    pub name: String,
    /// The address shown under the name.
    pub detail: String,
    /// What the page viewer opens.
    pub url: String,
    /// The address on the internet, for opening in the person's own browser.
    pub public: Option<String>,
    /// The address on the server, for reaching it over SSH when it has no
    /// public one.
    pub local: Option<(String, u16)>,
    pub source: Source,
    /// Looks like a control panel or an admin page.
    pub panel: bool,
}

/// What the first command found, before any page was asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub ports: BTreeSet<u16>,
    pub sites: Vec<Site>,
    pub routes: Vec<Route>,
    pub containers: Vec<Container>,
    /// The port of an aaPanel install, if it says.
    pub hosting_panel: Option<u16>,
    pub ssh_port: Option<u16>,
}

/// One nginx `server` block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Site {
    pub names: Vec<String>,
    pub port: u16,
    pub ssl: bool,
    /// Where `location /` sends requests, when it's a local service.
    pub proxy: Option<(String, u16)>,
    /// Other locations worth listing, such as `/phpmyadmin/`.
    pub extras: Vec<(String, Option<(String, u16)>)>,
}

/// One Cloudflare Tunnel route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub hostname: String,
    pub service: Option<(String, u16)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    pub image: String,
    pub ports: Vec<u16>,
}

/// What a page answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub https: bool,
    pub code: u16,
    pub title: String,
}

/// The first command: listening ports, nginx and tunnel configuration,
/// Docker's ports. Prints sections that start with `#`.
pub fn discover_command() -> String {
    r###"echo '#ssh'; echo "${SSH_CONNECTION##* }"
echo '#ports'; cat /proc/net/tcp /proc/net/tcp6 2>/dev/null | awk '$4 == "0A" { print $2 }'
echo '#nginx'
for f in /etc/nginx/nginx.conf /etc/nginx/sites-enabled/* /etc/nginx/conf.d/*.conf /www/server/panel/vhost/nginx/*.conf; do
  [ -f "$f" ] && [ -r "$f" ] && { echo "##file"; head -c 200000 "$f"; echo; }
done
echo '#tunnel'
for f in /etc/cloudflared/config.yml /etc/cloudflared/config.yaml "$HOME/.cloudflared/config.yml" "$HOME/.cloudflared/config.yaml"; do
  [ -r "$f" ] && { echo "##file"; head -c 100000 "$f"; echo; }
done
echo '#docker'; docker ps --format '{{.Names}}	{{.Image}}	{{.Ports}}' 2>/dev/null
echo '#panel'; [ -d /www/server/panel ] && { cat /www/server/panel/data/port.pl 2>/dev/null || echo 0; }
echo '#end'"###
        .to_string()
}

pub fn parse_found(out: &str) -> Found {
    let mut found = Found::default();
    let mut section = "";
    let mut files: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut current = String::new();
    let flush = |files: &mut BTreeMap<&str, Vec<String>>, section: &str, current: &mut String| {
        if !current.is_empty() {
            let key = match section {
                "nginx" => "nginx",
                _ => "tunnel",
            };
            files.entry(key).or_default().push(std::mem::take(current));
        }
    };
    for line in out.lines() {
        if let Some(name) = line.strip_prefix('#').filter(|n| {
            matches!(
                *n,
                "ssh" | "ports" | "nginx" | "tunnel" | "docker" | "panel" | "end"
            )
        }) {
            if matches!(section, "nginx" | "tunnel") {
                flush(&mut files, section, &mut current);
            }
            section = name;
            continue;
        }
        match section {
            "ssh" => found.ssh_port = line.trim().parse().ok(),
            "ports" => {
                if let Some(port) = line
                    .rsplit(':')
                    .next()
                    .and_then(|h| u16::from_str_radix(h.trim(), 16).ok())
                {
                    if port > 0 {
                        found.ports.insert(port);
                    }
                }
            }
            "nginx" | "tunnel" => {
                if line == "##file" {
                    flush(&mut files, section, &mut current);
                } else {
                    current.push_str(line);
                    current.push('\n');
                }
            }
            "docker" => {
                let mut parts = line.split('\t');
                if let (Some(name), Some(image)) = (parts.next(), parts.next()) {
                    let ports = parse_docker_ports(parts.next().unwrap_or(""));
                    if !name.is_empty() {
                        found.containers.push(Container {
                            name: name.to_string(),
                            image: image.to_string(),
                            ports,
                        });
                    }
                }
            }
            "panel" => {
                found.hosting_panel = line.trim().parse().ok().or(Some(0));
            }
            _ => {}
        }
    }
    for text in files.get("nginx").into_iter().flatten() {
        found.sites.extend(parse_nginx(text));
    }
    for text in files.get("tunnel").into_iter().flatten() {
        found.routes.extend(parse_tunnel(text));
    }
    found
}

/// `0.0.0.0:8080->80/tcp, :::8080->80/tcp` → [8080].
fn parse_docker_ports(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s
        .split(',')
        .filter_map(|p| {
            let (host, _) = p.split_once("->")?;
            host.rsplit(':').next()?.trim().parse().ok()
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

/// `http://127.0.0.1:8080/x` → ("127.0.0.1", 8080). Only addresses on the
/// server itself count.
fn local_target(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let host_port = rest.split(['/', '?']).next()?;
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || host_port.starts_with('[') => {
            (h.to_string(), p.parse().ok()?)
        }
        _ => (
            host_port.to_string(),
            if scheme == "https" { 443 } else { 80 },
        ),
    };
    let host = host.trim_matches(['[', ']']).to_string();
    let local = matches!(
        host.as_str(),
        "127.0.0.1" | "localhost" | "0.0.0.0" | "::1" | "::"
    );
    local.then(|| ("127.0.0.1".to_string(), port))
}

/// Strips comments and splits into words, keeping `{`, `}` and `;` apart.
fn nginx_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = match line.find('#') {
            Some(i) => &line[..i],
            None => line,
        };
        let mut word = String::new();
        let mut quote: Option<char> = None;
        for c in line.chars() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), c) => word.push(c),
                (None, '"' | '\'') => quote = Some(c),
                (None, '{' | '}' | ';') => {
                    if !word.is_empty() {
                        out.push(std::mem::take(&mut word));
                    }
                    out.push(c.to_string());
                }
                (None, c) if c.is_whitespace() => {
                    if !word.is_empty() {
                        out.push(std::mem::take(&mut word));
                    }
                }
                (None, c) => word.push(c),
            }
        }
        if !word.is_empty() {
            out.push(word);
        }
    }
    out
}

/// The `server` blocks of an nginx file.
pub fn parse_nginx(text: &str) -> Vec<Site> {
    let tokens = nginx_tokens(text);
    let mut sites = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i] == "server" && tokens.get(i + 1).map(String::as_str) == Some("{") {
            let (site, end) = parse_server(&tokens, i + 2);
            if let Some(site) = site {
                sites.push(site);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    sites
}

fn parse_server(t: &[String], mut i: usize) -> (Option<Site>, usize) {
    let mut site = Site::default();
    let mut port = None;
    // (path, proxy)
    let mut locations: Vec<(String, Option<(String, u16)>)> = Vec::new();
    while i < t.len() {
        match t[i].as_str() {
            "}" => {
                i += 1;
                break;
            }
            "listen" => {
                let mut j = i + 1;
                while j < t.len() && t[j] != ";" {
                    let w = &t[j];
                    if w == "ssl" || w == "quic" {
                        site.ssl = true;
                    } else if port.is_none() {
                        let p = w.rsplit(':').next().unwrap_or(w);
                        if let Ok(p) = p.parse::<u16>() {
                            port = Some(p);
                        }
                    }
                    j += 1;
                }
                i = j + 1;
            }
            "server_name" => {
                let mut j = i + 1;
                while j < t.len() && t[j] != ";" {
                    let n = t[j].to_lowercase();
                    let usable = n != "_"
                        && n != "localhost"
                        && !n.starts_with('~')
                        && !n.contains('*')
                        && !n.starts_with('$')
                        && n.contains('.')
                        && n.parse::<std::net::IpAddr>().is_err();
                    if usable && !site.names.contains(&n) {
                        site.names.push(n);
                    }
                    j += 1;
                }
                i = j + 1;
            }
            "location" => {
                // location [modifier] path {
                let mut j = i + 1;
                let mut path = String::new();
                while j < t.len() && t[j] != "{" {
                    path = t[j].clone();
                    j += 1;
                }
                let mut depth = 0;
                let mut proxy = None;
                j += 1;
                while j < t.len() {
                    match t[j].as_str() {
                        "{" => depth += 1,
                        "}" if depth == 0 => break,
                        "}" => depth -= 1,
                        "proxy_pass" if depth == 0 => {
                            proxy = t.get(j + 1).and_then(|u| local_target(u));
                        }
                        _ => {}
                    }
                    j += 1;
                }
                locations.push((path, proxy));
                i = j + 1;
            }
            "{" => {
                // Some other block (if, limit_except): skip it.
                let mut depth = 1;
                i += 1;
                while i < t.len() && depth > 0 {
                    match t[i].as_str() {
                        "{" => depth += 1,
                        "}" => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    site.port = port.unwrap_or(if site.ssl { 443 } else { 80 });
    if site.port == 443 {
        site.ssl = true;
    }
    for (path, proxy) in locations {
        if path == "/" {
            site.proxy = proxy;
        } else if is_panel_text(&path) && !path.starts_with('~') && path.starts_with('/') {
            site.extras.push((path, proxy));
        }
    }
    (Some(site), i)
}

/// The `ingress` routes of a cloudflared config.
pub fn parse_tunnel(text: &str) -> Vec<Route> {
    let mut routes = Vec::new();
    let mut host: Option<String> = None;
    let mut service: Option<String> = None;
    let mut push = |host: &mut Option<String>, service: &mut Option<String>| {
        if let Some(h) = host.take() {
            routes.push(Route {
                hostname: h,
                service: service.take().and_then(|s| local_target(&s)),
            });
        }
        *service = None;
    };
    for line in text.lines() {
        let l = line.trim();
        let l = l.strip_prefix("- ").unwrap_or(l).trim();
        let value = |key: &str| {
            l.strip_prefix(key)
                .map(|v| v.trim().trim_matches(['"', '\'']).to_string())
        };
        if let Some(h) = value("hostname:") {
            if line.trim_start().starts_with("- ") {
                push(&mut host, &mut service);
            }
            if !h.contains('*') && h.contains('.') {
                host = Some(h.to_lowercase());
            }
        } else if let Some(s) = value("service:") {
            if line.trim_start().starts_with("- ") {
                push(&mut host, &mut service);
            }
            service = Some(s);
        }
    }
    push(&mut host, &mut service);
    routes
}

/// Words that usually mean an admin page or control panel.
fn is_panel_text(s: &str) -> bool {
    const WORDS: [&str; 22] = [
        "admin",
        "panel",
        "dashboard",
        "phpmyadmin",
        "adminer",
        "pgadmin",
        "portainer",
        "grafana",
        "webmin",
        "cockpit",
        "aapanel",
        "cpanel",
        "plesk",
        "login",
        "sign in",
        "console",
        "manage",
        "control",
        "monitor",
        "kibana",
        "uptime",
        "netdata",
    ];
    let s = s.to_lowercase();
    WORDS.iter().any(|w| s.contains(w))
}

/// Ports that panels use by default.
fn is_panel_port(p: u16) -> bool {
    matches!(
        p,
        7800 | 8888 | 888 | 10000 | 9090 | 9443 | 2083 | 2087 | 8443 | 19999
    )
}

/// What the second command asks for: an id and an address, read on the
/// server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// A local port, over http then https.
    Port(u16),
    /// A site's name, reached on this server's own nginx.
    Site { name: String, port: u16, ssl: bool },
}

impl Ask {
    fn key(&self) -> String {
        match self {
            Ask::Port(p) => format!("port:{p}"),
            Ask::Site { name, .. } => format!("site:{name}"),
        }
    }
}

/// Everything worth asking for its title.
pub fn asks(found: &Found) -> Vec<Ask> {
    let mut v = Vec::new();
    for p in &found.ports {
        if Some(*p) != found.ssh_port && *p != 22 {
            v.push(Ask::Port(*p));
        }
    }
    let mut seen = BTreeSet::new();
    for s in &found.sites {
        if let Some(n) = s.names.first() {
            if seen.insert(n.clone()) {
                v.push(Ask::Site {
                    name: n.clone(),
                    port: s.port,
                    ssl: s.ssl,
                });
            }
        }
    }
    v
}

/// The second command: one line per ask, `key<TAB>scheme<TAB>code<TAB>title`.
/// Pages are fetched on the server itself, so nothing goes out to the
/// internet; sites are reached through the server's own nginx.
pub fn probe_command(asks: &[Ask]) -> String {
    let mut s = String::from(
        r#"T=$(mktemp); trap 'rm -f "$T"' EXIT
title() { grep -io '<title[^>]*>[^<]*' "$T" 2>/dev/null | head -n1 | sed 's/<[^>]*>//' | tr -d '\t\r\n' | head -c 120; }
probe() { k=$1; order=$2; shift 2
  for scheme in $order; do
    : > "$T"
    c=$(curl -sk -m 3 --max-filesize 2000000 -o "$T" -w '%{http_code}' "$@" "$scheme://$URL" 2>/dev/null)
    [ "$c" != "000" ] && [ -n "$c" ] && { printf '%s\t%s\t%s\t%s\n' "$k" "$scheme" "$c" "$(title)"; return; }
  done
  printf '%s\t-\t0\t\n' "$k"
}
command -v curl >/dev/null || { echo nocurl; exit 0; }
"#,
    );
    for a in asks {
        match a {
            Ask::Port(p) => {
                // https first: a plain request to a TLS port fails fast,
                // while some TLS ports answer plain requests with an error.
                s.push_str(&format!(
                    "URL=127.0.0.1:{p}/ probe {} 'https http'\n",
                    sh_quote(&a.key())
                ));
            }
            Ask::Site { name, port, ssl } => {
                let n = sh_quote(name);
                let resolve = sh_quote(&format!("{name}:{port}:127.0.0.1"));
                let order = if *ssl { "'https http'" } else { "'http https'" };
                s.push_str(&format!(
                    "URL={n}:{port}/ probe {} {order} --resolve {resolve}\n",
                    sh_quote(&a.key())
                ));
            }
        }
    }
    s
}

pub fn parse_answers(out: &str) -> BTreeMap<String, Answer> {
    out.lines()
        .filter_map(|l| {
            let mut p = l.splitn(4, '\t');
            let key = p.next()?.to_string();
            let scheme = p.next()?;
            let code: u16 = p.next()?.trim().parse().ok()?;
            let title = clean_title(p.next().unwrap_or(""));
            (code > 0).then(|| {
                (
                    key,
                    Answer {
                        https: scheme == "https",
                        code,
                        title,
                    },
                )
            })
        })
        .collect()
}

fn clean_title(t: &str) -> String {
    let t: String = t.chars().filter(|c| !c.is_control()).collect();
    let t = t
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A title that says nothing about the app.
fn generic(title: &str) -> bool {
    let t = title.to_lowercase();
    t.is_empty()
        || t.starts_with("welcome to nginx")
        || t.starts_with("apache2 ")
        || t.contains("not found")
        || t.starts_with("40")
        || t.starts_with("50")
        || t == "index of /"
        || t == "document"
        || t == "redirecting..."
}

fn site_url(name: &str, port: u16, https: bool) -> String {
    let scheme = if https { "https" } else { "http" };
    let default = if https { 443 } else { 80 };
    if port == default {
        format!("{scheme}://{name}/")
    } else {
        format!("{scheme}://{name}:{port}/")
    }
}

/// Puts what was found and what the pages said together into one list:
/// admin panels first, then the rest, each by name.
pub fn build(found: &Found, answers: &BTreeMap<String, Answer>) -> Vec<WebApp> {
    let mut apps: Vec<WebApp> = Vec::new();
    let mut used_ports = BTreeSet::new();
    if let Some(p) = found.ssh_port {
        used_ports.insert(p);
    }
    used_ports.insert(22);
    let mut names = BTreeSet::new();

    // Sites by name: nginx first, then tunnel routes that nginx doesn't know.
    let mut https_names: BTreeSet<&str> = BTreeSet::new();
    for s in &found.sites {
        if s.ssl {
            for n in &s.names {
                https_names.insert(n);
            }
        }
    }
    for s in &found.sites {
        let Some(name) = s.names.first() else {
            continue;
        };
        if let Some((_, p)) = &s.proxy {
            used_ports.insert(*p);
        }
        if !names.insert(name.clone()) {
            continue;
        }
        // The same name can have several blocks: a redirect on port 80 and
        // the real site on 443.
        let proxy = found
            .sites
            .iter()
            .filter(|x| x.names.contains(name))
            .find_map(|x| x.proxy.clone());
        let answer = answers.get(&format!("site:{name}"));
        // A site with an https block opens over https on its usual port.
        let (port, https) = if https_names.contains(name.as_str()) {
            (
                found
                    .sites
                    .iter()
                    .find(|x| x.ssl && x.names.contains(name))
                    .map_or(443, |x| x.port),
                true,
            )
        } else {
            (s.port, answer.is_some_and(|a| a.https))
        };
        let url = site_url(name, port, https);
        // A site that only redirects says nothing itself; the app behind it
        // usually does.
        let title = answer
            .map(|a| a.title.clone())
            .filter(|t| !generic(t))
            .or_else(|| {
                let (_, p) = proxy.as_ref()?;
                answers.get(&format!("port:{p}")).map(|a| a.title.clone())
            })
            .unwrap_or_default();
        apps.push(WebApp {
            id: format!("site:{name}"),
            name: if generic(&title) {
                name.clone()
            } else {
                title.clone()
            },
            detail: name.clone(),
            url: url.clone(),
            public: Some(url),
            local: proxy,
            source: Source::Nginx,
            panel: is_panel_text(name) || (!generic(&title) && is_panel_text(&title)),
        });
    }
    for r in &found.routes {
        if let Some((_, p)) = &r.service {
            used_ports.insert(*p);
        }
        if !names.insert(r.hostname.clone()) {
            continue;
        }
        let port_title = r
            .service
            .as_ref()
            .and_then(|(_, p)| answers.get(&format!("port:{p}")))
            .map(|a| a.title.clone())
            .unwrap_or_default();
        let url = format!("https://{}/", r.hostname);
        let quiet = r
            .service
            .as_ref()
            .is_some_and(|(_, p)| !answers.contains_key(&format!("port:{p}")));
        apps.push(WebApp {
            id: format!("site:{}", r.hostname),
            name: if generic(&port_title) {
                r.hostname.clone()
            } else {
                port_title.clone()
            },
            detail: if quiet {
                format!("{} · not answering", r.hostname)
            } else {
                r.hostname.clone()
            },
            url: url.clone(),
            public: Some(url),
            local: r.service.clone(),
            source: Source::Tunnel,
            panel: is_panel_text(&r.hostname) || is_panel_text(&port_title),
        });
    }
    // Admin pages inside a site, such as /phpmyadmin/.
    for s in &found.sites {
        for (path, proxy) in &s.extras {
            if let Some((_, p)) = proxy {
                used_ports.insert(*p);
            }
            let base = match s.names.first() {
                Some(n) => {
                    let https = https_names.contains(n.as_str());
                    site_url(n, if https { 443 } else { s.port }, https)
                }
                None => site_url("127.0.0.1", s.port, s.ssl),
            };
            let url = format!("{}{}", base.trim_end_matches('/'), path);
            let id = format!("path:{url}");
            if apps.iter().any(|a| a.id == id) {
                continue;
            }
            let label = path.trim_matches('/').replace(['/', '-', '_'], " ");
            apps.push(WebApp {
                id,
                name: known_name(&label).unwrap_or_else(|| title_case(&label)),
                detail: url
                    .trim_start_matches("http://")
                    .trim_start_matches("https://")
                    .to_string(),
                public: s.names.first().map(|_| url.clone()),
                local: if s.names.is_empty() {
                    Some(("127.0.0.1".into(), s.port))
                } else {
                    proxy.clone()
                },
                url,
                source: Source::Nginx,
                panel: true,
            });
        }
    }
    // Unnamed nginx sites are reached by their port below.
    // Docker containers by their published ports.
    let mut container_of: BTreeMap<u16, &Container> = BTreeMap::new();
    for c in &found.containers {
        for p in &c.ports {
            container_of.insert(*p, c);
        }
    }
    // Every other port that answers like a web server.
    for p in &found.ports {
        if used_ports.contains(p) {
            continue;
        }
        let Some(answer) = answers.get(&format!("port:{p}")) else {
            continue;
        };
        let container = container_of.get(p);
        let hosting = found.hosting_panel.is_some_and(|hp| hp == *p);
        // A web server's own welcome or error page isn't an app.
        if generic(&answer.title) && container.is_none() && !hosting && !is_panel_port(*p) {
            continue;
        }
        let scheme = if answer.https { "https" } else { "http" };
        let url = format!("{scheme}://127.0.0.1:{p}/");
        let name = if hosting {
            "aaPanel".to_string()
        } else if !generic(&answer.title) {
            answer.title.clone()
        } else if let Some(c) = container {
            title_case(&c.name.replace(['-', '_'], " "))
        } else {
            format!("Port {p}")
        };
        apps.push(WebApp {
            id: format!("port:{p}"),
            name,
            detail: match container {
                Some(c) => format!("Port {p} · {}", c.name),
                None => format!("Port {p}"),
            },
            url,
            public: None,
            local: Some(("127.0.0.1".into(), *p)),
            source: if container.is_some() {
                Source::Docker
            } else {
                Source::Port
            },
            panel: hosting
                || is_panel_port(*p)
                || is_panel_text(&answer.title)
                || container.is_some_and(|c| is_panel_text(&c.name) || is_panel_text(&c.image)),
        });
    }
    apps.sort_by(|a, b| {
        b.panel
            .cmp(&a.panel)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    apps
}

/// How well-known tools spell their own names.
fn known_name(s: &str) -> Option<String> {
    let t = s.to_lowercase();
    let name = match t.trim() {
        "phpmyadmin" => "phpMyAdmin",
        "adminer" => "Adminer",
        "pgadmin" | "pgadmin4" => "pgAdmin",
        "wp admin" => "WordPress admin",
        "admin" => "Admin",
        _ => return None,
    };
    Some(name.to_string())
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// True when an address may be kept as the last page of an app: the same
/// site, so a remembered page can't send the viewer somewhere else.
pub fn same_site(a: &str, b: &str) -> bool {
    fn origin(u: &str) -> Option<String> {
        let (scheme, rest) = u.split_once("://")?;
        let host = rest.split(['/', '?', '#']).next()?;
        Some(format!(
            "{}://{}",
            scheme.to_lowercase(),
            host.to_lowercase()
        ))
    }
    matches!((origin(a), origin(b)), (Some(x), Some(y)) if x == y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NGINX: &str = r#"
# A comment with server { braces }
server {
    listen 80;
    listen [::]:80;
    server_name watch.example.test;
    return 301 https://$host$request_uri;
}
server {
    listen 443 ssl http2;
    server_name watch.example.test;
    location / { proxy_pass http://127.0.0.1:8095; proxy_set_header Host $host; }
    location ~ \.php$ { include fastcgi.conf; }
}
server {
    listen 80 default_server;
    server_name _;
    root /var/www/html;
    location /phpmyadmin/ { proxy_pass http://127.0.0.1:8091/; }
    location / { try_files $uri $uri/ =404; }
    if ($host = x) { return 404; }
}
server {
    listen 8080;
    server_name "panel.example.test" www.panel.example.test 10.0.0.1;
    location / { proxy_pass http://localhost:8090; }
    location /static/ { root /srv; }
}
"#;

    #[test]
    fn reads_nginx() {
        let s = parse_nginx(NGINX);
        assert_eq!(s.len(), 4);
        assert_eq!(s[0].names, vec!["watch.example.test"]);
        assert!(!s[0].ssl && s[0].port == 80);
        assert!(s[1].ssl && s[1].port == 443);
        assert_eq!(s[1].proxy, Some(("127.0.0.1".into(), 8095)));
        assert!(s[2].names.is_empty());
        assert_eq!(
            s[2].extras,
            vec![("/phpmyadmin/".into(), Some(("127.0.0.1".into(), 8091)))]
        );
        assert_eq!(
            s[3].names,
            vec!["panel.example.test", "www.panel.example.test"]
        );
        assert_eq!(s[3].port, 8080);
        assert_eq!(s[3].proxy, Some(("127.0.0.1".into(), 8090)));
        assert!(s[3].extras.is_empty());
    }

    #[test]
    fn reads_tunnel_routes() {
        let r = parse_tunnel(
            "tunnel: abc\ncredentials-file: /etc/cloudflared/abc.json\ningress:\n  - hostname: tunnel.example.test\n    service: http://localhost:8095\n  - service: http://127.0.0.1:9000\n    hostname: \"api.example.test\"\n  - hostname: '*.example.test'\n    service: http://10.0.0.5:80\n  - service: http_status:404\n",
        );
        assert_eq!(
            r,
            vec![
                Route {
                    hostname: "tunnel.example.test".into(),
                    service: Some(("127.0.0.1".into(), 8095))
                },
                Route {
                    hostname: "api.example.test".into(),
                    service: Some(("127.0.0.1".into(), 9000))
                },
            ]
        );
    }

    #[test]
    fn puts_it_all_together() {
        let out = format!(
            "#ssh\n2222\n#ports\n0100007F:1F9F\n0100007F:1F9A\n00000000:0050\n0100007F:1E78\n00000000:08AE\n00000000000000000000000000000000:2328\n#nginx\n##file\n{NGINX}\n#tunnel\n##file\ningress:\n  - hostname: tunnel.example.test\n    service: http://localhost:8095\n#docker\nadminer\tadminer:latest\t0.0.0.0:9000->8080/tcp, :::9000->8080/tcp\n#panel\n7800\n#end\n"
        );
        let found = parse_found(&out);
        assert_eq!(found.ssh_port, Some(2222));
        assert_eq!(
            found.ports.iter().copied().collect::<Vec<_>>(),
            vec![80, 2222, 7800, 8090, 8095, 9000]
        );
        assert_eq!(found.hosting_panel, Some(7800));
        assert_eq!(found.containers[0].ports, vec![9000]);
        let asks = asks(&found);
        assert!(asks.contains(&Ask::Port(7800)));
        assert!(!asks.contains(&Ask::Port(2222)));
        assert!(asks.contains(&Ask::Site {
            name: "watch.example.test".into(),
            port: 80,
            ssl: false
        }));
        let script = probe_command(&asks);
        assert!(script.contains("'http https' --resolve watch.example.test:80:127.0.0.1"));
        let answers = parse_answers(
            "port:80\thttp\t200\tWelcome to nginx!\nport:7800\thttps\t404\t404 Not Found\nport:8090\thttp\t200\tServer Admin\nport:8095\thttp\t200\tMedia Watch\nport:9000\thttp\t200\tLogin - Adminer\nsite:watch.example.test\thttp\t301\t\nsite:panel.example.test\thttp\t200\tServer Admin\n",
        );
        let apps = build(&found, &answers);
        let names: Vec<_> = apps.iter().map(|a| (a.name.as_str(), a.panel)).collect();
        assert_eq!(
            names,
            vec![
                ("aaPanel", true),
                ("Login - Adminer", true),
                ("phpMyAdmin", true),
                ("Server Admin", true),
                ("Media Watch", false),
                ("Media Watch", false),
            ],
            "{apps:#?}"
        );
        let watch = apps
            .iter()
            .find(|a| a.id == "site:watch.example.test")
            .unwrap();
        assert_eq!(watch.url, "https://watch.example.test/");
        assert_eq!(watch.local, Some(("127.0.0.1".into(), 8095)));
        let panel = apps
            .iter()
            .find(|a| a.id == "site:panel.example.test")
            .unwrap();
        assert_eq!(panel.url, "http://panel.example.test:8080/");
        let aa = apps.iter().find(|a| a.id == "port:7800").unwrap();
        assert_eq!(aa.url, "https://127.0.0.1:7800/");
        assert_eq!(aa.public, None);
        let pma = apps.iter().find(|a| a.name == "phpMyAdmin").unwrap();
        assert_eq!(pma.url, "http://127.0.0.1/phpmyadmin/");
        assert!(
            apps.iter().all(|a| a.id != "port:80"),
            "nginx's welcome page isn't an app"
        );
        let adminer = apps.iter().find(|a| a.id == "port:9000").unwrap();
        assert_eq!(adminer.source, Source::Docker);
        assert_eq!(adminer.detail, "Port 9000 · adminer");
        // The tunnel route shares its name with nothing in nginx here, but
        // points at a port nginx already serves.
        assert!(apps.iter().all(|a| a.id != "port:8095"));
        assert!(apps.iter().any(|a| a.id == "site:tunnel.example.test"));
    }

    #[test]
    fn remembers_pages_only_on_the_same_site() {
        assert!(same_site("https://a.test/x", "https://A.test/y?z"));
        assert!(!same_site("https://a.test/", "https://b.test/"));
        assert!(!same_site("http://a.test/", "https://a.test/"));
        assert!(!same_site("javascript:alert(1)", "https://a.test/"));
    }
}
