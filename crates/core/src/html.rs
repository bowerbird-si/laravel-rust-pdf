//! W3C HTML5 document parsing and safe arena DOM representation.
//!
//! Uses `html5ever` with a zero-`unsafe`, arena-backed [`TreeSink`] that enforces
//! byte and nesting-depth quotas and extracts document metadata and stylesheets.

use std::borrow::Cow;
use std::cell::{Ref, RefCell};

use encoding_rs::Encoding;
use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Attribute, LocalName, Namespace, ParseOpts, QualName, parse_document};

use crate::error::{PdfError, Result};
use crate::options::DocumentInfo;

/// Arena index of a DOM node.
pub(crate) type NodeId = usize;

/// Data held by a single DOM node.
#[derive(Debug, Clone)]
pub(crate) enum NodeKind {
    Document,
    Element {
        qual_name: QualName,
        tag: String,
        attrs: Vec<(String, String)>,
        template_contents: Option<NodeId>,
    },
    Text(String),
    Comment,
}

/// A single node stored in [`DomTree`].
#[derive(Debug, Clone)]
pub(crate) struct DomNode {
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
    pub(crate) kind: NodeKind,
}

/// Arena-allocated HTML5 DOM tree.
#[derive(Debug, Clone)]
pub(crate) struct DomTree {
    pub(crate) nodes: Vec<DomNode>,
}

impl DomTree {
    pub(crate) fn root(&self) -> NodeId {
        0
    }

    pub(crate) fn node(&self, id: NodeId) -> &DomNode {
        &self.nodes[id]
    }

    pub(crate) fn tag_name(&self, id: NodeId) -> Option<&str> {
        match &self.nodes[id].kind {
            NodeKind::Element { tag, .. } => Some(tag.as_str()),
            _ => None,
        }
    }

    pub(crate) fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        match &self.nodes[id].kind {
            NodeKind::Element { attrs, .. } => attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str()),
            _ => None,
        }
    }

    pub(crate) fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.collect_text(id, &mut out);
        out
    }

    fn collect_text(&self, id: NodeId, out: &mut String) {
        match &self.nodes[id].kind {
            NodeKind::Text(t) => out.push_str(t),
            NodeKind::Document | NodeKind::Element { .. } => {
                for &child in &self.nodes[id].children {
                    self.collect_text(child, out);
                }
            }
            NodeKind::Comment => {}
        }
    }

    /// Serializes an element subtree (such as inline `<svg>`) back to valid XML.
    pub(crate) fn serialize_xml(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.write_xml(id, &mut out);
        out
    }

    fn write_xml(&self, id: NodeId, out: &mut String) {
        match &self.nodes[id].kind {
            NodeKind::Element { qual_name, attrs, .. } => {
                let name = qual_name.local.as_ref();
                out.push('<');
                out.push_str(name);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    for ch in v.chars() {
                        match ch {
                            '&' => out.push_str("&amp;"),
                            '<' => out.push_str("&lt;"),
                            '>' => out.push_str("&gt;"),
                            '"' => out.push_str("&quot;"),
                            other => out.push(other),
                        }
                    }
                    out.push('"');
                }
                if self.nodes[id].children.is_empty() {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    for &child in &self.nodes[id].children {
                        self.write_xml(child, out);
                    }
                    out.push_str("</");
                    out.push_str(name);
                    out.push('>');
                }
            }
            NodeKind::Text(t) => {
                for ch in t.chars() {
                    match ch {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        other => out.push(other),
                    }
                }
            }
            NodeKind::Document => {
                for &child in &self.nodes[id].children {
                    self.write_xml(child, out);
                }
            }
            NodeKind::Comment => {}
        }
    }

    /// Validates that DOM nesting depth does not exceed `max_depth`.
    pub(crate) fn check_depth(&self, max_depth: usize) -> Result<()> {
        let mut stack = vec![(self.root(), 0usize)];
        while let Some((id, depth)) = stack.pop() {
            if depth > max_depth {
                return Err(PdfError::LimitExceeded(format!(
                    "HTML element nesting depth exceeded limit of {max_depth}"
                )));
            }
            for &child in &self.nodes[id].children {
                let next_depth = if matches!(self.nodes[child].kind, NodeKind::Element { .. }) {
                    depth + 1
                } else {
                    depth
                };
                stack.push((child, next_depth));
            }
        }
        Ok(())
    }

    /// Extracts `<title>` and `<meta>` metadata, `<style>` text, and `<link rel="stylesheet">` hrefs.
    pub(crate) fn extract_head_assets(&self) -> (DocumentInfo, Vec<String>, Vec<String>) {
        let mut info = DocumentInfo::default();
        let mut inline_styles = Vec::new();
        let mut linked_styles = Vec::new();
        let mut seen_title = false;

        let mut stack = vec![self.root()];
        while let Some(id) = stack.pop() {
            if let NodeKind::Element { tag, .. } = &self.nodes[id].kind {
                match tag.as_str() {
                    "title" if !seen_title => {
                        let text = self.text_content(id).trim().to_owned();
                        if !text.is_empty() {
                            info.title = Some(text);
                            seen_title = true;
                        }
                    }
                    "meta" => {
                        if let (Some(name), Some(content)) = (self.attr(id, "name"), self.attr(id, "content"))
                        {
                            let val = content.trim().to_owned();
                            if !val.is_empty() {
                                match name.trim().to_ascii_lowercase().as_str() {
                                    "author" => info.author = Some(val),
                                    "description" => info.subject = Some(val),
                                    "keywords" => info.keywords = Some(val),
                                    _ => {}
                                }
                            }
                        }
                    }
                    "style" => {
                        inline_styles.push(self.text_content(id));
                    }
                    "link" => {
                        let is_stylesheet = self.attr(id, "rel").is_some_and(|r| {
                            r.split_ascii_whitespace()
                                .any(|t| t.eq_ignore_ascii_case("stylesheet"))
                        });
                        if is_stylesheet && let Some(href) = self.attr(id, "href") {
                            let h = href.trim();
                            if !h.is_empty() {
                                linked_styles.push(h.to_owned());
                            }
                        }
                    }
                    "script" | "noscript" | "template" => continue,
                    _ => {}
                }
            }
            for &child in self.nodes[id].children.iter().rev() {
                stack.push(child);
            }
        }

        (info, inline_styles, linked_styles)
    }

    /// Finds the `<body>` element if present, otherwise returns the document root.
    pub(crate) fn body_or_root(&self) -> NodeId {
        let mut stack = vec![self.root()];
        while let Some(id) = stack.pop() {
            if self.tag_name(id) == Some("body") {
                return id;
            }
            for &child in self.nodes[id].children.iter().rev() {
                stack.push(child);
            }
        }
        self.root()
    }
}

