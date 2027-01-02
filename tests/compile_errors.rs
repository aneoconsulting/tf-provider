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

//! The mistakes in a schema must be refused by the compiler, with an understandable message

/// To accept the new messages: `TRYBUILD=overwrite cargo +1.88 test --test compile_errors -- --ignored`
#[test]
#[ignore = "the messages depend on the version of Rust: the CI only checks them with the minimum one"]
fn compile_errors() {
    trybuild::TestCases::new().compile_fail("tests/compile_errors/*.rs");
}
