use super::*;
use std::collections::BTreeSet;

/// Host names saved in the user's SSH settings, in the order they appear.
pub fn hosts() -> Vec<String> {
    let folder = home().join(".ssh");
    let mut found = Vec::new();
    collect(
        &folder.join("config"),
        &folder,
        &mut BTreeSet::new(),
        &mut found,
    );
    found
}

fn collect(file: &Path, folder: &Path, seen: &mut BTreeSet<PathBuf>, found: &mut Vec<String>) {
    let Ok(bytes) = fs::read(file) else { return };
    if !seen.insert(file.to_owned()) {
        return;
    }
    for line in String::from_utf8_lossy(&bytes).lines() {
        let words = words(line);
        let Some((keyword, values)) = words.split_first() else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("host") {
            for name in values {
                // A pattern is a rule for other names, not a hub to connect to.
                if !name.contains(['*', '?', '!'])
                    && relay::valid_host(name)
                    && !found.contains(name)
                {
                    found.push(name.clone());
                }
            }
        } else if keyword.eq_ignore_ascii_case("include") {
            for value in values {
                for path in included(value, folder) {
                    collect(&path, folder, seen, found);
                }
            }
        }
    }
}

// The keyword can be followed by "=", and a value with spaces is quoted.
fn words(line: &str) -> Vec<String> {
    let line = line.trim();
    if line.starts_with('#') {
        return Vec::new();
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut words = vec![keyword.to_owned()];
    let mut word = String::new();
    let mut quoted = false;
    for c in rest.chars().chain([' ']) {
        if c == '"' {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            if word.starts_with('#') {
                break;
            }
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    words
}

fn included(value: &str, folder: &Path) -> Vec<PathBuf> {
    let path = match value.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => folder.join(value),
    };
    let Some(pattern) = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.contains(['*', '?']))
    else {
        return vec![path];
    };
    let mut files: Vec<_> = fs::read_dir(path.parent().unwrap_or(folder))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.starts_with('.') == pattern.starts_with('.')
                    && matches(pattern.as_bytes(), name.as_bytes())
            })
        })
        .map(|entry| entry.path())
        .collect();
    files.sort_unstable();
    files
}

fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.split_first(), name.split_first()) {
        (None, None) => true,
        (Some((b'*', rest)), _) => {
            matches(rest, name) || !name.is_empty() && matches(pattern, &name[1..])
        }
        (Some((b'?', rest)), Some((_, name))) => matches(rest, name),
        (Some((expected, rest)), Some((actual, name))) => expected == actual && matches(rest, name),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_names_from_included_files_without_patterns_or_repeats() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        fs::create_dir(folder.join("config.d")).unwrap();
        for (name, text) in [
            (
                "config",
                "# Host commented\nInclude config.d/*.conf\nHost main-pc backup # note\n  HostName 192.0.2.1\n\
                 host=\"quoted\"\nHost * !blocked web-?\nMatch host other\nHost main-pc -bad\nInclude config\n",
            ),
            ("config.d/b.conf", "Host second\n"),
            ("config.d/a.conf", "HOST\tfirst\r\n"),
            ("config.d/a.conf.bak", "Host old\n"),
        ] {
            fs::write(folder.join(name), text).unwrap();
        }
        let mut found = Vec::new();
        collect(
            &folder.join("config"),
            folder,
            &mut BTreeSet::new(),
            &mut found,
        );
        assert_eq!(found, ["first", "second", "main-pc", "backup", "quoted"]);
    }
}
