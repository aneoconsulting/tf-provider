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

//! Implementation of [`ValueLike`] for the standard types, and the ones of the library

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    num::NonZero,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserializer, Serialize, de::DeserializeSeed};

use super::{
    AttributeLike, Description, ValueLike,
    sealed::{Type, Untyped},
    types::{Bool, FieldVisitor, List, Map, Number, Set, Struct, StructType},
};
use crate::{
    AttributePath, Diagnostics,
    encoding::de::decode,
    utils::tuple_sizes,
    value::{Dynamic, MaybeUnknown, StructEmpty, Value, ValueAny},
};

macro_rules! schema_type {
    ($($type:ident: $($ty:ty),*;)*) => {
        $($(impl ValueLike for $ty {
            type Type = $type;
        })*)*
    };
}

schema_type! {
    String: String, str, char, PathBuf, Path;
    String: IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6;
    Number: f32, f64;
    Bool: bool;
}

macro_rules! schema_integer {
    ($($ty:ty),*) => {
        schema_type! { Number: $($ty, NonZero<$ty>),*; }
    };
}

schema_integer!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize
);

impl ValueLike for StructEmpty {
    type Type = Struct<Self>;
}

impl StructType for StructEmpty {
    fn fields(_: FieldVisitor<'_, Self>) {}
}

impl ValueLike for ValueAny {
    type Type = Untyped;
    const NULLABLE: bool = true;
    const UNKNOWN: bool = true;

    fn residual(&self) -> Option<Value<Infallible>> {
        match self {
            Self::Null => Some(Value::Null),
            Self::Unknown => Some(Value::Unknown),
            _ => None,
        }
    }
}

macro_rules! schema_pointer {
    ($([$($generics:tt)*] $ty:ty => $type:ty, $decode_element:expr;)*) => {
        $(impl<T: ValueLike + $($generics)*> ValueLike for $ty {
            type Type = $type;
            const NULLABLE: bool = T::NULLABLE;
            const UNKNOWN: bool = T::UNKNOWN;

            fn description() -> Description {
                T::description()
            }

            fn decode_element<'de, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
                index: usize,
                seed: V,
                deserializer: D,
            ) -> Result<V::Value, D::Error> {
                $decode_element(index, seed, deserializer)
            }

            fn residual(&self) -> Option<Value<Infallible>> {
                T::residual(self)
            }

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                T::validate(self, diags, path)
            }
        })*
    };
}
schema_pointer! {
    [?Sized] Box<T> => T::Type, T::decode_element;
    [?Sized] Arc<T> => T::Type, T::decode_element;
    [?Sized] &T => T::Type, T::decode_element;
    [ToOwned + ?Sized] Cow<'_, T> => T::Type, T::decode_element;
    // Terraform sends a pair: the type, and the value
    [Sized] Dynamic<T> => Self, <Self as Type>::decode_element;
}

macro_rules! schema_wrapper {
    ($($ty:ident: $nullable:expr, $unknown:expr, $value:path, { $($none:path => $residual:expr),* };)*) => {
        $(impl<T: ValueLike> ValueLike for $ty<T> {
            type Type = T::Type;
            const NULLABLE: bool = $nullable;
            const UNKNOWN: bool = $unknown;

            fn description() -> Description {
                T::description()
            }

            fn decode_element<'de, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
                index: usize,
                seed: V,
                deserializer: D,
            ) -> Result<V::Value, D::Error> {
                T::decode_element(index, seed, deserializer)
            }

            fn residual(&self) -> Option<Value<Infallible>> {
                match self {
                    $value(value) => value.residual(),
                    $($none => Some($residual),)*
                }
            }

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                if let $value(value) = self {
                    value.validate(diags, path);
                }
            }
        })*
    };
}

schema_wrapper! {
    Value: true, true, Value::Value, { Value::Null => Value::Null, Value::Unknown => Value::Unknown };
    MaybeUnknown: false, true, MaybeUnknown::Value, { MaybeUnknown::Unknown => Value::Unknown };
    Option: true, false, Some, { None => Value::Null };
}

macro_rules! schema_collection {
    ($([$($generics:tt)*] $ty:ty => $type:ident, $validate:expr;)*) => {
        $(impl<$($generics)* T: ValueLike> ValueLike for $ty {
            type Type = $type<T>;

            fn description() -> Description {
                T::description()
            }

            fn decode_element<'de, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
                _: usize,
                seed: V,
                deserializer: D,
            ) -> Result<V::Value, D::Error> {
                decode::<T, _, _>(seed, deserializer)
            }

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                $validate(self, diags, path)
            }
        })*
    };
}

schema_collection! {
    [] Vec<T> => List, validate_list;
    [] BTreeSet<T> => Set, validate_set;
    [S,] HashSet<T, S> => Set, validate_set;
    [K: Serialize + ValueLike<Type = String>,] BTreeMap<K, T> => Map, validate_map;
    [K: Serialize + ValueLike<Type = String>, S,] HashMap<K, T, S> => Map, validate_map;
}

fn validate_list<T: ValueLike>(list: &[T], diags: &mut Diagnostics, path: AttributePath) {
    for (index, value) in list.iter().enumerate() {
        value.validate(diags, path.clone().index(index as i64));
    }
}

/// Terraform has no path for the elements of a set
fn validate_set<'a, T: ValueLike + 'a>(
    set: impl IntoIterator<Item = &'a T>,
    diags: &mut Diagnostics,
    path: AttributePath,
) {
    for value in set {
        value.validate(diags, path.clone());
    }
}

fn validate_map<'a, K: Serialize + 'a, T: ValueLike + 'a>(
    map: impl IntoIterator<Item = (&'a K, &'a T)>,
    diags: &mut Diagnostics,
    path: AttributePath,
) {
    for (key, value) in map {
        // The key as Terraform knows it
        let path = match serde_json::to_value(key) {
            Ok(serde_json::Value::String(key)) => path.clone().key(key),
            _ => path.clone(),
        };
        value.validate(diags, path);
    }
}

macro_rules! schema_tuple {
    ($($name:ident $index:tt)*) => {
        impl<$($name: AttributeLike),*> ValueLike for ($($name,)*) {
            type Type = Self;

            fn decode_element<'de, Seed: DeserializeSeed<'de>, De: Deserializer<'de>>(
                index: usize,
                seed: Seed,
                deserializer: De,
            ) -> Result<Seed::Value, De::Error> {
                match index {
                    $($index => decode::<$name, _, _>(seed, deserializer),)*
                    _ => seed.deserialize(deserializer),
                }
            }

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                $(self.$index.validate(diags, path.clone().index($index));)*
            }
        }
    };
}

tuple_sizes!(schema_tuple);
