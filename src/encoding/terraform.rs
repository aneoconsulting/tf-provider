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

//! Serialization of what is sent to Terraform

use serde::{
    Serialize, Serializer,
    ser::{
        Error, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant, SerializeTuple,
        SerializeTupleStruct, SerializeTupleVariant,
    },
};

use super::DYNAMIC_NAME;

/// Serializer that wraps the one of Message Pack for the whole value
///
/// The dynamic values recognize it, and the numbers that Terraform does not support are refused.
pub(crate) struct Terraform<S> {
    inner: S,
    /// The value is the content of the first newtype of [`DYNAMIC_NAME`]
    dynamic: bool,
}

impl<S> Terraform<S> {
    pub(crate) fn new(inner: S) -> Self {
        let dynamic = false;
        Self { inner, dynamic }
    }
}

/// Value, or content of a collection, that is serialized with [`Terraform`]
pub(crate) struct Wrapped<T>(T);

impl<T: Serialize + ?Sized> Serialize for Wrapped<&T> {
    #[inline]
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(Terraform::new(serializer))
    }
}

macro_rules! scalars {
    ($($method:ident($($arg:ident: $ty:ty),*);)*) => {
        $(#[inline]
        fn $method(self, $($arg: $ty),*) -> Result<S::Ok, S::Error> {
            self.inner.$method($($arg),*)
        })*
    };
}
macro_rules! floats {
    ($($method:ident($ty:ty);)*) => {
        $(#[inline]
        fn $method(self, value: $ty) -> Result<S::Ok, S::Error> {
            if !value.is_finite() {
                // Terraform can even crash
                return Err(S::Error::custom(format_args!("`{value}` is not a number for Terraform")));
            }
            self.inner.$method(value)
        })*
    };
}
macro_rules! collections {
    ($($method:ident($($arg:ident: $ty:ty),*) -> $content:ident;)*) => {
        $(#[inline]
        fn $method(self, $($arg: $ty),*) -> Result<Self::$content, S::Error> {
            self.inner.$method($($arg),*).map(Wrapped)
        })*
    };
}
macro_rules! contents {
    ($($content:ident: $method:ident($($name:ident)?);)*) => {
        $(impl<C: $content> $content for Wrapped<C> {
            type Ok = C::Ok;
            type Error = C::Error;

            #[inline]
            fn $method<T: Serialize + ?Sized>(
                &mut self,
                $($name: &'static str,)?
                value: &T,
            ) -> Result<(), C::Error> {
                self.0.$method($($name,)? &Wrapped(value))
            }
            #[inline]
            fn end(self) -> Result<C::Ok, C::Error> {
                self.0.end()
            }
        })*
    };
}

impl<S: Serializer> Serializer for Terraform<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Wrapped<S::SerializeSeq>;
    type SerializeTuple = Wrapped<S::SerializeTuple>;
    type SerializeTupleStruct = Wrapped<S::SerializeTupleStruct>;
    type SerializeTupleVariant = Wrapped<S::SerializeTupleVariant>;
    type SerializeMap = Wrapped<S::SerializeMap>;
    type SerializeStruct = Wrapped<S::SerializeStruct>;
    type SerializeStructVariant = Wrapped<S::SerializeStructVariant>;

    /// Terraform expects the same representation as in JSON
    #[inline]
    fn is_human_readable(&self) -> bool {
        !self.dynamic
    }

    scalars! {
        serialize_bool(value: bool);
        serialize_i8(value: i8);
        serialize_i16(value: i16);
        serialize_i32(value: i32);
        serialize_i64(value: i64);
        serialize_u8(value: u8);
        serialize_u16(value: u16);
        serialize_u32(value: u32);
        serialize_u64(value: u64);
        serialize_char(value: char);
        serialize_str(value: &str);
        serialize_bytes(value: &[u8]);
        serialize_none();
        serialize_unit();
        serialize_unit_struct(name: &'static str);
        serialize_unit_variant(name: &'static str, index: u32, variant: &'static str);
    }
    floats! {
        serialize_f32(f32);
        serialize_f64(f64);
    }
    #[inline]
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<S::Ok, S::Error> {
        self.inner.serialize_some(&Wrapped(value))
    }
    #[inline]
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        match name {
            DYNAMIC_NAME => value.serialize(Self {
                dynamic: !self.dynamic,
                ..self
            }),
            // The unknown values have a special serializer
            rmp_serde::MSGPACK_EXT_STRUCT_NAME => self.inner.serialize_newtype_struct(name, value),
            _ => self.inner.serialize_newtype_struct(name, &Wrapped(value)),
        }
    }
    #[inline]
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        let value = &Wrapped(value);
        self.inner
            .serialize_newtype_variant(name, index, variant, value)
    }
    collections! {
        serialize_seq(len: Option<usize>) -> SerializeSeq;
        serialize_tuple(len: usize) -> SerializeTuple;
        serialize_tuple_struct(name: &'static str, len: usize) -> SerializeTupleStruct;
        serialize_tuple_variant(name: &'static str, index: u32, variant: &'static str, len: usize) -> SerializeTupleVariant;
        serialize_map(len: Option<usize>) -> SerializeMap;
        serialize_struct(name: &'static str, len: usize) -> SerializeStruct;
        serialize_struct_variant(name: &'static str, index: u32, variant: &'static str, len: usize) -> SerializeStructVariant;
    }
}

contents! {
    SerializeSeq: serialize_element();
    SerializeTuple: serialize_element();
    SerializeTupleStruct: serialize_field();
    SerializeTupleVariant: serialize_field();
    SerializeStruct: serialize_field(name);
    SerializeStructVariant: serialize_field(name);
}

impl<C: SerializeMap> SerializeMap for Wrapped<C> {
    type Ok = C::Ok;
    type Error = C::Error;

    #[inline]
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), C::Error> {
        self.0.serialize_key(&Wrapped(key))
    }
    #[inline]
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), C::Error> {
        self.0.serialize_value(&Wrapped(value))
    }
    #[inline]
    fn end(self) -> Result<C::Ok, C::Error> {
        self.0.end()
    }
}
