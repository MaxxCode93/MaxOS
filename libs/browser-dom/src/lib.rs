//! A minimal, arena-allocated `no_std` DOM ported from `lucid-softworks/browser`.
//! Nodes are referenced by [`NodeId`] (an index into the arena).

#![no_std]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::ops::Index;

/// Insertion-order attribute map for an HTML/XML element (`no_std`, no external deps).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttrMap(Vec<(String, String)>);

impl AttrMap {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn get(&self, key: &str) -> Option<&String> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut String> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    pub fn insert(&mut self, key: String, val: String) -> Option<String> {
        if let Some((_, existing)) = self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(core::mem::replace(existing, val))
        } else {
            self.0.push((key, val));
            None
        }
    }

    pub fn shift_remove(&mut self, key: &str) -> Option<String> {
        let pos = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(pos).1)
    }

    pub fn swap_remove(&mut self, key: &str) -> Option<String> {
        let pos = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.swap_remove(pos).1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&String, &mut String)> {
        self.0.iter_mut().map(|(k, v)| (&*k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &String> {
        self.0.iter().map(|(_, v)| v)
    }

    pub fn entry(&mut self, key: String) -> Entry<'_> {
        if let Some(idx) = self.0.iter().position(|(k, _)| *k == key) {
            Entry::Occupied(OccupiedEntry { map: self, idx })
        } else {
            Entry::Vacant(VacantEntry { map: self, key })
        }
    }
}

pub enum Entry<'a> {
    Occupied(OccupiedEntry<'a>),
    Vacant(VacantEntry<'a>),
}

pub struct OccupiedEntry<'a> {
    map: &'a mut AttrMap,
    idx: usize,
}

impl<'a> OccupiedEntry<'a> {
    pub fn get(&self) -> &String {
        &self.map.0[self.idx].1
    }
    pub fn get_mut(&mut self) -> &mut String {
        &mut self.map.0[self.idx].1
    }
    pub fn insert(&mut self, val: String) -> String {
        core::mem::replace(&mut self.map.0[self.idx].1, val)
    }
}

pub struct VacantEntry<'a> {
    map: &'a mut AttrMap,
    key: String,
}

impl<'a> VacantEntry<'a> {
    pub fn insert(self, val: String) -> &'a mut String {
        self.map.0.push((self.key, val));
        let last = self.map.0.len() - 1;
        &mut self.map.0[last].1
    }
}

impl<'a> Entry<'a> {
    pub fn or_insert(self, default: String) -> &'a mut String {
        match self {
            Entry::Occupied(o) => &mut o.map.0[o.idx].1,
            Entry::Vacant(v) => v.insert(default),
        }
    }
}

impl Index<&str> for AttrMap {
    type Output = String;
    fn index(&self, key: &str) -> &Self::Output {
        self.get(key).expect("no entry found for key")
    }
}

impl FromIterator<(String, String)> for AttrMap {
    fn from_iter<T: IntoIterator<Item = (String, String)>>(iter: T) -> Self {
        let mut m = AttrMap::new();
        for (k, v) in iter {
            m.insert(k, v);
        }
        m
    }
}

impl IntoIterator for AttrMap {
    type Item = (String, String);
    type IntoIter = alloc::vec::IntoIter<(String, String)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a AttrMap {
    type Item = (&'a String, &'a String);
    type IntoIter = core::iter::Map<core::slice::Iter<'a, (String, String)>, fn(&'a (String, String)) -> (&'a String, &'a String)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

/// Index of a node within a [`Document`]'s arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub usize);

#[derive(Debug, Clone)]
pub enum NodeData {
    /// The root document node.
    Document,
    /// An element, e.g. `<div class="x">`.
    Element(ElementData),
    /// A run of text.
    Text(String),
    /// A comment `<!-- ... -->`.
    Comment(String),
    /// A CDATA section `<![CDATA[ ... ]]>` (nodeType 4).
    Cdata(String),
    /// A `DocumentFragment` — a parentless container whose children move on insertion.
    DocumentFragment,
    /// A `<!DOCTYPE ...>` node (nodeType 10).
    DocumentType(DoctypeData),
    /// A processing instruction `<?target data?>` (nodeType 7).
    ProcessingInstruction(ProcessingInstructionData),
}

#[derive(Debug, Clone)]
pub struct DoctypeData {
    pub name: String,
    pub public_id: String,
    pub system_id: String,
}

#[derive(Debug, Clone)]
pub struct ProcessingInstructionData {
    pub target: String,
    pub data: String,
}

#[derive(Debug, Clone, Default)]
pub struct ElementData {
    /// Dirty input value, separate from the `value` content attribute (the default value).
    pub value: Option<String>,
    pub tag: String,
    pub attrs: AttrMap,
    /// The element's namespace URI. `None` = HTML namespace.
    pub namespace: Option<String>,
}

impl ElementData {
    pub fn current_value(&self) -> Option<&str> {
        self.value
            .as_deref()
            .or_else(|| self.attrs.get("value").map(String::as_str))
    }
    pub fn id(&self) -> Option<&str> {
        self.attrs.get("id").map(String::as_str)
    }
    /// Whitespace-separated class list.
    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.attrs
            .get("class")
            .map(String::as_str)
            .unwrap_or("")
            .split_whitespace()
    }
}

#[derive(Debug, Clone)]
pub struct Node {
    pub data: NodeData,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
}

/// An arena of nodes. Node 0 is always the [`NodeData::Document`] root.
#[derive(Debug, Clone, Default)]
pub struct Document {
    nodes: Vec<Node>,
}

impl Document {
    pub fn new() -> Self {
        let mut doc = Document { nodes: Vec::new() };
        doc.alloc(NodeData::Document, None);
        doc
    }

    /// The document root, always [`NodeId`]`(0)`.
    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    pub fn get(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }

    pub fn get_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.0]
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn prune_invalid(&mut self) {
        let len = self.nodes.len();
        for node in &mut self.nodes {
            node.children.retain(|c| c.0 < len);
            if let Some(p) = node.parent {
                if p.0 >= len {
                    node.parent = None;
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Allocate a node (without linking it as anyone's child) and return its id.
    pub fn alloc(&mut self, data: NodeData, parent: Option<NodeId>) -> NodeId {
        let id = NodeId(self.nodes.len());
        self.nodes.push(Node {
            data,
            parent,
            children: Vec::new(),
        });
        id
    }

    /// Allocate `data` as a child of `parent`, linking both directions.
    pub fn append_child(&mut self, parent: NodeId, data: NodeData) -> NodeId {
        let id = self.alloc(data, Some(parent));
        self.nodes[parent.0].children.push(id);
        id
    }

    /// Convenience: create an element child.
    pub fn append_element(&mut self, parent: NodeId, tag: &str) -> NodeId {
        self.append_child(
            parent,
            NodeData::Element(ElementData {
                value: None,
                tag: tag.to_string(),
                attrs: Default::default(),
                namespace: None,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn builds_a_small_tree() {
        let mut doc = Document::new();
        let root = doc.root();
        let html = doc.append_element(root, "html");
        let body = doc.append_element(html, "body");
        doc.append_child(body, NodeData::Text("hi".into()));

        assert_eq!(doc.get(root).children, vec![html]);
        assert_eq!(doc.get(html).children, vec![body]);
        assert_eq!(doc.get(body).children.len(), 1);
        assert_eq!(doc.get(body).parent, Some(html));
    }
}
