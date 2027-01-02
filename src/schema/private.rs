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
    de::{
        DeserializeSeed, Error, IgnoredAny, MapAccess, SeqAccess, Unexpected, Visitor,
        value::UnitDeserializer,
    },
    ser::SerializeStruct,
};

use super::{
    ValueLike,
    sealed::{Foreign, is_optional_block},
    types::StructType,
};
use crate::{
    encoding::de::decode,
    value::{MaybeUnknown, Value, de::unknown, serde_as_vec},
};

pub use super::{
    sealed::{AsBlock, default_constraint, has_dynamic, is_list},
    shape::describe,
};
pub use serde;

/// Error of a field that is missing
pub fn required<T, E: Error>(value: Option<T>, name: &'static str) -> Result<T, E> {
    value.ok_or_else(|| E::missing_field(name))
}

/// Structure that derives `Schema`: its fields can be decoded one by one, among the ones of another structure
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be flattened",
    note = "only a structure that derives `Schema`, and whose fields have names, can be flattened"
)]
pub trait Fields: StructType {
    /// Names of its own fields, followed by all the names of each flattened structure
    const PARTS: &'static [&'static [&'static str]];
    /// All the names
    const NAMES: &'static [&'static str] = AllNames::<Self>::NAMES;
    /// Are some of the fields nested blocks
    const HAS_BLOCKS: bool;
    /// Does the last argument contain all the remaining ones
    const VARIADIC: bool;

    /// Fields that are already decoded
    type Partial;

    /// No field is decoded
    fn start() -> Self::Partial;

    /// Structure whose fields are all decoded
    fn finish<E: Error>(partial: Self::Partial) -> Result<Self, E>;
}

/// See [`Fields`]
pub trait SerializeFields: Fields {
    /// Serialize all the fields, including the ones of the flattened structures
    fn serialize_fields<S: SerializeStruct>(&self, state: &mut S) -> Result<(), S::Error>;
}

/// See [`Fields`]
pub trait DeserializeFields<'de>: Fields {
    /// Decode the value of the field whose name is at this index
    fn decode_field<A: MapAccess<'de>>(
        partial: &mut Self::Partial,
        index: usize,
        map: &mut A,
    ) -> Result<(), A::Error>;

    /// Decode all the fields, as the arguments of a function
    ///
    /// A structure that has blocks cannot be used for them.
    fn decode_arguments<A: SeqAccess<'de>>(_seq: &mut A) -> Result<Self, A::Error> {
        Err(A::Error::invalid_type(Unexpected::Seq, &"an object"))
    }
}

/// Concatenation of the names, the length of an array being unable to depend on a generic type
struct AllNames<T, const CAPACITY: usize = 0>(PhantomData<T>);

impl<T: Fields, const CAPACITY: usize> AllNames<T, CAPACITY> {
    /// The names beyond the capacity are ignored
    const ARRAY: [&'static str; CAPACITY] = {
        let mut names = [""; CAPACITY];
        let mut index = 0;
        while index < CAPACITY && index < Self::LEN {
            let (part, name) = locate(T::PARTS, index);
            names[index] = T::PARTS[part][name];
            index += 1;
        }
        names
    };
    const LEN: usize = {
        let (mut len, mut part) = (0, 0);
        while part < T::PARTS.len() {
            len += T::PARTS[part].len();
            part += 1;
        }
        len
    };
}

impl<T: Fields> AllNames<T> {
    const NAMES: &'static [&'static str] = {
        let names: &'static [&'static str] = match Self::LEN {
            _ if T::PARTS.len() == 1 => T::PARTS[0],
            0..=32 => &AllNames::<T, 32>::ARRAY,
            33..=256 => &AllNames::<T, 256>::ARRAY,
            257..=4096 => &AllNames::<T, 4096>::ARRAY,
            _ => panic!("the structure has too many fields"),
        };
        names.split_at(Self::LEN).0
    };
}

/// Position of a name of [`Fields::NAMES`]: index of the part, and index in this part
pub const fn locate(parts: &[&[&str]], mut index: usize) -> (usize, usize) {
    let mut part = 0;
    while index >= parts[part].len() {
        index -= parts[part].len();
        part += 1;
    }
    (part, index)
}

