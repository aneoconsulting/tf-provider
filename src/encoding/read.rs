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

//! Reading of the values encoded in Message Pack by Terraform
//!
//! The content of a dynamic value is checked against its type while it is read.

use std::mem;

use serde::{
    Deserializer,
    de::{
        DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor,
        value::{
            BorrowedStrDeserializer, Error, MapAccessDeserializer, StrDeserializer,
            UnitDeserializer,
        },
    },
    forward_to_deserialize_any,
};

use super::{
    DYNAMIC_NAME, NUMBER_NAME, VALUE_NAME,
    de::{Typed, inexact, parse_number},
    raw::DecodeError,
    types::Type,
};
use crate::{
    attribute_path::AttributePath,
    schema::{AttributeType, sealed::Untyped},
    value::de::unknown,
};

pub(crate) const NULL: &[u8] = &[0xc0];

pub(crate) enum Token<'b> {
    Null,
    Unknown,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    String(&'b [u8]),
    Bytes(&'b [u8]),
    List(usize),
    Map(usize),
}

impl Token<'_> {
    /// The numbers can be sent as text
    fn has_type(&self, ty: &AttributeType) -> bool {
        use AttributeType::{Bool, List, Map, Number, Object, Set, String, Tuple};
        match (self, ty) {
            (Token::Null | Token::Unknown, _)
            | (Token::Bool(_), Bool)
            | (Token::Int(_) | Token::Uint(_) | Token::Float(_), Number)
            | (Token::String(_), String | Number)
            | (Token::List(_), List(_) | Set(_))
            | (Token::Map(_), Map(_)) => true,
            (Token::List(len), Tuple(types)) => *len == types.len(),
            (Token::Map(len), Object(types)) => *len == types.len(),
            _ => false,
        }
    }
}

/// Conversion of the data that can be kept in the value, if they live long enough
pub(crate) type Borrow<'b, 'de> = fn(&'b [u8]) -> Option<&'de [u8]>;

/// Decode a whole value, and locate the error if any
pub(crate) fn decode<'de, S: DeserializeSeed<'de>>(
    data: &'de [u8],
    seed: S,
) -> Result<S::Value, DecodeError> {
    let mut input = Input::new(data, Some);
    let value = input.decode(None, seed)?;
    if !input.data.is_empty() {
        let message = "unexpected data after the value";
        return Err((AttributePath::root(), message.into()));
    }
    Ok(value)
}

/// Decode the type, and the content of a dynamic value
pub(crate) fn decode_dynamic<'b, 'de, S: DeserializeSeed<'de>>(
    data: &'b [u8],
    borrow: Borrow<'b, 'de>,
    seed: S,
) -> Result<(Option<AttributeType>, S::Value), String> {
    let mut input = Input::new(data, borrow);
    let ty = Reader::new(&mut input).read_type();
    let ty = ty.map_err(|error| error.to_string())?;
    match input.decode(ty.as_ref(), seed) {
        Ok(value) => Ok((ty, value)),
        // The errors can only be reported on the whole attribute
        Err((path, message)) if path.steps.is_empty() => Err(message),
        Err((path, message)) => Err(format!("{message}, at `{path}`")),
    }
}

/// Data being read
struct Input<'b, 'de> {
    /// What has not been read
    data: &'b [u8],
    borrow: Borrow<'b, 'de>,
    /// If the next value is a number sent as text, it is given as it is
    raw: bool,
    /// Where the error occured, starting from the end
    path: AttributePath,
}

impl<'b, 'de> Input<'b, 'de> {
    fn new(data: &'b [u8], borrow: Borrow<'b, 'de>) -> Self {
        Self {
            data,
            borrow,
            raw: false,
            path: AttributePath::root(),
        }
    }

    fn decode<S: DeserializeSeed<'de>>(
        &mut self,
        ty: Option<&AttributeType>,
        seed: S,
    ) -> Result<S::Value, DecodeError> {
        let result = seed.deserialize(Typed::<Untyped, _>::new(Reader { input: self, ty }));
        result.map_err(|error| {
            self.path.steps.reverse();
            (mem::take(&mut self.path), error.to_string())
        })
    }
}

/// Deserializer of the next value
///
/// It is moved through several layers for each value, so it must stay small.
struct Reader<'r, 'b, 'de> {
    input: &'r mut Input<'b, 'de>,
    /// Type of this value, if it is inside a dynamic one
    ty: Option<&'r AttributeType>,
}

