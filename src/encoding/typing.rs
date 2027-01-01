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

//! Dynamic values: their type is written along with them, in another buffer
//!
//! The type is directly written in JSON. A collection is a tuple or an object, unless another kind was received
//! or declared, and all its elements have the same type.

use std::{cell::OnceCell, ops::Range, ptr};

use serde::{
    Serialize, Serializer,
    de::value::Error,
    ser::{Error as _, SerializeMap},
};
use serde_bytes::{ByteBuf, Bytes};

use super::{
    buffer::Buffer,
    ser::{Kind, Only, Scalar, Simple, Target, key},
    types::Type,
};
use crate::{
    schema::{AttributeType, shape::Shape},
    value::number::is_number,
};

/// Serialize the content of a dynamic value with its type, given the one that was received for the same value
///
/// The type contains the ones of the nested values, like Terraform does.
/// It is not sent with a value that is null or unknown if it was not received.
pub(crate) fn serialize_dynamic<T: Serialize + ?Sized, S: Serializer>(
    value: &T,
    shape: &'static Shape,
    received: Option<&AttributeType>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let known = Known::new(shape);
    // All the values have this type, so none of them is dynamic
    if let Some(ty) = known.ty()
        && received.is_none_or(|received| received == ty)
    {
        return with_type(ty, value).serialize(serializer);
    }
    let mut output = Output::default();
    let found = typed(value, &known, shape, received, &mut output).map_err(S::Error::custom)?;
    if received.is_none() && found != Found::Value {
        return output.value.serialize(serializer);
    }
    (Bytes::new(&output.ty), output.value).serialize(serializer)
}

/// Value with its type, as Terraform encodes it
pub(crate) fn with_type<T: Serialize>(ty: &AttributeType, value: T) -> impl Serialize {
    (ByteBuf::from(ty.to_string()), value)
}

/// Write the type of a value, and its content
fn typed<T: Serialize + ?Sized>(
    value: &T,
    known: &Known,
    shape: &'static Shape,
    received: Option<&AttributeType>,
    output: &mut Output,
) -> Result<Found, Error> {
    let (ty, content) = (output.ty.len(), output.value.position());
    let mut write = |received| {
        output.ty.truncate(ty);
        output.value.truncate(content);
        value.serialize(Simple::new(Typing {
            known,
            shape,
            received,
            output: &mut *output,
        }))
    };
    match write(received)? {
        Found::Changed => write(None),
        found => Ok(found),
    }
}

/// Shape that was found, and what its values have in common
struct Known {
    shape: &'static Shape,
    /// Type, if all the values have the same one
    ty: OnceCell<Option<AttributeType>>,
    fields: Vec<(&'static str, &'static Shape)>,
    next: OnceCell<Box<Known>>,
}

impl Known {
    fn new(shape: &'static Shape) -> Self {
        Self {
            shape,
            ty: OnceCell::new(),
            fields: shape.fields(),
            next: OnceCell::new(),
        }
    }

    fn get(&self, shape: &'static Shape) -> &Self {
        if ptr::eq(self.shape, shape) {
            return self;
        }
        let next = self.next.get_or_init(|| Self::new(shape).into());
        next.get(shape)
    }

    fn ty(&self) -> Option<&AttributeType> {
        self.ty.get_or_init(|| self.shape.declared()).as_ref()
    }

    /// Shape of an attribute, or of an element of a map
    fn attribute(&self, name: &str) -> Result<&'static Shape, Error> {
        if !matches!(self.shape, Shape::Structure(_)) {
            return Ok(self.shape.element(0));
        }
        let mut fields = self.fields.iter();
        let field = fields.find(|(field, _)| *field == name);
        let field =
            field.ok_or_else(|| Error::custom(format_args!("unexpected attribute `{name}`")))?;
        Ok(field.1)
    }
}

/// Value, and its type
#[derive(Default)]
struct Output {
    /// Type in JSON
    ty: Vec<u8>,
    value: Buffer,
}

impl Output {
    fn write(&mut self, value: &(impl Serialize + ?Sized)) -> Result<(), Error> {
        serde_json::to_writer(&mut self.ty, value).map_err(Error::custom)
    }

    /// The types are the same, whatever the order of their attributes
    fn same(&self, a: Range<usize>, b: Range<usize>) -> bool {
        let (a, b) = (&self.ty[a], &self.ty[b]);
        let parse = |ty| serde_json::from_slice::<Type>(ty).ok().map(|ty| ty.0);
        a == b || (a.len() == b.len() && parse(a) == parse(b))
    }
}

/// Target that writes the type of a value
struct Typing<'a> {
    known: &'a Known,
    shape: &'static Shape,
    /// Type that was received for this value
    received: Option<&'a AttributeType>,
    output: &'a mut Output,
}