/// Are the names of a flattened structure different from the previous ones
pub const fn has_new_names<T: Fields>(part: usize) -> bool {
    let (mut start, mut index) = (0, 0);
    while index < part {
        start += T::PARTS[index].len();
        index += 1;
    }
    let mut index = 0;
    while index < T::PARTS[part].len() {
        let mut other = 0;
        while other < start {
            if same_name(T::NAMES[other], T::PARTS[part][index]) {
                return false;
            }
            other += 1;
        }
        index += 1;
    }
    true
}

const fn same_name(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// Decode a structure
pub fn deserialize_struct<'de, T: DeserializeFields<'de>, D: Deserializer<'de>>(
    name: &'static str,
    deserializer: D,
) -> Result<T, D::Error> {
    let visitor = StructVisitor {
        name,
        ty: PhantomData,
    };
    deserializer.deserialize_struct(name, T::NAMES, visitor)
}

struct StructVisitor<T> {
    name: &'static str,
    ty: PhantomData<T>,
}

impl<'de, T: DeserializeFields<'de>> Visitor<'de> for StructVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "struct {}", self.name)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<T, A::Error> {
        T::decode_arguments(&mut seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<T, A::Error> {
        let mut partial = T::start();
        while let Some(index) = map.next_key_seed(FieldNames(T::NAMES))? {
            match index {
                Some(index) => T::decode_field(&mut partial, index, &mut map)?,
                None => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        T::finish(partial)
    }
}

/// Get the index of the field
struct FieldNames(&'static [&'static str]);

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
    fn seed<A: ?Sized, const NULLABLE: bool>() -> Seed<Foreign<A, NULLABLE, false>, T> {
        Seed(PhantomData)
    }
}

impl<T> NoWrapper<T> for Wrapper<T> {}

macro_rules! wrappers {
    ($($wrapper:ident: $nullable:expr, $unknown:literal;)*) => {
        $(impl<T> Wrapper<$wrapper<T>> {
            /// Decoding of a field whose Terraform type is `A`
            pub fn seed<A: ?Sized, const NULLABLE: bool>()
            -> Seed<Foreign<A, $nullable, $unknown>, $wrapper<T>> {
                Seed(PhantomData)
            }
        })*
    };
}

wrappers! {
    Value: true, true;
    MaybeUnknown: NULLABLE, true;
    Option: true, false;
}

/// Decoding of an attribute
pub fn attribute<T>() -> Seed<T, T> {
    Seed(PhantomData)
}

/// Decoding of a value of type `V` from the type `Y`
pub struct Seed<Y, V>(PhantomData<(Y, V)>);

impl<'de, Y: ValueLike, V: Deserialize<'de>> DeserializeSeed<'de> for Seed<Y, V> {
    type Value = V;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<V, D::Error> {
        decode::<Y, _, _>(PhantomData, deserializer)
    }
}

impl<Y, V> Seed<Y, V> {
    /// Same decoding, for a value of type `W`
    pub fn with<W>(self) -> Seed<Y, W> {
        Seed(PhantomData)
    }
}

/// Structure whose field `INDEX`, of type `T`, is serialized by a function
pub trait SerializeWith<T, const INDEX: usize> {
    /// Call the function
    fn serialize_with<S: Serializer>(value: &T, serializer: S) -> Result<S::Ok, S::Error>;
}

/// Structure whose field `INDEX`, of type `T`, is deserialized by a function
pub trait DeserializeWith<'de, T, const INDEX: usize> {
    /// Call the function
    fn deserialize_with<D: Deserializer<'de>>(deserializer: D) -> Result<T, D::Error>;
}

/// Field `INDEX` of the structure `S`, that is converted by a function
pub struct Converted<S, T, const INDEX: usize> {
    /// Value, or reference to it to serialize it
    pub value: T,
    structure: PhantomData<S>,
}

impl<S, T, const INDEX: usize> Converted<S, T, INDEX> {
    /// Field to convert
    pub fn new(value: T) -> Self {
        Self {
            value,
            structure: PhantomData,
        }
    }
}

impl<S: SerializeWith<T, INDEX>, T, const INDEX: usize> Serialize for Converted<S, &T, INDEX> {
    fn serialize<Z: Serializer>(&self, serializer: Z) -> Result<Z::Ok, Z::Error> {
        S::serialize_with(self.value, serializer)
    }
}

impl<'de, S: DeserializeWith<'de, T, INDEX>, T, const INDEX: usize> Deserialize<'de>
    for Converted<S, T, INDEX>
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        S::deserialize_with(deserializer).map(Self::new)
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