/// Decodes raw HTML bytes using an explicit encoding label (for example `"UTF-8"`, `"ISO-8859-1"`).
pub(crate) fn decode_html_bytes(bytes: &[u8], encoding_label: Option<&str>) -> Result<String> {
    let label = encoding_label.unwrap_or("utf-8").trim();
    let enc = Encoding::for_label(label.as_bytes())
        .ok_or_else(|| PdfError::UnsupportedEncoding(format!("unsupported encoding {label:?}")))?;
    let (cow, _, _) = enc.decode(bytes);
    Ok(cow.into_owned())
}

/// Applies the `convert_entities` compatibility substitution for named euro and pound entities.
///
/// HTML5 natively decodes `&euro;` and `&pound;`; this helper also preserves PHP's
/// `convert_entities` behaviour when raw currency entities appear in text.
pub(crate) fn preprocess_html(html: &str, convert_entities: bool) -> Cow<'_, str> {
    if !convert_entities || (!html.contains("&euro;") && !html.contains("&pound;")) {
        return Cow::Borrowed(html);
    }
    Cow::Owned(html.replace("&euro;", "&#8364;").replace("&pound;", "&#163;"))
}

/// Parses an HTML5 string into a [`DomTree`], enforcing byte and nesting depth limits.
pub(crate) fn parse_html(
    html: &str,
    max_html_bytes: usize,
    max_nesting_depth: usize,
    convert_entities: bool,
) -> Result<DomTree> {
    if html.len() > max_html_bytes {
        return Err(PdfError::LimitExceeded(format!(
            "HTML input size ({} bytes) exceeds limit of {max_html_bytes} bytes",
            html.len()
        )));
    }
    let prepared = preprocess_html(html, convert_entities);
    let sink = ArenaSink::new();
    let tree = parse_document(sink, ParseOpts::default()).one(prepared.as_ref());
    tree.check_depth(max_nesting_depth)?;
    Ok(tree)
}

#[derive(Debug)]
struct ArenaElemName<'a> {
    nodes: Ref<'a, Vec<DomNode>>,
    id: NodeId,
}

impl html5ever::interface::ElemName for ArenaElemName<'_> {
    fn ns(&self) -> &Namespace {
        match &self.nodes[self.id].kind {
            NodeKind::Element { qual_name, .. } => &qual_name.ns,
            _ => unreachable!("elem_name only called on element nodes"),
        }
    }

    fn local_name(&self) -> &LocalName {
        match &self.nodes[self.id].kind {
            NodeKind::Element { qual_name, .. } => &qual_name.local,
            _ => unreachable!("elem_name only called on element nodes"),
        }
    }
}

struct ArenaSink {
    nodes: RefCell<Vec<DomNode>>,
}

impl ArenaSink {
    fn new() -> Self {
        Self {
            nodes: RefCell::new(vec![DomNode {
                parent: None,
                children: Vec::new(),
                kind: NodeKind::Document,
            }]),
        }
    }

    fn push_node(&self, kind: NodeKind) -> NodeId {
        let mut nodes = self.nodes.borrow_mut();
        let id = nodes.len();
        nodes.push(DomNode {
            parent: None,
            children: Vec::new(),
            kind,
        });
        id
    }

