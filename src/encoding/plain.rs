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

//! Values without any schema, as they are encoded for Terraform

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fmt,
};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{
        Error as _, IgnoredAny, IntoDeserializer, MapAccess, SeqAccess, Visitor,
        value::{
            CowStrDeserializer, Error, MapAccessDeserializer, MapDeserializer, SeqDeserializer,
            UnitDeserializer,
        },
    },
    forward_to_deserialize_any,
};

use crate::{
    encoding::{
        de::{exact_float, inexact},
        ser::to_plain,
    },
    schema::AttributeType,
    utils::serde_unknown,
};

/// Type encoded by Terraform
pub(crate) struct Type(pub(crate) AttributeType);

impl<'de> Deserialize<'de> for Type {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TypeVisitor;
        impl<'de> Visitor<'de> for TypeVisitor {
            type Value = Type;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Terraform type")
            }

            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Type, E> {
                Ok(Type(match name {
                    "string" => AttributeType::String,
                    "number" => AttributeType::Number,
                    "bool" => AttributeType::Bool,
                    "dynamic" => AttributeType::Any,
                    _ => return Err(E::custom(format_args!("unknown type `{name}`"))),
                }))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Type, A::Error> {
                fn argument<'de, T: Deserialize<'de>, A: SeqAccess<'de>>(
                    seq: &mut A,
                ) -> Result<T, A::Error> {
                    seq.next_element()?
                        .ok_or_else(|| A::Error::custom("incomplete type"))
                }
                let kind: Cow<str> = argument(&mut seq)?;
                let ty = match &*kind {
                    "list" => AttributeType::List(argument::<Type, _>(&mut seq)?.0.into()),
                    "set" => AttributeType::Set(argument::<Type, _>(&mut seq)?.0.into()),
                    "map" => AttributeType::Map(argument::<Type, _>(&mut seq)?.0.into()),
                    "tuple" => {
                        let types: Vec<Type> = argument(&mut seq)?;
                        AttributeType::Tuple(types.into_iter().map(|ty| ty.0).collect())
                    }
                    "object" => {
                        let types: HashMap<String, Type> = argument(&mut seq)?;
                        AttributeType::Object(types.into_iter().map(|(k, ty)| (k, ty.0)).collect())
                    }
                    _ => return Err(A::Error::custom(format_args!("unknown type `{kind}`"))),
                };
                // Terraform could add the list of the optional attributes of an object
                while seq.next_element::<Plain>()?.is_some() {}
                Ok(Type(ty))
            }
        }
        deserializer.deserialize_any(TypeVisitor)
    }
}

impl AttributeType {
    /// Type of an element of a list, a set, or a tuple
    pub(crate) fn element(&self, index: usize) -> &Self {
        match self {
            Self::List(ty) | Self::Set(ty) => ty,
            Self::Tuple(types) => types.get(index).unwrap_or(&Self::Any),
            _ => &Self::Any,
        }
    }

    /// Type of an attribute of an object, or an element of a map
    pub(crate) fn attribute(&self, name: &str) -> &Self {
        match self {
            Self::Map(ty) => ty,
            Self::Object(types) => types.get(name).unwrap_or(&Self::Any),
            _ => &Self::Any,
        }
    }
}

