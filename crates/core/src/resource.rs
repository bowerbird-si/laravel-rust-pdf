//! Policy-checked resource loading, chroot path confinement, and data URI decoding.
//!
//! Enforces Section 7 of `design/SPEC.md`:
//! - Local reads are confined to canonical `chroot` directory roots (empty denies all).
//! - Path resolution is handle-relative; reads check the opened file type and size.
//! - Remote HTTP(S) fetching is disabled by default and requires both `enable_remote = true`
//!   and a non-empty `allowed_remote_hosts` allowlist, rejecting private/loopback/link-local IPs.
//! - `data:` URIs do not require remote opt-in but are subject to MIME and byte quotas.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use cap_std::{
    ambient_authority,
    fs::{Dir, File, OpenOptions},
};
use url::Url;

use crate::error::{PdfError, Result};
use crate::options::{BaseContext, EngineOptions, ResourceLimits};

/// A resolved asset payload with its optional media type and effective base reference.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolvedResource {
    /// Raw asset bytes.
    pub bytes: Vec<u8>,
    /// Optional MIME type (for example `"image/png"`, `"image/jpeg"`, `"image/svg+xml"`, `"text/css"`).
    pub mime_type: Option<String>,
    /// Optional resolved source label for relative sub-resource resolution.
    pub resolved_path: Option<PathBuf>,
}

impl ResolvedResource {
    /// Creates a payload from a custom resolver. Set `resolved_path` to an effective
    /// local path or final URL when a stylesheet has relative dependencies.
    ///
    /// ```
    /// use laravel_rust_pdf_core::ResolvedResource;
    /// let css = ResolvedResource::new(b"p { color: red }".to_vec());
    /// assert!(!css.bytes.is_empty());
    /// ```
    pub fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            mime_type: None,
            resolved_path: None,
        }
    }
}

/// Policy-checked provider for local files, stylesheets, images, and fonts.
pub trait ResourceResolver: Send + Sync {
    /// Resolves a resource reference (`src`, `href`, or top-level file path) under `options` and `base`.
    fn resolve(
        &self,
        reference: &str,
        base: &BaseContext,
        options: &EngineOptions,
    ) -> Result<ResolvedResource>;
}

/// Tracks per-document resource quotas (request count and decoded image memory).
#[derive(Debug, Clone)]
pub(crate) struct ResourceBudget {
    limits: ResourceLimits,
    requests_used: usize,
    decoded_image_bytes_used: usize,
}

impl ResourceBudget {
    pub(crate) fn new(limits: ResourceLimits) -> Self {
        Self {
            limits,
            requests_used: 0,
            decoded_image_bytes_used: 0,
        }
    }

    pub(crate) fn charge_request(&mut self) -> Result<()> {
        if self.requests_used >= self.limits.max_asset_requests {
            return Err(PdfError::LimitExceeded(format!(
                "asset request count exceeded limit of {}",
                self.limits.max_asset_requests
            )));
        }
        self.requests_used += 1;
        Ok(())
    }

    pub(crate) fn check_asset_size(&self, size: usize) -> Result<()> {
        if size > self.limits.max_asset_bytes {
            return Err(PdfError::LimitExceeded(format!(
                "asset size {size} bytes exceeds limit of {} bytes",
                self.limits.max_asset_bytes
            )));
        }
        Ok(())
    }

    pub(crate) fn charge_decoded_image(
        &mut self,
        width: u32,
        height: u32,
        bytes_per_pixel: usize,
    ) -> Result<()> {
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| PdfError::LimitExceeded("decoded image dimensions overflow".to_owned()))?;
        let bytes = pixels
            .checked_mul(bytes_per_pixel)
            .ok_or_else(|| PdfError::LimitExceeded("decoded image byte count overflow".to_owned()))?;
        let next = self
            .decoded_image_bytes_used
            .checked_add(bytes)
            .ok_or_else(|| PdfError::LimitExceeded("aggregate decoded image memory overflow".to_owned()))?;
        if next > self.limits.max_decoded_image_bytes {
            return Err(PdfError::LimitExceeded(format!(
                "decoded image memory ({next} bytes) exceeds limit of {} bytes",
                self.limits.max_decoded_image_bytes
            )));
        }
        self.decoded_image_bytes_used = next;
        Ok(())
    }
}

