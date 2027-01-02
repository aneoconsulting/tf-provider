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

//! Encoding of the values exchanged with Terraform
//!
//! A [`RawValue`](raw::RawValue) is what Terraform sends and receives.
//! - When writing, the Rust value is serialized directly, by [`terraform::Terraform`].
//!   The type of a [`Dynamic`](crate::value::Dynamic) is sent before its value:
//!   if it is not known in advance, [`typing`] first writes both of them in buffers.
//! - When reading, the Rust value is deserialized directly by [`read::Reader`], that checks the content of a `Dynamic`
//!   against its type. [`de::Typed`] refuses the values that the schema does not accept.
//!
//! The other uses of serde only see the value of a `Dynamic`.

mod buffer;
pub(crate) mod de;
pub(crate) mod raw;
pub(crate) mod read;
mod ser;
mod terraform;
mod types;
pub(crate) mod typing;

/// Newtype with which [`Dynamic`](crate::value::Dynamic) is recognized
///
/// When reading, the outermost one is given its encoding, that contains the whole type, and the others their content.
///
/// When writing, there are two newtypes, one inside the other. The first serializer of the two is not human readable
/// if it is one of ours. The second is human readable again for the outermost value, that is sent with its type.
/// The others give what they contain, with the type that was received if any.
pub(crate) const DYNAMIC_NAME: &str = "$tf_provider::Dynamic";

/// Newtype with which [`Value`](crate::value::Value) is recognized when reading, to be directly given its content
pub(crate) const VALUE_NAME: &str = "$tf_provider::Value";

/// Newtype with which [`Number`](crate::value::Number) is recognized when reading, to be given all its digits
pub(crate) const NUMBER_NAME: &str = "$tf_provider::Number";
