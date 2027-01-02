//! Bounded metadata for controls whose accessible names do not distinguish them.
use crate::snapshot_views::{Control, Entry};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use turbo_dom_parser::rtdom::{tree::Handle, DocumentExt, Tree};

const MAX_SIGNAL_CHARS: usize = 512;
const MAX_HINT_BYTES: usize = 512;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Signals {
    data_icon: String,
    sprite: String,
    classes: String,
    image: String,
    test_id: String,
    name: String,
    id: String,
    context: String,
}

#[derive(Deserialize)]
struct LiveControl {
    #[serde(flatten)]
    control: Control,
    #[serde(default, rename = "_hint_signals")]
    signals: Signals,
}

pub(super) fn from_live(value: serde_json::Value) -> Result<Vec<Control>, String> {
    let rows: Vec<LiveControl> = serde_json::from_value(value)
        .map_err(|error| format!("Invalid live control snapshot: {error}"))?;
    Ok(rows
        .into_iter()
        .map(|mut row| {
            row.control.hint = derive(&row.signals);
            row.control
        })
        .collect())
}

pub(super) fn candidates<'a>(names: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    let mut counts = BTreeMap::new();
    for name in names {
        *counts.entry(name).or_insert(0usize) += 1;
    }
    counts
        .into_iter()
        .filter(|(name, count)| name.trim().is_empty() || *count > 1)
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// Count only returned refs, after view filtering and byte/count trimming.
pub(super) fn select(entries: &mut [Entry]) {
    let names = candidates(entries.iter().map(|entry| entry.control.name.as_str()));
    for entry in entries {
        if !names.contains(&entry.control.name) {
            entry.control.hint = None;
        }
    }
}

fn prefix(value: &str, chars: usize) -> String {
    value.chars().take(chars).collect()
}

fn clean(value: &str) -> String {
    prefix(
        &prefix(value, MAX_SIGNAL_CHARS)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        96,
    )
}

fn stable(value: &str) -> bool {
    if value.is_empty() || value.len() > 128 {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if [
        ":r",
        "radix-",
        "headlessui-",
        "mui-",
        "react-select-",
        "«r",
        "_r_",
        "css-",
        "ember",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        return false;
    }
    let compact: String = lower.chars().filter(|ch| *ch != '-').collect();
    if compact.len() >= 16 && compact.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return false;
    }
    !lower.chars().all(|ch| ch.is_ascii_digit())
}

fn font_awesome_style(class: &str) -> bool {
    [
        "fa-solid",
        "fa-regular",
        "fa-brands",
        "fa-light",
        "fa-duotone",
        "fa-fw",
        "fa-spin",
        "fa-pulse",
        "fa-border",
        "fa-pull-left",
        "fa-pull-right",
        "fa-xs",
        "fa-sm",
        "fa-lg",
        "fa-xl",
        "fa-2xl",
        "fa-rotate-90",
        "fa-rotate-180",
        "fa-rotate-270",
        "fa-flip-horizontal",
        "fa-flip-vertical",
        "fa-flip-both",
    ]
    .contains(&class)
        || class
            .strip_prefix("fa-")
            .and_then(|value| value.strip_suffix('x'))
            .and_then(|value| value.parse::<u8>().ok())
            .is_some_and(|size| (1..=10).contains(&size))
}

fn icon(signals: &Signals) -> String {
    let data = clean(&signals.data_icon);
    if !data.is_empty() {
        return data;
    }
    if let Some((_, fragment)) = signals.sprite.rsplit_once('#') {
        let fragment = clean(fragment);
        if !fragment.is_empty() {
            return fragment;
        }
    }
    signals
        .classes
        .split_whitespace()
        .find(|class| {
            ["fa-", "bi-", "icon-", "lucide-", "ti-", "mdi-"]
                .iter()
                .any(|prefix| class.starts_with(prefix) && class.len() > prefix.len())
                && !font_awesome_style(class)
        })
        .map(clean)
        .unwrap_or_default()
}

fn image_filename(source: &str) -> String {
    let source = source.trim();
    let absolute = if source.starts_with("//") {
        url::Url::parse(&format!("https:{source}")).ok()
    } else {
        url::Url::parse(source).ok()
    };
    let path = match absolute {
        Some(url) if matches!(url.scheme(), "http" | "https" | "file") => url.path().to_owned(),
        Some(_) => return String::new(),
        None => source
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .to_owned(),
    };
    let filename = path.rsplit('/').next().unwrap_or_default();
    clean(&percent_encoding::percent_decode_str(filename).decode_utf8_lossy())
}

