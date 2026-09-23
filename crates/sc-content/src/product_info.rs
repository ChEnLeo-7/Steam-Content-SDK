//! Bounded reader for the binary KeyValues buffer that PICS ProductInfo carries.
//!
//! Steam returns an App's or Package's product information as a binary KeyValues document inside the
//! response entry's `buffer` field. This module reads that document without trusting it: every walk is
//! bounded by depth, node count, name length, string length, and the buffer's own length, and any
//! malformed byte is a typed error rather than a panic or an unbounded allocation.
//!
//! Only structure is read here. Depot identities are collected as numbers; string values are never
//! retained, copied, or reported, so a live buffer never leaves the process through this path.

use sc_types::{DepotId, ManifestId};

/// Maximum nesting depth accepted in a product-info document.
pub const MAX_DEPTH: usize = 16;
/// Maximum number of nodes accepted in one document.
pub const MAX_NODES: usize = 200_000;
/// Maximum length of one node name in bytes, excluding the terminator.
pub const MAX_NAME_BYTES: usize = 256;
/// Maximum length of one string value in bytes, excluding the terminator.
pub const MAX_STRING_BYTES: usize = 64 * 1024;
/// Maximum number of depot identities one document may yield.
pub const MAX_DEPOT_IDS: usize = 4_096;

/// Type bytes of the binary KeyValues encoding.
mod type_byte {
    pub const OBJECT: u8 = 0;
    pub const STRING: u8 = 1;
    pub const INT32: u8 = 2;
    pub const FLOAT32: u8 = 3;
    pub const POINTER: u8 = 4;
    pub const WIDE_STRING: u8 = 5;
    pub const COLOR: u8 = 6;
    pub const UINT64: u8 = 7;
    pub const END: u8 = 8;
}

/// A typed rejection of a malformed or oversized product-info document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductInfoError {
    /// The document ended in the middle of a node.
    Truncated,
    /// A node name or string value had no terminator before the end of the buffer.
    Unterminated,
    /// Nesting exceeded [`MAX_DEPTH`].
    TooDeep,
    /// The document held more than [`MAX_NODES`] nodes.
    TooManyNodes,
    /// A node name exceeded [`MAX_NAME_BYTES`].
    NameTooLong,
    /// A string value exceeded [`MAX_STRING_BYTES`].
    StringTooLong,
    /// A type byte outside the encoding's range appeared.
    UnknownType(u8),
    /// More than [`MAX_DEPOT_IDS`] depot identities were found.
    TooManyDepots,
    /// The text encoding held a stray brace, an unquoted token, or a key without a value or block.
    UnexpectedToken,
}

/// A node value under the encoding, borrowed from the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NodeValue<'a> {
    /// An object node; its children follow until an end marker.
    Object,
    /// A byte string value.
    String(&'a [u8]),
    /// A signed 32-bit value.
    Int32(i32),
    /// A 32-bit float value.
    Float32(f32),
    /// A 32-bit pointer value.
    Pointer(u32),
    /// A UTF-16 value, reported by code-unit count only.
    WideString(usize),
    /// A 32-bit colour value.
    Color(u32),
    /// An unsigned 64-bit value.
    UInt64(u64),
}

impl NodeValue<'_> {
    /// Reads this value as a non-negative 32-bit identity, when the type can carry one.
    pub fn as_identity(&self) -> Option<u32> {
        match self {
            NodeValue::Int32(value) => u32::try_from(*value).ok(),
            NodeValue::UInt64(value) => u32::try_from(*value).ok(),
            NodeValue::String(bytes) => std::str::from_utf8(bytes).ok()?.trim().parse().ok(),
            NodeValue::Pointer(value) | NodeValue::Color(value) => Some(*value),
            NodeValue::Object | NodeValue::Float32(_) | NodeValue::WideString(_) => None,
        }
    }
}

/// How one step of the walk ended.
enum Step {
    /// A node was read and the walk continues.
    Continue,
    /// An end marker closed the current object.
    End,
    /// The visitor asked to stop.
    Stop,
}

/// A depth-first walk over one binary KeyValues document.
pub struct KeyValuesWalker<'a> {
    bytes: &'a [u8],
    cursor: usize,
    nodes: usize,
}

impl<'a> KeyValuesWalker<'a> {
    /// Creates a walker over one document.
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            cursor: 0,
            nodes: 0,
        }
    }

    /// Walks the document depth-first, calling `visitor` with each node's path and value.
    ///
    /// An object node is reported before its children; an end marker is never reported. Returning
    /// `false` from the visitor stops the walk without an error.
    pub fn walk<F>(&mut self, mut visitor: F) -> Result<(), ProductInfoError>
    where
        F: FnMut(&[&'a [u8]], NodeValue<'a>) -> bool,
    {
        let mut path: Vec<&'a [u8]> = Vec::new();
        while self.cursor < self.bytes.len() {
            match self.walk_node(&mut visitor, &mut path)? {
                Step::Continue => {}
                Step::End | Step::Stop => break,
            }
        }
        Ok(())
    }

    fn walk_node<F>(
        &mut self,
        visitor: &mut F,
        path: &mut Vec<&'a [u8]>,
    ) -> Result<Step, ProductInfoError>
    where
        F: FnMut(&[&'a [u8]], NodeValue<'a>) -> bool,
    {
        if path.len() >= MAX_DEPTH {
            return Err(ProductInfoError::TooDeep);
        }
        let kind = self.read_byte()?;
        if kind == type_byte::END {
            return Ok(Step::End);
        }
        let name = self.read_name()?;
        self.count_node()?;
        let value = self.read_value(kind)?;
        path.push(name);
        let mut outcome = if visitor(path, value) {
            Step::Continue
        } else {
            Step::Stop
        };
        if matches!(outcome, Step::Continue) && kind == type_byte::OBJECT {
            loop {
                match self.walk_node(visitor, path)? {
                    Step::Continue => {}
                    Step::End => break,
                    Step::Stop => {
                        outcome = Step::Stop;
                        break;
                    }
                }
            }
        }
        path.pop();
        Ok(outcome)
    }

    fn read_value(&mut self, kind: u8) -> Result<NodeValue<'a>, ProductInfoError> {
        match kind {
            type_byte::OBJECT => Ok(NodeValue::Object),
            type_byte::STRING => Ok(NodeValue::String(self.read_c_string()?)),
            type_byte::INT32 => Ok(NodeValue::Int32(i32::from_le_bytes(
                self.read_array::<4>()?,
            ))),
            type_byte::FLOAT32 => Ok(NodeValue::Float32(f32::from_le_bytes(
                self.read_array::<4>()?,
            ))),
            type_byte::POINTER => Ok(NodeValue::Pointer(u32::from_le_bytes(
                self.read_array::<4>()?,
            ))),
            type_byte::COLOR => Ok(NodeValue::Color(u32::from_le_bytes(
                self.read_array::<4>()?,
            ))),
            type_byte::UINT64 => Ok(NodeValue::UInt64(u64::from_le_bytes(
                self.read_array::<8>()?,
            ))),
            type_byte::WIDE_STRING => {
                // Count UTF-16 code units up to a terminator without retaining the text.
                let mut units = 0_usize;
                loop {
                    if self.read_array::<2>()? == [0, 0] {
                        return Ok(NodeValue::WideString(units));
                    }
                    units = units.saturating_add(1);
                    if units > MAX_STRING_BYTES {
                        return Err(ProductInfoError::StringTooLong);
                    }
                }
            }
            other => Err(ProductInfoError::UnknownType(other)),
        }
    }

    fn read_name(&mut self) -> Result<&'a [u8], ProductInfoError> {
        self.read_c_string_bounded(MAX_NAME_BYTES, ProductInfoError::NameTooLong)
    }

    fn read_c_string(&mut self) -> Result<&'a [u8], ProductInfoError> {
        self.read_c_string_bounded(MAX_STRING_BYTES, ProductInfoError::StringTooLong)
    }

    fn read_c_string_bounded(
        &mut self,
        limit: usize,
        too_long: ProductInfoError,
    ) -> Result<&'a [u8], ProductInfoError> {
        let start = self.cursor;
        let mut length = 0_usize;
        loop {
            let byte = self.read_byte()?;
            if byte == 0 {
                break;
            }
            length = length.saturating_add(1);
            if length > limit {
                return Err(too_long);
            }
        }
        self.bytes
            .get(start..start + length)
            .ok_or(ProductInfoError::Truncated)
    }

    /// Byte offset the walk has reached, for structural fingerprints.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Nodes read so far, for structural fingerprints.
    pub fn nodes(&self) -> usize {
        self.nodes
    }

    fn count_node(&mut self) -> Result<(), ProductInfoError> {
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > MAX_NODES {
            return Err(ProductInfoError::TooManyNodes);
        }
        Ok(())
    }

    fn peek(&self) -> Result<u8, ProductInfoError> {
        self.bytes
            .get(self.cursor)
            .copied()
            .ok_or(ProductInfoError::Truncated)
    }

    fn read_byte(&mut self) -> Result<u8, ProductInfoError> {
        let byte = self.peek()?;
        self.cursor = self.cursor.saturating_add(1);
        Ok(byte)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], ProductInfoError> {
        let end = self.cursor.saturating_add(N);
        let slice = self
            .bytes
            .get(self.cursor..end)
            .ok_or(ProductInfoError::Truncated)?;
        let mut out = [0_u8; N];
        out.copy_from_slice(slice);
        self.cursor = end;
        Ok(out)
    }
}

