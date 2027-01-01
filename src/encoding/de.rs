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
//! that converts the strings if the Rust type requests a number.
//! The Terraform type of the attributes is only needed for the Rust types that accept anything.
//!
//! The null and unknown values are refused according to the schema, before the Rust type sees them.

use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, EnumAccess, Error, MapAccess, SeqAccess, VariantAccess, Visitor},
};

use crate::schema::{
    AttributeLike, ValueLike,
    sealed::{Type, Untyped},
    shape::Shape,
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
const TEXT: u8 = 3;
/// The content is the value itself, and not an unknown value
const NEWTYPE: u8 = 4;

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

impl<D> Typed<Untyped, D> {
    /// Deserializer of a value whose Terraform type is not known
    pub(crate) fn untyped(inner: D) -> Self {
        Self::new(inner)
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
        // Message Pack would refuse the other values without calling the visitor
        deserialize_bool() => deserialize_any, ANY;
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
        deserialize_f32() => deserialize_any, FLOAT;
        deserialize_f64() => deserialize_any, FLOAT;
        deserialize_str() => deserialize_str, TEXT;
        deserialize_string() => deserialize_string, TEXT;
        deserialize_char() => deserialize_char, ANY;
        deserialize_bytes() => deserialize_bytes, ANY;
        deserialize_byte_buf() => deserialize_byte_buf, ANY;
        deserialize_option() => deserialize_option, ANY;
        deserialize_unit() => deserialize_unit, ANY;
        deserialize_unit_struct(name: &'static str) => deserialize_unit_struct, ANY;
        deserialize_newtype_struct(name: &'static str) => deserialize_newtype_struct, NEWTYPE;
        deserialize_seq() => deserialize_seq, ANY;
        deserialize_tuple(len: usize) => deserialize_tuple, ANY;
        deserialize_tuple_struct(name: &'static str, len: usize) => deserialize_tuple_struct, ANY;
        deserialize_map() => deserialize_map, ANY;
        deserialize_struct(name: &'static str, fields: &'static [&'static str]) => deserialize_struct, ANY;
        deserialize_enum(name: &'static str, variants: &'static [&'static str]) => deserialize_enum, ANY;
        deserialize_identifier() => deserialize_identifier, ANY;
        deserialize_ignored_any() => deserialize_ignored_any, ANY;
    }
}

macro_rules! visit {
    ($($method:ident($ty:ty);)*) => {
        $(fn $method<E: Error>(self, value: $ty) -> Result<V::Value, E> {
            self.inner.$method(value)
        })*
    };
}
macro_rules! visit_wide {
    ($($method:ident($ty:ty);)*) => {
        $(fn $method<E: Error>(self, value: $ty) -> Result<V::Value, E> {
            if REQUESTED == FLOAT
                && let Some(value) = exact_float(&value.to_string())
            {
                return self.inner.visit_f64(value);
            }
            self.inner.$method(value)
        })*
    };
}
macro_rules! visit_text {
    ($($method:ident($ty:ty);)*) => {
        $(fn $method<E: Error>(self, value: $ty) -> Result<V::Value, E> {
            let is_number = const {
                match REQUESTED {
                    NUMBER | FLOAT => true,
                    TEXT => false,
                    _ => matches!(Y::Type::SHAPE, Shape::Number),
                }
            };
            if !is_number {
                return self.inner.$method(value);
            }
            if let Ok(value) = value.parse() {
                return self.inner.visit_i64(value);
            }
            if let Ok(value) = value.parse() {
                return self.inner.visit_u64(value);
            }
            if let Ok(value) = value.parse() {
                return self.visit_i128(value);
            }
            if let Ok(value) = value.parse() {
                return self.visit_u128(value);
            }
            if let Some(value) = exact_float(&value) {
                return self.inner.visit_f64(value);
            }
            // Custom types can support more numbers
            let inexact = (REQUESTED == FLOAT && value.parse::<f64>().is_ok()).then(|| inexact(&value));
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
        visit_i8(i8);
        visit_i16(i16);
        visit_i32(i32);
        visit_i64(i64);
        visit_u8(u8);
        visit_u16(u16);
        visit_u32(u32);
        visit_u64(u64);
        visit_f32(f32);
        visit_f64(f64);
        visit_char(char);
        visit_bytes(&[u8]);
        visit_borrowed_bytes(&'de [u8]);
        visit_byte_buf(Vec<u8>);
    }
    visit_wide! {
        visit_i128(i128);
        visit_u128(u128);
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
        if !Y::UNKNOWN && REQUESTED != NEWTYPE {
            return Err(D::Error::custom("the value is not known yet"));
        }
        self.inner.visit_newtype_struct(Typed::<Y, D>::new(content))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<V::Value, A::Error> {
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

/// Error for a number that would lose digits as a float
pub(crate) fn inexact(number: &str) -> String {
    format!("the number {number} is too large, or too precise")
}

/// Float whose shortest representation is the given number
pub(crate) fn exact_float(text: &str) -> Option<f64> {
    text.parse()
        .ok()
        .filter(|value: &f64| value.to_string() == text)
}