#[derive(Clone, Copy, PartialEq)]
enum Found {
    Value,
    Null,
    Unknown,
    /// The value must be written again with the declared type instead of the one that was received
    Changed,
}

/// Collection being visited
struct Frame<'a> {
    /// Start of the known shapes, and the one of this collection
    shapes: &'a Known,
    known: &'a Known,
    is_list: bool,
    /// Type that was received for this collection
    received: Option<&'a AttributeType>,
    /// Type that was received, or the declared one
    expected: Option<&'a AttributeType>,
    /// Position of its type
    start: usize,
    /// Position of its value
    content: usize,
    /// Number of elements, without the omitted ones
    len: usize,
    /// Type of the first element, as long as they all have the same one
    first: Option<Range<usize>>,
    /// Next element: start of its type and of its value, its shape, and its expected type
    entry: (usize, (usize, usize)),
    shape: &'static Shape,
    next: Option<&'a AttributeType>,
}

fn unexpected() -> Error {
    Error::custom("the value does not have the type of the schema")
}

impl<'a> Frame<'a> {
    fn new(
        shapes: &'a Known,
        shape: &'static Shape,
        received: Option<&'a AttributeType>,
        is_list: bool,
        len: Option<usize>,
        output: &mut Output,
    ) -> Result<Self, Error> {
        use AttributeType::{List, Map, Object, Set, Tuple};
        let shape = shape.content();
        let is_valid = match shape {
            Shape::String | Shape::Number | Shape::Bool => false,
            Shape::List(_) | Shape::Set(_) | Shape::Tuple(_) => is_list,
            Shape::Map(_) | Shape::Structure(_) => !is_list,
            _ => true,
        };
        if !is_valid {
            return Err(unexpected());
        }
        // The type of a value of another kind is not useful, nor the one of a tuple whose length has changed
        let received = received.filter(|ty| match ty {
            List(_) | Set(_) => is_list,
            Tuple(types) => is_list && len.is_none_or(|len| len == types.len()),
            Map(_) | Object(_) => !is_list,
            _ => false,
        });
        let known = shapes.get(shape);
        let start = output.ty.len();
        let header: &[u8] = if is_list {
            b"[\"tuple\",["
        } else {
            b"[\"object\",{"
        };
        output.ty.extend_from_slice(header);
        Ok(Frame {
            shapes,
            known,
            is_list,
            received,
            expected: received.or_else(|| known.ty()),
            start,
            content: output.value.begin(),
            len: 0,
            first: None,
            entry: Default::default(),
            shape,
            next: None,
        })
    }

    /// Prepare the next attribute
    fn key(&mut self, name: &str, output: &mut Output) -> Result<(), Error> {
        self.entry = (output.ty.len(), output.value.position());
        self.next = self.expected.and_then(|ty| ty.attribute(name));
        self.shape = self.known.attribute(name)?;
        output.write(name)?;
        output.ty.push(b':');
        output.value.push(Scalar::String(name));
        Ok(())
    }

    /// Visit the next element
    fn value<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        output: &mut Output,
    ) -> Result<(), Error> {
        if self.is_list {
            self.next = self.expected.and_then(|ty| ty.element(self.len));
            self.shape = self.known.shape.element(self.len);
        }
        let start = output.ty.len();
        let found = typed(value, self.shapes, self.shape, self.next, output)?;
        self.push(start, found, output);
        Ok(())
    }

    /// Add the element that has been visited, whose type starts at this position
    fn push(&mut self, start: usize, found: Found, output: &mut Output) {
        // The missing attributes have been decoded as null
        let is_missing = match self.received {
            Some(AttributeType::Map(_)) => true,
            Some(AttributeType::Object(_)) => self.next.is_none(),
            _ => false,
        };
        if is_missing && found == Found::Null && matches!(self.known.shape, Shape::Structure(_)) {
            output.ty.truncate(self.entry.0);
            output.value.truncate(self.entry.1);
            return;
        }
        let ty = start..output.ty.len();
        if self.len == 0 {
            self.first = Some(ty);
        } else if self.kind().is_some() {
            self.first = self.first.take_if(|first| output.same(first.clone(), ty));
        }
        self.len += 1;
        output.ty.push(b',');
    }

    /// Start of the expected type, and type of its elements, if they must all have the same one
    fn kind(&self) -> Option<(&'static [u8], &'a AttributeType)> {
        match self.expected? {
            AttributeType::List(ty) => Some((b"[\"list\",", ty)),
            AttributeType::Set(ty) => Some((b"[\"set\",", ty)),
            AttributeType::Map(ty) => Some((b"[\"map\",", ty)),
            _ => None,
        }
    }

    fn finish(self, output: &mut Output) -> Result<Found, Error> {
        let start = self.start;
        match (self.kind(), self.first) {
            (Some((header, element)), _) if self.len == 0 => {
                output.ty.truncate(start);
                output.ty.extend_from_slice(header);
                output.write(element)?;
            }
            (Some((header, _)), Some(first)) => {
                let element = start + header.len();
                output.ty[start..element].copy_from_slice(header);
                let end = element + first.len();
                output.ty.copy_within(first, element);
                output.ty.truncate(end);
            }
            (Some(_), None) if self.received.is_some() && self.known.ty().is_some() => {
                return Ok(Found::Changed);
            }
            _ => {
                if self.len > 0 {
                    output.ty.pop();
                }
                output.ty.push(if self.is_list { b']' } else { b'}' });
            }
        }
        output.ty.push(b']');
        output.value.end(self.content, self.is_list, self.len);
        Ok(Found::Value)
    }
}

