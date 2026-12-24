// This file is part of the tf-provider project
//
// Copyright (C) ANEO, 2024-2024. All rights reserved.
//
// Licensed under the Apache License, Version 2.0 (the "License")
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Handling of write-only attributes
//!
//! Terraform rejects any state where a write-only attribute is not null.
//! The values are replaced directly in the encoded state,
//! in order to keep all the others untouched, whatever their type is.

use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
};

use rmp::Marker;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::value::{RawValue as RawJson, to_raw_value};

use crate::{
    attribute_path::AttributePath,
    raw::RawValue,
    schema::{Attribute, AttributeConstraint, AttributeType, Block, NestedBlock},
};

const NIL: u8 = 0xc0;

/// Paths of the write-only attributes that are not null in `value`
pub(crate) fn find(block: &Block, value: &RawValue) -> Vec<AttributePath> {
    locate(block, value)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

/// Replace by null all the write-only attributes in `value`
pub(crate) fn clear(block: &Block, value: RawValue) -> RawValue {
    if !block_has_write_only(block) {
        return value;
    }
    let found = locate(block, &value);
    match value {
        RawValue::Json(data) => match serde_json::from_slice(&data) {
            Ok(json) => RawValue::Json(clear_block(block, json).get().into()),
            // The error is reported when the value is actually deserialized
            Err(_) => RawValue::Json(data),
        },
        RawValue::MessagePack(data) if !found.is_empty() => {
            let mut cleared = Vec::with_capacity(data.len());
            let mut end = 0;
            for (_, range) in found {
                cleared.extend_from_slice(&data[end..range.start]);
                cleared.push(NIL);
                end = range.end;
            }
            cleared.extend_from_slice(&data[end..]);
            RawValue::MessagePack(cleared)
        }
        value => value,
    }
}

/// Paths and encoded positions of the write-only attributes that are not null, in order
fn locate(block: &Block, value: &RawValue) -> Vec<(AttributePath, Range<usize>)> {
    // Terraform always uses Message Pack, except for the state upgrades
    let RawValue::MessagePack(data) = value else {
        return vec![];
    };
    let mut walker = Walker {
        data,
        pos: 0,
        found: vec![],
    };
    // If the value is malformed, the error is reported when it is actually deserialized
    _ = walker.block(block, &AttributePath::root());
    walker.found
}

fn has_write_only(attributes: &HashMap<String, Attribute>) -> bool {
    attributes.values().any(|attribute| {
        attribute.constraint.is_write_only()
            || match &attribute.attr_type {
                AttributeType::AttributeSingle(attributes)
                | AttributeType::AttributeList(attributes)
                | AttributeType::AttributeMap(attributes) => has_write_only(attributes),
                _ => false,
            }
    })
}

fn block_has_write_only(block: &Block) -> bool {
    has_write_only(&block.attributes)
        || block.blocks.values().any(|block| match block {
            NestedBlock::Single(block)
            | NestedBlock::Group(block)
            | NestedBlock::List(block)
            | NestedBlock::Optional(block)
            | NestedBlock::Map(block) => block_has_write_only(block),
            NestedBlock::Set(_) => false,
        })
}

fn clear_block(block: &Block, json: Box<RawJson>) -> Box<RawJson> {
    rewrite(json, |object: &mut BTreeMap<String, Box<RawJson>>| {
        clear_attributes(&block.attributes, object);
        for (name, value) in object {
            let Some(block) = block.blocks.get(name) else {
                continue;
            };
            let json = std::mem::take(value);
            *value = match block {
                NestedBlock::Single(block) | NestedBlock::Group(block) => clear_block(block, json),
                NestedBlock::List(block) | NestedBlock::Optional(block) => {
                    each_in_list(json, |json| clear_block(block, json))
                }
                NestedBlock::Map(block) => each_in_map(json, |json| clear_block(block, json)),
                NestedBlock::Set(_) => json,
            };
        }
    })
}

fn clear_attributes(
    attributes: &HashMap<String, Attribute>,
    object: &mut BTreeMap<String, Box<RawJson>>,
) {
    let clear_object =
        |attributes, json| rewrite(json, |object| clear_attributes(attributes, object));
    for (name, value) in object {
        let Some(attribute) = attributes.get(name) else {
            continue;
        };
        // This leaves null in place of the value
        let json = std::mem::take(value);
        if attribute.constraint.is_write_only() {
            continue;
        }
        *value = match &attribute.attr_type {
            AttributeType::AttributeSingle(attributes) => clear_object(attributes, json),
            AttributeType::AttributeList(attributes) => {
                each_in_list(json, |json| clear_object(attributes, json))
            }
            AttributeType::AttributeMap(attributes) => {
                each_in_map(json, |json| clear_object(attributes, json))
            }
            _ => json,
        };
    }
}

fn each_in_list(json: Box<RawJson>, f: impl Fn(Box<RawJson>) -> Box<RawJson>) -> Box<RawJson> {
    rewrite(json, |list: &mut Vec<Box<RawJson>>| {
        for value in list {
            *value = f(std::mem::take(value));
        }
    })
}

fn each_in_map(json: Box<RawJson>, f: impl Fn(Box<RawJson>) -> Box<RawJson>) -> Box<RawJson> {
    rewrite(json, |map: &mut BTreeMap<String, Box<RawJson>>| {
        for value in map.values_mut() {
            *value = f(std::mem::take(value));
        }
    })
}

/// Modify the content of `json`. Null, and any value that is not a `T`, are kept as is.
fn rewrite<T: DeserializeOwned + Serialize>(
    json: Box<RawJson>,
    f: impl FnOnce(&mut T),
) -> Box<RawJson> {
    let Ok(mut content) = serde_json::from_str(json.get()) else {
        return json;
    };
    f(&mut content);
    to_raw_value(&content).unwrap_or(json)
}

/// Element of the encoded value. The content of maps and arrays comes right after.
enum Element<'a> {
    Map(usize),
    Array(usize),
    Str(&'a [u8]),
    /// Any other value, including null and unknown
    Other,
}

struct Walker<'a> {
    data: &'a [u8],
    pos: usize,
    found: Vec<(AttributePath, Range<usize>)>,
}