    fn detach(&self, id: NodeId) {
        let mut nodes = self.nodes.borrow_mut();
        if let Some(parent) = nodes[id].parent.take() {
            nodes[parent].children.retain(|&c| c != id);
        }
    }
}

impl TreeSink for ArenaSink {
    type Handle = NodeId;
    type Output = DomTree;
    type ElemName<'a>
        = ArenaElemName<'a>
    where
        Self: 'a;

    fn finish(self) -> Self::Output {
        DomTree {
            nodes: self.nodes.into_inner(),
        }
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> Self::Handle {
        0
    }

    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> Self::ElemName<'a> {
        ArenaElemName {
            nodes: self.nodes.borrow(),
            id: *target,
        }
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Self::Handle {
        let template_contents = if flags.template {
            Some(self.push_node(NodeKind::Document))
        } else {
            None
        };
        let tag = name.local.to_string().to_ascii_lowercase();
        let attr_pairs = attrs
            .into_iter()
            .map(|a| (a.name.local.to_string(), a.value.to_string()))
            .collect();
        self.push_node(NodeKind::Element {
            qual_name: name,
            tag,
            attrs: attr_pairs,
            template_contents,
        })
    }

    fn create_comment(&self, _text: StrTendril) -> Self::Handle {
        self.push_node(NodeKind::Comment)
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Self::Handle {
        self.push_node(NodeKind::Comment)
    }

    fn append(&self, parent: &Self::Handle, child: NodeOrText<Self::Handle>) {
        match child {
            NodeOrText::AppendNode(id) => {
                self.detach(id);
                let mut nodes = self.nodes.borrow_mut();
                nodes[id].parent = Some(*parent);
                nodes[*parent].children.push(id);
            }
            NodeOrText::AppendText(text) => {
                let mut nodes = self.nodes.borrow_mut();
                if let Some(&last) = nodes[*parent].children.last()
                    && let NodeKind::Text(ref mut existing) = nodes[last].kind
                {
                    existing.push_str(text.as_ref());
                    return;
                }
                let id = nodes.len();
                nodes.push(DomNode {
                    parent: Some(*parent),
                    children: Vec::new(),
                    kind: NodeKind::Text(text.to_string()),
                });
                nodes[*parent].children.push(id);
            }
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &Self::Handle,
        prev_element: &Self::Handle,
        child: NodeOrText<Self::Handle>,
    ) {
        let has_parent = self.nodes.borrow()[*element].parent.is_some();
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _name: StrTendril, _public_id: StrTendril, _system_id: StrTendril) {}

    fn get_template_contents(&self, target: &Self::Handle) -> Self::Handle {
        match self.nodes.borrow()[*target].kind {
            NodeKind::Element {
                template_contents: Some(id),
                ..
            } => id,
            _ => 0,
        }
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Self::Handle, new_node: NodeOrText<Self::Handle>) {
        let Some(parent) = self.nodes.borrow()[*sibling].parent else {
            return;
        };
        match new_node {
            NodeOrText::AppendNode(id) => {
                self.detach(id);
                let mut nodes = self.nodes.borrow_mut();
                if let Some(pos) = nodes[parent].children.iter().position(|&c| c == *sibling) {
                    nodes[id].parent = Some(parent);
                    nodes[parent].children.insert(pos, id);
                }
            }
            NodeOrText::AppendText(text) => {
                let mut nodes = self.nodes.borrow_mut();
                if let Some(pos) = nodes[parent].children.iter().position(|&c| c == *sibling) {
                    if pos > 0 {
                        let prev = nodes[parent].children[pos - 1];
                        if let NodeKind::Text(ref mut existing) = nodes[prev].kind {
                            existing.push_str(text.as_ref());
                            return;
                        }
                    }
                    let id = nodes.len();
                    nodes.push(DomNode {
                        parent: Some(parent),
                        children: Vec::new(),
                        kind: NodeKind::Text(text.to_string()),
                    });
                    nodes[parent].children.insert(pos, id);
                }
            }
        }
    }

    fn add_attrs_if_missing(&self, target: &Self::Handle, attrs: Vec<Attribute>) {
        let mut nodes = self.nodes.borrow_mut();
        if let NodeKind::Element {
            attrs: ref mut existing,
            ..
        } = nodes[*target].kind
        {
            for attr in attrs {
                let name = attr.name.local.as_ref();
                if !existing.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
                    existing.push((name.to_owned(), attr.value.to_string()));
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &Self::Handle) {
        self.detach(*target);
    }

    fn reparent_children(&self, node: &Self::Handle, new_parent: &Self::Handle) {
        let children = {
            let mut nodes = self.nodes.borrow_mut();
            std::mem::take(&mut nodes[*node].children)
        };
        let mut nodes = self.nodes.borrow_mut();
        for child in children {
            nodes[child].parent = Some(*new_parent);
            nodes[*new_parent].children.push(child);
        }
    }
}
