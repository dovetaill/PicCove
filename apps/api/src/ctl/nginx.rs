use super::*;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
#[cfg(test)]
mod tests;

#[derive(Debug)]
struct Directive {
    words: Vec<String>,
    body: Option<Vec<Directive>>,
    file: PathBuf,
}

enum Token {
    Word(String),
    End,
    Open,
    Close,
}

fn parse(file: &Path, text: &str) -> Result<Vec<Directive>> {
    use Token::*;
    let mut tokens = Vec::new();
    let mut word = String::new();
    let (mut active, mut quote, mut variable) = (false, None, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let c = chars.next().context("Nginx 转义未结束")?;
            if !matches!(c, '\\' | '"' | '\'' | ' ' | ';' | '{' | '}' | '#') {
                word.push('\\');
            }
            word.push(c);
            active = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
            active = true;
        } else if c == '#' && !active {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
        } else if variable || (c == '{' && word.ends_with('$')) {
            word.push(c);
            variable = c != '}';
        } else if c.is_whitespace() || matches!(c, ';' | '{' | '}') {
            if active {
                tokens.push(Word(std::mem::take(&mut word)));
                active = false;
            }
            match c {
                ';' => tokens.push(End),
                '{' => tokens.push(Open),
                '}' => tokens.push(Close),
                _ => (),
            }
        } else {
            word.push(c);
            active = true;
        }
    }
    ensure!(
        quote.is_none() && !active,
        "Nginx 配置未结束：{}",
        file.display()
    );
    fn block(
        file: &Path,
        tokens: &mut impl Iterator<Item = Token>,
        nested: bool,
    ) -> Result<Vec<Directive>> {
        let mut result = Vec::new();
        let mut words = Vec::new();
        while let Some(token) = tokens.next() {
            match token {
                Word(value) => words.push(value),
                Close => {
                    ensure!(nested && words.is_empty(), "Nginx 块结束符异常");
                    return Ok(result);
                }
                End | Open => {
                    ensure!(!words.is_empty(), "Nginx 指令为空");
                    let body = if matches!(token, Open) {
                        Some(block(file, tokens, true)?)
                    } else {
                        None
                    };
                    result.push(Directive {
                        words: std::mem::take(&mut words),
                        body,
                        file: file.into(),
                    });
                }
            }
        }
        ensure!(!nested && words.is_empty(), "Nginx 块未闭合");
        Ok(result)
    }
    block(file, &mut tokens.into_iter(), false)
}

// Absolute include symlinks resolve inside the selected system tree, including sites-enabled links.
fn input_path(root: &Path, path: &Path, links: usize) -> Result<PathBuf> {
    let mut resolved = root.to_owned();
    for part in path.strip_prefix(root)?.components() {
        match part {
            Component::Normal(name) => resolved.push(name),
            Component::ParentDir => {
                if resolved != root {
                    resolved.pop();
                }
                continue;
            }
            _ => continue,
        }
        if fs::symlink_metadata(&resolved)?.is_symlink() {
            ensure!(links < 40, "Nginx include 软链循环：{}", path.display());
            let target = fs::read_link(&resolved)?;
            let path = if target.is_absolute() {
                root.join(target.strip_prefix("/")?)
            } else {
                resolved.parent().unwrap().join(target)
            };
            resolved = input_path(root, &path, links + 1)?;
        }
    }
    Ok(resolved)
}

fn expand(root: &Path, pattern: &Path) -> Result<Vec<PathBuf>> {
    if !pattern
        .as_os_str()
        .as_bytes()
        .iter()
        .any(|c| b"*?[".contains(c))
    {
        return Ok(vec![pattern.into()]);
    }
    let name = CString::new(
        pattern
            .file_name()
            .context("include 缺少文件名")?
            .as_bytes(),
    )?;
    let mut matches = Vec::new();
    for parent in expand(root, pattern.parent().context("include 缺少父目录")?)? {
        let real = match input_path(root, &parent, 0) {
            Ok(p) => p,
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                continue
            }
            Err(e) => return Err(e),
        };
        for entry in fs::read_dir(real)? {
            let entry = entry?;
            let file = CString::new(entry.file_name().as_bytes())?;
            if unsafe { libc::fnmatch(name.as_ptr(), file.as_ptr(), libc::FNM_PERIOD) } == 0 {
                matches.push(parent.join(entry.file_name()));
            }
        }
    }
    matches.sort();
    Ok(matches)
}

struct Config<'a> {
    sys_root: &'a Path,
    sites: Vec<PathBuf>,
    ancestors: BTreeSet<PathBuf>,
}