impl<'a> Walker<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        let taken = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(taken)
    }

    /// Read a length encoded with `size` bytes
    fn len(&mut self, size: usize) -> Option<usize> {
        let bytes = self.take(size)?;
        Some(bytes.iter().fold(0, |len, b| len << 8 | *b as usize))
    }

    fn next(&mut self) -> Option<Element<'a>> {
        // Number of bytes to skip
        let skip = match Marker::from_u8(self.take(1)?[0]) {
            Marker::FixMap(len) => return Some(Element::Map(len.into())),
            Marker::Map16 => return self.len(2).map(Element::Map),
            Marker::Map32 => return self.len(4).map(Element::Map),
            Marker::FixArray(len) => return Some(Element::Array(len.into())),
            Marker::Array16 => return self.len(2).map(Element::Array),
            Marker::Array32 => return self.len(4).map(Element::Array),
            Marker::FixStr(len) => return self.take(len.into()).map(Element::Str),
            Marker::Str8 => {
                let len = self.len(1)?;
                return self.take(len).map(Element::Str);
            }
            Marker::Str16 => {
                let len = self.len(2)?;
                return self.take(len).map(Element::Str);
            }
            Marker::Str32 => {
                let len = self.len(4)?;
                return self.take(len).map(Element::Str);
            }
            Marker::Null | Marker::True | Marker::False => 0,
            Marker::FixPos(_) | Marker::FixNeg(_) | Marker::Reserved => 0,
            Marker::U8 | Marker::I8 => 1,
            Marker::U16 | Marker::I16 => 2,
            Marker::U32 | Marker::I32 | Marker::F32 => 4,
            Marker::U64 | Marker::I64 | Marker::F64 => 8,
            Marker::Bin8 => self.len(1)?,
            Marker::Bin16 => self.len(2)?,
            Marker::Bin32 => self.len(4)?,
            // The type of the extension takes one byte
            Marker::FixExt1 => 2,
            Marker::FixExt2 => 3,
            Marker::FixExt4 => 5,
            Marker::FixExt8 => 9,
            Marker::FixExt16 => 17,
            Marker::Ext8 => self.len(1)? + 1,
            Marker::Ext16 => self.len(2)? + 1,
            Marker::Ext32 => self.len(4)? + 1,
        };
        self.take(skip)?;
        Some(Element::Other)
    }

    /// Skip a whole value, including its content
    fn skip(&mut self) -> Option<()> {
        let mut remaining = 1usize;
        while remaining > 0 {
            remaining -= 1;
            remaining = remaining.checked_add(match self.next()? {
                Element::Map(len) => len.checked_mul(2)?,
                Element::Array(len) => len,
                Element::Str(_) | Element::Other => 0,
            })?;
        }
        Some(())
    }

    fn block(&mut self, block: &Block, path: &AttributePath) -> Option<()> {
        self.object(&block.attributes, &block.blocks, path)
    }

    fn object(
        &mut self,
        attributes: &HashMap<String, Attribute>,
        blocks: &HashMap<String, NestedBlock>,
        path: &AttributePath,
    ) -> Option<()> {
        self.map(|walker, name| {
            if let Some(attribute) = attributes.get(name) {
                walker.attribute(attribute, &path.clone().attribute(name.to_string()))
            } else if let Some(block) = blocks.get(name) {
                walker.nested_block(block, &path.clone().attribute(name.to_string()))
            } else {
                walker.skip()
            }
        })
    }

    fn attribute(&mut self, attribute: &Attribute, path: &AttributePath) -> Option<()> {
        if attribute.constraint.is_write_only() {
            let start = self.pos;
            self.skip()?;
            if !self.is_null(start, &attribute.attr_type) {
                self.found.push((path.clone(), start..self.pos));
            }
            return Some(());
        }
        let no_block = HashMap::new();
        match &attribute.attr_type {
            AttributeType::AttributeSingle(attributes) => self.object(attributes, &no_block, path),
            AttributeType::AttributeList(attributes) => self.array(|walker, index| {
                walker.object(attributes, &no_block, &path.clone().index(index))
            }),
            AttributeType::AttributeMap(attributes) => self.map(|walker, key| {
                walker.object(attributes, &no_block, &path.clone().key(key.to_string()))
            }),
            // Terraform forbids write-only attributes within sets
            _ => self.skip(),
        }
    }

    fn nested_block(&mut self, block: &NestedBlock, path: &AttributePath) -> Option<()> {
        match block {
            NestedBlock::Single(block) | NestedBlock::Group(block) => self.block(block, path),
            NestedBlock::List(block) | NestedBlock::Optional(block) => {
                self.array(|walker, index| walker.block(block, &path.clone().index(index)))
            }
            NestedBlock::Map(block) => {
                self.map(|walker, key| walker.block(block, &path.clone().key(key.to_string())))
            }
            // Terraform forbids write-only attributes within sets
            NestedBlock::Set(_) => self.skip(),
        }
    }

    /// Call `f` on each entry of a map. Null and unknown maps are skipped.
    fn map(&mut self, mut f: impl FnMut(&mut Self, &str) -> Option<()>) -> Option<()> {
        let start = self.pos;
        let Element::Map(len) = self.next()? else {
            self.pos = start;
            return self.skip();
        };
        for _ in 0..len {
            let Element::Str(key) = self.next()? else {
                return None;
            };
            f(self, std::str::from_utf8(key).ok()?)?;
        }
        Some(())
    }

    /// Call `f` on each element of an array. Null and unknown arrays are skipped.
    fn array(&mut self, mut f: impl FnMut(&mut Self, i64) -> Option<()>) -> Option<()> {
        let start = self.pos;
        let Element::Array(len) = self.next()? else {
            self.pos = start;
            return self.skip();
        };
        for index in 0..len {
            f(self, index as i64)?;
        }
        Some(())
    }

    /// Check if the value starting at `start` is null
    fn is_null(&self, start: usize, attr_type: &AttributeType) -> bool {
        let mut walker = Walker {
            data: self.data,
            pos: start,
            found: vec![],
        };
        if *attr_type == AttributeType::Any && self.data[start] != NIL {
            // Dynamic values are encoded as `[type, value]`
            if !matches!(walker.next(), Some(Element::Array(2))) || walker.skip().is_none() {
                return false;
            }
        }
        self.data.get(walker.pos) == Some(&NIL)
    }
}