/// Structural facts about a buffer that did not parse as binary KeyValues.
///
/// This is the no-guess instrument for establishing an encoding: it reports byte positions, a type
/// byte, and protobuf tag pairs - never a name, a string, or any value.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProductInfoFingerprint {
    /// The buffer's first byte, or zero when it was empty.
    pub first_byte: u8,
    /// Offset at which the KeyValues walk stopped.
    pub bkv_failed_at: u32,
    /// The type byte at that offset, when the buffer still had one.
    pub bkv_type_at_failure: Option<u8>,
    /// Nodes read before the walk stopped.
    pub bkv_nodes_before_failure: u32,
    /// Top-level protobuf `(field_number, wire_type)` pairs, when the buffer scans as one.
    pub proto_tags: Vec<(u32, u8)>,
    /// Offset at which a text walk stopped, when the text path was taken.
    pub text_failed_at: u32,
    /// The byte at that offset, when the buffer still had one.
    pub text_byte_at_failure: Option<u8>,
    /// Text tokens read successfully before the walk stopped.
    pub text_tokens_read: u32,
}

/// Reads a bounded varint at `cursor`, returning the value and the next offset.
fn read_varint(bytes: &[u8], cursor: usize) -> Option<(u64, usize)> {
    let mut value = 0_u64;
    let mut shift = 0_u32;
    let mut at = cursor;
    loop {
        let byte = *bytes.get(at)?;
        at = at.checked_add(1)?;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some((value, at));
        }
        shift = shift.checked_add(7)?;
        if shift > 63 {
            return None;
        }
    }
}

/// Skips one protobuf field value of the given wire type, returning the next offset.
fn skip_field(bytes: &[u8], cursor: usize, wire_type: u8) -> Option<usize> {
    match wire_type {
        0 => read_varint(bytes, cursor).map(|(_, next)| next),
        1 => cursor.checked_add(8).filter(|end| *end <= bytes.len()),
        2 => {
            let (length, next) = read_varint(bytes, cursor)?;
            let length = usize::try_from(length).ok()?;
            next.checked_add(length).filter(|end| *end <= bytes.len())
        }
        5 => cursor.checked_add(4).filter(|end| *end <= bytes.len()),
        _ => None,
    }
}

/// Fingerprints a buffer without interpreting any of its values.
pub fn fingerprint(buffer: &[u8], max_tags: usize) -> ProductInfoFingerprint {
    let mut out = ProductInfoFingerprint {
        first_byte: buffer.first().copied().unwrap_or(0),
        ..ProductInfoFingerprint::default()
    };
    let mut walker = KeyValuesWalker::new(buffer);
    if let Err(_error) = walker.walk(|_, _| true) {
        out.bkv_failed_at = u32::try_from(walker.cursor).unwrap_or(u32::MAX);
        out.bkv_type_at_failure = buffer.get(walker.cursor).copied();
    }
    out.bkv_nodes_before_failure = u32::try_from(walker.nodes()).unwrap_or(u32::MAX);

    // The encoding is chosen from the first non-whitespace byte, exactly as `read_product_info` does,
    // so a document that merely begins with a newline is still fingerprinted on its text path.
    let leading = buffer
        .iter()
        .copied()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c));
    if matches!(leading, Some(b'"') | Some(b'{')) {
        let mut reader = TextKeyValues::new(buffer);
        if read_text_with(&mut reader, 8).is_err() {
            out.text_failed_at = u32::try_from(reader.cursor()).unwrap_or(u32::MAX);
            out.text_byte_at_failure = buffer.get(reader.cursor()).copied();
            out.text_tokens_read = u32::try_from(reader.tokens()).unwrap_or(u32::MAX);
        }
    }

    let mut cursor = 0_usize;
    let mut tags: Vec<(u32, u8)> = Vec::new();
    let mut plausible = true;
    while cursor < buffer.len() {
        let Some((tag, next)) = read_varint(buffer, cursor) else {
            plausible = false;
            break;
        };
        let field = u32::try_from(tag >> 3).unwrap_or(0);
        let wire_type = (tag & 7) as u8;
        if field == 0 || tags.len() >= max_tags {
            plausible = field != 0;
            break;
        }
        tags.push((field, wire_type));
        let Some(after) = skip_field(buffer, next, wire_type) else {
            plausible = false;
            break;
        };
        cursor = after;
    }
    if plausible && cursor == buffer.len() {
        out.proto_tags = tags;
    }
    out
}

/// A bounded tokenizer and walker for the text KeyValues encoding.
///
/// The live ProductInfo buffers observed here begin with `"`, hold no NUL bytes, and stop a binary
/// walk at the first 256-byte name scan - the shape of the text encoding rather than the binary one.
/// This reader accepts that encoding under the same limits as the binary reader and reports the same
/// structure, so both can be offered from one entry point.
struct TextKeyValues<'a> {
    bytes: &'a [u8],
    cursor: usize,
    nodes: usize,
    tokens: usize,
}

enum TextToken<'a> {
    Key(&'a [u8]),
    Open,
    Close,
}