impl Config<'_> {
    fn load(&mut self, path: &Path, context: &str) -> Result<Vec<Directive>> {
        let real = input_path(self.sys_root, path, 0)
            .with_context(|| format!("读取 Nginx include {} 失败", path.display()))?;
        ensure!(
            self.ancestors.insert(real.clone()),
            "Nginx include 循环：{}",
            path.display()
        );
        let nodes = parse(path, &fs::read_to_string(&real)?)?;
        let result = self.includes(nodes, context)?;
        self.ancestors.remove(&real);
        Ok(result)
    }

    fn includes(&mut self, nodes: Vec<Directive>, context: &str) -> Result<Vec<Directive>> {
        let mut expanded = Vec::new();
        for mut node in nodes {
            let command = &node.words[0];
            if command == "include" {
                ensure!(
                    node.words.len() == 2 && node.body.is_none(),
                    "Nginx include 参数无效"
                );
                let pattern = Path::new(&node.words[1]);
                let path = if pattern.is_absolute() {
                    self.sys_root.join(pattern.strip_prefix("/")?)
                } else {
                    self.sys_root.join("etc/nginx").join(pattern)
                };
                if context == "http"
                    && path.file_name().is_some_and(|n| n == "*.conf" || n == "*")
                    && !path
                        .parent()
                        .unwrap()
                        .as_os_str()
                        .as_bytes()
                        .iter()
                        .any(|c| b"*?[".contains(c))
                {
                    self.sites.push(path.parent().unwrap().to_owned());
                }
                for child in expand(self.sys_root, &path)? {
                    expanded.extend(self.load(&child, context)?);
                }
            } else {
                if let Some(children) = node.body.take() {
                    node.body = Some(self.includes(children, command)?);
                }
                expanded.push(node);
            }
        }
        Ok(expanded)
    }
}

fn web_port(value: &str) -> bool {
    if value.starts_with("unix:") {
        return false;
    }
    let port = value
        .rsplit_once(':')
        .filter(|_| !value.ends_with(']'))
        .map(|(_, p)| p)
        .unwrap_or(value);
    match port.parse::<u16>() {
        Ok(n) => matches!(n, 80 | 443),
        Err(_) => true,
    } // A bare address defaults to port 80.
}

fn regex_matches(pattern: &str, domain: &str) -> Result<bool> {
    // Nginx uses PCRE. POSIX ERE covers ordinary host expressions and capture-all names.
    // Translate common PCRE groups; leave an actionable diagnostic for unsupported expressions.
    let mut p = pattern
        .replace("(?:", "(")
        .replace(r"\d", "[0-9]")
        .replace(r"\w", "[[:alnum:]_]");
    for prefix in ["(?<", "(?P<"] {
        while let Some(i) = p.find(prefix) {
            let last = p[i..]
                .find('>')
                .context("无法判断 Nginx 正则，建议使用 --origin")?;
            p.replace_range(i..=i + last, "(");
        }
    }
    ensure!(
        !p.contains("(?"),
        "无法判断 Nginx 正则 {pattern}，建议使用 --origin"
    );
    let re = CString::new(p)?;
    let host = CString::new(domain)?;
    unsafe {
        let mut compiled = std::mem::MaybeUninit::uninit();
        ensure!(
            libc::regcomp(
                compiled.as_mut_ptr(),
                re.as_ptr(),
                libc::REG_EXTENDED | libc::REG_NOSUB
            ) == 0,
            "无法解析 Nginx 正则 {pattern}，建议使用 --origin"
        );
        let mut compiled = compiled.assume_init();
        let rc = libc::regexec(&compiled, host.as_ptr(), 0, std::ptr::null_mut(), 0);
        libc::regfree(&mut compiled);
        ensure!(rc == 0 || rc == libc::REG_NOMATCH, "Nginx 正则匹配失败");
        Ok(rc == 0)
    }
}

fn matches_name(name: &str, domain: &str) -> Result<bool> {
    if let Some(pattern) = name.strip_prefix('~') {
        return regex_matches(pattern, domain);
    }
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    Ok(name == domain
        || name
            .strip_prefix('*')
            .is_some_and(|suffix| !suffix.is_empty() && domain.ends_with(suffix))
        || name
            .strip_suffix(".*")
            .is_some_and(|prefix| domain.starts_with(&format!("{prefix}.")))
        || (name.starts_with('.') && (domain == &name[1..] || domain.ends_with(&name))))
}

