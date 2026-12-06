//! W3C HTML5 document parsing and safe arena DOM representation.
//!
//! Uses `html5ever` with a zero-`unsafe`, arena-backed [`TreeSink`] that enforces
//! byte and nesting-depth quotas and extracts document metadata and stylesheets.

use std::borrow::Cow;
use std::cell::{Cell, Ref, RefCell};

use encoding_rs::Encoding;
use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Attribute, ParseOpts, QualName, parse_document};

use crate::error::{PdfError, Result};
use crate::options::{DocumentInfo, ResourceLimits};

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
    depth: usize,
    pub(crate) children: Vec<NodeId>,
    pub(crate) kind: NodeKind,
}

/// Author stylesheets in document order.
pub(crate) enum AuthorSheet {
    Inline(String),
    Linked(String),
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

    /// Extracts `<title>` and `<meta>` metadata, `<style>` text, and `<link rel="stylesheet">` hrefs.
    pub(crate) fn extract_head_assets(&self) -> (DocumentInfo, Vec<AuthorSheet>) {
        let mut info = DocumentInfo::default();
        let mut styles = Vec::new();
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
                        styles.push(AuthorSheet::Inline(self.text_content(id)));
                    }
                    "link" => {
                        let is_stylesheet = self.attr(id, "rel").is_some_and(|r| {
                            r.split_ascii_whitespace()
                                .any(|t| t.eq_ignore_ascii_case("stylesheet"))
                        });
                        if is_stylesheet && let Some(href) = self.attr(id, "href") {
                            let h = href.trim();
                            if !h.is_empty() {
                                styles.push(AuthorSheet::Linked(h.to_owned()));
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

        (info, styles)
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
pub(crate) fn parse_html(html: &str, limits: &ResourceLimits, convert_entities: bool) -> Result<DomTree> {
    if html.len() > limits.max_html_bytes {
        return Err(PdfError::LimitExceeded(format!(
            "HTML input size ({} bytes) exceeds limit of {} bytes",
            html.len(),
            limits.max_html_bytes
        )));
    }
    let prepared = preprocess_html(html, convert_entities);
    let mut parser = parse_document(ArenaSink::new(limits), ParseOpts::default());
    // TreeSink callbacks are infallible. Feed bounded chunks so a quota failure
    // terminates parsing shortly after the sink stops accepting nodes and payload.
    let mut rest = prepared.as_ref();
    while !rest.is_empty() {
        let end = rest.floor_char_boundary(rest.len().min(4096));
        let (chunk, tail) = rest.split_at(end);
        parser.process(StrTendril::from_slice(chunk));
        parser.tokenizer.sink.sink.check_failure()?;
        rest = tail;
    }
    parser.finish()
}

const DISCARDED_NODE: NodeId = usize::MAX;

struct ArenaSink<'a> {
    nodes: RefCell<Vec<DomNode>>,
    limits: &'a ResourceLimits,
    failure: Cell<Option<&'static str>>,
    payload: Cell<usize>,
    discarded_element_name: RefCell<QualName>,
}

impl<'a> ArenaSink<'a> {
    fn new(limits: &'a ResourceLimits) -> Self {
        Self {
            nodes: RefCell::new(vec![DomNode {
                parent: None,
                depth: 0,
                children: Vec::new(),
                kind: NodeKind::Document,
            }]),
            limits,
            failure: Cell::new((limits.max_html_nodes == 0).then_some("HTML node count exceeded limit")),
            payload: Cell::new(0),
            discarded_element_name: RefCell::new(QualName::new(None, html5ever::ns!(html), "div".into())),
        }
    }

    fn check_failure(&self) -> Result<()> {
        self.failure
            .get()
            .map_or(Ok(()), |message| Err(PdfError::LimitExceeded(message.to_owned())))
    }

    fn reserve_nodes(&self, len: usize, count: usize) -> bool {
        if count > self.limits.max_html_nodes.saturating_sub(len) {
            self.failure.set(Some("HTML node count exceeded limit"));
            false
        } else {
            true
        }
    }

    fn charge_payload(&self, bytes: usize) -> bool {
        let used = self.payload.get();
        if bytes > self.limits.max_html_payload_bytes.saturating_sub(used) {
            self.failure
                .set(Some("HTML text and attribute payload exceeded limit"));
            false
        } else {
            self.payload.set(used + bytes);
            true
        }
    }

    fn push_node(&self, kind: NodeKind) -> NodeId {
        let mut nodes = self.nodes.borrow_mut();
        let id = nodes.len();
        if self.failure.get().is_some() || !self.reserve_nodes(id, 1) {
            return DISCARDED_NODE;
        }
        nodes.push(DomNode {
            parent: None,
            depth: 0,
            children: Vec::new(),
            kind,
        });
        id
    }

    // Most appends attach a new leaf. The adoption agency algorithm can also move
    // subtrees, in which case every affected element (including templates) must fit.
    fn attach(&self, nodes: &mut [DomNode], parent: NodeId, child: NodeId) {
        nodes[child].parent = Some(parent);
        let max_depth = self.limits.max_nesting_depth.min(256);
        let mut current = Some((child, nodes[parent].depth));
        let mut pending = Vec::new();
        while let Some((id, parent_depth)) = current {
            let node = &mut nodes[id];
            let depth = parent_depth + usize::from(matches!(node.kind, NodeKind::Element { .. }));
            if depth > max_depth {
                self.failure
                    .set(Some("HTML element nesting depth exceeded limit"));
                return;
            }
            if depth != node.depth {
                node.depth = depth;
                pending.extend(node.children.iter().map(|&child| (child, depth)));
                if let NodeKind::Element {
                    template_contents: Some(fragment),
                    ..
                } = node.kind
                {
                    pending.push((fragment, depth));
                }
            }
            current = pending.pop();
        }
    }

    fn detach(&self, id: NodeId) {
        let mut nodes = self.nodes.borrow_mut();
        if let Some(parent) = nodes[id].parent.take() {
            nodes[parent].children.retain(|&c| c != id);
        }
    }
}

impl TreeSink for ArenaSink<'_> {
    type Handle = NodeId;
    type Output = Result<DomTree>;
    type ElemName<'a>
        = Ref<'a, QualName>
    where
        Self: 'a;

    fn finish(self) -> Self::Output {
        self.check_failure()?;
        Ok(DomTree {
            nodes: self.nodes.into_inner(),
        })
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn get_document(&self) -> Self::Handle {
        0
    }

    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> Self::ElemName<'a> {
        if *target == DISCARDED_NODE {
            return self.discarded_element_name.borrow();
        }
        Ref::map(self.nodes.borrow(), |nodes| match &nodes[*target].kind {
            NodeKind::Element { qual_name, .. } => qual_name,
            _ => unreachable!("elem_name only called on element nodes"),
        })
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Self::Handle {
        if self.failure.get().is_none() {
            if attrs.len() > self.limits.max_html_attributes {
                self.failure
                    .set(Some("HTML per-element attribute count exceeded limit"));
            } else if self.reserve_nodes(self.nodes.borrow().len(), 1 + usize::from(flags.template)) {
                for attr in &attrs {
                    if !self.charge_payload(attr.name.local.len().saturating_add(attr.value.len())) {
                        break;
                    }
                }
            }
        }
        if self.failure.get().is_some() {
            self.discarded_element_name.replace(name);
            return DISCARDED_NODE;
        }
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
        if self.failure.get().is_some() {
            return;
        }
        match child {
            NodeOrText::AppendNode(id) => {
                self.detach(id);
                let mut nodes = self.nodes.borrow_mut();
                self.attach(&mut nodes, *parent, id);
                nodes[*parent].children.push(id);
            }
            NodeOrText::AppendText(text) => {
                if !self.charge_payload(text.len()) {
                    return;
                }
                let mut nodes = self.nodes.borrow_mut();
                if let Some(&last) = nodes[*parent].children.last()
                    && let NodeKind::Text(ref mut existing) = nodes[last].kind
                {
                    existing.push_str(text.as_ref());
                    return;
                }
                let id = nodes.len();
                if !self.reserve_nodes(id, 1) {
                    return;
                }
                nodes.push(DomNode {
                    parent: Some(*parent),
                    depth: 0,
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
        if self.failure.get().is_some() {
            return;
        }
        let has_parent = self.nodes.borrow()[*element].parent.is_some();
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(&self, _name: StrTendril, _public_id: StrTendril, _system_id: StrTendril) {}

    fn get_template_contents(&self, target: &Self::Handle) -> Self::Handle {
        if self.failure.get().is_some() {
            return DISCARDED_NODE;
        }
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
        if self.failure.get().is_some() {
            return;
        }
        let Some(parent) = self.nodes.borrow()[*sibling].parent else {
            return;
        };
        match new_node {
            NodeOrText::AppendNode(id) => {
                self.detach(id);
                let mut nodes = self.nodes.borrow_mut();
                if let Some(pos) = nodes[parent].children.iter().position(|&c| c == *sibling) {
                    self.attach(&mut nodes, parent, id);
                    nodes[parent].children.insert(pos, id);
                }
            }
            NodeOrText::AppendText(text) => {
                if !self.charge_payload(text.len()) {
                    return;
                }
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
                    if !self.reserve_nodes(id, 1) {
                        return;
                    }
                    nodes.push(DomNode {
                        parent: Some(parent),
                        depth: 0,
                        children: Vec::new(),
                        kind: NodeKind::Text(text.to_string()),
                    });
                    nodes[parent].children.insert(pos, id);
                }
            }
        }
    }

    fn add_attrs_if_missing(&self, target: &Self::Handle, attrs: Vec<Attribute>) {
        if self.failure.get().is_some() {
            return;
        }
        let mut nodes = self.nodes.borrow_mut();
        if let NodeKind::Element {
            attrs: ref mut existing,
            ..
        } = nodes[*target].kind
        {
            for attr in attrs {
                let name = attr.name.local.as_ref();
                if !existing.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
                    if existing.len() >= self.limits.max_html_attributes {
                        self.failure
                            .set(Some("HTML per-element attribute count exceeded limit"));
                        break;
                    }
                    if !self.charge_payload(name.len().saturating_add(attr.value.len())) {
                        break;
                    }
                    existing.push((name.to_owned(), attr.value.to_string()));
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &Self::Handle) {
        if self.failure.get().is_some() {
            return;
        }
        self.detach(*target);
    }

    fn reparent_children(&self, node: &Self::Handle, new_parent: &Self::Handle) {
        if self.failure.get().is_some() {
            return;
        }
        let children = {
            let mut nodes = self.nodes.borrow_mut();
            std::mem::take(&mut nodes[*node].children)
        };
        let mut nodes = self.nodes.borrow_mut();
        for child in children {
            self.attach(&mut nodes, *new_parent, child);
            if self.failure.get().is_some() {
                return;
            }
            nodes[*new_parent].children.push(child);
        }
    }
}
