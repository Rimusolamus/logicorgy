pub fn plural(n: impl TryInto<i64>, noun: &str) -> String {
    match n.try_into().unwrap_or(i64::MAX) {
        1 => format!("1 {noun}"),
        n => format!("{n} {noun}s"),
    }
}

pub fn slug(text: &str) -> String {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return "unnamed".into();
    }
    words.join("_").chars().take(40).collect()
}

pub fn folders_of(path: &str) -> Vec<String> {
    path.split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn spaced(numbers: &[i64]) -> String {
    let texts: Vec<String> = numbers.iter().map(i64::to_string).collect();
    texts.join(" ")
}

pub fn contains_ci(text: &str, part: &str) -> bool {
    text.to_lowercase().contains(&part.to_lowercase())
}

pub fn segments(path: &str) -> Vec<String> {
    path.split('>')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Loose comparison of a menu title: "..." and "…", straight and curly apostrophes, case.
pub fn canon(t: &str) -> String {
    t.replace("...", "…")
        .replace('\u{2019}', "'")
        .trim()
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_paths() {
        assert_eq!(
            segments("Audio Units > Maker >  Plug-in >"),
            ["Audio Units", "Maker", "Plug-in"]
        );
        assert!(segments(" > ").is_empty());
    }

    #[test]
    fn titles_are_compared_loosely() {
        assert_eq!(canon(" Save As... "), "save as…");
        assert_eq!(canon("Don\u{2019}t Save"), "don't save");
        assert_eq!(
            segments("File > Bounce >  Regions in Place… >"),
            ["File", "Bounce", "Regions in Place…"]
        );
    }
}