impl<'r, 'b, 'de> Reader<'r, 'b, 'de> {
    fn new(input: &'r mut Input<'b, 'de>) -> Self {
        Self { input, ty: None }
    }

    /// Next value inside this one, or this one once its type is known
    fn next<'s>(&'s mut self, ty: Option<&'s AttributeType>) -> Reader<'s, 'b, 'de> {
        let input = &mut *self.input;
        Reader { input, ty }
    }

    #[inline]
    fn take(&mut self, len: usize) -> Result<&'b [u8], Error> {
        self.input.data.split_off(..len).ok_or_else(end_of_data)
    }

    /// First byte of the value
    fn marker(&self) -> Option<&u8> {
        self.input.data.first()
    }

    #[inline]
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let bytes = self.take(N)?.first_chunk();
        bytes.copied().ok_or_else(end_of_data)
    }

    /// Length written with 1, 2 or 4 bytes
    fn len(&mut self, size: u8) -> Result<usize, Error> {
        Ok(match size {
            0 => self.array::<1>()?[0].into(),
            1 => u16::from_be_bytes(self.array()?).into(),
            _ => u32::from_be_bytes(self.array()?) as usize,
        })
    }

    #[inline(always)]
    fn token(&mut self) -> Result<Token<'b>, Error> {
        let [marker] = self.array()?;
        Ok(match marker {
            0x00..=0x7f => Token::Int(marker.into()),
            0x80..=0x8f => Token::Map((marker & 0xf).into()),
            0x90..=0x9f => Token::List((marker & 0xf).into()),
            0xa0..=0xbf => Token::String(self.take((marker & 0x1f).into())?),
            0xc0 => Token::Null,
            0xc2 | 0xc3 => Token::Bool(marker == 0xc3),
            0xc4..=0xc6 => {
                let len = self.len(marker - 0xc4)?;
                Token::Bytes(self.take(len)?)
            }
            // The details of the unknown values are not used
            0xc7..=0xc9 => {
                let len = self.len(marker - 0xc7)?;
                self.take(1)?;
                self.take(len)?;
                Token::Unknown
            }
            0xca => Token::Float(f32::from_be_bytes(self.array()?).into()),
            0xcb => Token::Float(f64::from_be_bytes(self.array()?)),
            0xcc => Token::Uint(u8::from_be_bytes(self.array()?).into()),
            0xcd => Token::Uint(u16::from_be_bytes(self.array()?).into()),
            0xce => Token::Uint(u32::from_be_bytes(self.array()?).into()),
            0xcf => Token::Uint(u64::from_be_bytes(self.array()?)),
            0xd0 => Token::Int(i8::from_be_bytes(self.array()?).into()),
            0xd1 => Token::Int(i16::from_be_bytes(self.array()?).into()),
            0xd2 => Token::Int(i32::from_be_bytes(self.array()?).into()),
            0xd3 => Token::Int(i64::from_be_bytes(self.array()?)),
            0xd4..=0xd8 => {
                self.take(1 + (1 << (marker - 0xd4)))?;
                Token::Unknown
            }
            0xd9..=0xdb => {
                let len = self.len(marker - 0xd9)?;
                Token::String(self.take(len)?)
            }
            0xdc | 0xdd => Token::List(self.len(marker - 0xdc + 1)?),
            0xde | 0xdf => Token::Map(self.len(marker - 0xde + 1)?),
            0xe0..=0xff => Token::Int((marker as i8).into()),
            0xc1 => return Err(Error::custom("invalid data")),
        })
    }

    fn skip(&mut self) -> Result<(), Error> {
        let mut remaining = 1_usize;
        while remaining > 0 {
            remaining -= 1;
            remaining = remaining.saturating_add(match self.token()? {
                Token::List(len) => len,
                Token::Map(len) => len.saturating_mul(2),
                _ => 0,
            });
        }
        Ok(())
    }

    /// Type of the value that follows it, if there is one: the null and unknown values can be sent without type
    ///
    /// If there are several ones, the last is the only one that is not `dynamic`.
    fn read_type(&mut self) -> Result<Option<AttributeType>, Error> {
        loop {
            let start = self.input.data;
            match self.token()? {
                Token::Null | Token::Unknown => {
                    self.input.data = start;
                    return Ok(None);
                }
                Token::List(2) => {
                    if let Token::Bytes(ty) = self.token()? {
                        match serde_json::from_slice(ty).map_err(Error::custom)? {
                            Type(AttributeType::Any) => continue,
                            Type(ty) => return Ok(Some(ty)),
                        }
                    }
                }
                _ => {}
            }
            return Err(Error::custom("expected a value with its type"));
        }
    }

    fn visit<V: Visitor<'de>>(mut self, visitor: V, kind: Kind) -> Result<V::Value, Error> {
        if matches!(self.ty, Some(AttributeType::Any)) {
            let ty = self.read_type()?;
            return Reader {
                ty: ty.as_ref(),
                ..self
            }
            .visit(visitor, kind);
        }
        let raw = mem::take(&mut self.input.raw);
        let mut token = self.token()?;
        if let Some(ty) = self.ty {
            if !token.has_type(ty) {
                return Err(wrong_type(ty));
            }
            if let (Token::String(text), AttributeType::Number, false) = (&token, ty, raw) {
                token = number(text)?;
            }
        }
        match token {
            Token::Null => visitor.visit_unit(),
            Token::Unknown => visitor.visit_newtype_struct(UnitDeserializer::<Error>::new()),
            Token::Bool(value) => visitor.visit_bool(value),
            Token::Int(value) => visitor.visit_i64(value),
            Token::Uint(value) => visitor.visit_u64(value),
            Token::Float(value) => visitor.visit_f64(value),
            Token::String(text) => match (kind, (self.input.borrow)(text)) {
                (Kind::Variant, _) => visitor.visit_enum(StrDeserializer::new(str(text)?)),
                (_, Some(text)) => visitor.visit_borrowed_str(str(text)?),
                (_, None) => visitor.visit_str(str(text)?),
            },
            Token::Bytes(bytes) => match (self.input.borrow)(bytes) {
                Some(bytes) => visitor.visit_borrowed_bytes(bytes),
                None => visitor.visit_bytes(bytes),
            },
            Token::List(len) | Token::Map(len) => {
                let missing = match (kind, self.ty) {
                    // Otherwise, none is missing unless there are unexpected ones, which is an error
                    (Kind::Structure(fields), Some(_)) if len < fields.len() => fields.to_vec(),
                    _ => Vec::new(),
                };
                let mut elements = Elements {
                    remaining: len,
                    index: 0,
                    name: b"",
                    ty: None,
                    missing,
                    reader: self,
                };
                let value = match (token, kind) {
                    (Token::List(_), _) => visitor.visit_seq(&mut elements)?,
                    (_, Kind::Variant) => {
                        visitor.visit_enum(MapAccessDeserializer::new(&mut elements))?
                    }
                    _ => visitor.visit_map(&mut elements)?,
                };
                if elements.remaining > 0 {
                    return Err(Error::invalid_length(len, &"fewer elements"));
                }
                Ok(value)
            }
        }
    }
}

