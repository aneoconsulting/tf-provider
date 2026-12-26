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

#![doc = include_str!("../README.md")]
//!
//! # Overview
//!
//! Implementing a provider consists in implementing the [`Resource`], [`DataSource`],
//! [`EphemeralResource`], and/or [`Function`] traits, and implementing the [`Provider`] trait that references them.
//! The provider is then started with [`serve`].
//!
//! - [`schema`] describes the attributes and blocks to Terraform.
//! - [`value`] has the types to store the values of those attributes, that can be null or unknown.
//! - [`Diagnostics`] reports errors and warnings to the user.
//!
//! The traits [`DynamicResource`], [`DynamicDataSource`], [`DynamicEphemeralResource`],
//! [`DynamicFunction`], and [`DynamicProvider`]
//! are the counterparts without automatic conversion: they work directly with [`RawValue`].
//! They are implemented automatically from the previous ones.

#![warn(missing_docs)]

mod attribute_path;
mod data_source;
mod diagnostics;
mod encoding;
mod ephemeral_resource;
mod function;
mod plugin;
mod provider;
mod resource;
mod server;
mod tf6provider;
mod utils;

pub mod schema;
pub mod value;

#[allow(dead_code, clippy::all)] // Generated code
mod tfplugin6 {
    tonic::include_proto!("tfplugin6");
}

pub use attribute_path::{AttributePath, AttributePathStep};
pub use data_source::{DataSource, DynamicDataSource};
pub use diagnostics::{Diagnostic, Diagnostics};
pub use encoding::raw::RawValue;
pub use ephemeral_resource::{DynamicEphemeralResource, EphemeralResource};
pub use function::{DynamicFunction, Function};
pub use provider::{DynamicProvider, Provider};
pub use resource::{DynamicResource, MovedResource, Resource};
pub use server::{serve, serve_dynamic};

#[doc(hidden)]
pub mod __private {
    pub use crate::schema::private::*;
}

// The generated code refers to the crate by its name
#[cfg(test)]
extern crate self as tf_provider;

#[macro_export]
/// Build a hash map
///
/// # Examples
///
/// ```
/// # use tf_provider::map;
/// # use std::collections::HashMap;
/// let m: HashMap<String, String> = map!{
///     "key1" => "value1",
///     "key2" => "value2",
/// };
/// ```
///
/// # Remarks
///
/// Keys and Values are converted with [`Into::into`] to build the map.
/// Because of that, type annotations are usually required.
macro_rules! map {
    {$($key:expr => $value:expr),*} => {
        {
            let mut map = std::collections::HashMap::default();
            $(
                map.insert($key.into(), $value.into());
            )*
            map
        }
    };

    {$($key:expr => $value:expr),+ ,} => { map!{$($key => $value),+} };
}
