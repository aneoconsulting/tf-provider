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

//! Implementations that are generated along with an error
//!
//! Without them, each use of the structure would also be an error, and hide the actual one.
//! This is especially useful for rust-analyzer, that expands the macro while the structure is being written.

use proc_macro2::{Group, TokenStream};
use quote::quote;
use syn::{
    Generics, Ident, Result, Token, Visibility,
    ext::IdentExt,
    parse::{ParseStream, Parser},
    parse_quote, token,
};

/// Implement the same traits as the macro, for a structure that has no fields
///
/// The code is never executed, as there is an error. There is nothing if the structure has no name yet.
pub(crate) fn expand(input: TokenStream) -> TokenStream {
    implementations.parse2(input).unwrap_or_default()
}

/// The fields and the options are not read, as they can be invalid
fn implementations(input: ParseStream) -> Result<TokenStream> {
    while input.peek(Token![#]) {
        input.parse::<Token![#]>()?;
        input.parse::<Group>()?;
    }
    input.parse::<Visibility>()?;
    // `struct`, `enum`, or `union`
    input.call(Ident::parse_any)?;
    let ident: Ident = input.parse()?;
    let mut generics: Generics = input.parse()?;
    let is_tuple = input.peek(token::Paren);
    if is_tuple {
        input.parse::<Group>()?;
    }
    generics.where_clause = input.parse().unwrap_or_default();
    input.parse::<TokenStream>()?;

    let mut de_generics = generics.clone();
    de_generics.params.insert(0, parse_quote!('__de));
    let (de_impl, _, _) = de_generics.split_for_impl();
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    // `Struct` is accepted both as an attribute, and as a block.
    // A tuple structure may be nullable, depending on its content.
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::tf_provider::schema::ValueLike for #ident #ty_generics #where_clause {
            type Type = ::tf_provider::schema::types::Struct<Self>;
            const NULLABLE: bool = #is_tuple;
        }

        #[automatically_derived]
        impl #impl_generics ::tf_provider::schema::types::StructType for #ident #ty_generics #where_clause {
            fn fields(_: ::tf_provider::schema::types::FieldVisitor<'_, Self>) {}
        }

        #[automatically_derived]
        impl #impl_generics ::tf_provider::__private::Fields for #ident #ty_generics #where_clause {
            const PARTS: &'static [&'static [&'static str]] = &[&[]];
            const HAS_BLOCKS: bool = false;
            const VARIADIC: bool = false;
            type Partial = ();

            fn start() {}

            fn finish<__E: ::tf_provider::__private::serde::de::Error>(
                _: (),
            ) -> ::std::result::Result<Self, __E> {
                ::std::unimplemented!()
            }
        }

        #[automatically_derived]
        impl #impl_generics ::tf_provider::__private::SerializeFields for #ident #ty_generics #where_clause {
            fn serialize_fields<__S: ::tf_provider::__private::serde::ser::SerializeStruct>(
                &self,
                _: &mut __S,
            ) -> ::std::result::Result<(), __S::Error> {
                ::std::unimplemented!()
            }
        }

        #[automatically_derived]
        impl #de_impl ::tf_provider::__private::DeserializeFields<'__de> for #ident #ty_generics #where_clause {
            fn decode_field<__A: ::tf_provider::__private::serde::de::MapAccess<'__de>>(
                _: &mut (),
                _: usize,
                _: &mut __A,
            ) -> ::std::result::Result<(), __A::Error> {
                ::std::unimplemented!()
            }
        }

        #[automatically_derived]
        impl #impl_generics ::tf_provider::__private::serde::Serialize for #ident #ty_generics #where_clause {
            fn serialize<__S: ::tf_provider::__private::serde::Serializer>(
                &self,
                _: __S,
            ) -> ::std::result::Result<__S::Ok, __S::Error> {
                ::std::unimplemented!()
            }
        }

        #[automatically_derived]
        impl #de_impl ::tf_provider::__private::serde::Deserialize<'__de> for #ident #ty_generics #where_clause {
            fn deserialize<__D: ::tf_provider::__private::serde::Deserializer<'__de>>(
                _: __D,
            ) -> ::std::result::Result<Self, __D::Error> {
                ::std::unimplemented!()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The compiler stops at the syntax errors, but rust-analyzer expands the macro anyway
    #[test]
    fn incomplete_structures() {
        for (input, implementation) in [
            ("struct A { field: }", "impl ValueLike for A"),
            ("pub(crate) struct A { field }", "impl ValueLike for A"),
            (
                "#[tf(version = )] #[doc = ] struct A;",
                "impl ValueLike for A",
            ),
            (
                "struct A(Value<String>, #[tf(borrow)]);",
                "impl ValueLike for A",
            ),
            ("enum A { B(,), C: }", "impl ValueLike for A"),
            (
                "struct A<'a, T: Clone = i64, const N: usize> where T: Copy { field: &'a }",
                "impl<'a, T: Clone, const N: usize> ValueLike for A<'a, T, N> where T: Copy",
            ),
            (
                "struct A<T>(T, &) where T: Copy;",
                "impl<T> ValueLike for A<T> where T: Copy",
            ),
            (
                "struct A<T> where T { field: T }",
                "impl<T> ValueLike for A<T>",
            ),
        ] {
            let output = expand(input.parse().unwrap()).to_string().replace(' ', "");
            let implementation = format!("{implementation} {{")
                .replace("ValueLike", "::tf_provider::schema::ValueLike")
                .replace(' ', "");
            assert!(output.contains(&implementation), "{output}");
        }
        // There is no name yet
        for input in ["struct", "struct { field: String }"] {
            assert!(expand(input.parse().unwrap()).is_empty(), "{input}");
        }
    }
}
