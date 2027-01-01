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
    de::{EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor},
};

use crate::{
    encoding::{
        de::{AttributeOwned, Typed},
        plain::{Plain, PlainVisitor, Type},
        raw,
        ser::{DYNAMIC_NAME, to_plain_content},
    },
    schema::{AttributeLike, AttributeType, sealed::Type as _, shape::Shape},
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

impl<T: Serialize + AttributeLike> Dynamic<T> {
    /// Serialize the value with its whole type, that contains the ones of the nested values like Terraform does
    fn serialize_outermost<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let value = to_plain_content(&self.value).map_err(S::Error::custom)?;
        if self.ty.is_none() && matches!(value, Plain::Null | Plain::Unknown) {
            return value.serialize(serializer);
        }
        let (ty, value) = T::Type::SHAPE
            .resolve(value, self.ty.as_ref())
            .map_err(S::Error::custom)?;
        (Plain::from(&ty), value).serialize(serializer)
    }
}

impl<T: Serialize + AttributeLike> Serialize for Dynamic<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Content<'a, T>(&'a Dynamic<T>);
        impl<T: Serialize + AttributeLike> Serialize for Content<'_, T> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                if serializer.is_human_readable() {
                    return self.0.serialize_outermost(serializer);
                }
                (
                    Plain::from(self.0.ty.as_ref().unwrap_or(&AttributeType::Any)),
                    &self.0.value,
                )
                    .serialize(serializer)
            }
        }
        // The private states are not read by Terraform
        if !serializer.is_human_readable() {
            return self.serialize_outermost(serializer);
        }
        serializer.serialize_newtype_struct(DYNAMIC_NAME, &Content(self))
    }
}

impl<'de, T: Deserialize<'de> + AttributeLike> Dynamic<T> {
    /// Decode a value sent with its type
    fn from_plain<E: serde::de::Error>(value: Plain<'de>) -> Result<Self, E> {
        let mut value = match value {
            // `{"type": type, "value": value}` in JSON
            Plain::Map(mut pair) => {
                let mut field = |name| pair.remove(name).ok_or_else(|| E::missing_field(name));
                let Type(ty) = Type::deserialize(field("type")?).map_err(E::custom)?;
                Plain::Dynamic(ty, field("value")?.into())
            }
            value => value,
        };
        value.conform(&AttributeType::Any).map_err(E::custom)?;
        let (ty, value) = match value {
            Plain::Dynamic(ty, value) => {
                // The nested values can be sent with their own type
                let resolved = Shape::Untyped.resolve(*value, Some(&ty));
                let (ty, mut value) = resolved.map_err(E::custom)?;
                T::Type::SHAPE.complete(&mut value);
                (Some(ty), value)
            }
            value => (None, value),
        };
        // The errors can only be reported on the whole attribute
        let AttributeOwned::<T>(value) =
            raw::decode(PhantomData, Typed::untyped(value)).map_err(|(path, message)| {
                if path.steps.is_empty() {
                    E::custom(message)
                } else {
                    E::custom(format_args!("{message}, at `{path}`"))
                }
            })?;
        Ok(Self { value, ty })
    }
}

impl<'de, T: Deserialize<'de> + AttributeLike> Deserialize<'de> for Dynamic<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(DynamicVisitor(PhantomData))
    }
}

struct DynamicVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de> + AttributeLike> Visitor<'de> for DynamicVisitor<T> {
    type Value = Dynamic<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a value with its type")
    }

    /// The outer value has the type, and it has already been checked
    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Self::Value, A::Error> {
        let (_, content) = data.variant::<String>()?;
        let AttributeOwned::<T>(value) = content.newtype_variant()?;
        Ok(Dynamic::new(value))
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Dynamic::from_plain(Plain::Null)
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Dynamic::from_plain(Plain::Null)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, ext: D) -> Result<Self::Value, D::Error> {
        Dynamic::from_plain(PlainVisitor.visit_newtype_struct(ext)?)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Dynamic::from_plain(PlainVisitor.visit_seq(seq)?)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        Dynamic::from_plain(PlainVisitor.visit_map(map)?)
    }
}

#[cfg(test)]
mod tests;
