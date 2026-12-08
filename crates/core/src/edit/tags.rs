//! Tagged PDF: edits keep the page's marked content and its logical
//! structure intact. Text redrawn in its own text object is closed and
//! reopened in its marked-content sequences; the pieces get marked-content
//! ids of their own that are added to the structure element of the
//! original, so screen readers and reflow still find all of it. New text
//! becomes a paragraph of the structure; drawn lines and boxes are artifacts.

use lopdf::{Dictionary, Object, ObjectId};

use super::fonts::deref;

/// The document has a logical structure (tagged PDF).
pub(crate) fn is_tagged(doc: &lopdf::Document) -> bool {
    let Ok(root) = doc.catalog() else { return false };
    root.has(b"StructTreeRoot")
}

pub(super) fn struct_root_id(doc: &lopdf::Document) -> Option<ObjectId> {
    doc.catalog().ok()?.get(b"StructTreeRoot").ok()?.as_reference().ok()
}

/// The ParentTree dictionary (followed when indirect) and its id when indirect.
fn parent_tree(doc: &lopdf::Document) -> Option<(Option<ObjectId>, Dictionary)> {
    let root = doc.get_dictionary(struct_root_id(doc)?).ok()?;
    match root.get(b"ParentTree").ok()? {
        Object::Reference(id) => Some((Some(*id), doc.get_dictionary(*id).ok()?.clone())),
        Object::Dictionary(d) => Some((None, d.clone())),
        _ => None,
    }
}

/// Where a number tree keeps the value of `key`: (leaf node id or `None` for
/// the root written inline, index of the value in its /Nums).
fn find_num(doc: &lopdf::Document, node: Option<ObjectId>, dict: &Dictionary, key: i64, depth: usize) -> Option<(Option<ObjectId>, usize)> {
    if depth > 32 {
        return None;
    }
    if let Ok(nums) = dict.get(b"Nums").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
        for i in (0..nums.len()).step_by(2) {
            if nums[i].as_i64().ok() == Some(key) {
                return Some((node, i + 1));
            }
        }
    }
    if let Ok(kids) = dict.get(b"Kids").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
        for k in kids {
            let Ok(id) = k.as_reference() else { continue };
            let Ok(kd) = doc.get_dictionary(id) else { continue };
            if let Ok(lim) = kd.get(b"Limits").and_then(|o| o.as_array()) {
                let (lo, hi) = (lim.first().and_then(|o| o.as_i64().ok()), lim.get(1).and_then(|o| o.as_i64().ok()));
                if lo.is_some_and(|lo| key < lo) || hi.is_some_and(|hi| key > hi) {
                    continue;
                }
            }
            if let Some(r) = find_num(doc, Some(id), kd, key, depth + 1) {
                return Some(r);
            }
        }
    }
    None
}

/// The page's array of structure elements by marked-content id, as an object
/// id (made indirect when it was written inline).
fn page_array(doc: &mut lopdf::Document, page_id: ObjectId, create: bool) -> Option<ObjectId> {
    let sp = doc.get_dictionary(page_id).ok()?.get(b"StructParents").ok().and_then(|o| o.as_i64().ok());
    let (tree_id, tree) = parent_tree(doc)?;
    if let Some(sp) = sp {
        let (node, idx) = find_num(doc, tree_id, &tree, sp, 0)?;
        let value = match node {
            Some(n) => doc.get_dictionary(n).ok()?.get(b"Nums").ok()?.as_array().ok()?.get(idx)?.clone(),
            None => deref(doc, tree.get(b"Nums").ok()?).as_array().ok()?.get(idx)?.clone(),
        };
        return match value {
            Object::Reference(id) => Some(id),
            Object::Array(a) => {
                let id = doc.add_object(Object::Array(a));
                set_num_value(doc, tree_id, node, idx, Object::Reference(id));
                Some(id)
            }
            _ => None,
        };
    }
    if !create {
        return None;
    }
    // A page without marked content in the structure: give it a key.
    let arr = doc.add_object(Object::Array(Vec::new()));
    let next = push_num(doc, Object::Reference(arr))?;
    doc.get_dictionary_mut(page_id).ok()?.set("StructParents", next);
    Some(arr)
}

