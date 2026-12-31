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

use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeSeed, Error, MapAccess, Visitor, value::UnitDeserializer},
};

use super::{
    AttributeLike, ValueLike,
    sealed::{Foreign, is_optional_block},
};
use crate::{
    encoding::de::decode,
    value::{MaybeUnknown, Value, de::unknown, serde_as_vec},
};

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

/// Added before the names of the fields, for the functions to recognize a structure that derives `Schema`
///
/// The names from serde cannot be used: they include the aliases.
pub const ARGUMENTS: &str = "$tf_provider::arguments";
/// Same as [`ARGUMENTS`], for a structure whose last field contains all the remaining arguments
///
/// The name of this field is repeated for each of them.
pub const VARIADIC: &str = "$tf_provider::variadic";

/// Add an argument to the variadic field
pub fn append<'de, T: AttributeLike + Deserialize<'de>, A: MapAccess<'de>>(
    list: Option<Vec<T>>,
    map: &mut A,
) -> Result<Vec<T>, A::Error> {
    let mut list = list.unwrap_or_default();
    list.push(map.next_value::<AttributeOwned<T>>()?.0);
    Ok(list)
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

/// Type of a field that is not [`ValueLike`], because it comes from another crate
///
/// It accepts neither null nor unknown, unless it is wrapped: `Wrapper::<T>::seed` is a function of the structure
/// for the wrappers, and the one of [`NoWrapper`] for the other types.
///
/// An attribute that can be null is given to the type even if it is null: it might have its own representation.
pub struct Wrapper<T>(PhantomData<T>);

/// See [`Wrapper`]
pub trait NoWrapper<T> {
    /// Decoding of a field whose Terraform type is `A`
    fn seed<A: ?Sized, const NULLABLE: bool>() -> ForeignSeed<Foreign<A, NULLABLE, false>, T> {
        ForeignSeed(PhantomData)
    }
}

impl<T> NoWrapper<T> for Wrapper<T> {}

macro_rules! wrappers {
    ($($wrapper:ident: $nullable:expr, $unknown:literal;)*) => {
        $(impl<T> Wrapper<$wrapper<T>> {
            /// Decoding of a field whose Terraform type is `A`
            pub fn seed<A: ?Sized, const NULLABLE: bool>()
            -> ForeignSeed<Foreign<A, $nullable, $unknown>, $wrapper<T>> {
                ForeignSeed(PhantomData)
            }
        })*
    };
}

wrappers! {
    Value: true, true;
    MaybeUnknown: NULLABLE, true;
    Option: true, false;
}

/// Decoding of a value of type `V` from the type `Y`
pub struct ForeignSeed<Y, V>(PhantomData<(Y, V)>);

impl<'de, Y: ValueLike, V: Deserialize<'de>> DeserializeSeed<'de> for ForeignSeed<Y, V> {
    type Value = V;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<V, D::Error> {
        decode::<Y, _, _>(PhantomData, deserializer)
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
            return decode::<T, _, _>(PhantomData, deserializer).map(Self);
        }
        let human_readable = deserializer.is_human_readable();
        match serde_as_vec::deserialize(deserializer)? {
            Value::Value(block) => Ok(block),
            Value::Null => T::deserialize(UnitDeserializer::new()),
            Value::Unknown => decode::<T, _, _>(PhantomData, unknown(human_readable)),
        }
        .map(Self)
    }
}
