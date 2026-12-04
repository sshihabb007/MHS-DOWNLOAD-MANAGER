use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::Range;

use mhs_core::error::{MhsError, MhsResult};
use sha1::{Digest as _, Sha1};
use sha2::Sha256;

/// Maximum permitted Bencode container nesting depth (matching v1.2.4 `MaxBencodeDepth`).
pub const MAX_BENCODE_DEPTH: usize = 64;
/// Maximum items in a single Bencode list or dictionary.
pub const MAX_BENCODE_COLLECTION_ITEMS: usize = 250_000;
/// Maximum total Bencode nodes across an entire decoded document.
pub const MAX_BENCODE_TOTAL_NODES: usize = 500_000;

/// Options controlling Bencode decoding strictness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BencodeDecodeOptions {
    /// Reject unsorted or duplicate dictionary keys (required by BEP-3 canonical Bencode).
    pub strict_dict_order: bool,
    /// Permit unconsumed trailing bytes after the root value (needed for `ut_metadata` headers).
    pub allow_trailing: bool,
    /// Maximum nested container depth (`<= MAX_BENCODE_DEPTH`).
    pub max_depth: usize,
}

impl Default for BencodeDecodeOptions {
    fn default() -> Self {
        Self {
            strict_dict_order: true,
            allow_trailing: false,
            max_depth: MAX_BENCODE_DEPTH,
        }
    }
}

/// Decoded Bencode value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BencodeValue {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<BencodeNode>),
    Dict(BTreeMap<Vec<u8>, BencodeNode>),
}

/// Decoded Bencode AST node preserving exact source byte span (`raw_range`) for raw `info` hashing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BencodeNode {
    pub value: BencodeValue,
    pub raw_range: Range<usize>,
}

impl BencodeNode {
    /// Constructs an integer node.
    pub fn int(v: i64) -> Self {
        Self {
            value: BencodeValue::Int(v),
            raw_range: 0..0,
        }
    }

    /// Constructs a raw byte-string node.
    pub fn bytes(b: impl Into<Vec<u8>>) -> Self {
        Self {
            value: BencodeValue::Bytes(b.into()),
            raw_range: 0..0,
        }
    }

    /// Constructs a UTF-8 string node.
    pub fn str(s: &str) -> Self {
        Self::bytes(s.as_bytes().to_vec())
    }

    /// Constructs a list node.
    pub fn list(items: Vec<BencodeNode>) -> Self {
        Self {
            value: BencodeValue::List(items),
            raw_range: 0..0,
        }
    }

    /// Constructs a dictionary node.
    pub fn dict(map: BTreeMap<Vec<u8>, BencodeNode>) -> Self {
        Self {
            value: BencodeValue::Dict(map),
            raw_range: 0..0,
        }
    }

    /// Returns the integer value if this node is `Int`.
    pub fn as_int(&self) -> Option<i64> {
        match &self.value {
            BencodeValue::Int(v) => Some(*v),
            _ => None,
        }
    }