pub(super) fn site_path(
    sys_root: &Path,
    instance: &Path,
    domain: &str,
    previous: Option<&Path>,
) -> Result<PathBuf> {
    let mut config = Config {
        sys_root,
        sites: Vec::new(),
        ancestors: BTreeSet::new(),
    };
    let nodes = config.load(&sys_root.join("etc/nginx/nginx.conf"), "")?;
    let filename = format!("piccove{}.conf", https::suffix(instance));
    let sites: Vec<_> = config.sites.iter().map(|dir| dir.join(&filename)).collect();
    let path = if let Some(old) = previous {
        sites
            .iter()
            .find(|p| p.as_path() == old)
            .context("原受管站点目录已不在 http include 中")?
    } else {
        sites
            .first()
            .context("Nginx http 块缺少站点 include，请使用 --origin 接入已有反代")?
    };
    for http in nodes.iter().filter(|d| d.words[0] == "http") {
        for server in http
            .body
            .iter()
            .flatten()
            .filter(|d| d.words[0] == "server" && &d.file != path)
        {
            let body = server.body.as_deref().unwrap_or(&[]);
            let listeners: Vec<_> = body.iter().filter(|d| d.words[0] == "listen").collect();
            if !listeners.is_empty()
                && !listeners
                    .iter()
                    .any(|d| d.words.get(1).is_some_and(|v| web_port(v)))
            {
                continue;
            }
            for names in body.iter().filter(|d| d.words[0] == "server_name") {
                for name in &names.words[1..] {
                    ensure!(
                        !matches_name(name, domain)?,
                        "{domain} 与 {} 的 server_name {name} 冲突，请使用 --origin 接入已有反代",
                        names.file.display()
                    );
                }
            }
        }
    }
    Ok(path.clone())
}

pub(super) const LEGACY_MEDIA: &str = r"~ ^/(?!(?i:api|i|s|assets|app|auth|login|register)/)([A-Za-z0-9_-]+/[A-Za-z0-9._/-]+\.[A-Za-z0-9]+)$";

pub(super) fn proxy(port: u16) -> String {
    let mut text = String::from("    client_max_body_size 0;\n    proxy_http_version 1.1;\n    proxy_set_header Connection \"\";\n    proxy_set_header Host $http_host;\n    proxy_set_header Origin $http_origin;\n    proxy_set_header X-Real-IP $remote_addr;\n    proxy_set_header X-Forwarded-Proto https;\n");
    for location in [
        "= /app/admin/settings",
        "^~ /api/v1/storage-oauth/",
        "/api/",
        "/i/",
        "/s/",
        LEGACY_MEDIA,
        "/",
    ] {
        text.push_str(&format!("    location {location} {{\n"));
        if matches!(location, "/api/" | "^~ /api/v1/storage-oauth/") {
            text.push_str("        proxy_request_buffering off;\n");
        }
        if matches!(
            location,
            "= /app/admin/settings" | "/s/" | "^~ /api/v1/storage-oauth/"
        ) {
            text.push_str("        access_log off;\n");
        }
        if location == "= /app/admin/settings" {
            text.push_str("        add_header Referrer-Policy \"no-referrer\" always;\n");
        }
        if !matches!(location, "/" | "= /app/admin/settings") {
            text.push_str("        proxy_buffering off;\n        proxy_read_timeout 3600s;\n        proxy_send_timeout 3600s;\n");
        }
        text.push_str(&format!(
            "        proxy_pass http://127.0.0.1:{port};\n    }}\n"
        ));
    }
    text
}

pub(super) fn owner(instance: &Path) -> Result<String> {
    let path = instance.to_str().context("安装目录不是 UTF-8")?;
    ensure!(!path.chars().any(char::is_control), "安装目录含控制字符");
    Ok(format!("# piccove managed https site v1 dir={path}"))
}

fn quote(path: &Path) -> String {
    format!(
        "\"{}\"",
        path.display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
    )
}

pub(super) fn site(
    sys_root: &Path,
    instance: &Path,
    domain: &str,
    name: &str,
    port: u16,
    tls: bool,
) -> Result<String> {
    let redirect = if tls {
        format!("301 https://{domain}$request_uri")
    } else {
        "404".into()
    };
    let mut text = format!("{}\nserver {{\n    listen 80;\n    server_name {domain};\n    location ^~ /.well-known/acme-challenge/ {{\n        root {};\n        default_type text/plain;\n        try_files $uri =404;\n    }}\n    location / {{ return {redirect}; }}\n}}\n", owner(instance)?, quote(&acme::webroot(sys_root)));
    if tls {
        let dir = acme::root(sys_root).join("live").join(name);
        text.push_str(&format!("server {{\n    listen 443 ssl;\n    server_name {domain};\n    ssl_certificate {};\n    ssl_certificate_key {};\n    ssl_protocols TLSv1.2 TLSv1.3;\n    add_header Strict-Transport-Security \"max-age=31536000; includeSubDomains\" always;\n    add_header X-Content-Type-Options nosniff always;\n{}}}\n", quote(&dir.join("fullchain.pem")), quote(&dir.join("privkey.pem")), proxy(port)));
    }
    Ok(text)
}

