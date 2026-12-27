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

//! Used by the generated code

use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeSeed, Error, Visitor, value::UnitDeserializer},
};

use super::{ValueLike, sealed::is_optional_block};
use crate::value::{Value, de::unknown, serde_as_vec};

pub use super::{
    sealed::{AsBlock, default_constraint, has_dynamic},
    shape::describe,
};
pub use crate::encoding::de::AttributeOwned;
pub use serde;

/// Error of a field that is missing
pub fn required<T, E: Error>(value: Option<T>, name: &'static str) -> Result<T, E> {
    value.ok_or_else(|| E::missing_field(name))
}

/// Get the index of the field
pub struct FieldNames(pub &'static [&'static str]);

impl<'de> DeserializeSeed<'de> for FieldNames {
    type Value = Option<usize>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_identifier(self)
    }
}

impl Visitor<'_> for FieldNames {
    type Value = Option<usize>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("field identifier")
    }

    fn visit_str<E>(self, name: &str) -> Result<Self::Value, E> {
        Ok(self.0.iter().position(|other| *other == name))
    }
}

/// Encoding of a nested block
pub struct BlockRef<'a, T>(pub &'a T);

impl<T: ValueLike<Type: AsBlock> + Serialize> Serialize for BlockRef<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !is_optional_block::<T>() {
            return self.0.serialize(serializer);
        }
        let block = match self.0.residual() {
            None => Value::Value(self.0),
            Some(residual) => residual.map(|never| match never {}),
        };
        serde_as_vec::serialize(&block, serializer)
    }
}

/// Decoding of a nested block
pub struct BlockOwned<T>(pub T);

impl<'de, T: ValueLike<Type: AsBlock> + Deserialize<'de>> Deserialize<'de> for BlockOwned<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if const { !is_optional_block::<T>() } {
            return T::deserialize(deserializer).map(Self);
        }
        let human_readable = deserializer.is_human_readable();
        match serde_as_vec::deserialize(deserializer)? {
            Value::Value(block) => Ok(block),
            Value::Null => T::deserialize(UnitDeserializer::new()),
            Value::Unknown => unknown(human_readable),
        }
        .map(Self)
    }
}
