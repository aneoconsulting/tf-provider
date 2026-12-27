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

//! Utilities

use serde::Serialize;

use crate::diagnostics::Diagnostics;

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename = "_ExtStruct")]
pub(crate) struct ExtStruct(pub (i8, serde_bytes::ByteBuf));

pub(crate) mod serde_unknown {
    use super::ExtStruct;
    use serde::Serialize;

    pub fn serialize<S>(serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        ExtStruct((0, serde_bytes::ByteBuf::from(vec![]))).serialize(serializer)
    }
}

/// All the values, if none of them is missing
pub trait OptionFactor {
    type Output;
    fn factor(self) -> Self::Output;
}
/// Each value separately
pub trait OptionExpand {
    type Output;
    fn expand(self) -> Self::Output;
}

pub trait CollectDiagnostics {
    type Output;
    fn collect_diagnostics(self, diags: &mut Diagnostics) -> Self::Output;
}

impl<T> CollectDiagnostics for Option<T> {
    type Output = Self;
    fn collect_diagnostics(self, diags: &mut Diagnostics) -> Self::Output {
        if self.is_none() && diags.errors.is_empty() {
            diags.root_error_short("Internal error");
        }
        self
    }
}

impl<T, E> CollectDiagnostics for Result<T, E>
where
    E: ToString,
{
    type Output = Option<T>;
    fn collect_diagnostics(self, diags: &mut Diagnostics) -> Self::Output {
        match self {
            Ok(value) => Some(value),
            Err(err) => {
                diags.root_error("Internal error", err.to_string());
                None
            }
        }
    }
}

/// Call a macro for all the sizes of tuples, up to 16 like serde
macro_rules! tuple_sizes {
    ($macro:ident) => {
        tuple_sizes!($macro [] A 0 B 1 C 2 D 3 E 4 F 5 G 6 H 7 I 8 J 9 K 10 L 11 M 12 N 13 O 14 P 15);
    };
    ($macro:ident [$($done:tt)*]) => {};
    ($macro:ident [$($done:tt)*] $name:ident $index:tt $($rest:tt)*) => {
        $macro!($($done)* $name $index);
        tuple_sizes!($macro [$($done)* $name $index] $($rest)*);
    };
}

macro_rules! option_tuple {
    ($($name:ident $index:tt)*) => {
        impl<$($name),*> OptionFactor for ($(Option<$name>,)*) {
            type Output = Option<($($name,)*)>;
            fn factor(self) -> Self::Output {
                Some(($(self.$index?,)*))
            }
        }
        impl<$($name),*> OptionExpand for Option<($($name,)*)> {
            type Output = ($(Option<$name>,)*);
            fn expand(self) -> Self::Output {
                match self {
                    Some(values) => ($(Some(values.$index),)*),
                    None => ($(None::<$name>,)*),
                }
            }
        }
    };
}
tuple_sizes!(option_tuple);