/// Adds `value` to the parent tree under a new key, which it returns.
fn push_num(doc: &mut lopdf::Document, value: Object) -> Option<i64> {
    let (tree_id, tree) = parent_tree(doc)?;
    let root_id = struct_root_id(doc)?;
    let next = doc.get_dictionary(root_id).ok()?.get(b"ParentTreeNextKey").ok().and_then(|o| o.as_i64().ok()).unwrap_or_else(|| max_key(doc, tree_id, &tree, 0) + 1);
    // Add to the root's /Nums, or to the last leaf.
    let mut leaf = tree_id;
    let mut d = tree.clone();
    for _ in 0..32 {
        if d.has(b"Nums") {
            break;
        }
        let Some(last) = d.get(b"Kids").ok().map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()).and_then(|k| k.last()).and_then(|o| o.as_reference().ok()) else { break };
        leaf = Some(last);
        d = doc.get_dictionary(last).ok()?.clone();
    }
    match leaf {
        Some(id) if leaf != tree_id || tree_id.is_some() => {
            let dict = doc.get_dictionary_mut(id).ok()?;
            let mut nums = dict.get(b"Nums").ok().and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
            nums.push(Object::Integer(next));
            nums.push(value.clone());
            dict.set("Nums", Object::Array(nums));
            if let Ok(Object::Array(lim)) = dict.get_mut(b"Limits") {
                if lim.len() == 2 {
                    lim[1] = Object::Integer(next);
                }
            }
        }
        _ => {
            let root = doc.get_dictionary_mut(root_id).ok()?;
            if let Ok(Object::Dictionary(t)) = root.get_mut(b"ParentTree") {
                let mut nums = t.get(b"Nums").ok().and_then(|o| o.as_array().ok()).cloned().unwrap_or_default();
                nums.push(Object::Integer(next));
                nums.push(value.clone());
                t.set("Nums", Object::Array(nums));
            }
        }
    }
    doc.get_dictionary_mut(root_id).ok()?.set("ParentTreeNextKey", next + 1);
    Some(next)
}

fn max_key(doc: &lopdf::Document, _node: Option<ObjectId>, dict: &Dictionary, depth: usize) -> i64 {
    let mut m = -1;
    if depth > 32 {
        return m;
    }
    if let Ok(nums) = dict.get(b"Nums").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
        for i in (0..nums.len()).step_by(2) {
            m = m.max(nums[i].as_i64().unwrap_or(-1));
        }
    }
    if let Ok(kids) = dict.get(b"Kids").map(|o| deref(doc, o)).and_then(|o| o.as_array()) {
        for k in kids {
            if let Ok(d) = k.as_reference().and_then(|id| doc.get_dictionary(id)) {
                m = m.max(max_key(doc, None, d, depth + 1));
            }
        }
    }
    m
}

fn set_num_value(doc: &mut lopdf::Document, tree_id: Option<ObjectId>, node: Option<ObjectId>, idx: usize, v: Object) {
    let nums = match node {
        Some(n) => doc.get_dictionary_mut(n).ok().and_then(|d| d.get_mut(b"Nums").ok()),
        None => match tree_id {
            Some(t) => doc.get_dictionary_mut(t).ok().and_then(|d| d.get_mut(b"Nums").ok()),
            None => None,
        },
    };
    if let Some(Object::Array(a)) = nums {
        if idx < a.len() {
            a[idx] = v;
        }
    }
}

/// Sets entry `i` of an array object, padding with null.
fn set_entry(doc: &mut lopdf::Document, arr: ObjectId, i: usize, v: Object) {
    if let Ok(Object::Array(a)) = doc.get_object_mut(arr) {
        while a.len() <= i {
            a.push(Object::Null);
        }
        a[i] = v;
    }
}

