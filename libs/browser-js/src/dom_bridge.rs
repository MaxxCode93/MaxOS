//! Live DOM bridge between `js-lite` (`Interpreter`) and `maxos-browser-dom`.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use maxos_browser_dom::{self as dom, ElementData, NodeData, NodeId};
use maxos_browser_html as bhtml;

use crate::eval::Value;

pub(crate) const DOM_ID_KEY: &str = "__dom_id";
pub(crate) const DOM_STYLE_FOR_KEY: &str = "__dom_style_for";

pub(crate) fn extract_dom_id(map: &BTreeMap<String, Value>) -> Option<NodeId> {
    match map.get(DOM_ID_KEY) {
        Some(Value::Number(n)) if *n >= 0.0 => Some(NodeId(*n as usize)),
        _ => None,
    }
}

pub(crate) fn node_to_js(doc: &dom::Document, nid: NodeId) -> Value {
    if nid.0 >= doc.len() {
        return Value::Null;
    }
    let mut obj = BTreeMap::new();
    obj.insert(String::from(DOM_ID_KEY), Value::Number(nid.0 as f64));
    match &doc.get(nid).data {
        NodeData::Element(el) => {
            obj.insert(String::from("nodeType"), Value::Number(1.0));
            obj.insert(String::from("tagName"), Value::Str(el.tag.to_ascii_uppercase()));
            obj.insert(String::from("nodeName"), Value::Str(el.tag.to_ascii_uppercase()));
            obj.insert(String::from("id"), Value::Str(el.id().unwrap_or("").to_string()));
            obj.insert(
                String::from("className"),
                Value::Str(el.attrs.get("class").map(String::as_str).unwrap_or("").to_string()),
            );
            if let Some(v) = el.current_value() {
                obj.insert(String::from("value"), Value::Str(v.to_string()));
            }
            let mut style_obj = BTreeMap::new();
            style_obj.insert(String::from(DOM_STYLE_FOR_KEY), Value::Number(nid.0 as f64));
            if let Some(st) = el.attrs.get("style") {
                for item in st.split(';') {
                    if let Some((k, v)) = item.split_once(':') {
                        style_obj.insert(css_to_camel(k.trim()), Value::Str(v.trim().to_string()));
                    }
                }
            }
            obj.insert(String::from("style"), Value::Object(style_obj));
        }
        NodeData::Text(t) | NodeData::Cdata(t) => {
            obj.insert(String::from("nodeType"), Value::Number(3.0));
            obj.insert(String::from("nodeValue"), Value::Str(t.clone()));
            obj.insert(String::from("textContent"), Value::Str(t.clone()));
        }
        NodeData::Document => {
            obj.insert(String::from("nodeType"), Value::Number(9.0));
        }
        _ => {
            obj.insert(String::from("nodeType"), Value::Number(8.0));
        }
    }
    Value::Object(obj)
}

fn css_to_camel(prop: &str) -> String {
    let mut out = String::new();
    let mut upper_next = false;
    for ch in prop.chars() {
        if ch == '-' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

fn camel_to_css(prop: &str) -> String {
    let mut out = String::new();
    for ch in prop.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn find_tag(doc: &dom::Document, tag_lower: &str) -> Option<NodeId> {
    for i in 0..doc.len() {
        let nid = NodeId(i);
        if let NodeData::Element(el) = &doc.get(nid).data {
            if el.tag == tag_lower {
                return Some(nid);
            }
        }
    }
    None
}

pub(crate) fn get_element_by_id(doc: &dom::Document, id: &str) -> Option<NodeId> {
    for i in 0..doc.len() {
        let nid = NodeId(i);
        if let NodeData::Element(el) = &doc.get(nid).data {
            if el.id() == Some(id) {
                return Some(nid);
            }
        }
    }
    None
}

fn matches_simple_selector(el: &ElementData, sel: &str) -> bool {
    let s = sel.trim();
    if s.is_empty() {
        return false;
    }
    if s == "*" {
        return true;
    }
    // Split tag, #id, .class parts
    let mut rest = s;
    let mut req_tag: Option<&str> = None;
    let mut req_id: Option<&str> = None;
    let mut req_classes: Vec<&str> = Vec::new();

    if !rest.starts_with('.') && !rest.starts_with('#') {
        let end = rest.find(['.', '#', '[']).unwrap_or(rest.len());
        req_tag = Some(&rest[..end]);
        rest = &rest[end..];
    }
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('#') {
            let end = after.find(['.', '#', '[']).unwrap_or(after.len());
            req_id = Some(&after[..end]);
            rest = &after[end..];
        } else if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '#', '[']).unwrap_or(after.len());
            req_classes.push(&after[..end]);
            rest = &after[end..];
        } else {
            break;
        }
    }

    if let Some(t) = req_tag {
        if !el.tag.eq_ignore_ascii_case(t) {
            return false;
        }
    }
    if let Some(id) = req_id {
        if el.id() != Some(id) {
            return false;
        }
    }
    for cls in req_classes {
        if !el.classes().any(|c| c == cls) {
            return false;
        }
    }
    true
}

pub(crate) fn query_selector_all(doc: &dom::Document, root: NodeId, selector: &str) -> Vec<NodeId> {
    let mut out = Vec::new();
    for sel_part in selector.split(',') {
        let chain: Vec<&str> = sel_part.split_whitespace().collect();
        if chain.is_empty() {
            continue;
        }
        let target_sel = chain[chain.len() - 1];
        let mut stack = vec![root];
        while let Some(nid) = stack.pop() {
            if nid != root {
                if let NodeData::Element(el) = &doc.get(nid).data {
                    if matches_simple_selector(el, target_sel) && ancestors_match(doc, nid, &chain[..chain.len() - 1]) {
                        if !out.contains(&nid) {
                            out.push(nid);
                        }
                    }
                }
            }
            for &ch in doc.get(nid).children.iter().rev() {
                stack.push(ch);
            }
        }
    }
    out
}

