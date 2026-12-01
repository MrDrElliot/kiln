use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

pub fn load(file: &Path) -> Result<DocumentMut> {
    let text = fs::read_to_string(file).with_context(|| format!("could not read {}", file.display()))?;
    text.parse().with_context(|| format!("invalid {}", file.display()))
}

fn table_like<'a>(document: &'a DocumentMut, path: &[String]) -> Option<&'a dyn TableLike> {
    let mut current: &dyn TableLike = document.as_table();
    for part in path {
        current = current.get(part)?.as_table_like()?;
    }
    Some(current)
}

pub fn get<'a>(document: &'a DocumentMut, path: &[String], key: &str) -> Option<&'a Item> {
    let Some((last, parents)) = path.split_last() else {
        return document.as_table().get(key);
    };
    let item = table_like(document, parents)?.get(last)?;
    if item.as_str().is_some() {
        return (key == "version").then_some(item);
    }
    item.as_table_like()?.get(key)
}

pub fn exists(document: &DocumentMut, path: &[String]) -> bool {
    table_like(document, path).is_some()
}

fn implicit_table() -> Item {
    let mut table = Table::new();
    table.set_implicit(true);
    Item::Table(table)
}

fn table_like_mut<'a>(document: &'a mut DocumentMut, path: &[String]) -> Result<&'a mut dyn TableLike> {
    let mut current: &mut dyn TableLike = document.as_table_mut();
    for (depth, part) in path.iter().enumerate() {
        let last = depth + 1 == path.len();
        if current.get(part).is_none() {
            current.insert(part, if last { toml_edit::table() } else { implicit_table() });
        }
        let item = current.get_mut(part).context("the table vanished while editing")?;
        if let Some(text) = item.as_str().map(str::to_owned) {
            let mut inline = toml_edit::InlineTable::new();
            inline.insert("version", text.as_str().into());
            *item = Item::Value(Value::InlineTable(inline));
        }
        current = item.as_table_like_mut().with_context(|| format!("`{part}` in kiln.toml is not a table"))?;
    }
    Ok(current)
}

pub fn set(document: &mut DocumentMut, path: &[String], key: &str, value: Option<Item>) -> Result<()> {
    if value.is_none() && !exists(document, path) {
        return Ok(());
    }
    let table = table_like_mut(document, path)?;
    match value {
        Some(value) => {
            table.insert(key, value);
        }
        None => {
            table.remove(key);
        }
    }
    collapse_dependency(document, path);
    Ok(())
}

fn collapse_dependency(document: &mut DocumentMut, path: &[String]) {
    let [section, name] = path else {
        return;
    };
    if section != "dependencies" && section != "dev-dependencies" {
        return;
    }
    let Some(item) = document.get_mut(section).and_then(|item| item.as_table_like_mut()).and_then(|table| table.get_mut(name)) else {
        return;
    };
    let version = item
        .as_inline_table()
        .filter(|inline| inline.len() == 1)
        .and_then(|inline| inline.get("version"))
        .and_then(|value| value.as_str())
        .map(str::to_owned);
    if let Some(version) = version {
        *item = toml_edit::value(version);
    }
}

pub fn remove_table(document: &mut DocumentMut, path: &[String]) -> Result<()> {
    let Some((last, parents)) = path.split_last() else {
        bail!("cannot remove the whole kiln.toml");
    };
    let parent = table_like_mut(document, parents)?;
    parent.remove(last);
    Ok(())
}

pub fn string_list(items: &[String]) -> Item {
    toml_edit::value(Value::Array(items.iter().map(String::as_str).collect()))
}

pub fn display(item: Option<&Item>) -> Option<String> {
    let item = item?;
    if let Some(value) = item.as_bool() {
        return Some(if value { "on".to_owned() } else { "off".to_owned() });
    }
    if let Some(value) = item.as_str() {
        return Some(value.to_owned());
    }
    if let Some(value) = item.as_integer() {
        return Some(value.to_string());
    }
    if let Some(array) = item.as_array() {
        let parts: Vec<String> = array
            .iter()
            .map(|value| value.as_str().map(str::to_owned).unwrap_or_else(|| value.to_string().trim().to_owned()))
            .collect();
        return Some(parts.join(", "));
    }
    Some(item.to_string().trim().to_owned())
}

pub fn list_of(item: Option<&Item>) -> Vec<String> {
    item.and_then(Item::as_array)
        .map(|array| array.iter().filter_map(|value| value.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

pub fn split_list(text: &str) -> Vec<String> {
    text.split(',').map(|part| part.trim().to_owned()).filter(|part| !part.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn edits_nested_tables_and_keeps_comments() {
        let mut document: DocumentMut = "# my project\n[package]\nname = \"demo\"\n".parse().unwrap();
        set(&mut document, &path(&["profile", "fast"]), "lto", Some(toml_edit::value(true))).unwrap();
        set(&mut document, &path(&["build", "windows"]), "libs", Some(string_list(&["gdi32".to_owned()]))).unwrap();
        let text = document.to_string();
        assert!(text.starts_with("# my project"));
        assert!(text.contains("[profile.fast]\nlto = true"));
        assert!(text.contains("[build.windows]\nlibs = [\"gdi32\"]"));
        assert_eq!(display(get(&document, &path(&["profile", "fast"]), "lto")).as_deref(), Some("on"));
        set(&mut document, &path(&["profile", "fast"]), "lto", None).unwrap();
        assert!(get(&document, &path(&["profile", "fast"]), "lto").is_none());
    }

    #[test]
    fn dependency_strings_grow_into_tables_and_shrink_back() {
        let mut document: DocumentMut = "[dependencies]\nfmt = \"12.0.0\"\n".parse().unwrap();
        let fmt = path(&["dependencies", "fmt"]);
        assert_eq!(display(get(&document, &fmt, "version")).as_deref(), Some("12.0.0"));
        assert!(get(&document, &fmt, "private").is_none());
        set(&mut document, &fmt, "private", Some(toml_edit::value(true))).unwrap();
        assert!(document.to_string().contains("fmt = { version = \"12.0.0\", private = true }"));
        set(&mut document, &fmt, "private", None).unwrap();
        assert!(document.to_string().contains("fmt = \"12.0.0\""));
    }

    #[test]
    fn splits_and_shows_lists() {
        assert_eq!(split_list(" a, b ,,c "), ["a", "b", "c"]);
        let document: DocumentMut = "[build]\ndefines = [\"A\", \"B=1\"]\n".parse().unwrap();
        assert_eq!(display(get(&document, &path(&["build"]), "defines")).as_deref(), Some("A, B=1"));
    }
}
