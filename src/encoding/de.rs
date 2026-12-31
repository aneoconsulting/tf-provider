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

//! Decoding of what Terraform sends
//!
//! `0.1` is sent as a string, because no float is equal to it. The whole value is decoded through [`Typed`],
//! that converts the strings if the Rust type requests a number, and refuses the numbers that it cannot hold.
//! The Terraform type of the attributes is only needed for the Rust types that accept anything.
//!
//! The null and unknown values are refused according to the schema, before the Rust type sees them.

use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{
        DeserializeSeed, EnumAccess, Error, MapAccess, SeqAccess, Unexpected, VariantAccess,
        Visitor,
    },
    forward_to_deserialize_any,
};

use super::{DYNAMIC_NAME, VALUE_NAME, read::Token};
use crate::{
    schema::{
        AttributeLike, ValueLike,
        sealed::{Type, Untyped},
        shape::Shape,
    },
    value::number::is_number,
};

/// Decoding of an attribute from its type
pub struct AttributeOwned<T>(pub T);

impl<'de, T: AttributeLike + Deserialize<'de>> Deserialize<'de> for AttributeOwned<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        decode::<T, _, _>(PhantomData, deserializer).map(Self)
    }
}

/// Decode a value of type `Y`
pub(crate) fn decode<'de, Y: ValueLike + ?Sized, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
    seed: V,
    deserializer: D,
) -> Result<V::Value, D::Error> {
    // The binary formats, like the private states, only depend on the Rust types
    if !deserializer.is_human_readable() {
        return seed.deserialize(deserializer);
    }
    seed.deserialize(Typed::<Y, D>::new(deserializer))
}

/// Content of the variant of an enumeration
struct Variant<V>(V);

impl<'de, V: Visitor<'de>> DeserializeSeed<'de> for Variant<V> {
    type Value = V::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<V::Value, D::Error> {
        deserializer.deserialize_any(self.0)
    }
}

/// Deserializer or visitor for a value of type `Y`
///
/// It wraps each value several times, so all that is known at compile time is in its type.
/// `REQUESTED` is what the Rust type has requested, for a visitor.
pub(crate) struct Typed<Y: ?Sized, I, const REQUESTED: u8 = ANY> {
    inner: I,
    ty: PhantomData<Y>,
}

const ANY: u8 = 0;
const NUMBER: u8 = 1;
/// The large floats are seen as integers otherwise
const FLOAT: u8 = 2;
const SINGLE: u8 = 3;
const TEXT: u8 = 4;
/// The content is the value itself, and not an unknown value
const NEWTYPE: u8 = 5;

impl<Y: ValueLike + ?Sized, I, const REQUESTED: u8> Typed<Y, I, REQUESTED> {
    pub(crate) fn new(inner: I) -> Self {
        Self {
            inner,
            ty: PhantomData,
        }
    }

    fn check_null<E: Error>() -> Result<(), E> {
        if Y::NULLABLE {
            Ok(())
        } else {
            Err(E::custom("the value is required"))
        }
    }
}

macro_rules! deserialize {
    ($($method:ident($($arg:ident: $ty:ty),*) => $inner:ident, $requested:ident;)*) => {
        $(fn $method<V: Visitor<'de>>(self, $($arg: $ty,)* visitor: V) -> Result<V::Value, D::Error> {
            self.inner.$inner($($arg,)* Typed::<Y, V, $requested>::new(visitor))
        })*
    };
}

