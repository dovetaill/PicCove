use super::*;
use std::ops::Range;

#[derive(Default)]
pub(super) struct EnvFile {
    pub(super) text: String,
    entries: Vec<(String, Range<usize>)>,
}

impl EnvFile {
    pub(super) fn read(root: &Path) -> Result<Self> {
        let path = root.join(".env");
        ordinary(&path)?;
        Self::parse(
            fs::read_to_string(&path).with_context(|| format!("读取 {} 失败", path.display()))?,
        )
    }

    // Keep byte ranges of the values. Updating one key never reserializes its neighbours.
    pub(super) fn parse(text: String) -> Result<Self> {
        let mut entries = Vec::new();
        let mut offset = 0;
        while offset < text.len() {
            let end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
            let line = text[offset..end].trim_end_matches('\r');
            let value_end = offset + line.len();
            offset = end + 1;
            let line = line.trim_start();
            let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
            if line.starts_with('#') {
                continue;
            }
            let Some((name, rest)) = line.split_once('=') else {
                continue;
            };
            let start = value_end - rest.len();
            let leading = rest.len() - rest.trim_start().len();
            let raw = &rest[leading..];
            let range = if let Some(quote @ (b'\'' | b'"')) = raw.bytes().next() {
                let begin = start + leading;
                let mut escaped = false;
                let length = text[begin + 1..]
                    .bytes()
                    .position(|b| {
                        let close = !escaped && b == quote;
                        escaped = !escaped && b == b'\\';
                        close
                    })
                    .with_context(|| format!(".env 中 {} 的引号未闭合", name.trim()))?;
                let after = begin + length + 2;
                let tail = &text[after..];
                let newline = tail.find('\n').unwrap_or(tail.len());
                let suffix = tail[..newline].trim();
                ensure!(
                    suffix.is_empty() || suffix.starts_with('#'),
                    ".env 中 {} 的引号后有无效内容",
                    name.trim()
                );
                offset = after + newline + 1;
                begin..after
            } else {
                let comment = rest
                    .char_indices()
                    .find(|&(i, c)| c == '#' && i > 0 && rest[..i].ends_with(char::is_whitespace));
                let value = rest[..comment.map_or(rest.len(), |(i, _)| i)].trim_end();
                start + leading.min(value.len())..start + value.len()
            };
            entries.push((name.trim_end().to_owned(), range));
        }
        Ok(Self { text, entries })
    }

    pub(super) fn get(&self, key: &str) -> Option<String> {
        self.entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, range)| decode(&self.text[range.clone()]))
    }

    pub(super) fn required(&self, key: &str) -> Result<String> {
        self.get(key)
            .filter(|v| !v.is_empty())
            .with_context(|| format!(".env 缺少 {key}"))
    }

    // A storage switch appends this key to older installations. Undo that insertion on rollback.
    pub(super) fn remove(&self, root: &Path, key: &str) -> Result<()> {
        let mut text = self.text.clone();
        for (_, value) in self.entries.iter().rev().filter(|(name, _)| name == key) {
            let start = self.text[..value.start].rfind('\n').map_or(0, |i| i + 1);
            let end = self.text[value.end..]
                .find('\n')
                .map_or(self.text.len(), |i| value.end + i + 1);
            text.replace_range(start..end, "");
        }
        if text != self.text {
            atomic_write(&root.join(".env"), 0o600, |f| {
                Ok(f.write_all(text.as_bytes())?)
            })?;
        }
        Ok(())
    }

    pub(super) fn edited(&self, changes: &[(&str, &str)]) -> String {
        let mut text = String::with_capacity(self.text.len());
        let mut end = 0;
        let mut seen = BTreeSet::new();
        for (name, range) in &self.entries {
            if let Some(&(key, value)) = changes.iter().find(|(key, _)| *key == name) {
                seen.insert(key);
                text.push_str(&self.text[end..range.start]);
                text.push_str(&encode(value));
                if self.text[range.end..].starts_with('#') {
                    text.push(' ');
                }
                end = range.end;
            }
        }
        text.push_str(&self.text[end..]);
        let newline = if self.text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        for &(key, value) in changes {
            if !seen.contains(key) {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push_str(newline);
                }
                text.push_str(&format!("{key}={}{newline}", encode(value)));
            }
        }
        text
    }

    pub(super) fn update(&self, root: &Path, changes: &[(&str, &str)]) -> Result<()> {
        let text = self.edited(changes);
        let path = root.join(".env");
        let previous = check_replacement(&path)?;
        if text != self.text || previous.as_ref().is_none_or(|m| m.mode() & 0o777 != 0o600) {
            write_replacement(&path, previous.as_ref(), 0o600, |f| {
                Ok(f.write_all(text.as_bytes())?)
            })
            .context("原子写入 .env 失败")?;
        }
        Ok(())
    }
}