fn derive(signals: &Signals) -> Option<String> {
    let mut parts = Vec::new();
    for (label, value) in [
        ("icon", icon(signals)),
        ("img", image_filename(&signals.image)),
    ] {
        if !value.is_empty() {
            parts.push(format!("{label}:{value}"));
        }
    }
    for (label, value) in [
        ("data-testid", &signals.test_id),
        ("name", &signals.name),
        ("id", &signals.id),
    ] {
        let display = clean(value);
        if stable(value.trim()) && stable(&display) {
            parts.push(format!("{label}:{display}"));
            break;
        }
    }
    let context = clean(&signals.context);
    if !context.is_empty() {
        parts.push(format!("in:{context}"));
    }
    let hint = parts.join("; ");
    let mut end = hint.len().min(MAX_HINT_BYTES);
    while !hint.is_char_boundary(end) {
        end -= 1;
    }
    (!hint.is_empty()).then(|| hint[..end].to_owned())
}

fn attribute(tree: &Tree, node: Handle, name: &str) -> String {
    prefix(
        tree.get_attribute(node, name).unwrap_or_default(),
        MAX_SIGNAL_CHARS,
    )
}

fn descendant_attribute(tree: &Tree, node: Handle, selector: &str, name: &str) -> String {
    tree.node(node)
        .query_selector(selector)
        .map(|child| attribute(tree, child.handle(), name))
        .unwrap_or_default()
}

fn data_icon(tree: &Tree, node: Handle) -> String {
    let own = attribute(tree, node, "data-icon");
    if own.trim().is_empty() {
        descendant_attribute(tree, node, "[data-icon]", "data-icon")
    } else {
        own
    }
}

fn sprite(tree: &Tree, node: Handle) -> String {
    let Some(child) = tree.node(node).query_selector("use") else {
        return String::new();
    };
    let href = attribute(tree, child.handle(), "href");
    if href.is_empty() {
        attribute(tree, child.handle(), "xlink:href")
    } else {
        href
    }
}

fn classes(tree: &Tree, node: Handle) -> String {
    let mut classes = attribute(tree, node, "class");
    for child in tree
        .node(node)
        .query_selector_all("[class]")
        .into_iter()
        .take(16)
    {
        classes.push(' ');
        classes.push_str(&attribute(tree, child.handle(), "class"));
        if classes.chars().count() >= MAX_SIGNAL_CHARS {
            break;
        }
    }
    prefix(&classes, MAX_SIGNAL_CHARS)
}

pub(super) struct Collector<'a> {
    tree: &'a Tree,
    contexts: BTreeMap<Handle, String>,
}

impl<'a> Collector<'a> {
    pub(super) fn new(tree: &'a Tree) -> Self {
        Self {
            tree,
            contexts: BTreeMap::new(),
        }
    }

    fn context(&mut self, node: Handle) -> String {
        let mut parent = self.tree.parent(node);
        while let Some(node) = parent {
            if matches!(
                self.tree.tag_name(node).as_deref(),
                Some("TR" | "LI" | "ARTICLE")
            ) {
                return self
                    .contexts
                    .entry(node)
                    .or_insert_with(|| prefix(&self.tree.text_content(node), MAX_SIGNAL_CHARS))
                    .clone();
            }
            parent = self.tree.parent(node);
        }
        String::new()
    }

    pub(super) fn hint(&mut self, node: Handle) -> Option<String> {
        let tree = self.tree;
        let image = if tree.node(node).matches("img[src],input[type=image][src]") {
            attribute(tree, node, "src")
        } else {
            descendant_attribute(tree, node, "img[src],input[type=image][src]", "src")
        };
        derive(&Signals {
            data_icon: data_icon(tree, node),
            sprite: sprite(tree, node),
            classes: classes(tree, node),
            image,
            test_id: attribute(tree, node, "data-testid"),
            name: attribute(tree, node, "name"),
            id: attribute(tree, node, "id"),
            context: self.context(node),
        })
    }
}

#[cfg(test)]
#[path = "snapshot_hints_tests.rs"]
mod tests;