impl<'de, Y: ValueLike + ?Sized, D: Deserializer<'de>> Deserializer<'de> for Typed<Y, D> {
    type Error = D::Error;

    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }

    deserialize! {
        deserialize_any() => deserialize_any, ANY;
        // JSON would refuse the numbers sent as text without calling the visitor
        deserialize_i8() => deserialize_any, NUMBER;
        deserialize_i16() => deserialize_any, NUMBER;
        deserialize_i32() => deserialize_any, NUMBER;
        deserialize_i64() => deserialize_any, NUMBER;
        deserialize_i128() => deserialize_any, NUMBER;
        deserialize_u8() => deserialize_any, NUMBER;
        deserialize_u16() => deserialize_any, NUMBER;
        deserialize_u32() => deserialize_any, NUMBER;
        deserialize_u64() => deserialize_any, NUMBER;
        deserialize_u128() => deserialize_any, NUMBER;
        deserialize_f32() => deserialize_any, SINGLE;
        deserialize_f64() => deserialize_any, FLOAT;
        deserialize_bytes() => deserialize_bytes, ANY;
        deserialize_byte_buf() => deserialize_byte_buf, ANY;
        deserialize_option() => deserialize_option, ANY;
        deserialize_struct(name: &'static str, fields: &'static [&'static str]) => deserialize_struct, ANY;
        deserialize_enum(name: &'static str, variants: &'static [&'static str]) => deserialize_enum, ANY;
        deserialize_identifier() => deserialize_identifier, ANY;
        deserialize_ignored_any() => deserialize_ignored_any, ANY;
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, D::Error> {
        let visitor = Typed::<Y, V, NEWTYPE>::new(visitor);
        if Y::Type::IS_JSON && matches!(name, DYNAMIC_NAME | VALUE_NAME) {
            return self.inner.deserialize_option(visitor);
        }
        self.inner.deserialize_newtype_struct(name, visitor)
    }
    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        let visitor = Typed::<Y, V, TEXT>::new(visitor);
        if matches!(Y::Type::SHAPE, Shape::Number) {
            // Custom types can use the text of the numbers
            return self.inner.deserialize_identifier(visitor);
        }
        self.inner.deserialize_str(visitor)
    }
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.deserialize_str(visitor)
    }

    forward_to_deserialize_any! {
        bool char unit unit_struct seq tuple tuple_struct map
    }
}

macro_rules! visit {
    ($($method:ident($ty:ty);)*) => {
        $(fn $method<E: Error>(self, value: $ty) -> Result<V::Value, E> {
            self.inner.$method(value)
        })*
    };
}
/// The numbers must be the same once they are converted to the requested float
macro_rules! visit_integer {
    ($($method:ident($ty:ty);)*) => {
        $(fn $method<E: Error>(self, value: $ty) -> Result<V::Value, E> {
            let integer = value as i128;
            if (REQUESTED == FLOAT && integer as f64 as i128 != integer)
                || (REQUESTED == SINGLE && integer as f32 as i128 != integer)
            {
                return Err(E::custom(inexact(&value.to_string())));
            }
            self.inner.$method(value)
        })*
    };
}
macro_rules! visit_text {
    ($($method:ident($ty:ty);)*) => {
        $(fn $method<E: Error>(self, value: $ty) -> Result<V::Value, E> {
            let is_requested = const {
                match REQUESTED {
                    NUMBER | FLOAT | SINGLE => true,
                    TEXT => false,
                    _ => matches!(Y::Type::SHAPE, Shape::Number),
                }
            };
            if !is_requested {
                return self.inner.$method(value);
            }
            match parse_number(&value) {
                Some(Token::Int(value)) => return self.visit_i64(value),
                Some(Token::Uint(value)) => return self.visit_u64(value),
                Some(Token::Float(value)) if REQUESTED != NUMBER => return self.visit_f64(value),
                _ => {}
            }
            // Custom types can support more numbers
            let inexact = (REQUESTED != ANY && is_number(&value)).then(|| inexact(&value));
            self.inner
                .$method(value)
                .map_err(|err| inexact.map_or(err, E::custom))
        })*
    };
}

impl<'de, Y: ValueLike + ?Sized, V: Visitor<'de>, const REQUESTED: u8> Visitor<'de>
    for Typed<Y, V, REQUESTED>
{
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(f)
    }

    visit! {
        visit_bool(bool);
        visit_bytes(&[u8]);
        visit_borrowed_bytes(&'de [u8]);
        visit_byte_buf(Vec<u8>);
    }
    visit_integer! {
        visit_i64(i64);
        visit_u64(u64);
    }
    fn visit_f64<E: Error>(self, value: f64) -> Result<V::Value, E> {
        if REQUESTED == SINGLE && f64::from(value as f32) != value {
            return Err(E::custom(inexact(&value.to_string())));
        }
        self.inner.visit_f64(value)
    }
    visit_text! {
        visit_str(&str);
        visit_borrowed_str(&'de str);
        visit_string(String);
    }

    fn visit_none<E: Error>(self) -> Result<V::Value, E> {
        Self::check_null()?;
        self.inner.visit_none()
    }
    fn visit_unit<E: Error>(self) -> Result<V::Value, E> {
        Self::check_null()?;
        self.inner.visit_unit()
    }
    fn visit_some<D: Deserializer<'de>>(self, content: D) -> Result<V::Value, D::Error> {
        self.inner.visit_some(Typed::<Y, D>::new(content))
    }
    /// The unknown values are also seen as newtypes
    fn visit_newtype_struct<D: Deserializer<'de>>(self, content: D) -> Result<V::Value, D::Error> {
        if REQUESTED == NEWTYPE {
            return self.inner.visit_newtype_struct(Typed::<Y, D>::new(content));
        }
        if !Y::UNKNOWN {
            return Err(D::Error::custom("the value is not known yet"));
        }
        self.inner.visit_newtype_struct(content)
    }
    /// A structure could read its fields from a sequence, but only the arguments of a function are given this way
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<V::Value, A::Error> {
        if matches!(Y::Type::SHAPE, Shape::Structure(_)) {
            return Err(A::Error::invalid_type(Unexpected::Seq, &"an object"));
        }
        self.inner.visit_seq(Elements::<Y, A>::new(seq))
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        self.inner.visit_map(Elements::<Y, A>::new(map))
    }
    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<V::Value, A::Error> {
        self.inner.visit_enum(Elements::<Y, A>::new(data))
    }
}

/// Content of a collection of type `Y`, or seed of one of its elements
struct Elements<Y: ?Sized, I> {
    inner: I,
    index: usize,
    ty: PhantomData<Y>,
}

impl<Y: ?Sized, I> Elements<Y, I> {
    fn new(inner: I) -> Self {
        Self {
            inner,
            index: 0,
            ty: PhantomData,
        }
    }

    fn element<V>(&mut self, seed: V) -> Elements<Y, V> {
        let index = self.index;
        self.index += 1;
        Elements {
            index,
            ..Elements::new(seed)
        }
    }
}

impl<'de, Y: ValueLike + ?Sized, S: DeserializeSeed<'de>> DeserializeSeed<'de> for Elements<Y, S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<S::Value, D::Error> {
        Y::decode_element(self.index, self.inner, deserializer)
    }
}