/// Adds marked-content id `new` to the structure element that `orig`
/// belongs to (right after `orig` in its kids).
pub(crate) fn add_split(doc: &mut lopdf::Document, page_id: ObjectId, orig: i64, new: i64) {
    let Some(arr) = page_array(doc, page_id, false) else { return };
    let Some(elem) = doc.get_object(arr).ok().and_then(|o| o.as_array().ok()).and_then(|a| a.get(orig as usize)).and_then(|o| o.as_reference().ok()) else { return };
    set_entry(doc, arr, new as usize, Object::Reference(elem));
    let Ok(e) = doc.get_dictionary_mut(elem) else { return };
    // The element's kids: an integer, a marked-content reference or an array of them.
    let is = |o: &Object| match o {
        Object::Integer(i) => *i == orig,
        Object::Dictionary(d) => d.get(b"MCID").ok().and_then(|m| m.as_i64().ok()) == Some(orig),
        _ => false,
    };
    let page_of = |o: &Object| match o {
        Object::Dictionary(d) => d.get(b"Pg").ok().cloned(),
        _ => None,
    };
    let make = |old: &Object| match page_of(old) {
        Some(pg) => {
            let mut d = Dictionary::new();
            d.set("Type", Object::Name(b"MCR".to_vec()));
            d.set("Pg", pg);
            d.set("MCID", new);
            Object::Dictionary(d)
        }
        None => Object::Integer(new),
    };
    match e.get(b"K").ok().cloned() {
        Some(Object::Array(mut kids)) => {
            let at = kids.iter().position(is).map(|i| i + 1).unwrap_or(kids.len());
            let item = kids.get(at.saturating_sub(1)).map(make).unwrap_or(Object::Integer(new));
            kids.insert(at, item);
            e.set("K", Object::Array(kids));
        }
        Some(k) => {
            let item = make(&k);
            e.set("K", Object::Array(vec![k, item]));
        }
        None => e.set("K", Object::Integer(new)),
    }
}

/// Makes marked-content id `mcid` on the page a new paragraph (`role`) of
/// the structure, after the last element of the page (or at the end of the
/// document's top element).
pub(crate) fn add_new(doc: &mut lopdf::Document, page_id: ObjectId, mcid: i64, role: &str) {
    let Some(arr) = page_array(doc, page_id, true) else { return };
    let Some(root_id) = struct_root_id(doc) else { return };
    // A parent: that of the page's last element, else the top element.
    let last_elem = doc.get_object(arr).ok().and_then(|o| o.as_array().ok()).and_then(|a| a.iter().rev().find_map(|o| o.as_reference().ok()));
    let parent = last_elem
        .and_then(|e| doc.get_dictionary(e).ok()?.get(b"P").ok()?.as_reference().ok())
        .filter(|p| *p != root_id)
        .or_else(|| {
            let k = doc.get_dictionary(root_id).ok()?.get(b"K").ok()?;
            match deref(doc, k) {
                Object::Array(a) => a.first()?.as_reference().ok(),
                Object::Dictionary(_) => k.as_reference().ok(),
                _ => None,
            }
        })
        .unwrap_or(root_id);
    let mut d = Dictionary::new();
    d.set("Type", Object::Name(b"StructElem".to_vec()));
    d.set("S", Object::Name(role.as_bytes().to_vec()));
    d.set("P", parent);
    d.set("Pg", page_id);
    d.set("K", mcid);
    let id = doc.add_object(d);
    set_entry(doc, arr, mcid as usize, Object::Reference(id));
    if let Ok(p) = doc.get_dictionary_mut(parent) {
        let mut kids = match p.get(b"K").ok().cloned() {
            Some(Object::Array(a)) => a,
            Some(o) => vec![o],
            None => Vec::new(),
        };
        let at = last_elem.and_then(|e| kids.iter().position(|k| matches!(k, Object::Reference(r) if *r == e))).map(|i| i + 1).unwrap_or(kids.len());
        kids.insert(at, Object::Reference(id));
        p.set("K", Object::Array(kids));
    }
}

/// Puts annotation `annot` of page `page_id` in the structure: a new
/// element of `role` (Form for a form field, Link, Annot) at the end of the
/// document's top element, holding the annotation (OBJR).
pub(crate) fn add_annot(doc: &mut lopdf::Document, page_id: ObjectId, annot: ObjectId, role: &str) -> Option<()> {
    let root_id = struct_root_id(doc)?;
    let top = {
        let k = doc.get_dictionary(root_id).ok()?.get(b"K").ok()?;
        match deref(doc, k) {
            Object::Array(a) => a.first().and_then(|o| o.as_reference().ok()),
            Object::Dictionary(_) => k.as_reference().ok(),
            _ => None,
        }
    }
    .unwrap_or(root_id);
    let mut objr = Dictionary::new();
    objr.set("Type", Object::Name(b"OBJR".to_vec()));
    objr.set("Obj", annot);
    objr.set("Pg", page_id);
    let mut d = Dictionary::new();
    d.set("Type", Object::Name(b"StructElem".to_vec()));
    d.set("S", Object::Name(role.as_bytes().to_vec()));
    d.set("P", top);
    d.set("Pg", page_id);
    d.set("K", Object::Array(vec![Object::Dictionary(objr)]));
    let elem = doc.add_object(d);
    let key = push_num(doc, Object::Reference(elem))?;
    let p = doc.get_dictionary_mut(top).ok()?;
    let mut kids = match p.get(b"K").ok().cloned() {
        Some(Object::Array(a)) => a,
        Some(o) => vec![o],
        None => Vec::new(),
    };
    kids.push(Object::Reference(elem));
    p.set("K", Object::Array(kids));
    doc.get_dictionary_mut(annot).ok()?.set("StructParent", key);
    Some(())
}

