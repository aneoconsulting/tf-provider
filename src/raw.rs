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

//! [`RawValue`] module

use std::fmt::Display;

use crate::{attribute_path::AttributePath, diagnostics::Diagnostics, tfplugin6};
use serde::{Deserialize, Serialize};
use serde_path_to_error::Segment;

/// Encode a dynamic value with either Message Pack or JSON encoding
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum RawValue {
    /// Message Pack encoded value
    MessagePack(Vec<u8>),
    /// JSON encoded value
    Json(Vec<u8>),
}

const NULL_MESSAGE_PACK: [u8; 1] = [0xc0_u8];
const NULL_JSON: &str = "null";

/// Report a deserialization error on the attribute where it occured
fn report(diags: &mut Diagnostics, path: &serde_path_to_error::Path, error: &dyn Display) {
    let mut attribute = AttributePath::root();
    for segment in path {
        match segment {
            Segment::Seq { index } => attribute.add_index(*index as i64),
            // Struct fields and map keys cannot be distinguished
            Segment::Map { key } => attribute.add_attribute(key.clone()),
            Segment::Enum { .. } | Segment::Unknown => break,
        };
    }
    if attribute.steps.is_empty() {
        diags.root_error_short(error.to_string());
    } else {
        let detail = format!("Could not decode `{attribute}`");
        diags.error(error.to_string(), detail, attribute);
    }
}

impl RawValue {
    /// Check if the encoded value is null
    pub fn is_null(&self) -> bool {
        match self {
            RawValue::MessagePack(mp) => mp.is_empty() || mp.as_slice() == NULL_MESSAGE_PACK,
            RawValue::Json(json) => json.is_empty() || json.as_slice() == NULL_JSON.as_bytes(),
        }
    }

    /// Deserialize a [`RawValue`] into a concrete type
    ///
    /// # Arguments
    ///
    /// * `diags` - diagnostics where deserialization errors and warnings are reported
    ///
    /// # Remarks
    ///
    /// Returns [`None`] iff there is an error reported in diagnostics
    pub fn deserialize<'a, T>(&'a self, diags: &mut Diagnostics) -> Option<T>
    where
        T: Deserialize<'a>,
    {
        match self {
            Self::MessagePack(mp) => {
                let slice = if mp.is_empty() {
                    &NULL_MESSAGE_PACK
                } else {
                    mp.as_slice()
                };
                // Terraform uses the same representation as in JSON
                let mut deserializer =
                    rmp_serde::Deserializer::from_read_ref(slice).with_human_readable();
                serde_path_to_error::deserialize(&mut deserializer)
                    .map_err(|err| report(diags, err.path(), err.inner()))
                    .ok()
            }
            Self::Json(json) => {
                let slice = if json.is_empty() {
                    NULL_JSON.as_bytes()
                } else {
                    json.as_slice()
                };
                let mut deserializer = serde_json::Deserializer::from_slice(slice);
                let value = serde_path_to_error::deserialize(&mut deserializer)
                    .map_err(|err| report(diags, err.path(), err.inner()))
                    .ok()?;
                match deserializer.end() {
                    Ok(()) => Some(value),
                    Err(err) => {
                        diags.root_error_short(err.to_string());
                        None
                    }
                }
            }
        }
    }

    /// Deserialize a private state encoded by [`serialize_private_state`](Self::serialize_private_state)
    ///
    /// # Arguments
    ///
    /// * `diags` - diagnostics where deserialization errors and warnings are reported
    /// * `data` - encoded private state
    ///
    /// # Remarks
    ///
    /// Returns [`None`] iff there is an error reported in diagnostics
    pub fn deserialize_private_state<'a, T>(diags: &mut Diagnostics, data: &'a [u8]) -> Option<T>
    where
        T: Deserialize<'a>,
    {
        let slice = if data.is_empty() {
            &NULL_MESSAGE_PACK
        } else {
            data
        };
        let mut deserializer = rmp_serde::Deserializer::from_read_ref(slice);
        serde_path_to_error::deserialize(&mut deserializer)
            .map_err(|err| report(diags, err.path(), err.inner()))
            .ok()
    }

    /// Serialize a private state into a Message Pack encoded [`Vec<u8>`]
    ///
    /// # Arguments
    ///
    /// * `diags` - diagnostics where serialization errors and warnings are reported
    /// * `value` - object to encode
    ///
    /// # Remarks
    ///
    /// Types that have both a text and a binary representation, like [`IpAddr`](std::net::IpAddr),
    /// use the binary one, which is not supported by Terraform in a state.
    /// Use [`serialize`](Self::serialize) for the states.
    ///
    /// Returns [`None`] iff there is an error reported in diagnostics
    pub fn serialize_private_state<T>(diags: &mut Diagnostics, value: &T) -> Option<Vec<u8>>
    where
        T: Serialize,
    {
        match rmp_serde::to_vec_named(value) {
            Ok(value) => Some(value),
            Err(err) => {
                diags.root_error_short(err.to_string());
                None
            }
        }
    }

    /// Former name of [`serialize_private_state`](Self::serialize_private_state)
    #[deprecated(
        since = "0.3.0",
        note = "use `serialize_private_state` for private states, or `serialize` for states"
    )]
    pub fn serialize_vec<T>(diags: &mut Diagnostics, value: &T) -> Option<Vec<u8>>
    where
        T: Serialize,
    {
        Self::serialize_private_state(diags, value)
    }

    /// Serialize `value` into a [`RawValue`]
    ///
    /// # Arguments
    ///
    /// * `diags` - diagnostics where serialization errors and warnings are reported
    /// * `value` - object to encode
    ///
    /// # Remarks
    ///
    /// Returns [`None`] iff there is an error reported in diagnostics
    pub fn serialize<T>(diags: &mut Diagnostics, value: &T) -> Option<RawValue>
    where
        T: Serialize,
    {
        let mut data = Vec::new();
        // Terraform expects the same representation as in JSON
        let mut serializer = rmp_serde::Serializer::new(&mut data)
            .with_struct_map()
            .with_human_readable();
        match value.serialize(&mut serializer) {
            Ok(()) => Some(Self::MessagePack(data)),
            Err(err) => {
                diags.root_error_short(err.to_string());
                None
            }
        }
    }
}

impl From<tfplugin6::DynamicValue> for RawValue {
    fn from(value: tfplugin6::DynamicValue) -> Self {
        if value.msgpack.is_empty() {
            RawValue::Json(value.json)
        } else {
            RawValue::MessagePack(value.msgpack)
        }
    }
}

impl From<RawValue> for tfplugin6::DynamicValue {
    fn from(value: RawValue) -> Self {
        match value {
            RawValue::MessagePack(msgpack) => Self {
                msgpack,
                json: Default::default(),
            },
            RawValue::Json(json) => Self {
                msgpack: Default::default(),
                json,
            },
        }
    }
}

impl Default for RawValue {
    fn default() -> Self {
        RawValue::MessagePack(NULL_MESSAGE_PACK.to_vec())
    }
}