fn ancestors_match(doc: &dom::Document, mut nid: NodeId, chain: &[&str]) -> bool {
    if chain.is_empty() {
        return true;
    }
    let mut idx = chain.len();
    while idx > 0 {
        let want = chain[idx - 1];
        if want == ">" {
            idx -= 1;
            continue;
        }
        let mut found = false;
        while let Some(p) = doc.get(nid).parent {
            nid = p;
            if let NodeData::Element(el) = &doc.get(nid).data {
                if matches_simple_selector(el, want) {
                    found = true;
                    break;
                }
            }
        }
        if !found {
            return false;
        }
        idx -= 1;
    }
    true
}

pub(crate) fn get_elements_by_tag(doc: &dom::Document, root: NodeId, tag: &str) -> Vec<NodeId> {
    let mut out = Vec::new();
    let all = tag == "*";
    let mut stack = vec![root];
    while let Some(nid) = stack.pop() {
        if nid != root {
            if let NodeData::Element(el) = &doc.get(nid).data {
                if all || el.tag.eq_ignore_ascii_case(tag) {
                    out.push(nid);
                }
            }
        }
        for &ch in doc.get(nid).children.iter().rev() {
            stack.push(ch);
        }
    }
    out
}

pub(crate) fn get_elements_by_class(doc: &dom::Document, root: NodeId, cls: &str) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(nid) = stack.pop() {
        if nid != root {
            if let NodeData::Element(el) = &doc.get(nid).data {
                if el.classes().any(|c| c == cls) {
                    out.push(nid);
                }
            }
        }
        for &ch in doc.get(nid).children.iter().rev() {
            stack.push(ch);
        }
    }
    out
}

pub(crate) fn text_content(doc: &dom::Document, nid: NodeId) -> String {
    let mut out = String::new();
    let mut stack = vec![nid];
    while let Some(cur) = stack.pop() {
        match &doc.get(cur).data {
            NodeData::Text(t) | NodeData::Cdata(t) => out.push_str(t),
            _ => {
                for &ch in doc.get(cur).children.iter().rev() {
                    stack.push(ch);
                }
            }
        }
    }
    out
}

pub(crate) fn set_text_content(doc: &mut dom::Document, nid: NodeId, text: &str) {
    for ch in core::mem::take(&mut doc.get_mut(nid).children) {
        doc.get_mut(ch).parent = None;
    }
    if !text.is_empty() {
        doc.append_child(nid, NodeData::Text(String::from(text)));
    }
}

pub(crate) fn set_inner_html(doc: &mut dom::Document, nid: NodeId, html_src: &str) {
    for ch in core::mem::take(&mut doc.get_mut(nid).children) {
        doc.get_mut(ch).parent = None;
    }
    let frag = bhtml::parse(html_src);
    if let Some(body) = find_tag(&frag, "body") {
        let children = frag.get(body).children.clone();
        for ch in children {
            clone_subtree(&frag, ch, doc, nid);
        }
    }
}

fn clone_subtree(src: &dom::Document, src_id: NodeId, dst: &mut dom::Document, dst_parent: NodeId) {
    let data = src.get(src_id).data.clone();
    let new_id = dst.append_child(dst_parent, data);
    for &ch in &src.get(src_id).children {
        clone_subtree(src, ch, dst, new_id);
    }
}

pub(crate) fn append_child(doc: &mut dom::Document, parent: NodeId, child: NodeId) {
    if parent.0 >= doc.len() || child.0 >= doc.len() || parent == child {
        return;
    }
    if let Some(old_parent) = doc.get(child).parent {
        doc.get_mut(old_parent).children.retain(|&c| c != child);
    }
    doc.get_mut(child).parent = Some(parent);
    if !doc.get(parent).children.contains(&child) {
        doc.get_mut(parent).children.push(child);
    }
}

pub(crate) fn remove_child(doc: &mut dom::Document, parent: NodeId, child: NodeId) {
    if parent.0 >= doc.len() || child.0 >= doc.len() {
        return;
    }
    doc.get_mut(parent).children.retain(|&c| c != child);
    if doc.get(child).parent == Some(parent) {
        doc.get_mut(child).parent = None;
    }
}

pub(crate) fn set_inline_style(doc: &mut dom::Document, nid: NodeId, prop: &str, val: &str) {
    if nid.0 >= doc.len() {
        return;
    }
    let css_prop = camel_to_css(prop);
    if let NodeData::Element(el) = &mut doc.get_mut(nid).data {
        let existing = el.attrs.get("style").cloned().unwrap_or_default();
        let mut pairs: Vec<(String, String)> = Vec::new();
        for item in existing.split(';') {
            if let Some((k, v)) = item.split_once(':') {
                let kt = k.trim().to_ascii_lowercase();
                if !kt.is_empty() && kt != css_prop {
                    pairs.push((kt, v.trim().to_string()));
                }
            }
        }
        if !val.trim().is_empty() {
            pairs.push((css_prop, val.trim().to_string()));
        }
        let joined: Vec<String> = pairs.into_iter().map(|(k, v)| format!("{k}:{v}")).collect();
        el.attrs.insert(String::from("style"), joined.join(";"));
    }
}