#[cold]
fn end_of_data() -> Error {
    Error::custom("unexpected end of the data")
}

#[cold]
fn wrong_type(ty: &AttributeType) -> Error {
    Error::custom(format_args!("the value does not have the type {ty}"))
}

#[inline(never)]
fn number<'b>(text: &[u8]) -> Result<Token<'b>, Error> {
    let text = str(text)?;
    parse_number(text).ok_or_else(|| Error::custom(inexact(text)))
}

fn str(text: &[u8]) -> Result<&str, Error> {
    std::str::from_utf8(text).map_err(Error::custom)
}

/// What is requested by the Rust type
#[derive(Clone, Copy)]
enum Kind {
    Any,
    Variant,
    Structure(&'static [&'static str]),
}

/// Content of a collection
struct Elements<'r, 'b, 'de> {
    reader: Reader<'r, 'b, 'de>,
    remaining: usize,
    index: usize,
    /// Name and type of the next value of a map
    name: &'b [u8],
    ty: Option<&'r AttributeType>,
    /// Attributes of the structure that have not been read
    ///
    /// The ones that are not sent are null at the end, as Terraform would do if it knew the schema.
    missing: Vec<&'static str>,
}

impl Elements<'_, '_, '_> {
    /// The attributes of a structure and the keys of a map cannot be distinguished
    #[cold]
    fn add_name_to_path(&mut self) {
        let name = String::from_utf8_lossy(self.name).into_owned();
        self.reader.input.path.add_attribute(name);
    }
}