/// Default policy-checked local and `data:` URI resource resolver.
///
/// Local reads are confined to `options.chroot`. Remote `http://` and `https://`
/// fetches are rejected unless explicitly permitted and validated; this default
/// resolver does not open outbound network connections on its own.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalResourceResolver;

impl ResourceResolver for LocalResourceResolver {
    fn resolve(
        &self,
        reference: &str,
        base: &BaseContext,
        options: &EngineOptions,
    ) -> Result<ResolvedResource> {
        let trimmed = reference.trim();
        if trimmed.is_empty() {
            return Err(PdfError::ResourceDenied("empty resource reference".to_owned()));
        }

        if trimmed.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) {
            return decode_data_uri(trimmed, options.limits.max_asset_bytes);
        }

        if let Some(scheme) = extract_scheme(trimmed) {
            match scheme.as_str() {
                "http" | "https" => {
                    validate_remote_url(trimmed, options)?;
                    return Err(PdfError::ResourceDenied(format!(
                        "no remote HTTP fetcher configured for allowed URL {trimmed:?}"
                    )));
                }
                "file" => {
                    let url = Url::parse(trimmed).map_err(|e| {
                        PdfError::ResourceDenied(format!("invalid file URI {trimmed:?}: {e}"))
                    })?;
                    let path = url.to_file_path().map_err(|()| {
                        PdfError::ResourceDenied(format!("file URI {trimmed:?} does not map to a local path"))
                    })?;
                    return read_confined_file(&path, &options.chroot, options.limits.max_asset_bytes);
                }
                other => {
                    return Err(PdfError::ResourceDenied(format!(
                        "unsupported URI scheme {other:?}"
                    )));
                }
            }
        }

        // Check if base context specifies a remote protocol (http/https)
        if let Some(ref proto) = base.protocol {
            let p = proto.trim().to_ascii_lowercase();
            if p.starts_with("http://") || p.starts_with("https://") {
                let host = base.host.as_deref().unwrap_or_default();
                let base_path = base.path.as_deref().unwrap_or("/");
                let combined = format!("{proto}{host}{base_path}");
                if let Ok(base_url) = Url::parse(&combined)
                    && let Ok(joined) = base_url.join(trimmed)
                {
                    validate_remote_url(joined.as_str(), options)?;
                    return Err(PdfError::ResourceDenied(format!(
                        "no remote HTTP fetcher configured for allowed URL {:?}",
                        joined.as_str()
                    )));
                }
                return Err(PdfError::ResourceDenied(format!(
                    "remote resource access is disabled for {trimmed:?}"
                )));
            }
        }

        // Resolve relative or absolute local path against base.path
        let candidate = resolve_local_candidate(trimmed, base);
        read_confined_file(&candidate, &options.chroot, options.limits.max_asset_bytes)
    }
}

/// In-memory asset map resolver useful for synthetic tests and embedded assets.
///
/// Still enforces `data:` URI size budgets and rejects remote URLs unless allowed.
#[derive(Debug, Default, Clone)]
pub struct MemoryResourceResolver {
    assets: BTreeMap<PathBuf, Vec<u8>>,
}

impl MemoryResourceResolver {
    /// Creates an empty in-memory resolver.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts an asset under its normalized path. Paths escaping the memory root are ignored.
    pub fn insert(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        if let Some(key) = memory_key(Path::new(&name.into())) {
            self.assets.insert(key, bytes);
        }
    }
}

