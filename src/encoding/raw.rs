// This file is part of the tf-provider project
//
// Copyright (C) ANEO. All rights reserved.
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

use std::marker::PhantomData;

use super::{
    de::Typed,
    ser::{DYNAMIC_NAME, to_plain},
};
use crate::{attribute_path::AttributePath, diagnostics::Diagnostics, tfplugin6};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeSeed, ser::Error as _};
use serde_path_to_error::Segment;

/// Encode a dynamic value with either Message Pack or JSON encoding
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum RawValue {
    /// Message Pack encoded value
    MessagePack(Vec<u8>),
    /// JSON encoded value
    Json(Vec<u8>),
}

const NULL_MESSAGE_PACK: &[u8] = &[0xc0];
const NULL_JSON: &[u8] = b"null";

/// No data is the same as a null value
fn or_null<'a>(data: &'a [u8], null: &'a [u8]) -> &'a [u8] {
    if data.is_empty() { null } else { data }
}

/// Message of a decoding error, and the attribute where it occured
pub(crate) type DecodeError = (AttributePath, String);

/// Decode a value, and locate the error if any
pub(crate) fn decode<'de, S: DeserializeSeed<'de>, D: Deserializer<'de>>(
    seed: S,
    deserializer: D,
) -> Result<S::Value, DecodeError> {
    let mut track = serde_path_to_error::Track::new();
    let result = seed.deserialize(serde_path_to_error::Deserializer::new(
        deserializer,
        &mut track,
    ));
    result.map_err(|error| {
        let mut attribute = AttributePath::root();
        for segment in &track.path() {
            match segment {
                Segment::Seq { index } => attribute.add_index(*index as i64),
                // Struct fields and map keys cannot be distinguished
                Segment::Map { key } => attribute.add_attribute(key.clone()),
                // Not an attribute
                Segment::Enum { variant } if variant == DYNAMIC_NAME => &mut attribute,
                Segment::Enum { .. } | Segment::Unknown => break,
            };
        }
        (attribute, error.to_string())
    })
}

/// Encode a value like Terraform does in Message Pack
pub(crate) fn to_vec<T: Serialize>(value: &T) -> Result<Vec<u8>, rmp_serde::encode::Error> {
    rmp_serde::to_vec(&to_plain(value).map_err(rmp_serde::encode::Error::custom)?)
}

/// Report the decoding error on the attribute where it occured
fn report_decode<T>(diags: &mut Diagnostics, result: Result<T, DecodeError>) -> Option<T> {
    let (attribute, summary) = match result {
        Ok(value) => return Some(value),
        Err(error) => error,
    };
    if attribute.steps.is_empty() {
        diags.root_error_short(summary);
    } else {
        let detail = format!("Could not decode `{attribute}`");
        diags.error(summary, detail, attribute);
    }
    None
}

impl RawValue {
    /// Check if the encoded value is null
    pub fn is_null(&self) -> bool {
        match self {
            RawValue::MessagePack(mp) => mp.is_empty() || mp == NULL_MESSAGE_PACK,
            RawValue::Json(json) => json.is_empty() || json == NULL_JSON,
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
        report_decode(diags, self.decode(PhantomData))
    }

    /// Decode with a [`DeserializeSeed`], without reporting the error
    pub(crate) fn decode<'de, S: DeserializeSeed<'de>>(
        &'de self,
        seed: S,
    ) -> Result<S::Value, DecodeError> {
        match self {
            Self::MessagePack(mp) => {
                let data = or_null(mp, NULL_MESSAGE_PACK);
                // Terraform uses the same representation as in JSON
                let mut deserializer =
                    rmp_serde::Deserializer::from_read_ref(data).with_human_readable();
                decode(seed, Typed::untyped(&mut deserializer))
            }
            Self::Json(json) => {
                let mut deserializer =
                    serde_json::Deserializer::from_slice(or_null(json, NULL_JSON));
                let value = decode(seed, Typed::untyped(&mut deserializer))?;
                let end = deserializer.end();
                end.map_err(|error| (AttributePath::root(), error.to_string()))?;
                Ok(value)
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
        let data = or_null(data, NULL_MESSAGE_PACK);
        let deserializer = &mut rmp_serde::Deserializer::from_read_ref(data);
        report_decode(diags, decode(PhantomData, deserializer))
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
        rmp_serde::to_vec_named(value)
            .map_err(|err| diags.root_error_short(err.to_string()))
            .ok()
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
        to_vec(value)
            .map(Self::MessagePack)
            .map_err(|err| diags.root_error_short(err.to_string()))
            .ok()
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