/// Any value that can be exchanged with Terraform, without losing its numbers
pub(crate) enum Plain<'a> {
    Null,
    Unknown,
    Bool(bool),
    Int(i128),
    Float(f64),
    String(Cow<'a, str>),
    List(Vec<Plain<'a>>),
    Map(BTreeMap<Cow<'a, str>, Plain<'a>>),
    /// Encoded type of the next value, the other values are never binary for Terraform
    Bytes(Cow<'a, [u8]>),
    /// Value with its type: `[type, value]`
    Dynamic(AttributeType, Box<Plain<'a>>),
}

impl From<&AttributeType> for Plain<'_> {
    fn from(ty: &AttributeType) -> Self {
        Self::Bytes(ty.to_string().into_bytes().into())
    }
}

impl Plain<'_> {
    /// List, or value with its type
    pub(crate) fn list(mut list: Vec<Self>) -> Self {
        if let [Self::Bytes(ty), _] = &list[..]
            && let Ok(Type(ty)) = serde_json::from_slice(ty)
            && let Some(value) = list.pop()
        {
            return Self::Dynamic(ty, value.into());
        }
        Self::List(list)
    }

    /// Type of the same value in a configuration
    pub(crate) fn ty(&self) -> AttributeType {
        match self {
            Self::Null | Self::Unknown | Self::Bytes(_) => AttributeType::Any,
            Self::Bool(_) => AttributeType::Bool,
            Self::Int(_) | Self::Float(_) => AttributeType::Number,
            Self::String(_) => AttributeType::String,
            Self::List(list) => AttributeType::Tuple(list.iter().map(Self::ty).collect()),
            Self::Map(map) => {
                AttributeType::Object(map.iter().map(|(k, v)| (k.to_string(), v.ty())).collect())
            }
            Self::Dynamic(ty, _) => ty.clone(),
        }
    }

    /// Same value without its nested types, and without copying the strings
    pub(crate) fn borrowed(&self) -> Plain<'_> {
        match self {
            Self::Null => Plain::Null,
            Self::Unknown => Plain::Unknown,
            Self::Bool(value) => Plain::Bool(*value),
            Self::Int(value) => Plain::Int(*value),
            Self::Float(value) => Plain::Float(*value),
            Self::String(value) => Plain::String(Cow::Borrowed(value)),
            Self::Bytes(value) => Plain::Bytes(Cow::Borrowed(value)),
            Self::List(list) => Plain::List(list.iter().map(Self::borrowed).collect()),
            Self::Map(map) => {
                let map = map.iter();
                Plain::Map(
                    map.map(|(k, v)| (Cow::Borrowed(&**k), v.borrowed()))
                        .collect(),
                )
            }
            Self::Dynamic(_, value) => value.borrowed(),
        }
    }

    /// Representation of the value for the type `ty`, or an error if it has another type
    ///
    /// A number can be encoded as a string.
    /// The null attributes that are not in an object are removed: they were not in the configuration.
    pub(crate) fn conform(self, ty: &AttributeType) -> Result<Self, String> {
        Ok(match (self, ty) {
            (Self::Dynamic(_, value), ty) => value.conform(ty)?,
            (value @ (Self::Null | Self::Unknown), _)
            | (value @ Self::Bool(_), AttributeType::Bool)
            | (value @ (Self::Int(_) | Self::Float(_)), AttributeType::Number)
            | (value @ Self::String(_), AttributeType::String) => value,
            (Self::String(number), AttributeType::Number) => Self::number(&number)?,
            (Self::List(list), AttributeType::List(ty) | AttributeType::Set(ty)) => {
                let list = list.into_iter().map(|value| value.conform(ty));
                Self::List(list.collect::<Result<_, _>>()?)
            }
            (Self::List(list), AttributeType::Tuple(types)) if list.len() == types.len() => {
                let list = list.into_iter().zip(types);
                Self::List(
                    list.map(|(value, ty)| value.conform(ty))
                        .collect::<Result<_, _>>()?,
                )
            }
            (Self::Map(map), AttributeType::Map(ty)) => {
                let map = map.into_iter().map(|(k, v)| Ok((k, v.conform(ty)?)));
                Self::Map(map.collect::<Result<_, String>>()?)
            }
            (Self::Map(map), AttributeType::Object(types))
                if types.keys().all(|name| map.contains_key(&**name)) =>
            {
                let mut object = BTreeMap::new();
                for (name, value) in map {
                    match (types.get(&*name), value) {
                        (Some(ty), value) => object.insert(name, value.conform(ty)?),
                        (None, Self::Null) => None,
                        (None, _) => return Err(format!("unexpected attribute `{name}`")),
                    };
                }
                Self::Map(object)
            }
            (_, ty) => return Err(format!("the value does not have the type {ty}")),
        })
    }

    /// Number that Terraform encodes as a string when it has no exact representation: `0.1`
    fn number(number: &str) -> Result<Self, String> {
        if let Ok(int) = number.parse() {
            return Ok(Self::Int(int));
        }
        // Losing digits would change the value
        match exact_float(number) {
            Some(float) => Ok(Self::Float(float)),
            None if number.parse::<f64>().is_ok() => Err(inexact(number)),
            None => Err(format!("`{number}` is not a number")),
        }
    }
}