impl ResourceResolver for MemoryResourceResolver {
    fn resolve(
        &self,
        reference: &str,
        base: &BaseContext,
        options: &EngineOptions,
    ) -> Result<ResolvedResource> {
        let trimmed = reference.trim();
        if trimmed.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) {
            return decode_data_uri(trimmed, options.limits.max_asset_bytes);
        }
        if let Some(scheme) = extract_scheme(trimmed)
            && (scheme == "http" || scheme == "https")
        {
            validate_remote_url(trimmed, options)?;
            return Err(PdfError::ResourceDenied(format!(
                "no remote HTTP fetcher configured for {trimmed:?}"
            )));
        }
        let candidate = resolve_local_candidate(trimmed, base);
        let key = memory_key(&candidate)
            .ok_or_else(|| PdfError::ResourceDenied(format!("asset {trimmed:?} escapes the memory root")))?;
        if let Some(bytes) = self.assets.get(&key) {
            if bytes.len() > options.limits.max_asset_bytes {
                return Err(PdfError::LimitExceeded(format!(
                    "asset {trimmed:?} exceeds limit of {} bytes",
                    options.limits.max_asset_bytes
                )));
            }
            return Ok(ResolvedResource {
                bytes: bytes.clone(),
                mime_type: guess_mime_from_name(trimmed),
                resolved_path: Some(if candidate.is_absolute() {
                    Path::new("/").join(key)
                } else {
                    key
                }),
            });
        }
        // Fallback to confined local reads if chroot is configured
        LocalResourceResolver.resolve(reference, base, options)
    }
}

fn memory_key(path: &Path) -> Option<PathBuf> {
    let mut key = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(segment) => key.push(segment),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir if key.pop() => {}
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    Some(key)
}

fn extract_scheme(reference: &str) -> Option<String> {
    let colon = reference.find(':')?;
    let prefix = &reference[..colon];
    if prefix.is_empty() {
        return None;
    }
    let mut chars = prefix.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        Some(prefix.to_ascii_lowercase())
    } else {
        None
    }
}

fn resolve_local_candidate(reference: &str, base: &BaseContext) -> PathBuf {
    // Strip query string and fragment before treating as filesystem path
    let clean = reference.split(['?', '#']).next().unwrap_or(reference);
    let rel = Path::new(clean);
    if rel.is_absolute() {
        rel.to_path_buf()
    } else if let Some(ref base_path) = base.path {
        let base_dir = Path::new(base_path);
        base_dir.join(rel)
    } else {
        rel.to_path_buf()
    }
}

/// Resolves a stylesheet's identity and the base directory for its dependencies.
pub(crate) fn stylesheet_base(
    reference: &str,
    resolved: Option<&Path>,
    base: &BaseContext,
) -> (PathBuf, BaseContext) {
    let source = resolved.and_then(Path::to_str).unwrap_or(reference);
    let remote = if let Ok(url) = Url::parse(source) {
        Some(url)
    } else if let Some(protocol) = &base.protocol
        && matches!(protocol.as_str(), "http://" | "https://")
        && let Ok(url) = Url::parse(&format!(
            "{protocol}{}{}",
            base.host.as_deref().unwrap_or_default(),
            base.path.as_deref().unwrap_or("/")
        ))
    {
        url.join(source).ok()
    } else {
        None
    };
    if let Some(url) = remote
        && matches!(url.scheme(), "http" | "https")
        && let Some(host) = url.host_str()
        && let Ok(directory) = url.join(".")
    {
        let mut next = base.clone();
        next.protocol = Some(format!("{}://", url.scheme()));
        next.host = Some(
            url.port()
                .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}")),
        );
        next.path = Some(directory.path().to_owned());
        return (PathBuf::from(url.as_str()), next);
    }
    let path = resolved.map_or_else(|| resolve_local_candidate(reference, base), Path::to_path_buf);
    let mut next = base.clone();
    next.path = path.parent().map(|p| p.to_string_lossy().into_owned());
    (path, next)
}

