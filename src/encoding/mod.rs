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
//! - When writing, [`ser`] converts the Rust value into a [`Plain`](plain::Plain) one,
//!   that keeps everything that Terraform distinguishes, and it is then encoded.
//! - When reading, the Rust value is decoded directly through [`de::Typed`], that converts the numbers sent as text.

pub(crate) mod de;
pub(crate) mod plain;
pub(crate) mod raw;
pub(crate) mod ser;