impl<'a> TextKeyValues<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            cursor: 0,
            nodes: 0,
            tokens: 0,
        }
    }

    /// Byte offset the tokenizer has reached.
    fn cursor(&self) -> usize {
        self.cursor
    }

    /// Tokens returned so far.
    fn tokens(&self) -> usize {
        self.tokens
    }

    fn next_token(&mut self) -> Result<Option<TextToken<'a>>, ProductInfoError> {
        loop {
            let byte = match self.bytes.get(self.cursor) {
                Some(byte) => *byte,
                None => return Ok(None),
            };
            match byte {
                b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => {
                    self.cursor = self.cursor.saturating_add(1);
                }
                b'/' if self.bytes.get(self.cursor + 1) == Some(&b'/') => {
                    while let Some(byte) = self.bytes.get(self.cursor) {
                        if *byte == b'\n' {
                            break;
                        }
                        self.cursor = self.cursor.saturating_add(1);
                    }
                }
                // Every live buffer ended with one NUL byte after complete text: the terminator is the
                // end of the document, not an unexpected token.
                0 => return Ok(None),
                b'{' => {
                    self.cursor = self.cursor.saturating_add(1);
                    self.tokens = self.tokens.saturating_add(1);
                    return Ok(Some(TextToken::Open));
                }
                b'}' => {
                    self.cursor = self.cursor.saturating_add(1);
                    self.tokens = self.tokens.saturating_add(1);
                    return Ok(Some(TextToken::Close));
                }
                b'"' => {
                    let key = self.read_quoted()?;
                    self.tokens = self.tokens.saturating_add(1);
                    return Ok(Some(TextToken::Key(key)));
                }
                _ => return Err(ProductInfoError::UnexpectedToken),
            }
        }
    }

    /// Reads one quoted token, returning the bytes between the quotes with escapes left as written.
    fn read_quoted(&mut self) -> Result<&'a [u8], ProductInfoError> {
        self.cursor = self.cursor.saturating_add(1);
        let start = self.cursor;
        let mut length = 0_usize;
        loop {
            let byte = *self
                .bytes
                .get(self.cursor)
                .ok_or(ProductInfoError::Truncated)?;
            if byte == b'\\' {
                // An escape keeps both bytes inside the token and never terminates it.
                self.cursor = self.cursor.saturating_add(2);
                length = length.saturating_add(2);
            } else if byte == b'"' {
                let end = self.cursor;
                self.cursor = self.cursor.saturating_add(1);
                return self
                    .bytes
                    .get(start..end)
                    .ok_or(ProductInfoError::Truncated);
            } else {
                self.cursor = self.cursor.saturating_add(1);
                length = length.saturating_add(1);
            }
            if length > MAX_STRING_BYTES {
                return Err(ProductInfoError::StringTooLong);
            }
        }
    }

    fn record(&mut self) -> Result<(), ProductInfoError> {
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > MAX_NODES {
            return Err(ProductInfoError::TooManyNodes);
        }
        Ok(())
    }
}

/// Reads a text KeyValues document into the same structure the binary reader reports.
fn read_text(
    bytes: &[u8],
    name_limit: usize,
) -> Result<(ProductInfoStructure, Vec<Vec<u8>>), ProductInfoError> {
    let mut reader = TextKeyValues::new(bytes);
    read_text_with(&mut reader, name_limit)
}

fn read_text_with(
    reader: &mut TextKeyValues<'_>,
    name_limit: usize,
) -> Result<(ProductInfoStructure, Vec<Vec<u8>>), ProductInfoError> {
    let mut structure = ProductInfoStructure::default();
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut path: Vec<&[u8]> = Vec::new();
    read_text_block(
        reader,
        &mut path,
        &mut structure,
        &mut names,
        name_limit,
        false,
    )?;
    Ok((structure, names))
}

fn read_text_block<'a>(
    reader: &mut TextKeyValues<'a>,
    path: &mut Vec<&'a [u8]>,
    structure: &mut ProductInfoStructure,
    names: &mut Vec<Vec<u8>>,
    name_limit: usize,
    inside_block: bool,
) -> Result<(), ProductInfoError> {
    loop {
        let token = match reader.next_token()? {
            Some(token) => token,
            None => {
                return if inside_block {
                    Err(ProductInfoError::Truncated)
                } else {
                    Ok(())
                };
            }
        };
        match token {
            TextToken::Close => {
                return if inside_block {
                    Ok(())
                } else {
                    Err(ProductInfoError::UnexpectedToken)
                };
            }
            TextToken::Open => return Err(ProductInfoError::UnexpectedToken),
            TextToken::Key(key) => {
                if names.len() < name_limit && !names.iter().any(|seen| seen.as_slice() == key) {
                    names.push(key.to_vec());
                }
                if key.eq_ignore_ascii_case(b"depots") {
                    structure.has_depots = true;
                }
                if key.eq_ignore_ascii_case(b"depotids") {
                    structure.has_depotids = true;
                }
                // Observed shape: `depots` maps the depot identity to its own block, so the key itself
                // is the identity and no `depotid` child is present. The numeric test keeps this from
                // matching a descriptive key inside the same block.
                if path
                    .last()
                    .is_some_and(|name| name.eq_ignore_ascii_case(b"depots"))
                {
                    structure.depot_section_keys = structure.depot_section_keys.saturating_add(1);
                    if structure.sample_depot_keys.len() < 6
                        && !structure
                            .sample_depot_keys
                            .iter()
                            .any(|seen| seen.as_slice() == key)
                    {
                        structure.sample_depot_keys.push(key.to_vec());
                    }
                    if let Some(id) = parse_identity(key) {
                        structure.depot_section_numeric_keys =
                            structure.depot_section_numeric_keys.saturating_add(1);
                        if !structure.depot_ids.contains(&id) {
                            if structure.depot_ids.len() >= MAX_DEPOT_IDS {
                                return Err(ProductInfoError::TooManyDepots);
                            }
                            structure.depot_ids.push(id);
                        }
                    }
                }
                let value = match reader.next_token()? {
                    Some(TextToken::Key(value)) => value,
                    Some(TextToken::Open) => {
                        if path.len() >= MAX_DEPTH {
                            return Err(ProductInfoError::TooDeep);
                        }
                        reader.record()?;
                        path.push(key);
                        read_text_block(reader, path, structure, names, name_limit, true)?;
                        path.pop();
                        continue;
                    }
                    Some(TextToken::Close) | None => return Err(ProductInfoError::UnexpectedToken),
                };
                reader.record()?;
                structure.nodes = structure.nodes.saturating_add(1);
                structure.depth = structure.depth.max(path.len().saturating_add(1));
                let is_depotid = key.eq_ignore_ascii_case(b"depotid");
                let under_depotids = path
                    .last()
                    .is_some_and(|name| name.eq_ignore_ascii_case(b"depotids"));
                // The default-branch manifest identity sits at
                // depots/<depot>/manifests/public/gid, so the container chain names the depot.
                if key.eq_ignore_ascii_case(b"gid")
                    && path.len() >= 5
                    && path[1].eq_ignore_ascii_case(b"depots")
                    && path[3].eq_ignore_ascii_case(b"manifests")
                    && path[4].eq_ignore_ascii_case(b"public")
                {
                    if let (Some(depot_id), Some(manifest_id)) =
                        (parse_identity(path[2]), parse_identity_u64(value))
                    {
                        if structure.depot_manifests.len() < MAX_DEPOT_IDS
                            && !structure
                                .depot_manifests
                                .iter()
                                .any(|entry| entry.depot_id == depot_id)
                        {
                            structure.depot_manifests.push(DepotManifestRef {
                                depot_id,
                                manifest_id,
                            });
                        }
                    }
                }
                if is_depotid || under_depotids {
                    if let Some(id) = parse_identity(value) {
                        if !structure.depot_ids.contains(&id) {
                            if structure.depot_ids.len() >= MAX_DEPOT_IDS {
                                return Err(ProductInfoError::TooManyDepots);
                            }
                            structure.depot_ids.push(id);
                        }
                    }
                }
            }
        }
    }
}