/// Checks whether a candidate path resolves inside one of the canonical `chroot` roots,
/// then reads up to `max_bytes` from it.
///
/// Rejects empty `chroot` lists, non-existent paths, directories, `..` traversal escaping
/// the root, and symlinks pointing outside the root.
pub fn read_confined_file(
    candidate: &Path,
    chroot: &[PathBuf],
    max_bytes: usize,
) -> Result<ResolvedResource> {
    let candidate = std::path::absolute(candidate)?;
    for root in chroot {
        let root = std::path::absolute(root)?;
        let Ok(relative) = candidate.strip_prefix(&root) else {
            continue;
        };
        let Ok(directory) = Dir::open_ambient_dir(&root, ambient_authority()) else {
            continue;
        };
        match read_from_dir(&directory, relative, max_bytes) {
            Ok(bytes) => {
                return Ok(ResolvedResource {
                    mime_type: guess_mime_from_path(&candidate),
                    bytes,
                    resolved_path: Some(candidate),
                });
            }
            Err(PdfError::LimitExceeded(message)) => return Err(PdfError::LimitExceeded(message)),
            Err(_) => continue,
        }
    }
    Err(PdfError::ResourceDenied(format!(
        "local resource {} is not a readable regular file inside chroot",
        candidate.display()
    )))
}

pub(crate) fn open_regular_file(directory: &Dir, relative: &Path) -> Result<(File, cap_std::fs::Metadata)> {
    let mut options = OpenOptions::new();
    options.read(true);
    // Opening a FIFO for reading must not block before we can reject it.
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = directory.open_with(relative, &options)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(PdfError::ResourceDenied(format!(
            "path {} is not a regular file",
            relative.display()
        )));
    }
    Ok((file, metadata))
}

pub(crate) fn read_bounded_file(file: File, length: u64, max_bytes: usize) -> Result<Vec<u8>> {
    if length > max_bytes as u64 {
        return Err(PdfError::LimitExceeded(format!(
            "file ({length} bytes) exceeds limit of {max_bytes} bytes",
        )));
    }
    let mut bytes = Vec::with_capacity(length as usize);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(PdfError::LimitExceeded(format!(
            "file exceeds limit of {max_bytes} bytes"
        )));
    }
    Ok(bytes)
}

fn read_from_dir(directory: &Dir, relative: &Path, max_bytes: usize) -> Result<Vec<u8>> {
    let (file, metadata) = open_regular_file(directory, relative)?;
    read_bounded_file(file, metadata.len(), max_bytes)
}

/// Resolves symlinks and verifies that `candidate` lies within one of the canonical `chroot` roots.
///
/// This is only a path query, not authorization for a subsequent open.
/// Use [`read_confined_file`] to open a resource safely.
///
/// Compares path components directly rather than string prefixes so `/srv/app2` cannot
/// match `/srv/app`.
pub fn verify_confined_path(candidate: &Path, chroot: &[PathBuf]) -> Result<PathBuf> {
    if chroot.is_empty() {
        return Err(PdfError::ResourceDenied(
            "local resource reads are denied when chroot is empty".to_owned(),
        ));
    }

    let canonical_target = fs::canonicalize(candidate).map_err(|_| {
        PdfError::ResourceDenied(format!(
            "local resource {} could not be resolved",
            candidate.display()
        ))
    })?;

    for root in chroot {
        let Ok(canonical_root) = fs::canonicalize(root) else {
            continue;
        };
        if path_is_within_root(&canonical_target, &canonical_root) {
            return Ok(canonical_target);
        }
    }

    Err(PdfError::ResourceDenied(format!(
        "local path {} is outside configured chroot",
        candidate.display()
    )))
}

fn path_is_within_root(target: &Path, root: &Path) -> bool {
    let mut target_comps = target.components();
    for root_comp in root.components() {
        match target_comps.next() {
            Some(c) if c == root_comp => {}
            _ => return false,
        }
    }
    // Ensure no unnormalized parent components remain
    target.components().all(|c| !matches!(c, Component::ParentDir))
}

