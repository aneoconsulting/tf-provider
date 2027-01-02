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

//! Types sent by Terraform with the dynamic values

use std::{collections::HashMap, fmt};

use serde::{
    Deserialize, Deserializer,
    de::{Error as _, IgnoredAny, SeqAccess, Visitor},
};

use crate::schema::AttributeType;

/// Type encoded by Terraform
pub(crate) struct Type(pub(crate) AttributeType);

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    List,
    Set,
    Map,
    Tuple,
    Object,
}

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
                let ty = match argument(&mut seq)? {
                    Kind::List => AttributeType::List(argument::<Type, _>(&mut seq)?.0.into()),
                    Kind::Set => AttributeType::Set(argument::<Type, _>(&mut seq)?.0.into()),
                    Kind::Map => AttributeType::Map(argument::<Type, _>(&mut seq)?.0.into()),
                    Kind::Tuple => {
                        let types: Vec<Type> = argument(&mut seq)?;
                        AttributeType::Tuple(types.into_iter().map(|ty| ty.0).collect())
                    }
                    Kind::Object => {
                        let types: HashMap<String, Type> = argument(&mut seq)?;
                        AttributeType::Object(types.into_iter().map(|(k, ty)| (k, ty.0)).collect())
                    }
                };
                // Terraform could add the list of the optional attributes of an object
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Type(ty))
            }
        }
        deserializer.deserialize_any(TypeVisitor)
    }
}

impl AttributeType {
    /// Type of an element of a list, a set, or a tuple
    pub(crate) fn element(&self, index: usize) -> Option<&Self> {
        match self {
            Self::List(ty) | Self::Set(ty) => Some(ty),
            Self::Tuple(types) => types.get(index),
            _ => None,
        }
    }

    /// Type of an attribute of an object, or an element of a map
    pub(crate) fn attribute(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Map(ty) => Some(ty),
            // Faster than hashing the name if there are few attributes
            Self::Object(types) if types.len() <= 16 => {
                types.iter().find(|(key, _)| *key == name).map(|(_, ty)| ty)
            }
            Self::Object(types) => types.get(name),
            _ => None,
        }
    }
}