impl AttributeConstraint {
    fn is_write_only(&self) -> bool {
        matches!(self, Self::OptionalWriteOnly | Self::RequiredWriteOnly)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::map;

    fn attribute(attr_type: AttributeType, constraint: AttributeConstraint) -> Attribute {
        Attribute {
            attr_type,
            constraint,
            ..Default::default()
        }
    }

    fn secrets() -> HashMap<String, Attribute> {
        map! {
            "name" => attribute(AttributeType::String, AttributeConstraint::Optional),
            "secret" => attribute(AttributeType::String, AttributeConstraint::OptionalWriteOnly),
        }
    }

    fn schema() -> Block {
        let block = Block {
            attributes: secrets(),
            ..Default::default()
        };
        let mut attributes = secrets();
        for (name, attr_type) in [
            ("single", AttributeType::AttributeSingle(secrets())),
            ("list", AttributeType::AttributeList(secrets())),
            ("map", AttributeType::AttributeMap(secrets())),
        ] {
            attributes.insert(
                name.into(),
                attribute(attr_type, AttributeConstraint::Optional),
            );
        }
        attributes.insert(
            "any".into(),
            attribute(AttributeType::Any, AttributeConstraint::RequiredWriteOnly),
        );
        Block {
            attributes,
            blocks: map! {
                "block" => NestedBlock::Single(block.clone()),
                "blocks" => NestedBlock::List(block.clone()),
                "blockmap" => NestedBlock::Map(block),
            },
            ..Default::default()
        }
    }

    fn encode(value: &Value) -> RawValue {
        RawValue::MessagePack(rmp_serde::to_vec_named(value).unwrap())
    }

    fn state(name: &str, secret: Value, any: Value) -> Value {
        let object = |secret: Value| json!({"name": "n", "secret": secret});
        json!({
            "any": any,
            "block": object(secret.clone()),
            "blockmap": {"k": object(secret.clone())},
            "blocks": [object(secret.clone()), object(secret.clone())],
            "list": [object(secret.clone())],
            "map": {"k": object(secret.clone())},
            "name": name,
            "secret": secret.clone(),
            "single": object(secret),
            "zother": [1.5, -3, 1u64 << 40, true, null, {"a": []}],
        })
    }

    #[test]
    fn clear_everywhere() {
        let name = "x".repeat(70_000);
        // Strings with all the possible sizes of length
        for len in [0, 31, 32, 255, 256, 65_536] {
            let value = encode(&state(
                &name,
                json!("s".repeat(len)),
                json!(["\"string\"", "s"]),
            ));
            assert_eq!(find(&schema(), &value).len(), 9);
            let cleared = clear(&schema(), value);
            assert!(cleared == encode(&state(&name, Value::Null, Value::Null)));
            assert!(find(&schema(), &cleared).is_empty());
        }
    }

    #[test]
    fn clear_json_everywhere() {
        let encode = |value: Value| RawValue::Json(serde_json::to_vec(&value).unwrap());
        let value = encode(state(
            "n",
            json!("s"),
            json!({"type": "string", "value": "s"}),
        ));
        assert!(clear(&schema(), value) == encode(state("n", Value::Null, Value::Null)));
    }

    #[test]
    fn json_is_untouched() {
        for json in [
            r#"{"name":123456789012345678901234567890.10,"secret":null,"zother":1.0}"#,
            r#"{"block":null,"blocks":[],"list":null,"map":{},"secret":null}"#,
            "null",
            "",
            "{",
        ] {
            let value = RawValue::Json(json.into());
            assert!(clear(&schema(), value.clone()) == value);
        }
    }

    #[test]
    fn paths() {
        let value = encode(&json!({
            "blocks": [{"secret": null}, {"secret": "s"}],
            "map": {"k": {"secret": "s"}},
            "secret": "s",
        }));
        assert_eq!(
            find(&schema(), &value),
            [
                AttributePath::new("blocks").index(1).attribute("secret"),
                AttributePath::new("map").key("k").attribute("secret"),
                AttributePath::new("secret"),
            ]
        );
    }

    #[test]
    fn nothing_to_clear() {
        for value in [
            json!(null),
            json!({"any": ["\"string\"", null], "secret": null, "single": null, "list": null}),
        ] {
            let value = encode(&value);
            assert!(clear(&schema(), value.clone()) == value);
        }
        // Unknown block, and truncated value
        for data in [
            b"\x81\xa6blocks\xd4\x00\x00".to_vec(),
            b"\x81\xa6secret\xa5abc".to_vec(),
            b"\x81\xa6secret\xdf\xff\xff\xff\xff".to_vec(),
            vec![],
        ] {
            let value = RawValue::MessagePack(data);
            assert!(clear(&schema(), value.clone()) == value);
        }
    }

    #[test]
    fn unknown_is_cleared() {
        let value = RawValue::MessagePack(b"\x81\xa6secret\xd4\x00\x00".to_vec());
        assert!(clear(&schema(), value) == encode(&json!({"secret": null})));
    }
}
