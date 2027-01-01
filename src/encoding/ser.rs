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

//! Serialization of the content of the dynamic values, without losing anything that Terraform distinguishes
//!
//! Terraform distinguishes fewer values than serde: [`Simple`] merges them, and a [`Target`] only handles the others.

use serde::{
    Serialize, Serializer,
    de::value::Error,
    ser::{
        Error as _, Impossible, SerializeMap, SerializeSeq, SerializeStruct,
        SerializeStructVariant, SerializeTuple, SerializeTupleStruct, SerializeTupleVariant,
    },
};

use super::DYNAMIC_NAME;

/// Value that does not contain others
#[derive(Clone, Copy)]
pub(crate) enum Scalar<'a> {
    Null,
    Unknown,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    String(&'a str),
    Bytes(&'a [u8]),
}

/// What is done with the values
pub(crate) trait Target: Sized {
    type Ok;
    /// The elements of a list have no key
    type Content: SerializeMap<Ok = Self::Ok, Error = Error>;

    fn scalar(self, value: Scalar) -> Result<Self::Ok, Error>;

    fn collection(self, _: Kind, _: Option<usize>) -> Result<Self::Content, Error> {
        Err(Error::custom(NOT_A_KEY))
    }

    /// Variant of an enumeration that is directly a collection
    fn variant(self, _: &'static str, _: Kind, _: usize) -> Result<Self::Content, Error> {
        Err(Error::custom(NOT_A_KEY))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    List,
    /// Nested dynamic value: its type, and its content
    Nested,
    Map,
}

/// Serializer that gives the values to a target
pub(crate) struct Simple<T> {
    target: T,
    /// The value is the content of a nested dynamic value
    dynamic: bool,
}

impl<T> Simple<T> {
    pub(crate) fn new(target: T) -> Self {
        let dynamic = false;
        Self { target, dynamic }
    }
}

macro_rules! scalars {
    ($($method:ident($ty:ty) => $variant:ident;)*) => {
        $(fn $method(self, value: $ty) -> Result<T::Ok, Error> {
            self.target.scalar(Scalar::$variant(value.into()))
        })*
    };
}
macro_rules! collections {
    ($($method:ident($($arg:ident: $ty:ty),*) -> $ok:ident => $kind:ident, $len:expr;)*) => {
        $(fn $method(self, $($arg: $ty),*) -> Result<Self::$ok, Error> {
            self.target.collection(Kind::$kind, $len).map(Content)
        })*
    };
}

impl<T: Target> Serializer for Simple<T> {
    type Ok = T::Ok;
    type Error = Error;
    type SerializeSeq = Content<T::Content>;
    type SerializeTuple = Content<T::Content>;
    type SerializeTupleStruct = Content<T::Content>;
    type SerializeTupleVariant = Content<T::Content>;
    type SerializeMap = T::Content;
    type SerializeStruct = Content<T::Content>;
    type SerializeStructVariant = Content<T::Content>;

    fn is_human_readable(&self) -> bool {
        !self.dynamic
    }

    scalars! {
        serialize_bool(bool) => Bool;
        serialize_i8(i8) => Int;
        serialize_i16(i16) => Int;
        serialize_i32(i32) => Int;
        serialize_i64(i64) => Int;
        serialize_u8(u8) => Uint;
        serialize_u16(u16) => Uint;
        serialize_u32(u32) => Uint;
        serialize_u64(u64) => Uint;
        serialize_f32(f32) => Float;
        serialize_f64(f64) => Float;
        serialize_str(&str) => String;
        serialize_bytes(&[u8]) => Bytes;
    }
    fn serialize_char(self, value: char) -> Result<T::Ok, Error> {
        self.serialize_str(value.encode_utf8(&mut [0; 4]))
    }
    fn serialize_none(self) -> Result<T::Ok, Error> {
        self.serialize_unit()
    }
    fn serialize_some<V: Serialize + ?Sized>(self, value: &V) -> Result<T::Ok, Error> {
        value.serialize(Simple::new(self.target))
    }
    fn serialize_unit(self) -> Result<T::Ok, Error> {
        self.target.scalar(Scalar::Null)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<T::Ok, Error> {
        self.target.collection(Kind::List, Some(0))?.end()
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<T::Ok, Error> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<V: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &V,
    ) -> Result<T::Ok, Error> {
        if name == rmp_serde::MSGPACK_EXT_STRUCT_NAME {
            return self.target.scalar(Scalar::Unknown);
        }
        value.serialize(Simple {
            target: self.target,
            dynamic: name == DYNAMIC_NAME,
        })
    }
    fn serialize_newtype_variant<V: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &V,
    ) -> Result<T::Ok, Error> {
        let mut map = self.serialize_map(Some(1))?;
        map.serialize_entry(variant, value)?;
        map.end()
    }
    collections! {
        serialize_seq(len: Option<usize>) -> SerializeSeq => List, len;
        serialize_tuple_struct(_name: &'static str, len: usize) -> SerializeTupleStruct => List, Some(len);
        serialize_struct(_name: &'static str, len: usize) -> SerializeStruct => Map, Some(len);
    }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Error> {
        let kind = if self.dynamic {
            Kind::Nested
        } else {
            Kind::List
        };
        self.target.collection(kind, Some(len)).map(Content)
    }
    fn serialize_map(self, len: Option<usize>) -> Result<T::Content, Error> {
        self.target.collection(Kind::Map, len)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Error> {
        self.target.variant(variant, Kind::List, len).map(Content)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Error> {
        self.target.variant(variant, Kind::Map, len).map(Content)
    }
}

/// Content of a collection that is not a map for serde
pub(crate) struct Content<C>(C);

macro_rules! contents {
    ($($trait:ident: $method:ident($($name:ident)?);)*) => {
        $(impl<C: SerializeMap> $trait for Content<C> {
            type Ok = C::Ok;
            type Error = C::Error;

            fn $method<T: Serialize + ?Sized>(
                &mut self,
                $($name: &'static str,)?
                value: &T,
            ) -> Result<(), C::Error> {
                $(self.0.serialize_key($name)?;)?
                self.0.serialize_value(value)
            }
            fn end(self) -> Result<C::Ok, C::Error> {
                self.0.end()
            }
        })*
    };
}
contents! {
    SerializeSeq: serialize_element();
    SerializeTuple: serialize_element();
    SerializeTupleStruct: serialize_field();
    SerializeTupleVariant: serialize_field();
    SerializeStruct: serialize_field(name);
    SerializeStructVariant: serialize_field(name);
}

/// Target that gives the only value that is expected to a function
pub(crate) struct Only<F>(pub(crate) F);

const NOT_A_KEY: &str = "the keys of a map must be strings";

impl<T, F: FnOnce(Scalar) -> Result<T, Error>> Target for Only<F> {
    type Ok = T;
    type Content = Impossible<T, Error>;

    #[inline(always)]
    fn scalar(self, value: Scalar) -> Result<T, Error> {
        self.0(value)
    }
}

/// Target that gives the key of a map to a function: Terraform only has strings
pub(crate) fn key(write: impl FnOnce(&str) -> Result<(), Error>) -> Simple<impl Target<Ok = ()>> {
    Simple::new(Only(|key: Scalar| match key {
        Scalar::String(key) => write(key),
        _ => Err(Error::custom(NOT_A_KEY)),
    }))
}