impl Serialize for Plain<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Unknown => serde_unknown::serialize(serializer),
            Self::Bool(value) => value.serialize(serializer),
            Self::Int(value) => match (i64::try_from(*value), u64::try_from(*value)) {
                (Ok(value), _) => value.serialize(serializer),
                (_, Ok(value)) => value.serialize(serializer),
                _ => serializer.collect_str(value),
            },
            // `0.1` as a float is not the one of the configuration
            Self::Float(value) => serializer.collect_str(value),
            Self::String(value) => value.serialize(serializer),
            Self::List(value) => value.serialize(serializer),
            Self::Map(value) => value.serialize(serializer),
            Self::Bytes(value) => serializer.serialize_bytes(value),
            Self::Dynamic(ty, value) => (Self::from(ty), value).serialize(serializer),
        }
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Plain<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(PlainVisitor)
    }
}

struct PlainVisitor;

impl<'de> Visitor<'de> for PlainVisitor {
    type Value = Plain<'de>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a value")
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Plain::Null)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Plain::Null)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, ext: D) -> Result<Self::Value, D::Error> {
        IgnoredAny::deserialize(ext)?;
        Ok(Plain::Unknown)
    }
    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(Plain::Bool(value))
    }
    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(Plain::Int(value.into()))
    }
    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(Plain::Int(value.into()))
    }
    fn visit_f32<E: serde::de::Error>(self, value: f32) -> Result<Self::Value, E> {
        to_plain(&value).map_err(E::custom)
    }
    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
        Ok(Plain::Float(value))
    }
    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(Plain::String(value.to_owned().into()))
    }
    fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E> {
        Ok(Plain::String(value.into()))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut list = Vec::new();
        while let Some(value) = seq.next_element()? {
            list.push(value);
        }
        Ok(Plain::list(list))
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        BTreeMap::deserialize(MapAccessDeserializer::new(map)).map(Plain::Map)
    }
    fn visit_bytes<E>(self, value: &[u8]) -> Result<Self::Value, E> {
        Ok(Plain::Bytes(value.to_owned().into()))
    }
}

impl<'de> IntoDeserializer<'de, Error> for Plain<'de> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

impl<'de> Deserializer<'de> for Plain<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Plain::Null => visitor.visit_unit(),
            Plain::Unknown => visitor.visit_newtype_struct(UnitDeserializer::<Error>::new()),
            Plain::Bool(value) => visitor.visit_bool(value),
            Plain::Int(value) => match (value.try_into(), value.try_into()) {
                (Ok(value), _) => visitor.visit_i64(value),
                (_, Ok(value)) => visitor.visit_u64(value),
                _ => visitor.visit_i128(value),
            },
            Plain::Float(value) => visitor.visit_f64(value),
            Plain::String(value) => {
                CowStrDeserializer::<Error>::new(value).deserialize_any(visitor)
            }
            Plain::List(list) => SeqDeserializer::new(list.into_iter()).deserialize_any(visitor),
            Plain::Map(map) => MapDeserializer::new(map.into_iter()).deserialize_any(visitor),
            Plain::Bytes(value) => visitor.visit_byte_buf(value.into_owned()),
            Plain::Dynamic(ty, value) => {
                let pair = [Plain::from(&ty), *value];
                visitor.visit_seq(SeqDeserializer::new(pair.into_iter()))
            }
        }
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Plain::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self {
            Plain::String(value) => {
                CowStrDeserializer::new(value).deserialize_enum(name, variants, visitor)
            }
            Plain::Map(map) => MapAccessDeserializer::new(MapDeserializer::new(map.into_iter()))
                .deserialize_enum(name, variants, visitor),
            _ => self.deserialize_any(visitor),
        }
    }
    /// Contrary to the other attributes, Terraform has not checked the names
    fn deserialize_ignored_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        Err(Error::custom("unexpected attribute"))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct identifier
    }
}