fn encode(value: &str) -> String {
    if value
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '$' | '#' | '\'' | '"' | '\\'))
    {
        format!(
            "\"{}\"",
            value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "$$")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('\t', "\\t")
        )
    } else {
        value.to_owned()
    }
}

fn decode(raw: &str) -> String {
    let Some(quote @ (b'\'' | b'"')) = raw.bytes().next() else {
        return raw.replace("$$", "$");
    };
    let mut chars = raw[1..raw.len() - 1].chars().peekable();
    let mut value = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some(&ch) if ch == quote as char || (quote == b'"' && ch == '\\') => {
                    value.push(ch);
                    chars.next();
                }
                Some(&ch @ ('n' | 'r' | 't')) if quote == b'"' => {
                    value.push(match ch {
                        'n' => '\n',
                        'r' => '\r',
                        _ => '\t',
                    });
                    chars.next();
                }
                _ => value.push(c),
            }
        } else {
            value.push(c);
            if c == '$' && quote == b'"' && chars.peek() == Some(&'$') {
                chars.next();
            }
        }
    }
    value
}

pub(super) const ADMIN_PASSWORD: &str = "PICCOVE_ADMIN_PASSWORD";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_only_named_values_and_keeps_multiline_comments_and_modes() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join(".env");
        let data = "# head\r\nexport PICCOVE_PORT = 18081  # port\r\nOTHER='line 1\nPICCOVE_PORT=7777'\r\nCONTACT_URL= # optional\r\nPICCOVE_PORT=18082";
        fs::write(&path, data).unwrap();
        let before = fs::metadata(&path).unwrap();
        let env = EnvFile::read(t.path()).unwrap();
        assert_eq!(env.required("PICCOVE_PORT").unwrap(), "18082");
        assert_eq!(env.get("CONTACT_URL").as_deref(), Some(""));
        env.update(
            t.path(),
            &[
                ("PICCOVE_PORT", "19000"),
                ("CONTACT_URL", "mailto:a@b"),
                ("NEW", "v"),
            ],
        )
        .unwrap();
        let expected = "# head\r\nexport PICCOVE_PORT = 19000  # port\r\nOTHER='line 1\nPICCOVE_PORT=7777'\r\nCONTACT_URL=mailto:a@b # optional\r\nPICCOVE_PORT=19000\r\nNEW=v\r\n";
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        let after = fs::metadata(&path).unwrap();
        assert_eq!(
            (after.uid(), after.gid(), after.mode() & 0o777),
            (before.uid(), before.gid(), 0o600)
        );
        for secret in [
            "ab$HOME '\"\\ end",
            "  leading and trailing ",
            "ends in \\",
            "$$#\t",
        ] {
            EnvFile::read(t.path())
                .unwrap()
                .update(t.path(), &[(ADMIN_PASSWORD, secret)])
                .unwrap();
            assert_eq!(
                EnvFile::read(t.path())
                    .unwrap()
                    .get(ADMIN_PASSWORD)
                    .as_deref(),
                Some(secret)
            );
        }
        fs::write(&path, "OTHER='unfinished\nPICCOVE_PORT=18081").unwrap();
        assert!(EnvFile::read(t.path()).is_err());
    }
}