/// The highest marked-content id the page's structure knows of.
pub(crate) fn page_max_mcid(doc: &mut lopdf::Document, page_id: ObjectId) -> i64 {
    page_array(doc, page_id, false).and_then(|a| doc.get_object(a).ok()?.as_array().ok().map(|v| v.len() as i64 - 1)).unwrap_or(-1)
}

/// Roles that sit inside a block (a paragraph, heading or list item):
/// text marked with them belongs to the enclosing block.
pub(super) const INLINE: &[&str] = &[
    "Span", "Quote", "Note", "Reference", "BibEntry", "Code", "Link", "Annot", "Ruby", "RB", "RT", "RP", "Warichu", "WT", "WP", "Em", "Strong", "Sub", "Lbl", "LBody",
];

/// The standard role of a structure element (custom roles followed through the RoleMap).
pub(super) fn role_of(doc: &lopdf::Document, role_map: Option<&Dictionary>, elem: &Dictionary) -> Option<String> {
    let mut s = elem.get(b"S").ok()?.as_name().ok()?.to_vec();
    for _ in 0..8 {
        match role_map.and_then(|m| m.get(&s).ok()).map(|o| deref(doc, o)).and_then(|o| o.as_name().ok()) {
            Some(n) if n != s.as_slice() => s = n.to_vec(),
            _ => break,
        }
    }
    Some(String::from_utf8_lossy(&s).into_owned())
}

/// For the page's marked-content ids: the block-level structure element
/// the content belongs to (a paragraph, heading, list item, table cell …)
/// and its standard role.
pub(crate) fn page_blocks(doc: &lopdf::Document, page_id: ObjectId) -> std::collections::HashMap<i64, (ObjectId, String)> {
    let mut out = std::collections::HashMap::new();
    let Some(root_id) = struct_root_id(doc) else { return out };
    let Ok(root) = doc.get_dictionary(root_id) else { return out };
    let role_map = root.get(b"RoleMap").ok().map(|o| deref(doc, o)).and_then(|o| o.as_dict().ok());
    let Some(sp) = doc.get_dictionary(page_id).ok().and_then(|d| d.get(b"StructParents").ok()).and_then(|o| o.as_i64().ok()) else { return out };
    let Some((tree_id, tree)) = parent_tree(doc) else { return out };
    let Some((node, idx)) = find_num(doc, tree_id, &tree, sp, 0) else { return out };
    let nums = match node {
        Some(n) => doc.get_dictionary(n).ok().and_then(|d| d.get(b"Nums").ok()),
        None => tree.get(b"Nums").ok(),
    };
    let Some(arr) = nums.map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()).and_then(|a| a.get(idx)).map(|o| deref(doc, o)).and_then(|o| o.as_array().ok()) else { return out };
    let mut cache: std::collections::HashMap<ObjectId, Option<(ObjectId, String)>> = std::collections::HashMap::new();
    for (mcid, e) in arr.iter().enumerate() {
        let Ok(mut id) = e.as_reference() else { continue };
        let start = id;
        if let Some(v) = cache.get(&start) {
            if let Some(v) = v {
                out.insert(mcid as i64, v.clone());
            }
            continue;
        }
        let mut found = None;
        for _ in 0..32 {
            let Ok(d) = doc.get_dictionary(id) else { break };
            let Some(role) = role_of(doc, role_map, d) else { break };
            let parent = d.get(b"P").ok().and_then(|o| o.as_reference().ok()).filter(|p| *p != root_id);
            let parent_is_elem = parent.and_then(|p| doc.get_dictionary(p).ok()).is_some_and(|pd| pd.has(b"S"));
            if INLINE.contains(&role.as_str()) && parent_is_elem {
                id = parent.unwrap();
                continue;
            }
            found = Some((id, role));
            break;
        }
        cache.insert(start, found.clone());
        if let Some(v) = found {
            out.insert(mcid as i64, v);
        }
    }
    out
}