/// Parses a decimal 64-bit identity from a text value, rejecting anything else.
fn parse_identity_u64(bytes: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|value| *value != 0)
}

/// Parses a decimal identity from a text value, rejecting anything else.
fn parse_identity(bytes: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>().ok().filter(|value| *value != 0)
}

/// Reports the field names a text document exposed before it stopped making sense.
///
/// A rejected document is still informative: the keys read before the failure state where the layout
/// diverged. Names are schema-level facts, so reporting them keeps the values out of the picture.
pub fn partial_text_names(bytes: &[u8], limit: usize) -> Vec<Vec<u8>> {
    let mut reader = TextKeyValues::new(bytes);
    let mut structure = ProductInfoStructure::default();
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut path: Vec<&[u8]> = Vec::new();
    let _ = read_text_block(
        &mut reader,
        &mut path,
        &mut structure,
        &mut names,
        limit,
        false,
    );
    names
}

/// Reads a product-info buffer under either encoding and reports its structure.
///
/// The encoding is chosen from the first non-whitespace byte: `"` or `{` is the text encoding, and
/// anything else is the binary one. The returned name list is bounded by `name_limit`.
pub fn read_product_info(
    bytes: &[u8],
    name_limit: usize,
) -> Result<(ProductInfoStructure, Vec<Vec<u8>>), ProductInfoError> {
    let first = bytes
        .iter()
        .copied()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c));
    match first {
        Some(b'"') | Some(b'{') => read_text(bytes, name_limit),
        Some(byte) if byte <= type_byte::END => {
            let structure = collect_depot_ids(bytes)?;
            let names = distinct_names(bytes, name_limit)?;
            Ok((structure, names))
        }
        // Neither encoding starts with this byte, and guessing one would be worse than reporting it.
        Some(_) => Err(ProductInfoError::UnexpectedToken),
        None => Ok((ProductInfoStructure::default(), Vec::new())),
    }
}

/// One depot's default-branch manifest identity, as the AppInfo document declares it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DepotManifestRef {
    /// The depot the manifest belongs to.
    pub depot_id: u32,
    /// The manifest identity itself.
    pub manifest_id: u64,
}

/// What one document yielded, without retaining any of its string values.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProductInfoStructure {
    /// Depot identities in the order they appeared, deduplicated.
    pub depot_ids: Vec<u32>,
    /// Number of nodes visited.
    pub nodes: usize,
    /// Maximum depth reached.
    pub depth: usize,
    /// True when a `depots` key appeared, whether or not it yielded depot identities.
    pub has_depots: bool,
    /// True when a `depotids` key appeared, the shape a package document uses.
    pub has_depotids: bool,
    /// Direct child keys seen inside a `depots` block.
    pub depot_section_keys: u32,
    /// How many of those child keys were numeric, which is the shape that carries the identity itself.
    pub depot_section_numeric_keys: u32,
    /// A bounded sample of those child keys, all of them schema-level numeric identities.
    pub sample_depot_keys: Vec<Vec<u8>>,
    /// The default-branch manifest each depot declared, in document order.
    pub depot_manifests: Vec<DepotManifestRef>,
}

/// Collects the depot identities a product-info document defines.
///
/// Two shapes are recognised, both taken from observed live documents rather than from an assumption:
/// a `depotid` node, and any non-object node directly under a `depotids` object. Names are compared
/// case-insensitively and never retained.
pub fn collect_depot_ids(bytes: &[u8]) -> Result<ProductInfoStructure, ProductInfoError> {
    let mut structure = ProductInfoStructure::default();
    let mut overflow = false;
    let mut walker = KeyValuesWalker::new(bytes);
    walker.walk(|node_path, value| {
        structure.nodes = structure.nodes.saturating_add(1);
        structure.depth = structure.depth.max(node_path.len());
        if node_path
            .last()
            .is_some_and(|name| name.eq_ignore_ascii_case(b"depots"))
        {
            structure.has_depots = true;
        }
        let is_depotid = node_path
            .last()
            .is_some_and(|name| name.eq_ignore_ascii_case(b"depotid"));
        let under_depotids = node_path
            .iter()
            .rev()
            .nth(1)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"depotids"));
        if (is_depotid || under_depotids) && !matches!(value, NodeValue::Object) {
            if let Some(id) = value.as_identity().filter(|id| *id != 0) {
                if structure.depot_ids.contains(&id) {
                    return true;
                }
                if structure.depot_ids.len() >= MAX_DEPOT_IDS {
                    overflow = true;
                    return false;
                }
                structure.depot_ids.push(id);
            }
        }
        true
    })?;
    if overflow {
        return Err(ProductInfoError::TooManyDepots);
    }
    Ok(structure)
}

/// Reports the distinct node names a document uses, bounded and order-preserving.
///
/// Field names are schema-level facts rather than content: this is how the extraction rules above are
/// confirmed against a live document instead of assumed. Values are never reported.
pub fn distinct_names(bytes: &[u8], limit: usize) -> Result<Vec<Vec<u8>>, ProductInfoError> {
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut walker = KeyValuesWalker::new(bytes);
    walker.walk(|node_path, _| {
        if let Some(name) = node_path.last() {
            if names.len() < limit && !names.iter().any(|seen| seen.as_slice() == *name) {
                names.push(name.to_vec());
            }
        }
        true
    })?;
    Ok(names)
}

/// Where one depot's manifest comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DepotManifestSource {
    /// The depot states its own manifest for the requested branch.
    Own(u64),
    /// The depot states no manifest and names the App that provides its content.
    FromApp(u32),
    /// The depot states no manifest and names no usable provider.
    Absent,
}

/// The facts this resolution needs, whatever shape the document arrived in.
#[derive(Debug, Default)]
struct AppInfoFacts {
    /// Depot identity, requested branch, manifest identity.
    manifests: Vec<(u32, Vec<u8>, u64)>,
    /// Depot identity and the App it names as its provider.
    providers: Vec<(u32, u32)>,
    workshop_depot: Option<u32>,
    free_to_download: bool,
}

/// Reads the facts from either shape, using the same first-byte dispatch as [`read_product_info`].
///
/// Live AppInfo buffers arrive as text KeyValues terminated by one NUL byte, and the binary shape is
/// observed too; guessing one encoding is worse than reporting the other, so both are read.
fn app_info_facts(bytes: &[u8]) -> Result<AppInfoFacts, ProductInfoError> {
    let first = bytes
        .iter()
        .copied()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c));
    match first {
        Some(b'"') | Some(b'{') => read_text_facts(bytes),
        Some(byte) if byte <= type_byte::END => read_binary_facts(bytes),
        Some(_) => Err(ProductInfoError::UnexpectedToken),
        None => Ok(AppInfoFacts::default()),
    }
}