    /// Returns the byte slice if this node is `Bytes`.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match &self.value {
            BencodeValue::Bytes(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    /// Returns a UTF-8 `&str` if this node is valid UTF-8 `Bytes`.
    pub fn as_str(&self) -> Option<&str> {
        self.as_bytes().and_then(|b| std::str::from_utf8(b).ok())
    }

    /// Returns lossy UTF-8 text if this node is `Bytes`.
    pub fn as_str_lossy(&self) -> Option<String> {
        self.as_bytes()
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }

    /// Returns the slice of items if this node is `List`.
    pub fn as_list(&self) -> Option<&[BencodeNode]> {
        match &self.value {
            BencodeValue::List(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// Returns the map if this node is `Dict`.
    pub fn as_dict(&self) -> Option<&BTreeMap<Vec<u8>, BencodeNode>> {
        match &self.value {
            BencodeValue::Dict(map) => Some(map),
            _ => None,
        }
    }

    /// Looks up a raw byte key in a `Dict` node.
    pub fn dict_get(&self, key: &[u8]) -> Option<&BencodeNode> {
        self.as_dict().and_then(|d| d.get(key))
    }

    /// Looks up a UTF-8 key in a `Dict` node.
    pub fn dict_get_str(&self, key: &str) -> Option<&BencodeNode> {
        self.dict_get(key.as_bytes())
    }
}

enum Frame {
    List {
        start: usize,
        items: Vec<BencodeNode>,
    },
    Dict {
        start: usize,
        entries: BTreeMap<Vec<u8>, BencodeNode>,
        pending_key: Option<Vec<u8>>,
        prev_key: Option<Vec<u8>>,
    },
}

fn bencode_err(msg: impl Into<String>) -> MhsError {
    MhsError::ArchiveUnsafe(format!("invalid bencode: {}", msg.into()))
}

fn parse_strict_int_bytes(raw: &[u8]) -> MhsResult<i64> {
    if raw.is_empty() {
        return Err(bencode_err("empty integer"));
    }
    if raw == b"-0" {
        return Err(bencode_err("negative zero integer"));
    }
    let digits = if raw[0] == b'-' {
        if raw.len() == 1 {
            return Err(bencode_err("lone minus sign in integer"));
        }
        &raw[1..]
    } else {
        raw
    };
    if digits.len() > 1 && digits[0] == b'0' {
        return Err(bencode_err("leading zero in integer"));
    }
    if !digits.iter().all(u8::is_ascii_digit) {
        return Err(bencode_err("non-digit character in integer"));
    }
    let s = std::str::from_utf8(raw).map_err(|_| bencode_err("non-UTF8 integer"))?;
    s.parse::<i64>()
        .map_err(|_| bencode_err("integer out of i64 range"))
}

fn parse_strict_byte_len(raw: &[u8]) -> MhsResult<usize> {
    if raw.is_empty() {
        return Err(bencode_err("empty byte-string length"));
    }
    if raw.len() > 1 && raw[0] == b'0' {
        return Err(bencode_err("leading zero in byte-string length"));
    }
    if !raw.iter().all(u8::is_ascii_digit) {
        return Err(bencode_err("non-digit in byte-string length"));
    }
    let s = std::str::from_utf8(raw).map_err(|_| bencode_err("non-UTF8 byte-string length"))?;
    s.parse::<usize>()
        .map_err(|_| bencode_err("byte-string length overflow"))
}

fn attach_node(
    stack: &mut [Frame],
    node: BencodeNode,
    strict_dict_order: bool,
) -> MhsResult<Option<BencodeNode>> {
    let Some(top) = stack.last_mut() else {
        return Ok(Some(node));
    };
    match top {
        Frame::List { items, .. } => {
            if items.len() >= MAX_BENCODE_COLLECTION_ITEMS {
                return Err(bencode_err("list exceeds max item limit"));
            }
            items.push(node);
            Ok(None)
        }
        Frame::Dict {
            entries,
            pending_key,
            prev_key,
            ..
        } => {
            if let Some(key) = pending_key.take() {
                if entries.len() >= MAX_BENCODE_COLLECTION_ITEMS {
                    return Err(bencode_err("dictionary exceeds max entry limit"));
                }
                entries.insert(key, node);
            } else {
                let BencodeValue::Bytes(key) = node.value else {
                    return Err(bencode_err("dictionary key must be a byte string"));
                };
                if strict_dict_order
                    && let Some(prev) = prev_key.as_ref()
                    && key <= *prev
                {
                    return Err(bencode_err(
                        "dictionary keys are out of lexicographical order or duplicated",
                    ));
                }
                *prev_key = Some(key.clone());
                *pending_key = Some(key);
            }
            Ok(None)
        }
    }
}

/// Strictly parses a complete canonical Bencode document (sorted unique dict keys, depth `<= 64`, no trailing bytes).
pub fn parse_bencode(data: &[u8]) -> MhsResult<BencodeNode> {
    let (node, _) = parse_bencode_with_options(data, BencodeDecodeOptions::default())?;
    Ok(node)
}

/// Parses a complete Bencode document tolerating unsorted dict keys (e.g. legacy external trackers).
pub fn parse_bencode_lenient(data: &[u8]) -> MhsResult<BencodeNode> {
    let (node, _) = parse_bencode_with_options(
        data,
        BencodeDecodeOptions {
            strict_dict_order: false,
            allow_trailing: false,
            max_depth: MAX_BENCODE_DEPTH,
        },
    )?;
    Ok(node)
}

/// Parses a leading Bencode value tolerating unsorted dict keys and trailing bytes (e.g. `ut_metadata`),
/// returning `(node, consumed_bytes)`.
pub fn parse_bencode_lenient_prefix(data: &[u8]) -> MhsResult<(BencodeNode, usize)> {
    parse_bencode_with_options(
        data,
        BencodeDecodeOptions {
            strict_dict_order: false,
            allow_trailing: true,
            max_depth: MAX_BENCODE_DEPTH,
        },
    )
}

/// Parses Bencode iteratively with bounded depth (`<= MAX_BENCODE_DEPTH`) and explicit options.
pub fn parse_bencode_with_options(
    data: &[u8],
    opts: BencodeDecodeOptions,
) -> MhsResult<(BencodeNode, usize)> {
    if data.is_empty() {
        return Err(bencode_err("empty input"));
    }
    let max_depth = opts.max_depth.clamp(1, MAX_BENCODE_DEPTH);
    let mut stack: Vec<Frame> = Vec::new();
    let mut pos = 0usize;
    let mut total_nodes = 0usize;

    let root = loop {
        // Close any container at `e` before reading a new token.
        if !stack.is_empty() && data.get(pos) == Some(&b'e') {
            if matches!(
                stack.last(),
                Some(Frame::Dict {
                    pending_key: Some(_),
                    ..
                })
            ) {
                return Err(bencode_err("dictionary key missing value before 'e'"));
            }
            pos += 1;
            let finished = match stack.pop().expect("non-empty stack") {
                Frame::List { start, items } => BencodeNode {
                    value: BencodeValue::List(items),
                    raw_range: start..pos,
                },
                Frame::Dict { start, entries, .. } => BencodeNode {
                    value: BencodeValue::Dict(entries),
                    raw_range: start..pos,
                },
            };
            if let Some(done) = attach_node(&mut stack, finished, opts.strict_dict_order)? {
                break done;
            }
            continue;
        }

        if pos >= data.len() {
            return Err(bencode_err("unexpected end of input"));
        }

        total_nodes += 1;
        if total_nodes > MAX_BENCODE_TOTAL_NODES {
            return Err(bencode_err("total bencode node limit exceeded"));
        }

        let expecting_dict_key = matches!(
            stack.last(),
            Some(Frame::Dict {
                pending_key: None,
                ..
            })
        );

        let token_start = pos;
        let ch = data[pos];
        match ch {
            b'i' => {
                if expecting_dict_key {
                    return Err(bencode_err("dictionary key must be a byte string, got int"));
                }
                if stack.len() > max_depth {
                    return Err(bencode_err("bencode nesting depth limit exceeded"));
                }
                pos += 1;
                let rel_end = data[pos..]
                    .iter()
                    .position(|&b| b == b'e')
                    .ok_or_else(|| bencode_err("unterminated integer"))?;
                let val = parse_strict_int_bytes(&data[pos..pos + rel_end])?;
                pos += rel_end + 1;
                let node = BencodeNode {
                    value: BencodeValue::Int(val),
                    raw_range: token_start..pos,
                };
                if let Some(done) = attach_node(&mut stack, node, opts.strict_dict_order)? {
                    break done;
                }
            }
            b'l' => {
                if expecting_dict_key {
                    return Err(bencode_err(
                        "dictionary key must be a byte string, got list",
                    ));
                }
                if stack.len() >= max_depth {
                    return Err(bencode_err("bencode nesting depth limit exceeded"));
                }
                pos += 1;
                stack.push(Frame::List {
                    start: token_start,
                    items: Vec::new(),
                });
            }
            b'd' => {
                if expecting_dict_key {
                    return Err(bencode_err(
                        "dictionary key must be a byte string, got dict",
                    ));
                }
                if stack.len() >= max_depth {
                    return Err(bencode_err("bencode nesting depth limit exceeded"));
                }
                pos += 1;
                stack.push(Frame::Dict {
                    start: token_start,
                    entries: BTreeMap::new(),
                    pending_key: None,
                    prev_key: None,
                });
            }
            b'0'..=b'9' => {
                if stack.len() > max_depth {
                    return Err(bencode_err("bencode nesting depth limit exceeded"));
                }
                let rel_colon = data[pos..]
                    .iter()
                    .position(|&b| b == b':')
                    .ok_or_else(|| bencode_err("missing ':' in byte string"))?;
                let byte_len = parse_strict_byte_len(&data[pos..pos + rel_colon])?;
                pos += rel_colon + 1;
                let end = pos
                    .checked_add(byte_len)
                    .ok_or_else(|| bencode_err("byte string length overflow"))?;
                if end > data.len() {
                    return Err(bencode_err("truncated byte string"));
                }
                let slice = data[pos..end].to_vec();
                pos = end;
                let node = BencodeNode {
                    value: BencodeValue::Bytes(slice),
                    raw_range: token_start..pos,
                };
                if let Some(done) = attach_node(&mut stack, node, opts.strict_dict_order)? {
                    break done;
                }
            }
            other => {
                return Err(bencode_err(format!("unexpected tag byte 0x{other:02x}")));
            }
        }
    };

    if !opts.allow_trailing && pos != data.len() {
        return Err(bencode_err("unexpected trailing bytes after root value"));
    }

    Ok((root, pos))
}

/// Encodes a [`BencodeNode`] canonically (dictionary keys sorted in raw lexicographical byte order).
pub fn encode_bencode(node: &BencodeNode) -> Vec<u8> {
    encode_value(&node.value)
}

/// Encodes a [`BencodeValue`] canonically into bytes.
pub fn encode_value(val: &BencodeValue) -> Vec<u8> {
    let mut out = Vec::new();
    encode_value_into(val, &mut out);
    out
}

/// Appends canonical Bencode serialization of `val` into `out`.
pub fn encode_value_into(val: &BencodeValue, out: &mut Vec<u8>) {
    let mut stack: Vec<EncodeItem<'_>> = vec![EncodeItem::Value(val)];
    while let Some(item) = stack.pop() {
        match item {
            EncodeItem::Byte(b) => out.push(b),
            EncodeItem::Value(v) => match v {
                BencodeValue::Int(n) => {
                    out.push(b'i');
                    out.extend_from_slice(n.to_string().as_bytes());
                    out.push(b'e');
                }
                BencodeValue::Bytes(bytes) => {
                    out.extend_from_slice(bytes.len().to_string().as_bytes());
                    out.push(b':');
                    out.extend_from_slice(bytes);
                }
                BencodeValue::List(items) => {
                    out.push(b'l');
                    stack.push(EncodeItem::Byte(b'e'));
                    for child in items.iter().rev() {
                        stack.push(EncodeItem::Value(&child.value));
                    }
                }
                BencodeValue::Dict(map) => {
                    out.push(b'd');
                    stack.push(EncodeItem::Byte(b'e'));
                    // `BTreeMap<Vec<u8>, _>` iterates in exact raw unsigned byte lexicographical order.
                    for (k, child) in map.iter().rev() {
                        stack.push(EncodeItem::Value(&child.value));
                        stack.push(EncodeItem::Bytes(k.as_slice()));
                    }
                }
            },
            EncodeItem::Bytes(bytes) => {
                out.extend_from_slice(bytes.len().to_string().as_bytes());
                out.push(b':');
                out.extend_from_slice(bytes);
            }
        }
    }
}

enum EncodeItem<'a> {
    Value(&'a BencodeValue),
    Bytes(&'a [u8]),
    Byte(u8),
}

/// Computes the BitTorrent v1 SHA-1 `info_hash` over raw `info` dictionary bytes.
pub fn compute_info_hash_v1(raw_info_bytes: &[u8]) -> [u8; 20] {
    Sha1::digest(raw_info_bytes).into()
}

/// Computes the BitTorrent v2 SHA-256 `info_hash` over raw `info` dictionary bytes.
pub fn compute_info_hash_v2(raw_info_bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(raw_info_bytes).into()
}

/// Encodes `bytes` as lowercase hexadecimal.
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Decodes a 40-char hex or 32-char RFC 4648 Base32 BitTorrent v1 info-hash into 20 bytes.
pub fn decode_btih_hex_or_base32(raw: &str) -> MhsResult<[u8; 20]> {
    let clean = raw.trim();
    if clean.len() == 40 {
        if !clean.is_ascii() {
            return Err(MhsError::InvalidUrl(format!(
                "invalid non-ASCII hex BTIH: {clean:?}"
            )));
        }
        let mut out = [0u8; 20];
        let (chunks, _) = clean.as_bytes().as_chunks::<2>();
        for (slot, pair) in out.iter_mut().zip(chunks.iter()) {
            let pair_str = std::str::from_utf8(pair)
                .map_err(|_| MhsError::InvalidUrl(format!("invalid hex BTIH: {clean:?}")))?;
            *slot = u8::from_str_radix(pair_str, 16)
                .map_err(|_| MhsError::InvalidUrl(format!("invalid hex BTIH: {clean:?}")))?;
        }
        return Ok(out);
    }
    if clean.len() == 32 {
        let mut bit_buf: u32 = 0;
        let mut bit_count: u32 = 0;
        let mut out = [0u8; 20];
        let mut out_idx = 0usize;
        for ch in clean.bytes() {
            let val = match ch {
                b'A'..=b'Z' => u32::from(ch - b'A'),
                b'a'..=b'z' => u32::from(ch - b'a'),
                b'2'..=b'7' => 26 + u32::from(ch - b'2'),
                _ => {
                    return Err(MhsError::InvalidUrl(format!(
                        "invalid Base32 BTIH: {clean:?}"
                    )));
                }
            };
            bit_buf = (bit_buf << 5) | val;
            bit_count += 5;
            if bit_count >= 8 && out_idx < 20 {
                bit_count -= 8;
                out[out_idx] = ((bit_buf >> bit_count) & 0xFF) as u8;
                out_idx += 1;
            }
        }
        if out_idx == 20 {
            return Ok(out);
        }
    }
    Err(MhsError::InvalidUrl(
        "malformed BitTorrent info-hash (btih must be 40-char hex or 32-char Base32)".into(),
    ))
}

/// Parses BEP-53 magnet `so=` file-index specifications (e.g. `"0,2-4"` -> `[0, 2, 3, 4]`),
/// deduplicating while bounding individual range spans to `<= 10_000`.
pub fn parse_bep53_select_only(spec: &str) -> Vec<usize> {
    let mut target = Vec::new();
    for raw_tok in spec.split(',') {
        let tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }
        if let Some((a_str, b_str)) = tok.split_once('-') {
            if let (Ok(a), Ok(b)) = (a_str.trim().parse::<usize>(), b_str.trim().parse::<usize>())
                && b >= a
                && (b - a) <= 10_000
            {
                for idx in a..=b {
                    if !target.contains(&idx) {
                        target.push(idx);
                    }
                }
            }
        } else if let Ok(idx) = tok.parse::<usize>()
            && !target.contains(&idx)
        {
            target.push(idx);
        }
    }
    target
}