impl<'a> Target for Typing<'a> {
    type Ok = Found;
    type Content = Content<'a>;

    fn scalar(self, value: Scalar) -> Result<Self::Ok, Error> {
        self.output.value.push(value);
        let ty: &[u8] = match (&value, self.shape.content()) {
            (Scalar::Null | Scalar::Unknown, _) => {
                let declared = || self.known.get(self.shape).ty();
                let ty = self.received.or_else(declared);
                self.output.write(ty.unwrap_or(&AttributeType::Any))?;
                return Ok(match value {
                    Scalar::Null => Found::Null,
                    _ => Found::Unknown,
                });
            }
            (Scalar::Bool(_), Shape::Bool | Shape::Untyped) => b"\"bool\"",
            (
                Scalar::Int(_) | Scalar::Uint(_) | Scalar::Float(_),
                Shape::Number | Shape::Untyped,
            ) => b"\"number\"",
            (Scalar::String(_), Shape::String | Shape::Untyped) => b"\"string\"",
            (Scalar::String(value), Shape::Number) if is_number(value) => b"\"number\"",
            _ => return Err(unexpected()),
        };
        self.output.ty.extend_from_slice(ty);
        Ok(Found::Value)
    }

    fn collection(self, kind: Kind, len: Option<usize>) -> Result<Content<'a>, Error> {
        if kind == Kind::Nested {
            return Ok(Content::Nested(self, None));
        }
        let is_list = kind == Kind::List;
        Ok(Content::Collection {
            frame: Frame::new(
                self.known,
                self.shape,
                self.received,
                is_list,
                len,
                self.output,
            )?,
            variant: None,
            output: self.output,
        })
    }

    fn variant(self, name: &'static str, kind: Kind, len: usize) -> Result<Content<'a>, Error> {
        let Self { known, output, .. } = self;
        let mut variant = Frame::new(known, self.shape, self.received, false, Some(1), output)?;
        variant.key(name, output)?;
        let is_list = kind == Kind::List;
        let (shape, received) = (variant.shape, variant.next);
        Ok(Content::Collection {
            frame: Frame::new(known, shape, received, is_list, Some(len), output)?,
            variant: Some(variant),
            output,
        })
    }
}

/// Content of a collection, or of a nested dynamic value
enum Content<'a> {
    Collection {
        frame: Frame<'a>,
        /// Variant that contains this collection
        variant: Option<Frame<'a>>,
        output: &'a mut Output,
    },
    /// The second one is the type that was received with the value, once it has been visited
    Nested(Typing<'a>, Option<AttributeType>),
}

impl SerializeMap for Content<'_> {
    type Ok = Found;
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Error> {
        if let Self::Collection { frame, output, .. } = self {
            key.serialize(self::key(|name| frame.key(name, output)))?;
        }
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Error> {
        match self {
            Self::Collection { frame, output, .. } => frame.value(value, output)?,
            Self::Nested(typing, Some(own)) => {
                typed(value, typing.known, typing.shape, Some(own), typing.output)?;
            }
            Self::Nested(_, own) => {
                let parse = |ty: Scalar| match ty {
                    Scalar::Bytes(ty) => serde_json::from_slice(ty).map_err(Error::custom),
                    _ => Err(unexpected()),
                };
                let ty: Type = value.serialize(Simple::new(Only(parse)))?;
                *own = Some(ty.0);
            }
        }
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Error> {
        match self {
            Self::Collection {
                frame,
                variant,
                output,
            } => {
                let start = frame.start;
                let found = frame.finish(output)?;
                match variant {
                    Some(mut variant) if found != Found::Changed => {
                        variant.push(start, found, output);
                        variant.finish(output)
                    }
                    _ => Ok(found),
                }
            }
            // A null value that was received with a type is not a missing one
            Self::Nested(..) => Ok(Found::Value),
        }
    }
}
