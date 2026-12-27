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

//! Serialization of the values without losing anything that Terraform distinguishes

use std::{borrow::Cow, collections::BTreeMap, fmt::Display};

use serde::{
    Serialize, Serializer,
    de::value::Error,
    ser::{
        Error as _, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
        SerializeTuple, SerializeTupleStruct, SerializeTupleVariant,
    },
};

use super::plain::Plain;

/// Convert a value without losing its numbers
pub(crate) fn to_plain<T: Serialize + ?Sized>(value: &T) -> Result<Plain<'static>, Error> {
    value.serialize(PlainSerializer::default())
}

/// Convert the content of a [`Dynamic`](crate::value::Dynamic), the nested ones being left as they are
pub(crate) fn to_plain_content<T: Serialize + ?Sized>(value: &T) -> Result<Plain<'static>, Error> {
    value.serialize(PlainSerializer {
        nested: true,
        ..Default::default()
    })
}

/// Name with which [`Dynamic`](crate::value::Dynamic) is recognized
///
/// The whole type is only known by the outermost one. The others give what they contain:
/// they are serialized again as not human readable, and they are deserialized as a variant with this name.
pub(crate) const DYNAMIC_NAME: &str = "$tf_provider::Dynamic";

#[derive(Clone, Copy, Default)]
struct PlainSerializer {
    /// Inside a dynamic value
    nested: bool,
    /// The value is itself a nested dynamic value
    dynamic: bool,
}

impl PlainSerializer {
    fn content<T: Serialize + ?Sized>(self, value: &T) -> Result<Plain<'static>, Error> {
        value.serialize(Self {
            dynamic: false,
            ..self
        })
    }

    fn collection<C: Default>(self, variant: Option<&'static str>) -> Result<Collection<C>, Error> {
        Ok(Collection {
            serializer: self,
            content: C::default(),
            key: "".into(),
            variant,
        })
    }
}

/// Content of a collection, or of the variant of an enumeration
struct Collection<C> {
    serializer: PlainSerializer,
    content: C,
    key: Cow<'static, str>,
    variant: Option<&'static str>,
}

type List = Collection<Vec<Plain<'static>>>;
type Map = Collection<BTreeMap<Cow<'static, str>, Plain<'static>>>;

fn variant(name: Option<&'static str>, value: Plain<'static>) -> Result<Plain<'static>, Error> {
    Ok(match name {
        Some(name) => Plain::Map(BTreeMap::from([(name.into(), value)])),
        None => value,
    })
}

macro_rules! integers {
    ($($method:ident($ty:ty);)*) => {
        $(fn $method(self, value: $ty) -> Result<Self::Ok, Error> {
            Ok(Plain::Int(value.into()))
        })*
    };
}

impl Serializer for PlainSerializer {
    type Ok = Plain<'static>;
    type Error = Error;
    type SerializeSeq = List;
    type SerializeTuple = List;
    type SerializeTupleStruct = List;
    type SerializeTupleVariant = List;
    type SerializeMap = Map;
    type SerializeStruct = Map;
    type SerializeStructVariant = Map;

    fn is_human_readable(&self) -> bool {
        !self.dynamic
    }