/// Validates a remote `http://` or `https://` URL against `options.enable_remote`,
/// `options.allowed_remote_hosts`, allowed ports, and non-private resolved IP addresses.
pub fn validate_remote_url(raw_url: &str, options: &EngineOptions) -> Result<Url> {
    validate_remote_url_with_addresses(raw_url, options).map(|(url, _)| url)
}

/// Validates a remote URL and returns the checked addresses for a custom resolver.
///
/// Connect only to a returned address while preserving the original hostname for HTTP
/// and TLS. Revalidate each redirect, enforce time and byte limits, and do not let an
/// HTTP client resolve the hostname a second time.
///
/// ```
/// use laravel_rust_pdf_core::{EngineOptions, validate_remote_url_with_addresses};
/// let options = EngineOptions::default();
/// assert!(validate_remote_url_with_addresses("https://example.invalid/", &options).is_err());
/// ```
pub fn validate_remote_url_with_addresses(
    raw_url: &str,
    options: &EngineOptions,
) -> Result<(Url, Vec<SocketAddr>)> {
    if !options.enable_remote {
        return Err(PdfError::ResourceDenied(format!(
            "remote resource fetching is disabled for {raw_url:?}"
        )));
    }
    if options.allowed_remote_hosts.is_empty() {
        return Err(PdfError::ResourceDenied(
            "remote fetching requires a non-empty allowed_remote_hosts allowlist".to_owned(),
        ));
    }
    let parsed = Url::parse(raw_url)
        .map_err(|e| PdfError::ResourceDenied(format!("invalid remote URL {raw_url:?}: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(PdfError::ResourceDenied(format!(
            "disallowed remote scheme {:?}",
            parsed.scheme()
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PdfError::ResourceDenied(
            "remote URLs with embedded credentials are not allowed".to_owned(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| PdfError::ResourceDenied(format!("remote URL {raw_url:?} has no host")))?;
    let host_lower = host.to_ascii_lowercase();
    let host_allowed = options.allowed_remote_hosts.iter().any(|allowed| {
        let a = allowed.trim().to_ascii_lowercase();
        !a.is_empty() && a == host_lower
    });
    if !host_allowed {
        return Err(PdfError::ResourceDenied(format!(
            "host {host:?} is not in allowed_remote_hosts"
        )));
    }

    let port = parsed.port_or_known_default().unwrap_or(80);
    if !matches!(port, 80 | 443) {
        return Err(PdfError::ResourceDenied(format!(
            "remote port {port} is not allowed (only 80 and 443)"
        )));
    }

    let addrs = (host.trim_matches(['[', ']']), port)
        .to_socket_addrs()
        .map_err(|_| PdfError::ResourceDenied(format!("remote host {host:?} could not be resolved")))?;
    let mut validated = Vec::new();
    for addr in addrs {
        if !is_public_ip(addr.ip()) {
            return Err(PdfError::ResourceDenied(format!(
                "remote host {host:?} resolved to non-public address {}",
                addr.ip()
            )));
        }
        validated.push(addr);
    }
    if validated.is_empty() {
        return Err(PdfError::ResourceDenied(format!(
            "remote host {host:?} returned no addresses"
        )));
    }

    Ok((parsed, validated))
}

/// Returns `true` only for globally routable unicast IP addresses.
///
/// Special-purpose ranges are excluded. IPv4-mapped IPv6 addresses use the embedded IPv4 policy.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => is_public_ipv6(v6),
    }
}

// IANA's special-purpose registries include some globally reachable service addresses.
// This policy excludes those special assignments too, not just private addresses.
const fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !matches!(
        (a, b, c),
        (0 | 10 | 127 | 224..=255, _, _) // This network, private, loopback, multicast, reserved
            | (100, 64..=127, _) // Shared address space
            | (169, 254, _) // Link-local
            | (172, 16..=31, _) | (192, 168, _) // Private use
            | (192, 0, 0 | 2) | (192, 88, 99) // Protocol assignments, TEST-NET-1, 6to4 relay
            | (192, 31, 196) | (192, 52, 193) | (192, 175, 48) // AS112 and AMT
            | (198, 18 | 19, _) // Benchmarking
            | (198, 51, 100) | (203, 0, 113) // TEST-NET-2 and TEST-NET-3
    )
}

const fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    let [a, b, c, ..] = ip.segments();
    // Global unicast only. Exclude IETF assignments (including Teredo, benchmarking
    // and ORCHID), documentation, 6to4 and Direct Delegation AS112.
    matches!(a, 0x2000..=0x3fff)
        && !matches!(
            (a, b, c),
            (0x2001, 0..=0x01ff | 0x0db8, _)
                | (0x2002, _, _)
                | (0x2620, 0x004f, 0x8000)
                | (0x3fff, 0..=0x0fff, _)
        )
}

