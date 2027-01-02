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

//! Values that are sent along with their type

use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    ops::{Deref, DerefMut},
};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error as _, MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_bytes::ByteBuf;

use crate::{
    encoding::{
        DYNAMIC_NAME,
        de::AttributeOwned,
        raw,
        read::{Borrow, NULL, decode_dynamic},
        typing::{serialize_dynamic, with_type},
    },
    schema::{AttributeLike, AttributeType, sealed::Type as _},
    value::ValueAny,
};

/// Value of a dynamic attribute, whose type is chosen by the user
///
/// Terraform sends the type along with the value, and refuses to have it changed:
/// `["a"]` is a tuple, and it is not the same value as `tolist(["a"])`.
/// The type is kept with the value, and each part of it is used again as long as it matches,
/// the elements of a tuple being matched by position only if their number has not changed.
/// Otherwise, it is the one of `T`, and it is only deduced from the value where `T` does not specify it
/// ([`ValueAny`]), as if it was written in a configuration: a tuple, or an object.
/// The collections whose elements can have different types are also sent as tuples, and objects.
///
/// `T` is the shape of the values that are accepted, the others being refused when they are decoded,
/// so they are reported during the validation.
/// It can be recursive, contrary to the types of the other attributes:
///
/// ```
/// use tf_provider::{schema::{AttributeType, Schema}, value::{Dynamic, Value, ValueList}};
///
/// #[derive(Schema)]
/// struct Tree {
///     name: Value<String>,
///     children: ValueList<Value<Tree>>,
/// }
///
/// #[derive(Schema)]
/// struct State {
///     tree: Dynamic<Value<Tree>>,
/// }
///
/// assert_eq!(Schema::of::<State>().block.attributes["tree"].attr_type, AttributeType::Any);
/// ```
///
/// As usual, `T` must support the null, and unknown values: they are not handled by [`Dynamic`].
/// Use [`ValueAny`] inside for the parts whose shape is not known.
///
/// A [`Dynamic`] can also contain others, for example to insert a value that comes from another attribute:
/// it keeps the type that was received with it.
/// On the contrary, the type of a value that was received inside another one is only known by the outermost one,
/// so it is lost if the value is moved out of it.
///
/// The type is only exchanged with Terraform. For any other use of serde, including the private states,
/// a [`Dynamic`] is the same as its value: once it is decoded, it is like a [new](Dynamic::new) one.
///
/// The type is encoded in JSON, whose depth is limited: a value nested over a few dozen levels cannot be decoded.
#[derive(Clone, Default)]
pub struct Dynamic<T = ValueAny> {
    /// Value, that can be modified
    pub value: T,
    /// Type sent by Terraform with this value, unless it is part of the one of an outer value
    ty: Option<AttributeType>,
}

impl<T> Dynamic<T> {
    /// Value whose type is the one of `T`, or is deduced if `T` does not specify it
    pub const fn new(value: T) -> Self {
        Self { value, ty: None }
    }
}

impl<T> From<T> for Dynamic<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> Deref for Dynamic<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}
impl<T> DerefMut for Dynamic<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: fmt::Debug> fmt::Debug for Dynamic<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}
impl<T: fmt::Display> fmt::Display for Dynamic<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}

/// The types are not compared
impl<T: PartialEq> PartialEq for Dynamic<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}
impl<T: Eq> Eq for Dynamic<T> {}
impl<T: PartialOrd> PartialOrd for Dynamic<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.value.partial_cmp(&other.value)
    }
}
impl<T: Ord> Ord for Dynamic<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value.cmp(&other.value)
    }
}
impl<T: Hash> Hash for Dynamic<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}

impl<T: Serialize + AttributeLike> Serialize for Dynamic<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !serializer.is_human_readable() {
            return self.value.serialize(serializer);
        }
        serializer.serialize_newtype_struct(DYNAMIC_NAME, &Recognized(self))
    }
}

/// Dynamic value, whose serializer is not human readable if it is one of ours
struct Recognized<'a, T>(&'a Dynamic<T>);

impl<T: Serialize + AttributeLike> Serialize for Recognized<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            return self.0.value.serialize(serializer);
        }
        serializer.serialize_newtype_struct(DYNAMIC_NAME, &Content(self.0))
    }
}

/// Dynamic value sent to Terraform, whose serializer is still not human readable if it is inside another one
struct Content<'a, T>(&'a Dynamic<T>);

impl<T: Serialize + AttributeLike> Serialize for Content<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Dynamic { value, ty } = self.0;
        if serializer.is_human_readable() {
            if ty.is_none() && value.residual().is_some() {
                return value.serialize(serializer);
            }
            return serialize_dynamic(value, &T::Type::SHAPE, ty.as_ref(), serializer);
        }
        match ty {
            Some(ty) => with_type(ty, value).serialize(serializer),
            None => serializer.serialize_some(value),
        }
    }
}

impl<T: AttributeLike> Dynamic<T> {
    fn read<'b, 'de, E>(data: &'b [u8], borrow: Borrow<'b, 'de>) -> Result<Self, E>
    where
        T: Deserialize<'de>,
        E: serde::de::Error,
    {
        let (ty, AttributeOwned(value)) =
            decode_dynamic(data, borrow, PhantomData).map_err(E::custom)?;
        Ok(Self { value, ty })
    }
}

impl<'de, T: Deserialize<'de> + AttributeLike> Deserialize<'de> for Dynamic<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_newtype_struct(DYNAMIC_NAME, DynamicVisitor(PhantomData))
    }
}

struct DynamicVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de> + AttributeLike> Visitor<'de> for DynamicVisitor<T> {
    type Value = Dynamic<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a value with its type")
    }

    /// The outer value has the type, and the other formats only have the value
    fn visit_newtype_struct<D: Deserializer<'de>>(self, value: D) -> Result<Self::Value, D::Error> {
        let AttributeOwned(value) = AttributeOwned::deserialize(value)?;
        Ok(Dynamic::new(value))
    }

    fn visit_borrowed_bytes<E: serde::de::Error>(self, data: &'de [u8]) -> Result<Self::Value, E> {
        Dynamic::read(data, Some)
    }
    fn visit_bytes<E: serde::de::Error>(self, data: &[u8]) -> Result<Self::Value, E> {
        Dynamic::read(data, |_| None)
    }

    /// JSON of Terraform, unless it is null
    fn visit_some<D: Deserializer<'de>>(self, value: D) -> Result<Self::Value, D::Error> {
        value.deserialize_any(self)
    }
    fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        self.visit_bytes(NULL)
    }
    /// `{"value": value, "type": type}` in the JSON of Terraform
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Json {
            r#type: serde_json::Value,
            value: serde_json::Value,
        }
        let Json { r#type, value } = Json::deserialize(MapAccessDeserializer::new(map))?;
        let typed = (ByteBuf::from(r#type.to_string()), value);
        self.visit_bytes(&raw::to_vec(&typed).map_err(A::Error::custom)?)
    }
}

#[cfg(test)]
mod tests;