impl<'de, Y: ValueLike + ?Sized, A: SeqAccess<'de>> SeqAccess<'de> for Elements<Y, A> {
    type Error = A::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, A::Error> {
        let seed = self.element(seed);
        self.inner.next_element_seed(seed)
    }
    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

impl<'de, Y: ValueLike + ?Sized, A: MapAccess<'de>> MapAccess<'de> for Elements<Y, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, A::Error> {
        // The keys are always strings for Terraform
        self.inner.next_key_seed(Elements::<Untyped, _>::new(seed))
    }
    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, A::Error> {
        let seed = self.element(seed);
        self.inner.next_value_seed(seed)
    }
    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

impl<'de, Y: ValueLike + ?Sized, A: EnumAccess<'de>> EnumAccess<'de> for Elements<Y, A> {
    type Error = A::Error;
    type Variant = Elements<Y, A::Variant>;

    fn variant_seed<T: DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<(T::Value, Self::Variant), A::Error> {
        let (name, content) = self.inner.variant_seed(seed)?;
        Ok((name, Elements::new(content)))
    }
}

impl<'de, Y: ValueLike + ?Sized, A: VariantAccess<'de>> VariantAccess<'de> for Elements<Y, A> {
    type Error = A::Error;

    fn unit_variant(self) -> Result<(), A::Error> {
        self.inner.unit_variant()
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(
        mut self,
        seed: T,
    ) -> Result<T::Value, A::Error> {
        let seed = self.element(seed);
        self.inner.newtype_variant_seed(seed)
    }
    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, A::Error> {
        self.newtype_variant_seed(Variant(visitor))
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, A::Error> {
        self.newtype_variant_seed(Variant(visitor))
    }
}

/// Error for a number that would lose digits
pub(crate) fn inexact(number: &str) -> String {
    format!("the number {number} is too large, or too precise: the type `Number` supports it")
}

/// Number that is sent as text, unless it would lose digits
pub(crate) fn parse_number(text: &str) -> Option<Token<'static>> {
    let integer = text.parse().map(Token::Int);
    let integer = integer.or_else(|_| text.parse().map(Token::Uint));
    integer.ok().or_else(|| exact_float(text).map(Token::Float))
}

/// Float that Terraform considers as equal to the given number
///
/// The integers are compared exactly, and the other numbers are equal if their shortest representation is the same.
pub(crate) fn exact_float(text: &str) -> Option<f64> {
    let value: f64 = text.parse().ok()?;
    let same = if !text.contains('.') {
        format!("{value:.0}") == text
    } else if value.abs() >= 1e-5 {
        // Much faster, but the other numbers would have an exponent
        serde_json::to_string(&value).ok()? == text
    } else {
        value.to_string() == text
    };
    same.then_some(value)
}