/// Records one `depots`-relative fact, if the path and name describe one.
fn record_fact(facts: &mut AppInfoFacts, path: &[&[u8]], name: &[u8], value: Option<&[u8]>) {
    let Some(value) = value else {
        return;
    };
    let identity = std::str::from_utf8(value)
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok());
    if path
        .last()
        .is_some_and(|segment| segment.eq_ignore_ascii_case(b"common"))
        && name.eq_ignore_ascii_case(b"FreeToDownload")
    {
        facts.free_to_download = identity == Some(1);
    }
    let Some(depots) = path
        .iter()
        .position(|segment| segment.eq_ignore_ascii_case(b"depots"))
    else {
        return;
    };
    let rest = &path[depots.saturating_add(1)..];
    if rest.is_empty() {
        if name.eq_ignore_ascii_case(b"workshopdepot") {
            facts.workshop_depot = identity
                .and_then(|value| u32::try_from(value).ok())
                .filter(|depot| *depot != 0);
        }
        return;
    }
    let Some(depot_id) = parse_identity(rest[0]) else {
        return;
    };
    if rest.len() == 1 && name.eq_ignore_ascii_case(b"depotfromapp") {
        if let Some(provider) = identity
            .and_then(|value| u32::try_from(value).ok())
            .filter(|provider| *provider != 0)
        {
            facts.providers.push((depot_id, provider));
        }
    }
    if rest.len() == 3
        && rest[1].eq_ignore_ascii_case(b"manifests")
        && name.eq_ignore_ascii_case(b"gid")
        && identity.is_some_and(|gid| gid != 0)
    {
        if let Some(gid) = identity {
            facts.manifests.push((depot_id, rest[2].to_vec(), gid));
        }
    }
}

/// Reads the facts from a binary KeyValues document.
fn read_binary_facts(bytes: &[u8]) -> Result<AppInfoFacts, ProductInfoError> {
    let mut facts = AppInfoFacts::default();
    let mut walker = KeyValuesWalker::new(bytes);
    walker.walk(|node_path, value| {
        if node_path.len() < 2 {
            return true;
        }
        let name = node_path[node_path.len() - 1];
        let parent = &node_path[..node_path.len() - 1];
        match value {
            NodeValue::UInt64(inner) => {
                let text = inner.to_string();
                record_fact(&mut facts, parent, name, Some(text.as_bytes()));
            }
            NodeValue::Int32(inner) => {
                let text = inner.to_string();
                record_fact(&mut facts, parent, name, Some(text.as_bytes()));
            }
            NodeValue::String(inner) => record_fact(&mut facts, parent, name, Some(inner)),
            _ => {}
        }
        true
    })?;
    Ok(facts)
}

/// Reads the facts from a text KeyValues document.
fn read_text_facts(bytes: &[u8]) -> Result<AppInfoFacts, ProductInfoError> {
    let mut facts = AppInfoFacts::default();
    let mut reader = TextKeyValues::new(bytes);
    let mut path: Vec<Vec<u8>> = Vec::new();
    while let Some(token) = reader.next_token()? {
        match token {
            TextToken::Open => {}
            TextToken::Close => {
                path.pop();
            }
            TextToken::Key(name) => {
                // A name is followed either by its block or by its value, so the pair is consumed here.
                match reader.next_token()? {
                    Some(TextToken::Open) => {
                        if path.len() >= MAX_DEPTH {
                            return Err(ProductInfoError::TooDeep);
                        }
                        path.push(name.to_vec());
                    }
                    Some(TextToken::Key(value)) => {
                        let segments: Vec<&[u8]> =
                            path.iter().map(|segment| segment.as_slice()).collect();
                        record_fact(&mut facts, &segments, name, Some(value));
                    }
                    Some(TextToken::Close) => {
                        path.pop();
                    }
                    None => break,
                }
            }
        }
    }
    Ok(facts)
}

/// Resolves where one depot's manifest comes from.
///
/// The pinned reference (`ContentDownloader.GetSteam3DepotManifest` and `GetSteam3DepotProxyAppId` at
/// DepotDownloader `e7474cb9`) reads `depots/<depot>/manifests/<branch>/gid` first and consults
/// `depotfromapp` only when that section is absent; it deliberately does not read `sharedinstall`, whose
/// meaning its own comment calls unestablished, and it refuses to follow a provider that names the same
/// App. This reads those same two facts and retains none of the document's strings.
pub fn depot_manifest_source(
    bytes: &[u8],
    depot_id: u32,
    branch: &str,
    app_id: u32,
) -> Result<DepotManifestSource, ProductInfoError> {
    let facts = app_info_facts(bytes)?;
    let manifest = facts
        .manifests
        .iter()
        .find(|(depot, name, _)| *depot == depot_id && name.eq_ignore_ascii_case(branch.as_bytes()))
        .map(|(_, _, gid)| *gid);
    let provider = facts
        .providers
        .iter()
        .find(|(depot, _)| *depot == depot_id)
        .map(|(_, provider)| *provider);
    Ok(match (manifest, provider) {
        (Some(gid), _) => DepotManifestSource::Own(gid),
        (None, Some(provider)) if provider != app_id => DepotManifestSource::FromApp(provider),
        _ => DepotManifestSource::Absent,
    })
}

/// The depot a UGC item installs into: the `workshopdepot` value inside a Consumer App's `depots` object.
///
/// The pinned reference uses exactly this key for a Workshop download, and gives that depot the same
/// manifest identity as the item's own depot.
pub fn workshop_depot(bytes: &[u8]) -> Result<Option<u32>, ProductInfoError> {
    Ok(app_info_facts(bytes)?.workshop_depot)
}

/// Whether an App declares itself free to download.
///
/// The pinned reference keeps a depot with its own App in that case and otherwise attributes it to the
/// App named by `depotfromapp`, because that is the App whose license is required.
pub fn app_is_free_to_download(bytes: &[u8]) -> Result<bool, ProductInfoError> {
    Ok(app_info_facts(bytes)?.free_to_download)
}

/// The two product-info facts a Workshop depot resolution needs, as typed values.
///
/// This is the operational shape of the facts the readers above extract: the depot a Consumer App declares
/// for its Workshop content (`depots/workshopdepot`) and the manifest that depot declares for one branch
/// (`depots/<depot>/manifests/<branch>/gid`). A `None` says the document did not state the fact, which is
/// what lets a caller name the stage that could not proceed instead of receiving a zero identity. Neither
/// field is secret, so the whole value is safe to log.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorkshopDepotFacts {
    /// The depot named by `depots/workshopdepot`.
    pub depot_id: Option<DepotId>,
    /// The manifest named by `depots/<depot>/manifests/<branch>/gid`.
    pub manifest_id: Option<ManifestId>,
}