// Resolve only the inodes actually listening on TCP 80/443. Works on minimal Alpine without ss.
pub(super) fn check_ports(sys_root: &Path) -> Result<()> {
    let proc = sys_root.join("proc");
    let mut sockets = BTreeMap::new();
    for table in ["net/tcp", "net/tcp6"] {
        let data = match fs::read_to_string(proc.join(table)) {
            Err(e) if table.ends_with('6') && e.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        for line in data.lines().skip(1) {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.get(3) != Some(&"0A") {
                continue;
            }
            let port = fields[1].rsplit(':').next().unwrap();
            if matches!(port, "0050" | "01BB") {
                sockets.insert(
                    format!("socket:[{}]", fields.get(9).context("TCP 表缺少 inode")?),
                    if port == "0050" { 80 } else { 443 },
                );
            }
        }
    }
    if sockets.is_empty() {
        return Ok(());
    }
    let mut known = BTreeSet::new();
    for p in fs::read_dir(&proc)? {
        let p = p?;
        if p.file_name().to_string_lossy().parse::<u32>().is_err() {
            continue;
        }
        let fds = match fs::read_dir(p.path().join("fd")) {
            Ok(d) => d,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue
            }
            Err(e) => return Err(e.into()),
        };
        for fd in fds {
            let link = match fs::read_link(fd?.path()) {
                Ok(v) => v,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e.into()),
            };
            let Some(&port) = sockets.get(link.to_string_lossy().as_ref()) else {
                continue;
            };
            let exe = fs::read_link(p.path().join("exe"))?;
            ensure!(
                exe.file_name()
                    .is_some_and(|n| n == "nginx" || n == "nginx (deleted)"),
                "TCP {port} 已由 {}（PID {}）占用，请使用 --origin 接入已有反代",
                exe.display(),
                p.file_name().to_string_lossy()
            );
            known.insert(link);
        }
    }
    ensure!(
        known.len() == sockets.len(),
        "无法确认 80/443 监听进程的归属，请检查监听者或使用 --origin"
    );
    Ok(())
}

pub(super) fn install(rt: &Runtime, sys_root: &Path) -> Result<()> {
    if executable_on_path("nginx") {
        return Ok(());
    }
    let (program, args) = [
        ("apt-get", &["install", "-y", "nginx"][..]),
        ("dnf", &["install", "-y", "nginx"]),
        ("yum", &["install", "-y", "nginx"]),
        ("apk", &["add", "--no-cache", "nginx"]),
        ("pacman", &["-S", "--needed", "--noconfirm", "nginx"]),
        ("zypper", &["--non-interactive", "install", "nginx"]),
    ]
    .into_iter()
    .find(|(p, _)| executable_on_path(p))
    .context("缺少 nginx 及支持的包管理器，请使用 --origin 接入已有反代")?;
    if program == "apt-get" {
        rt.command(Command::new(program).arg("update"), None, None, 300)?;
    }
    rt.command(
        Command::new(program)
            .args(args)
            .env("DEBIAN_FRONTEND", "noninteractive"),
        None,
        None,
        600,
    )?;
    let cmd: &[&str] = match service::Init::at(sys_root)? {
        service::Init::Systemd => &["systemctl", "enable", "nginx"],
        service::Init::OpenRc => &["rc-update", "add", "nginx", "default"],
    };
    rt.command(Command::new(cmd[0]).args(&cmd[1..]), None, None, 90)?;
    Ok(())
}

pub(super) fn reload(rt: &Runtime, sys_root: &Path) -> Result<()> {
    rt.command(
        Command::new("nginx")
            .args(["-t", "-c"])
            .arg(sys_root.join("etc/nginx/nginx.conf")),
        None,
        None,
        30,
    )
    .context("nginx -t 失败")?;
    match service::Init::at(sys_root)? {
        service::Init::Systemd => {
            let state = rt.command(
                Command::new("systemctl").args(["show", "-p", "ActiveState", "--value", "nginx"]),
                None,
                None,
                30,
            )?;
            let action = match state.trim() {
                "active" | "reloading" => "reload",
                "inactive" | "failed" => "start",
                other => bail!("Nginx 正在切换状态或状态未知：{other}"),
            };
            rt.command(
                Command::new("systemctl").args([action, "nginx"]),
                None,
                None,
                90,
            )?;
        }
        service::Init::OpenRc => {
            rt.command(
                Command::new("rc-service").args(["--ifstopped", "nginx", "start"]),
                None,
                None,
                90,
            )?;
            rt.command(
                Command::new("rc-service").args(["nginx", "reload"]),
                None,
                None,
                90,
            )?;
        }
    }
    Ok(())
}
