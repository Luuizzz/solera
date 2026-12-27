//! Comparación de versiones al estilo semver, tolerante con lo que publican las apps.

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Parsed {
    numbers: Vec<u64>,
    pre: Vec<String>,
}

/// «v1.34.0+stable.12» y «1.34.0» son la misma versión.
pub fn clean(text: &str) -> &str {
    let text = text.trim();
    let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
    text.split('+').next().unwrap_or(text)
}

fn parse(text: &str) -> Option<Parsed> {
    let (base, pre) = clean(text).split_once('-').unwrap_or((clean(text), ""));
    let numbers: Option<Vec<u64>> = base.split('.').map(|n| n.parse().ok()).collect();
    let pre = pre.split('.').filter(|p| !p.is_empty()).map(str::to_owned).collect();
    Some(Parsed { numbers: numbers?, pre })
}

pub fn is_version(text: &str) -> bool {
    parse(text).is_some()
}

pub fn is_pre(text: &str) -> bool {
    parse(text).is_none_or(|p| !p.pre.is_empty())
}

fn order_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for (x, y) in a.iter().zip(b) {
        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            _ => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// `None` si alguna no es una versión reconocible: en la duda no se actualiza.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    let (a, b) = (parse(a)?, parse(b)?);
    let at = |p: &Parsed, i: usize| p.numbers.get(i).copied().unwrap_or(0);
    let numbers = (0..a.numbers.len().max(b.numbers.len())).map(|i| at(&a, i).cmp(&at(&b, i))).find(|o| o.is_ne());
    Some(numbers.unwrap_or_else(|| order_pre(&a.pre, &b.pre)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_ordered() {
        for (new, old) in
            [("1.10.0", "1.9.9"), ("v1.3.5", "1.3.5-beta.2"), ("1.3.5-beta.2", "1.3.4"), ("1.0.0-beta.10", "1.0.0-beta.9")]
        {
            assert_eq!(compare(new, old), Some(Ordering::Greater), "{new} > {old}");
            assert_eq!(compare(old, new), Some(Ordering::Less));
        }
        assert_eq!(compare("1.1.2.0", "1.1.2"), Some(Ordering::Equal));
        assert_eq!(compare("v1.34.0", "1.34.0+stable.7.abc"), Some(Ordering::Equal));
        assert_eq!(compare("latest", "1.0"), None);
    }

    #[test]
    fn previews_are_recognised() {
        assert!(is_pre("1.35.0-pre") && is_pre("nightly") && !is_pre("v1.34.0+x"));
    }
}
