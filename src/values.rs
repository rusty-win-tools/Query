use anyhow::{Context, Result, ensure};
use rusqlite::types::{Value, ValueRef};
use std::fmt::Write;

pub const MAX_VALUE: usize = 8192;

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Full(Value),
    Summary(String),
}

impl Cell {
    pub fn read(value: ValueRef<'_>) -> Self {
        Self::Full(match value {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => Value::Integer(n),
            ValueRef::Real(n) => Value::Real(n),
            ValueRef::Text(bytes) if bytes.len() > MAX_VALUE => {
                return Self::Summary(format!("TEXT · {} bytes", bytes.len()));
            }
            ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
                Ok(s) => Value::Text(s.to_owned()),
                Err(_) => return Self::Summary(format!("Non-UTF-8 TEXT · {} bytes", bytes.len())),
            },
            ValueRef::Blob(bytes) if bytes.len() > MAX_VALUE => {
                return Self::Summary(format!("BLOB · {} bytes", bytes.len()));
            }
            ValueRef::Blob(bytes) => Value::Blob(bytes.to_owned()),
        })
    }

    pub fn value(&self) -> Option<&Value> {
        match self {
            Self::Full(v) => Some(v),
            Self::Summary(_) => None,
        }
    }

    pub fn preview(&self) -> String {
        match self {
            Self::Full(v) => preview(v),
            Self::Summary(s) => s.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Null,
    Integer,
    Real,
    Text,
    Blob,
}

impl Kind {
    pub const ALL: [Self; 5] = [
        Self::Null,
        Self::Integer,
        Self::Real,
        Self::Text,
        Self::Blob,
    ];

    pub fn of(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Integer(_) => Self::Integer,
            Value::Real(_) => Self::Real,
            Value::Text(_) => Self::Text,
            Value::Blob(_) => Self::Blob,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Null => "NULL",
            Self::Integer => "INTEGER",
            Self::Real => "REAL",
            Self::Text => "TEXT",
            Self::Blob => "BLOB",
        }
    }

    pub fn parse(self, raw: &str) -> Result<Value> {
        Ok(match self {
            Self::Null => Value::Null,
            Self::Integer => Value::Integer(
                raw.trim()
                    .parse()
                    .context("Enter a signed 64-bit integer.")?,
            ),
            Self::Real => {
                let n = raw.trim().parse::<f64>().context("Enter a real number.")?;
                ensure!(n.is_finite(), "Enter a finite number.");
                Value::Real(n)
            }
            Self::Text => {
                ensure!(
                    raw.len() <= MAX_VALUE,
                    "Text exceeds {MAX_VALUE} UTF-8 bytes."
                );
                Value::Text(raw.to_owned())
            }
            Self::Blob => {
                let mut blob = Vec::new();
                let mut high = None;
                for c in raw.chars().filter(|c| !c.is_whitespace()) {
                    let nibble = c.to_digit(16).context("Use pairs of hexadecimal digits.")? as u8;
                    if let Some(first) = high.take() {
                        ensure!(blob.len() < MAX_VALUE, "BLOB exceeds {MAX_VALUE} bytes.");
                        blob.push(first * 16 + nibble);
                    } else {
                        high = Some(nibble);
                    }
                }
                ensure!(high.is_none(), "The last hex pair is incomplete.");
                Value::Blob(blob)
            }
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(result, "{b:02X}");
    }
    result
}

pub fn input(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Integer(n) => n.to_string(),
        Value::Real(n) => n.to_string(),
        Value::Text(s) => s.clone(),
        Value::Blob(bytes) => hex(bytes),
    }
}

pub fn describe(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::Text(s) => format!("TEXT {s:?}"),
        Value::Blob(b) => format!("BLOB X'{}'", hex(b)),
        _ => format!("{} {}", Kind::of(value).label(), input(value)),
    }
}

pub fn preview(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::Text(s) => {
            let end = s.floor_char_boundary(100.min(s.len()));
            let suffix = if end == s.len() { "" } else { "…" };
            format!("{:?}{suffix}", &s[..end])
        }
        Value::Blob(b) => format!("BLOB · {} bytes", b.len()),
        Value::Real(n) => format!("{n:?}"),
        Value::Integer(n) => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_types_and_reject_invalid_literals() {
        for value in [
            Value::Null,
            Value::Text("".into()),
            Value::Text("  NULL\n ".into()),
            Value::Integer(i64::MIN),
            Value::Real(1.25),
            Value::Blob(vec![0, 1, 255]),
        ] {
            assert_eq!(Kind::of(&value).parse(&input(&value)).unwrap(), value);
        }
        assert_ne!(
            describe(&Value::Null),
            describe(&Value::Text("NULL".into()))
        );
        assert!(Kind::Integer.parse("5.2").is_err());
        assert!(Kind::Real.parse("NaN").is_err());
        assert!(Kind::Blob.parse("ff 0").is_err());
        assert!(Kind::Blob.parse("ff ø").is_err());
        assert_eq!(
            Kind::Blob.parse("ab 00\n5F").unwrap(),
            Value::Blob(vec![171, 0, 95])
        );
    }
}
