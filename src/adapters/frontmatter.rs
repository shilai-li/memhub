//! Minimal YAML frontmatter reader: enough to find top-level and one-level
//! nested keys (`metadata.type`). Values are returned as raw strings.

#[derive(Debug, Clone, PartialEq)]
pub struct Frontmatter {
    /// ("name", "user-role"), ("metadata.type", "user"), …
    pub keys: Vec<(String, String)>,
    /// Byte offset where the body starts.
    pub body_start: usize,
}

impl Frontmatter {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// `None` = no frontmatter, `Some(Err)` = opened but never closed.
pub fn parse(text: &str) -> Option<Result<Frontmatter, String>> {
    let first_len = if text.starts_with("---\n") {
        4
    } else if text.starts_with("---\r\n") {
        5
    } else {
        return None;
    };
    let mut keys = Vec::new();
    let mut parent: Option<String> = None;
    let mut offset = first_len;
    for line in text[first_len..].split_inclusive('\n') {
        offset += line.len();
        let l = line.trim_end_matches(['\n', '\r']);
        if l == "---" || l == "..." {
            return Some(Ok(Frontmatter {
                keys,
                body_start: offset,
            }));
        }
        if l.trim().is_empty() || l.trim_start().starts_with('#') {
            continue;
        }
        let indented = l.starts_with(' ') || l.starts_with('\t');
        let t = l.trim();
        if let Some((k, v)) = t.split_once(':') {
            let k = k.trim().trim_matches('"').to_string();
            let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
            if indented {
                if let Some(p) = &parent {
                    keys.push((format!("{p}.{k}"), v));
                }
            } else {
                if v.is_empty() {
                    parent = Some(k.clone());
                } else {
                    parent = None;
                }
                keys.push((k, v));
            }
        }
    }
    Some(Err("frontmatter is opened with --- but never closed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_keys() {
        let fm = parse("---\nname: a\ndescription: \"b c\"\nmetadata:\n  type: user\n---\nbody")
            .unwrap()
            .unwrap();
        assert_eq!(fm.get("name"), Some("a"));
        assert_eq!(fm.get("description"), Some("b c"));
        assert_eq!(fm.get("metadata.type"), Some("user"));
        assert_eq!(
            &"---\nname: a\ndescription: \"b c\"\nmetadata:\n  type: user\n---\nbody"
                [fm.body_start..],
            "body"
        );
    }

    #[test]
    fn unclosed_and_absent() {
        assert!(parse("# x").is_none());
        assert!(parse("---\nname: a\n").unwrap().is_err());
    }
}