/// Reads the two facts a Workshop depot resolution needs from one AppInfo document.
///
/// The document is walked once, through the same first-byte dispatch as [`workshop_depot`] and
/// [`depot_manifest_source`], and no string value is retained. The manifest is read only for the depot
/// `workshopdepot` names, so a document that declares another depot's manifest cannot supply this
/// resolution's identity. The `depotfromapp` fallback is deliberately not followed here: it names a second
/// App whose own document holds the manifest, which is a second read rather than a fact of this one, so a
/// depot that states no manifest of its own yields `None` and the caller reports that stage.
pub fn workshop_depot_facts(
    bytes: &[u8],
    branch: &str,
) -> Result<WorkshopDepotFacts, ProductInfoError> {
    let facts = app_info_facts(bytes)?;
    let depot_id = facts
        .workshop_depot
        .map(|depot| DepotId::new(u64::from(depot)));
    let manifest_id = facts.workshop_depot.and_then(|depot| {
        facts
            .manifests
            .iter()
            .find(|(candidate, name, _)| {
                *candidate == depot && name.eq_ignore_ascii_case(branch.as_bytes())
            })
            .map(|(_, _, gid)| ManifestId::new(*gid))
    });
    Ok(WorkshopDepotFacts {
        depot_id,
        manifest_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(name: &str, children: &[u8]) -> Vec<u8> {
        let mut out = vec![type_byte::OBJECT];
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.extend_from_slice(children);
        out.push(type_byte::END);
        out
    }

    fn int_node(name: &str, value: i32) -> Vec<u8> {
        let mut out = vec![type_byte::INT32];
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.extend_from_slice(&value.to_le_bytes());
        out
    }

    fn string_node(name: &str, value: &str) -> Vec<u8> {
        let mut out = vec![type_byte::STRING];
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.extend_from_slice(value.as_bytes());
        out.push(0);
        out
    }

    fn concat(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.iter().flatten().copied().collect()
    }

    fn uint64_node(name: &str, value: u64) -> Vec<u8> {
        let mut out = vec![type_byte::UINT64];
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        out.extend_from_slice(&value.to_le_bytes());
        out
    }

    #[test]
    fn collects_app_depot_ids_from_a_depots_object() {
        // The shape observed live: appinfo/depots/<key>/depotid.
        let depots = concat(&[
            object("1", &int_node("depotid", 1)),
            object("228990", &string_node("depotid", "228990")),
            object("228988", &object("config", &string_node("installdir", "x"))),
        ]);
        let document = object("appinfo", &object("depots", &depots));
        let structure = collect_depot_ids(&document).expect("valid document");
        assert_eq!(structure.depot_ids, vec![1, 228_990]);
        assert!(structure.nodes >= 5);
        assert!(structure.depth >= 3);
    }

    #[test]
    fn collects_package_depot_ids_from_a_depotids_object() {
        // The shape observed live: depotids/<index> = <depotid>.
        let depotids = concat(&[
            string_node("0", "1"),
            string_node("1", "228990"),
            int_node("2", 22_899),
        ]);
        let document = concat(&[
            string_node("packageid", "123"),
            object("depotids", &depotids),
        ]);
        let structure = collect_depot_ids(&document).expect("valid document");
        assert_eq!(structure.depot_ids, vec![1, 228_990, 22_899]);
    }

    #[test]
    fn ignores_zero_and_duplicate_depot_ids() {
        let depotids = concat(&[
            string_node("0", "0"),
            string_node("1", "1"),
            string_node("2", "1"),
            string_node("3", "not-a-number"),
        ]);
        let document = object("depotids", &depotids);
        let structure = collect_depot_ids(&document).expect("valid document");
        assert_eq!(structure.depot_ids, vec![1]);
    }

    #[test]
    fn rejects_a_truncated_document() {
        let document = object("appinfo", &int_node("appid", 480));
        let truncated = &document[..document.len() - 2];
        assert_eq!(
            collect_depot_ids(truncated),
            Err(ProductInfoError::Truncated)
        );
    }

    #[test]
    fn rejects_an_unterminated_name() {
        let document = vec![type_byte::OBJECT, b'a', b'b'];
        assert_eq!(
            collect_depot_ids(&document),
            Err(ProductInfoError::Truncated)
        );
    }

    #[test]
    fn rejects_an_unknown_type_byte() {
        let document = vec![9_u8, b'a', 0];
        assert_eq!(
            collect_depot_ids(&document),
            Err(ProductInfoError::UnknownType(9))
        );
    }

    #[test]
    fn rejects_excessive_nesting() {
        let mut document = int_node("leaf", 1);
        for _ in 0..(MAX_DEPTH + 1) {
            document = object("n", &document);
        }
        assert_eq!(collect_depot_ids(&document), Err(ProductInfoError::TooDeep));
    }

    #[test]
    fn reports_field_names_without_reporting_values() {
        let document = object(
            "appinfo",
            &concat(&[
                string_node("appid", "480"),
                object("depots", &object("1", &int_node("depotid", 1))),
            ]),
        );
        let names = distinct_names(&document, 16).expect("valid document");
        let rendered: Vec<&str> = names
            .iter()
            .filter_map(|name| std::str::from_utf8(name).ok())
            .collect();
        assert!(rendered.contains(&"appinfo"));
        assert!(rendered.contains(&"depots"));
        assert!(rendered.contains(&"depotid"));
        assert!(!rendered.contains(&"480"));
    }

    #[test]
    fn reads_text_app_info_depots() {
        // The shape the live buffers actually use: text KeyValues, no NUL bytes.
        let document = br#"
"appinfo"
{
	"appid"		"480"
	"common"
	{
		"name"		"Spacewar"
	}
	"depots"
	{
		"1"
		{
			"depotid"		"1"
		}
		"228990"
		{
			"depotid"		"228990"
		}
	}
}
"#;
        let (structure, names) = read_product_info(document, 12).expect("valid text document");
        assert_eq!(structure.depot_ids, vec![1, 228_990]);
        let rendered: Vec<&str> = names
            .iter()
            .filter_map(|name| std::str::from_utf8(name).ok())
            .collect();
        assert!(rendered.contains(&"appinfo"));
        assert!(rendered.contains(&"depots"));
        assert!(rendered.contains(&"depotid"));
    }

    #[test]
    fn reads_text_package_depotids_and_tolerates_comments() {
        let document = br#"
"packageid"	"123"
// a comment line
"depotids"
{
	"0"	"1"
	"1"	"228990"
	"2"	"0"
	"3"	"not-a-number"
}
"#;
        let (structure, _names) = read_product_info(document, 8).expect("valid text document");
        assert_eq!(structure.depot_ids, vec![1, 228_990]);
    }

    #[test]
    fn reads_the_default_branch_manifest_identity() {
        let mut document = br#"
"appinfo"
{
	"depots"
	{
		"431961"
		{
			"manifests"
			{
				"public"
				{
					"gid"		"1234567890123456789"
					"size"		"42"
				}
			}
		}
	}
}
"#
        .to_vec();
        document.push(0);
        let (structure, _names) = read_product_info(&document, 64).expect("valid text document");
        assert_eq!(
            structure.depot_manifests,
            vec![DepotManifestRef {
                depot_id: 431_961,
                manifest_id: 1_234_567_890_123_456_789
            }]
        );
    }
    #[test]
    fn reads_text_depots_whose_key_is_the_identity() {
        // The live shape: `depots` maps the identity to its own block with no `depotid` child.
        let mut document = br#"
"appinfo"
{
	"depots"
	{
		"1"
		{
			"config"
			{
				"installdir"		"x"
			}
		}
		"228990"
		{
			"config"
			{
				"installdir"		"y"
			}
		}
	}
}
"#
        .to_vec();
        document.push(0);
        let (structure, _names) = read_product_info(&document, 64).expect("valid text document");
        assert!(structure.has_depots);
        assert_eq!(structure.depot_ids, vec![1, 228_990]);
        assert_eq!(structure.depot_section_numeric_keys, 2);
        assert_eq!(structure.depot_section_keys, 2);
        assert!(!structure.sample_depot_keys.is_empty());
    }
    #[test]
    fn accepts_a_nul_terminated_text_document() {
        // Every live buffer ended this way: complete text, then one NUL byte.
        let mut document = br#"
"appinfo"
{
	"appid"		"480"
	"depots"
	{
		"1"
		{
			"depotid"		"1"
		}
		"228990"
		{
			"depotid"		"228990"
		}
	}
}
"#
        .to_vec();
        document.push(0);
        let (structure, names) = read_product_info(&document, 12).expect("valid text document");
        assert_eq!(structure.depot_ids, vec![1, 228_990]);
        assert!(!names.is_empty());
    }

    #[test]
    fn rejects_unbalanced_text_documents() {
        let missing_close = br#""appinfo" { "appid" "480""#;
        assert_eq!(
            read_product_info(missing_close, 8),
            Err(ProductInfoError::Truncated)
        );
        let stray_close = br#""appid" "480" }"#;
        assert_eq!(
            read_product_info(stray_close, 8),
            Err(ProductInfoError::UnexpectedToken)
        );
        let unquoted = b"appid 480";
        assert_eq!(
            read_product_info(unquoted, 8),
            Err(ProductInfoError::UnexpectedToken)
        );
    }

    #[test]
    fn dispatches_on_the_first_non_whitespace_byte() {
        // Text starts with a quote, binary starts with a type byte; both reach the depot rules.
        let text = br#""depotids" { "0" "7" }"#;
        let (structure, _names) = read_product_info(text, 4).expect("text document");
        assert_eq!(structure.depot_ids, vec![7]);

        let binary = concat(&[object("depotids", &string_node("0", "9"))]);
        let (structure, _names) = read_product_info(&binary, 4).expect("binary document");
        assert_eq!(structure.depot_ids, vec![9]);
    }

    #[test]
    fn a_fingerprint_reports_structure_without_values() {
        // A buffer that is not this encoding: the walk stops and the fingerprint names the position
        // and the type byte there, never the bytes themselves.
        let mut document = vec![type_byte::STRING];
        document.extend(std::iter::repeat_n(b'x', 300));
        let print = fingerprint(&document, 8);
        assert_eq!(print.first_byte, type_byte::STRING);
        assert!(print.bkv_failed_at >= 1);
        assert!(print.proto_tags.is_empty());

        // A protobuf-shaped buffer reports its top-level tag pairs instead.
        let proto = vec![0x08, 0x2a, 0x12, 0x03, b'a', b'b', b'c'];
        let print = fingerprint(&proto, 8);
        assert_eq!(print.proto_tags, vec![(1, 0), (2, 2)]);

        // A text document that stops early reports where and on which byte, and how far it got.
        let broken = br#""appinfo" { "appid" 480 }"#;
        let print = fingerprint(broken, 8);
        assert_eq!(print.first_byte, b'"');
        assert!(print.text_tokens_read >= 3);
        assert!(print.text_byte_at_failure.is_some());
    }

    #[test]
    fn an_empty_document_yields_nothing() {
        let structure = collect_depot_ids(&[]).expect("empty document");
        assert_eq!(structure, ProductInfoStructure::default());
    }
    #[test]
    fn reads_a_depot_own_manifest_for_the_requested_branch() {
        let depot = object(
            "431961",
            &concat(&[
                object(
                    "manifests",
                    &object("public", &uint64_node("gid", 3_687_007_859_740_550_172)),
                ),
                object("manifests-beta", &uint64_node("gid", 7)),
            ]),
        );
        let document = object("appinfo", &object("depots", &depot));
        assert_eq!(
            depot_manifest_source(&document, 431_961, "public", 431_960).unwrap(),
            DepotManifestSource::Own(3_687_007_859_740_550_172)
        );
        // Another depot, and another branch, are not this depot's answer.
        assert_eq!(
            depot_manifest_source(&document, 431_966, "public", 431_960).unwrap(),
            DepotManifestSource::Absent
        );
        assert_eq!(
            depot_manifest_source(&document, 431_961, "beta", 431_960).unwrap(),
            DepotManifestSource::Absent
        );
    }

    #[test]
    fn follows_depotfromapp_only_when_the_depot_states_no_manifest() {
        // The shape the reference describes for a shared depot: no manifests section, a provider, and the
        // `sharedinstall` key it explicitly refuses to rely on.
        let shared = object(
            "431962",
            &concat(&[
                int_node("sharedinstall", 2),
                int_node("depotfromapp", 111_710),
            ]),
        );
        let document = object("appinfo", &object("depots", &shared));
        assert_eq!(
            depot_manifest_source(&document, 431_962, "public", 431_960).unwrap(),
            DepotManifestSource::FromApp(111_710)
        );

        // A depot that states its own manifest keeps it, provider or not.
        let own = object(
            "431962",
            &concat(&[
                int_node("depotfromapp", 111_710),
                object(
                    "manifests",
                    &object("public", &uint64_node("gid", 5_369_633_619_945_201_395)),
                ),
            ]),
        );
        let document = object("appinfo", &object("depots", &own));
        assert_eq!(
            depot_manifest_source(&document, 431_962, "public", 431_960).unwrap(),
            DepotManifestSource::Own(5_369_633_619_945_201_395)
        );

        // A provider that names this same App is not followed, so the walk cannot loop.
        let looping = object("431962", &int_node("depotfromapp", 431_960));
        let document = object("appinfo", &object("depots", &looping));
        assert_eq!(
            depot_manifest_source(&document, 431_962, "public", 431_960).unwrap(),
            DepotManifestSource::Absent
        );
    }

    #[test]
    fn a_depots_section_with_no_numeric_keys_yields_no_depot_but_keeps_its_own_keys() {
        // The fingerprint a partial or delta AppInfo response would leave: the section is present and carries
        // its named key, while no numeric child key - the shape that carries a depot identity - appears. A
        // live reading with `depots=0` and a named `workshopdepot` is exactly this shape, which is why the
        // probe now reports the section's own counts instead of only the identities it collected.
        let mut document = br#"
"appinfo"
{
	"depots"
	{
		"workshopdepot"		"431960"
	}
}
"#
        .to_vec();
        document.push(0);
        let (structure, _names) = read_product_info(&document, 64).unwrap();
        assert!(structure.depot_ids.is_empty());
        assert!(structure.has_depots);
        assert_eq!(structure.depot_section_keys, 1);
        assert_eq!(structure.depot_section_numeric_keys, 0);
        assert_eq!(workshop_depot(&document).unwrap(), Some(431_960));
    }

    /// The Consumer App shape the live reads confirmed: text KeyValues, one trailing NUL, `depots` whose child
    /// keys are the depot identities themselves, each depot declaring its own public manifest, and a
    /// `workshopdepot` naming the App's own id.
    ///
    /// Only values a live reading produced are used: App 431960, the identity-carrying keys 431961 and 431966,
    /// `workshopdepot` 431960, and the fact that both depots resolve as their own source
    /// (`sources=[431961:own | 431966:own]`). The live document holds five further named keys in that section,
    /// which no reading has named, so this fixture deliberately does not invent them. The `depotfromapp`
    /// fallback is exercised by its own synthetic test instead of being pasted in here.
    fn live_shaped_consumer_app_info() -> Vec<u8> {
        let mut document = br#"
"appinfo"
{
	"appid"		"431960"
	"common"
	{
		"FreeToDownload"		"0"
	}
	"depots"
	{
		"workshopdepot"		"431960"
		"431961"
		{
			"manifests"
			{
				"public"
				{
					"gid"		"3687007859740550172"
				}
			}
		}
		"431966"
		{
			"manifests"
			{
				"public"
				{
					"gid"		"5369633619945201395"
				}
			}
		}
	}
}
"#
        .to_vec();
        document.push(0);
        document
    }

    #[test]
    fn both_readers_agree_on_the_same_consumer_app_info_buffer() {
        // This is the reconciliation the live `depots=0` reading needed: one buffer, read through both entry
        // points. The binary-only walker rejects a text document outright, which is how the probe silently
        // reported no depots while `workshop_depot` read the very same buffer without complaint. The two
        // dispatching readers must see the same document, and the depot identities and the declared workshop
        // depot are different facts: this App defines depots 431961 and 431966 and names 431960 - its own id -
        // as the depot its Workshop content installs into.
        let document = live_shaped_consumer_app_info();
        assert_eq!(
            collect_depot_ids(&document),
            Err(ProductInfoError::NameTooLong),
            "the binary-only walker misreads a text document as binary and fails inside a name"
        );

        let (structure, _names) = read_product_info(&document, 64).expect("valid text document");
        assert!(structure.has_depots);
        assert_eq!(structure.depot_ids, vec![431_961, 431_966]);
        // Three keys in the section: the named `workshopdepot`, then the two identity-carrying keys.
        assert_eq!(structure.depot_section_keys, 3);
        assert_eq!(structure.depot_section_numeric_keys, 2);
        assert_eq!(workshop_depot(&document).unwrap(), Some(431_960));
        // Both depots state their own public manifest, which is what the live resolution reported.
        assert_eq!(
            depot_manifest_source(&document, 431_961, "public", 431_960).unwrap(),
            DepotManifestSource::Own(3_687_007_859_740_550_172)
        );
        assert_eq!(
            depot_manifest_source(&document, 431_966, "public", 431_960).unwrap(),
            DepotManifestSource::Own(5_369_633_619_945_201_395)
        );
    }

    #[test]
    fn resolves_a_text_appinfo_document_the_way_live_buffers_arrive() {
        // Text KeyValues terminated by one NUL byte is the shape live AppInfo buffers have.
        let document = live_shaped_consumer_app_info();
        assert_eq!(workshop_depot(&document).unwrap(), Some(431_960));
        assert!(!app_is_free_to_download(&document).unwrap());
        assert_eq!(
            depot_manifest_source(&document, 431_961, "public", 431_960).unwrap(),
            DepotManifestSource::Own(3_687_007_859_740_550_172)
        );
        assert_eq!(
            depot_manifest_source(&document, 431_966, "public", 431_960).unwrap(),
            DepotManifestSource::Own(5_369_633_619_945_201_395)
        );
    }

    #[test]
    fn reads_the_workshop_depot_a_consumer_app_declares() {
        let depots = concat(&[
            int_node("workshopdepot", 431_961),
            object("431961", &int_node("depotid", 431_961)),
        ]);
        let document = object("appinfo", &object("depots", &depots));
        assert_eq!(workshop_depot(&document).unwrap(), Some(431_961));
        let without = object("appinfo", &object("depots", &int_node("workshopdepot", 0)));
        assert_eq!(workshop_depot(&without).unwrap(), None);
    }

    #[test]
    fn reports_whether_an_app_is_free_to_download() {
        let free = object("appinfo", &object("common", &int_node("FreeToDownload", 1)));
        assert!(app_is_free_to_download(&free).unwrap());
        let paid = object("appinfo", &object("common", &int_node("FreeToDownload", 0)));
        assert!(!app_is_free_to_download(&paid).unwrap());
        let absent = object("appinfo", &object("common", &int_node("name", 7)));
        assert!(!app_is_free_to_download(&absent).unwrap());
    }

    #[test]
    fn reads_the_workshop_depot_and_its_branch_manifest_as_typed_facts() {
        // The depot the App names for its Workshop content also declares its own public manifest, so both
        // facts come from one walk of one document.
        let mut document = br#"
"appinfo"
{
	"depots"
	{
		"workshopdepot"		"431961"
		"431961"
		{
			"manifests"
			{
				"public"
				{
					"gid"		"3687007859740550172"
				}
			}
		}
		"431966"
		{
			"manifests"
			{
				"public"
				{
					"gid"		"5369633619945201395"
				}
			}
		}
	}
}
"#
        .to_vec();
        document.push(0);
        assert_eq!(
            workshop_depot_facts(&document, "public").unwrap(),
            WorkshopDepotFacts {
                depot_id: Some(DepotId::new(431_961)),
                manifest_id: Some(ManifestId::new(3_687_007_859_740_550_172)),
            }
        );
        // Another branch states no manifest, and the other depot's identity is never borrowed.
        assert_eq!(
            workshop_depot_facts(&document, "beta").unwrap(),
            WorkshopDepotFacts {
                depot_id: Some(DepotId::new(431_961)),
                manifest_id: None,
            }
        );
    }

    #[test]
    fn workshop_depot_facts_report_absent_facts_rather_than_zeroes() {
        // No `workshopdepot` at all: the document yields no depot and no manifest.
        let without = object(
            "appinfo",
            &object(
                "depots",
                &object(
                    "431961",
                    &object("manifests", &object("public", &uint64_node("gid", 7))),
                ),
            ),
        );
        assert_eq!(
            workshop_depot_facts(&without, "public").unwrap(),
            WorkshopDepotFacts::default()
        );

        // The live Consumer App shape names the App itself as the Workshop depot while the App declares
        // other depots, so the depot fact is present and the manifest fact is absent rather than borrowed.
        let live = live_shaped_consumer_app_info();
        assert_eq!(
            workshop_depot_facts(&live, "public").unwrap(),
            WorkshopDepotFacts {
                depot_id: Some(DepotId::new(431_960)),
                manifest_id: None,
            }
        );

        // A depot that states no manifest of its own and names a provider is the same absent fact here:
        // following `depotfromapp` is a second App's document, not a fact of this one.
        let shared = object(
            "appinfo",
            &object(
                "depots",
                &concat(&[
                    int_node("workshopdepot", 431_962),
                    object("431962", &int_node("depotfromapp", 111_710)),
                ]),
            ),
        );
        assert_eq!(
            workshop_depot_facts(&shared, "public").unwrap(),
            WorkshopDepotFacts {
                depot_id: Some(DepotId::new(431_962)),
                manifest_id: None,
            }
        );
    }
}
