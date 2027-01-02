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

//! Value kept in a buffer, to be serialized after its type

use std::cell::Cell;

use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeSeq},
};

use super::ser::Scalar;
use crate::value::Value;

/// Value without content, or start of a collection that is followed by its elements
#[derive(Clone, Copy)]
enum Token {
    Null,
    Unknown,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    /// End of the text
    String(usize),
    List(usize),
    Map(usize),
}

#[derive(Default)]
pub(crate) struct Buffer {
    tokens: Vec<Token>,
    text: String,
}

impl Buffer {
    pub(crate) fn position(&self) -> (usize, usize) {
        (self.tokens.len(), self.text.len())
    }

    /// Remove what has been added since this position
    pub(crate) fn truncate(&mut self, (tokens, text): (usize, usize)) {
        self.tokens.truncate(tokens);
        self.text.truncate(text);
    }

    pub(crate) fn push(&mut self, value: Scalar) {
        self.tokens.push(match value {
            Scalar::Null | Scalar::Bytes(_) => Token::Null,
            Scalar::Unknown => Token::Unknown,
            Scalar::Bool(value) => Token::Bool(value),
            Scalar::Int(value) => Token::Int(value),
            Scalar::Uint(value) => Token::Uint(value),
            Scalar::Float(value) => Token::Float(value),
            Scalar::String(value) => {
                self.text.push_str(value);
                Token::String(self.text.len())
            }
        });
    }

    /// Add a collection, whose length is given by [`Buffer::end`]
    pub(crate) fn begin(&mut self) -> usize {
        self.tokens.push(Token::Null);
        self.tokens.len() - 1
    }

    pub(crate) fn end(&mut self, start: usize, is_list: bool, len: usize) {
        self.tokens[start] = if is_list {
            Token::List(len)
        } else {
            Token::Map(len)
        };
    }
}

impl Serialize for Buffer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (position, text) = Default::default();
        let buffer = self;
        Next {
            buffer,
            position,
            text,
        }
        .serialize(serializer)
    }
}

/// Next value of the buffer
struct Next<'a> {
    buffer: &'a Buffer,
    position: Cell<usize>,
    text: Cell<usize>,
}

impl Serialize for Next<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let position = self.position.get();
        self.position.set(position + 1);
        match self.buffer.tokens[position] {
            Token::Null => serializer.serialize_unit(),
            Token::Unknown => Value::<()>::Unknown.serialize(serializer),
            Token::Bool(value) => serializer.serialize_bool(value),
            Token::Int(value) => serializer.serialize_i64(value),
            Token::Uint(value) => serializer.serialize_u64(value),
            Token::Float(value) => serializer.serialize_f64(value),
            Token::String(end) => {
                serializer.serialize_str(&self.buffer.text[self.text.replace(end)..end])
            }
            Token::List(len) => {
                let mut list = serializer.serialize_seq(Some(len))?;
                for _ in 0..len {
                    list.serialize_element(self)?;
                }
                list.end()
            }
            Token::Map(len) => {
                let mut map = serializer.serialize_map(Some(len))?;
                for _ in 0..len {
                    map.serialize_entry(self, self)?;
                }
                map.end()
            }
        }
    }
}