/// Decodes a `data:` URI (base64 or percent-encoded) while enforcing `max_bytes`.
pub fn decode_data_uri(uri: &str, max_bytes: usize) -> Result<ResolvedResource> {
    let rest = uri
        .get(5..)
        .ok_or_else(|| PdfError::ResourceDenied("malformed data URI".to_owned()))?;
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| PdfError::ResourceDenied("data URI missing comma separator".to_owned()))?;

    let mut is_base64 = false;
    let mut mime = None;
    for (idx, part) in meta.split(';').enumerate() {
        let p = part.trim();
        if idx == 0 && !p.is_empty() && p.contains('/') {
            mime = Some(p.to_ascii_lowercase());
        } else if p.eq_ignore_ascii_case("base64") {
            is_base64 = true;
        }
    }

    let bytes = if is_base64 {
        let cleaned: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        // Estimate decoded size before allocating
        let estimated = (cleaned.len() / 4).saturating_mul(3);
        if estimated > max_bytes.saturating_add(3) {
            return Err(PdfError::LimitExceeded(format!(
                "data URI decoded size exceeds limit of {max_bytes} bytes"
            )));
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(cleaned.as_bytes())
            .map_err(|e| PdfError::Render(format!("invalid base64 in data URI: {e}")))?;
        if decoded.len() > max_bytes {
            return Err(PdfError::LimitExceeded(format!(
                "data URI decoded size {} exceeds limit of {max_bytes} bytes",
                decoded.len()
            )));
        }
        decoded
    } else {
        let decoded = percent_decode_bytes(payload.as_bytes());
        if decoded.len() > max_bytes {
            return Err(PdfError::LimitExceeded(format!(
                "data URI payload {} exceeds limit of {max_bytes} bytes",
                decoded.len()
            )));
        }
        decoded
    };

    Ok(ResolvedResource {
        bytes,
        mime_type: mime,
        resolved_path: None,
    })
}

fn percent_decode_bytes(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%'
            && i + 2 < input.len()
            && let (Some(h), Some(l)) = (hex_val(input[i + 1]), hex_val(input[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn guess_mime_from_path(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    guess_mime_from_ext(ext)
}

fn guess_mime_from_name(name: &str) -> Option<String> {
    let clean = name.split(['?', '#']).next().unwrap_or(name);
    let ext = Path::new(clean).extension()?.to_str()?;
    guess_mime_from_ext(ext)
}

fn guess_mime_from_ext(ext: &str) -> Option<String> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png".to_owned()),
        "jpg" | "jpeg" => Some("image/jpeg".to_owned()),
        "svg" => Some("image/svg+xml".to_owned()),
        "css" => Some("text/css".to_owned()),
        "html" | "htm" => Some("text/html".to_owned()),
        "ttf" => Some("font/ttf".to_owned()),
        "otf" => Some("font/otf".to_owned()),
        _ => None,
    }
}
