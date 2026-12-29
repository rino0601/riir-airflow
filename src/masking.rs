use std::collections::HashSet;

const FIELDS: &[&str] = &[
    "access_key",
    "api_key",
    "apikey",
    "auth_header",
    "authorization",
    "bearer",
    "connection_string",
    "dsn",
    "passphrase",
    "passwd",
    "password",
    "private_key",
    "proxy",
    "proxies",
    "secret",
    "service_account",
    "service_key",
    "token",
    "keyfile_dict",
    "webhook_url",
];

pub(crate) struct Policy {
    fields: Vec<String>,
    minimum: usize,
}

impl Policy {
    pub fn new(hide: bool, extra: &str, minimum: usize) -> Self {
        let fields = FIELDS
            .iter()
            .copied()
            .chain(extra.split(',').map(str::trim))
            .filter(|s| hide && !s.is_empty())
            .map(str::to_lowercase)
            .collect();
        Self { fields, minimum }
    }

    pub fn sensitive(&self, name: &str) -> bool {
        if name.is_empty() || self.fields.is_empty() {
            return false;
        }
        let mut normalized = String::new();
        let mut split = String::new();
        let mut previous = ' ';
        let mut chars = name.trim().chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_alphanumeric() || c == '_' {
                if c.is_uppercase()
                    && (previous.is_lowercase()
                        || previous.is_numeric()
                        || previous.is_uppercase()
                            && chars.peek().is_some_and(|c| c.is_lowercase()))
                {
                    split.push('_');
                }
                normalized.extend(c.to_lowercase());
                split.extend(c.to_lowercase());
            } else if !normalized.ends_with('_') {
                normalized.push('_');
                split.push('_');
            }
            previous = c;
        }
        self.fields
            .iter()
            .any(|s| normalized.contains(s) || split.contains(s))
    }

    pub fn accepts(&self, value: &str) -> bool {
        !value.is_empty()
            && !value.eq_ignore_ascii_case("airflow")
            && value.chars().count() >= self.minimum
    }
}

#[derive(Default)]
pub(crate) struct Masks(HashSet<String>);

impl Masks {
    pub fn add(&mut self, value: String) {
        self.0.insert(value);
    }

    // Match the longest literal at the first occurrence and never rescan replacements.
    pub fn replace(&self, mut text: &str, replacement: &str) -> String {
        let mut result = String::new();
        while let Some((offset, len)) = self
            .0
            .iter()
            .filter_map(|s| text.find(s).map(|i| (i, s.len())))
            .min_by_key(|&(i, len)| (i, std::cmp::Reverse(len)))
        {
            result.push_str(&text[..offset]);
            result.push_str(replacement);
            text = &text[offset + len..];
        }
        result.push_str(text);
        result
    }
}
