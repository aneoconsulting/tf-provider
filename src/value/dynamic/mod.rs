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

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

use crate::{
    encoding::{
        de::{AttributeOwned, Typed},
        plain::{Plain, Type},
        raw,
        ser::to_plain,
    },
    schema::{AttributeLike, AttributeType, sealed::Type as _},
    value::ValueAny,
};

/// Value of a dynamic attribute, whose type is chosen by the user
///
/// Terraform sends the type along with the value, and refuses to have it changed:
/// `["a"]` is a tuple, and it is not the same value as `tolist(["a"])`.
/// The type is kept with the value, and it is used again as long as it matches.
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
/// Use [`ValueAny`] inside for the parts whose shape is not known,
/// or another [`Dynamic`] for the ones that must keep their own type when the rest is modified.
///
/// The type is encoded in JSON, whose depth is limited: a value nested over a few dozen levels cannot be decoded.
#[derive(Clone, Default)]
pub struct Dynamic<T = ValueAny> {
    /// Value, that can be modified
    pub value: T,
    /// Type sent by Terraform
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
        use serde::ser::Error;
        // The nested ones are only serialized once
        let value = to_plain(&self.value).map_err(S::Error::custom)?;
        if let Some(ty) = &self.ty
            && let Ok(value) = value.borrowed().conform(ty)
        {
            return (Plain::from(ty), value).serialize(serializer);
        }
        if matches!(value, Plain::Null | Plain::Unknown) {
            return value.serialize(serializer);
        }
        let ty = T::Type::SHAPE.type_of(&value);
        // The nested types are part of the one of the outermost value, like Terraform does
        let value = value.conform(&ty).map_err(S::Error::custom)?;
        (Plain::from(&ty), value).serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de> + AttributeLike> Deserialize<'de> for Dynamic<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (ty, value) = match Plain::deserialize(deserializer)? {
            value @ (Plain::Null | Plain::Unknown) => (None, value),
            Plain::Dynamic(ty, value) => (Some(ty), *value),
            // `{"type": type, "value": value}` in JSON
            Plain::Map(mut pair) => {
                let mut field = |name| {
                    let value = pair.remove(name);
                    value.ok_or_else(|| D::Error::missing_field(name))
                };
                let Type(ty) = Type::deserialize(field("type")?).map_err(D::Error::custom)?;
                (Some(ty), field("value")?)
            }
            _ => return Err(D::Error::custom("expected a value with its type")),
        };
        let value = match &ty {
            Some(ty) => {
                let mut value = value.conform(ty).map_err(D::Error::custom)?;
                T::Type::SHAPE.complete(&mut value, ty);
                value
            }
            None => value,
        };
        // The errors can only be reported on the whole attribute
        let AttributeOwned::<T, T>(value, _) = raw::decode(PhantomData, Typed::untyped(value))
            .map_err(|(path, message)| {
                if path.steps.is_empty() {
                    D::Error::custom(message)
                } else {
                    D::Error::custom(format_args!("{message}, at `{path}`"))
                }
            })?;
        Ok(Self { value, ty })
    }
}

#[cfg(test)]
mod tests;