    integers! {
        serialize_i8(i8);
        serialize_i16(i16);
        serialize_i32(i32);
        serialize_i64(i64);
        serialize_i128(i128);
        serialize_u8(u8);
        serialize_u16(u16);
        serialize_u32(u32);
        serialize_u64(u64);
    }
    fn serialize_u128(self, value: u128) -> Result<Self::Ok, Error> {
        Ok(value
            .try_into()
            .map_or_else(|_| Plain::String(value.to_string().into()), Plain::Int))
    }
    fn serialize_bool(self, value: bool) -> Result<Self::Ok, Error> {
        Ok(Plain::Bool(value))
    }
    fn serialize_f32(self, value: f32) -> Result<Self::Ok, Error> {
        // Shortest decimal number, instead of the exact value
        self.serialize_f64(value.to_string().parse().map_err(Error::custom)?)
    }
    fn serialize_f64(self, value: f64) -> Result<Self::Ok, Error> {
        if !value.is_finite() {
            return Err(Error::custom(format_args!(
                "`{value}` is not a number for Terraform"
            )));
        }
        Ok(Plain::Float(value))
    }
    fn serialize_char(self, value: char) -> Result<Self::Ok, Error> {
        self.collect_str(&value)
    }
    fn serialize_str(self, value: &str) -> Result<Self::Ok, Error> {
        self.collect_str(value)
    }
    fn collect_str<T: Display + ?Sized>(self, value: &T) -> Result<Self::Ok, Error> {
        Ok(Plain::String(value.to_string().into()))
    }
    fn serialize_bytes(self, value: &[u8]) -> Result<Self::Ok, Error> {
        Ok(Plain::Bytes(value.to_vec().into()))
    }
    fn serialize_none(self) -> Result<Self::Ok, Error> {
        Ok(Plain::Null)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Self::Ok, Error> {
        self.content(value)
    }
    fn serialize_unit(self) -> Result<Self::Ok, Error> {
        Ok(Plain::Null)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Error> {
        Ok(Plain::List(Vec::new()))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Error> {
        Ok(Plain::String(variant.into()))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Error> {
        if name == rmp_serde::MSGPACK_EXT_STRUCT_NAME {
            return Ok(Plain::Unknown);
        }
        if name == DYNAMIC_NAME {
            return value.serialize(Self {
                dynamic: self.nested,
                ..self
            });
        }
        self.content(value)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Error> {
        variant(Some(name), self.content(value)?)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<List, Error> {
        self.collection(None)
    }
    fn serialize_tuple(self, _: usize) -> Result<List, Error> {
        self.collection(None)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<List, Error> {
        self.collection(None)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        _: usize,
    ) -> Result<List, Error> {
        self.collection(Some(name))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Map, Error> {
        self.collection(None)
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Map, Error> {
        self.collection(None)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        _: usize,
    ) -> Result<Map, Error> {
        self.collection(Some(name))
    }
}

macro_rules! lists {
    ($($trait:ident: $method:ident;)*) => {
        $(impl $trait for List {
            type Ok = Plain<'static>;
            type Error = Error;

            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
                self.content.push(self.serializer.content(value)?);
                Ok(())
            }
            fn end(self) -> Result<Self::Ok, Error> {
                variant(self.variant, Plain::list(self.content))
            }
        })*
    };
}
lists! {
    SerializeSeq: serialize_element;
    SerializeTuple: serialize_element;
    SerializeTupleStruct: serialize_field;
    SerializeTupleVariant: serialize_field;
}

macro_rules! structures {
    ($($trait:ident)*) => {
        $(impl $trait for Map {
            type Ok = Plain<'static>;
            type Error = Error;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                name: &'static str,
                value: &T,
            ) -> Result<(), Error> {
                self.content.insert(name.into(), self.serializer.content(value)?);
                Ok(())
            }
            fn end(self) -> Result<Self::Ok, Error> {
                variant(self.variant, Plain::Map(self.content))
            }
        })*
    };
}
structures! { SerializeStruct SerializeStructVariant }

impl SerializeMap for Map {
    type Ok = Plain<'static>;
    type Error = Error;

    /// Terraform only has strings as keys
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        self.key = match to_plain(key)? {
            Plain::String(key) => key,
            Plain::Int(key) => key.to_string().into(),
            _ => return Err(Error::custom("the keys of a map must be strings")),
        };
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        let key = std::mem::take(&mut self.key);
        self.content.insert(key, self.serializer.content(value)?);
        Ok(())
    }
    fn end(self) -> Result<Self::Ok, Error> {
        Ok(Plain::Map(self.content))
    }
}
