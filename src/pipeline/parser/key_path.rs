//! The path of a value in a configuration file (`spring.datasource.url`), and
//! its key, which may hold a dot: `1.10`, `app.kubernetes.io/name`.

/// The keys leading to a value, joined by dots, with the indices of the
/// sequences on the way: `servers[0].name`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct KeyPath {
    text: String,
    /// Where the last key starts.
    last: usize,
}

impl KeyPath {
    /// The path to the value of `key` in this one.
    pub(crate) fn member(&self, key: &str) -> Self {
        let mut text = self.text.clone();
        if !text.is_empty() {
            text.push('.');
        }
        let last = text.len();
        text.push_str(key);
        Self { text, last }
    }

    /// The path to the item at `index` of the sequence this one leads to.
    pub(crate) fn item(&self, index: usize) -> Self {
        Self {
            text: format!("{}[{index}]", self.text),
            last: self.last,
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.text
    }

    /// The last key, with the indices read from its value: `servers[0]`.
    pub(crate) fn name(&self) -> &str {
        &self.text[self.last..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #243: the name is the whole key, dots included.
    #[test]
    fn a_key_holding_a_dot_is_whole() {
        let root = KeyPath::default();
        let version = root.member("versions").member("1.10");
        assert_eq!(
            (version.as_str(), version.name()),
            ("versions.1.10", "1.10")
        );
        let item = root.member("a.b").item(2);
        assert_eq!((item.as_str(), item.name()), ("a.b[2]", "a.b[2]"));
        let member = item.item(0).member("c");
        assert_eq!((member.as_str(), member.name()), ("a.b[2][0].c", "c"));
        assert_eq!((root.as_str(), root.name()), ("", ""));
        assert_eq!(root.item(1).as_str(), "[1]");
    }
}