impl<'de> SeqAccess<'de> for Elements<'_, '_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        let index = self.index;
        self.index += 1;
        let ty = self.reader.ty.and_then(|ty| ty.element(index));
        let value = seed.deserialize(self.reader.next(ty));
        value.map(Some).inspect_err(|_| {
            self.reader.input.path.add_index(index as i64);
        })
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.remaining)
    }
}

impl<'de> MapAccess<'de> for Elements<'_, '_, 'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        if self.remaining == 0 {
            return match self.missing.last() {
                Some(name) => {
                    self.name = name.as_bytes();
                    seed.deserialize(StrDeserializer::new(name)).map(Some)
                }
                None => Ok(None),
            };
        }
        let Token::String(name) = self.reader.token()? else {
            return Err(Error::custom("the names of the attributes must be strings"));
        };
        let borrowed = (self.reader.input.borrow)(name).map(str).transpose()?;
        let key = borrowed.map_or_else(|| str(name), Ok)?;
        self.name = name;
        if let Some(ty) = self.reader.ty {
            self.ty = ty.attribute(key);
            if self.ty.is_none() {
                return Err(Error::custom(format_args!("unexpected attribute `{key}`")));
            }
            self.missing.retain(|missing| *missing != key);
        }
        match borrowed {
            Some(key) => seed.deserialize(BorrowedStrDeserializer::new(key)),
            None => seed.deserialize(StrDeserializer::new(key)),
        }
        .map(Some)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let mut null;
        let reader = if self.remaining == 0 {
            self.missing.pop();
            null = Input::new(NULL, |_| None);
            Reader::new(&mut null)
        } else {
            self.remaining -= 1;
            self.reader.next(self.ty)
        };
        let value = seed.deserialize(reader);
        value.inspect_err(|_| self.add_name_to_path())
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.remaining + self.missing.len())
    }
}

impl<'de> Deserializer<'de> for Reader<'_, '_, 'de> {
    type Error = Error;

    /// Terraform uses the same representation as in JSON
    fn is_human_readable(&self) -> bool {
        true
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.visit(visitor, Kind::Any)
    }
    fn deserialize_option<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        if matches!(self.ty, Some(AttributeType::Any)) {
            let ty = self.read_type()?;
            return self.next(ty.as_ref()).deserialize_option(visitor);
        }
        if self.marker() == NULL.first() {
            self.token()?;
            return visitor.visit_none();
        }
        visitor.visit_some(self)
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        match name {
            // Otherwise, its type is a part of the one of the outer value
            DYNAMIC_NAME if matches!(self.ty, None | Some(AttributeType::Any)) => {
                let start = self.input.data;
                self.skip()?;
                let data = &start[..start.len() - self.input.data.len()];
                match (self.input.borrow)(data) {
                    Some(data) => visitor.visit_borrowed_bytes(data),
                    None => visitor.visit_bytes(data),
                }
            }
            VALUE_NAME => {
                if matches!(self.ty, Some(AttributeType::Any)) {
                    let ty = self.read_type()?;
                    let reader = self.next(ty.as_ref());
                    return reader.deserialize_newtype_struct(name, visitor);
                }
                match self.marker() {
                    Some(0xc0) => {
                        self.token()?;
                        visitor.visit_unit()
                    }
                    Some(0xc7..=0xc9 | 0xd4..=0xd8) => {
                        self.token()?;
                        visitor.visit_newtype_struct(unknown(true))
                    }
                    _ => visitor.visit_some(self),
                }
            }
            NUMBER_NAME => {
                self.input.raw = true;
                visitor.visit_newtype_struct(self)
            }
            _ => visitor.visit_newtype_struct(self),
        }
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.visit(visitor, Kind::Variant)
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.visit(visitor, Kind::Structure(fields))
    }
    /// Text, even if it is a number
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.input.raw = true;
        self.visit(visitor, Kind::Any)
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Error> {
        if self.ty.is_some() {
            // Contrary to the other attributes, Terraform has not checked the names
            return Err(Error::custom("unexpected attribute"));
        }
        self.skip()?;
        visitor.visit_unit()
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map
    }
}
