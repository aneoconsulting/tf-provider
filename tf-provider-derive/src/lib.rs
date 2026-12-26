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

//! Derive macros for [tf-provider](https://docs.rs/tf-provider), which re-exports them

#![warn(missing_docs)]

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{format_ident, quote, quote_spanned};
use syn::{
    Attribute, Data, DeriveInput, Error, Expr, ExprLit, Field, Fields, GenericParam, Lifetime,
    LifetimeParam, Lit, LitInt, LitStr, Result, WherePredicate, ext::IdentExt, parse_macro_input,
    parse_quote, spanned::Spanned,
};

/// Derive the schema, and the serialization, from a structure
///
/// See the documentation of `tf_provider::schema`.
#[proc_macro_derive(Schema, attributes(tf))]
pub fn derive_schema(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    expand(parse_macro_input!(input))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Options of the structure
#[derive(Default)]
struct StructOptions {
    version: Option<LitInt>,
    deprecated: bool,
    description: Option<Expr>,
    /// Functions called with the whole structure
    validate: Vec<Expr>,
}

/// Options of a field
#[derive(Default)]
struct FieldOptions {
    required: bool,
    optional: bool,
    computed: bool,
    write_only: bool,
    sensitive: bool,
    deprecated: bool,
    /// The field borrows from the input
    borrow: bool,
    rename: Option<LitStr>,
    attr_type: Option<Expr>,
    /// Replaces the documentation comments
    description: Option<Expr>,
    /// Functions called with the whole field
    validate: Vec<Expr>,
    block: bool,
}

impl StructOptions {
    fn parse(attrs: &[Attribute]) -> Result<Self> {
        let mut options = Self::default();
        for attr in attrs.iter().filter(|attr| attr.path().is_ident("tf")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("version") {
                    options.version = Some(meta.value()?.parse()?);
                } else if meta.path.is_ident("deprecated") {
                    options.deprecated = true;
                } else if meta.path.is_ident("description") {
                    options.description = Some(meta.value()?.parse()?);
                } else if meta.path.is_ident("validate") {
                    options.validate.push(meta.value()?.parse()?);
                } else {
                    return Err(meta
                        .error("expected `version`, `deprecated`, `description`, or `validate`"));
                }
                Ok(())
            })?;
        }
        Ok(options)
    }
}

impl FieldOptions {
    fn parse(field: &Field) -> Result<Self> {
        let mut options = Self::default();
        for attr in field.attrs.iter().filter(|attr| attr.path().is_ident("tf")) {
            attr.parse_nested_meta(|meta| {
                match meta.path.require_ident()?.to_string().as_str() {
                    "required" => options.required = true,
                    "optional" => options.optional = true,
                    "computed" => options.computed = true,
                    "write_only" => options.write_only = true,
                    "sensitive" => options.sensitive = true,
                    "deprecated" => options.deprecated = true,
                    "borrow" => options.borrow = true,
                    "block" => options.block = true,
                    "rename" => options.rename = Some(meta.value()?.parse()?),
                    "type" => options.attr_type = Some(meta.value()?.parse()?),
                    "description" => options.description = Some(meta.value()?.parse()?),
                    "validate" => options.validate.push(meta.value()?.parse()?),
                    _ => return Err(meta.error("unknown option")),
                }
                Ok(())
            })?;
        }
        Ok(options)
    }

    /// Expression of type `AttributeConstraint`
    fn constraint(&self, field: &Field) -> Result<TokenStream> {
        let constraint = quote!(::tf_provider::schema::AttributeConstraint);
        match (self.required, self.optional, self.computed, self.write_only) {
            (true, false, false, false) => Ok(quote!(#constraint::Required)),
            (false, true, false, false) => Ok(quote!(#constraint::Optional)),
            (false, false, true, false) => Ok(quote!(#constraint::Computed)),
            (false, true, true, false) => Ok(quote!(#constraint::OptionalComputed)),
            (true, false, false, true) => Ok(quote!(#constraint::RequiredWriteOnly)),
            (false, true, false, true) => Ok(quote!(#constraint::OptionalWriteOnly)),
            (false, false, false, _) if self.attr_type.is_some() => {
                Err("`required`, `optional`, or `computed` must be specified along with `type`")
            }
            // Deduced from the type of the field
            (false, false, false, write_only) => {
                let ty = &field.ty;
                let (optional, required) = if write_only {
                    (quote!(OptionalWriteOnly), quote!(RequiredWriteOnly))
                } else {
                    (quote!(Optional), quote!(Required))
                };
                Ok(quote! {
                    if <#ty as ::tf_provider::schema::ValueLike>::NULLABLE {
                        #constraint::#optional
                    } else {
                        #constraint::#required
                    }
                })
            }
            (_, _, true, true) => Err("a write-only attribute cannot be computed"),
            (true, true, _, _) => Err("an attribute cannot be both required and optional"),
            (true, _, true, _) => Err("an attribute cannot be both required and computed"),
        }
        .map_err(|message| Error::new(field.span(), message))
    }

    /// Check that the type is supported, along with all the values that Terraform can send
    fn check_type(&self, field: &Field) -> Option<TokenStream> {
        if self.attr_type.is_some() {
            return None;
        }
        let ty = &field.ty;
        let (condition, message) = if self.block {
            (
                quote!(::tf_provider::__private::accepts_blocks::<#ty>()),
                "the blocks can be unknown: wrap the type in a `Value`",
            )
        } else if self.optional || self.computed {
            (
                quote!(<#ty as ::tf_provider::schema::ValueLike>::NULLABLE),
                "an optional or computed attribute can be null: wrap the type in a `Value`",
            )
        } else if self.required {
            return None;
        } else {
            (
                quote!(::tf_provider::__private::accepts_unknown::<#ty>()),
                "the attribute and its elements can be unknown: wrap them in a `Value` or a `Required`, or specify the constraint",
            )
        };
        Some(quote_spanned! {field.ty.span()=>
            assert!(#condition, #message);
        })
    }

    fn check_block(&self, field: &Field) -> Result<()> {
        if self.required
            || self.optional
            || self.computed
            || self.write_only
            || self.sensitive
            || self.deprecated
            || self.attr_type.is_some()
        {
            return Err(Error::new(
                field.span(),
                "a block only supports the options `rename`, `description`, and `validate`",
            ));
        }
        Ok(())
    }
}

/// Description from the option, or from the documentation comments
fn description(option: &Option<Expr>, attrs: &[Attribute]) -> TokenStream {
    let lines: Vec<Expr> = match option {
        Some(description) => vec![description.clone()],
        None => attrs
            .iter()
            .filter(|attr| attr.path().is_ident("doc"))
            .filter_map(|attr| attr.meta.require_name_value().ok())
            .map(|meta| match &meta.value {
                Expr::Lit(ExprLit {
                    lit: Lit::Str(line),
                    ..
                }) => {
                    let line = line.value();
                    let line = line.strip_prefix(' ').unwrap_or(&line);
                    parse_quote!(#line)
                }
                // Like `include_str!`
                other => other.clone(),
            })
            .collect(),
    };
    quote!(::tf_provider::__private::description(&[#(#lines),*]))
}

fn expand(input: DeriveInput) -> Result<TokenStream> {
    let options = StructOptions::parse(&input.attrs)?;

    let Data::Struct(data) = &input.data else {
        return Err(Error::new(
            input.ident.span(),
            "only structures are supported",
        ));
    };
    if let Fields::Unnamed(_) = &data.fields {
        return Err(Error::new(
            input.ident.span(),
            "the fields must have a name",
        ));
    }

    let mut names: Vec<LitStr> = Vec::new();
    let mut idents = Vec::new();
    let mut attributes = Vec::new();
    let mut blocks = Vec::new();
    let mut serialize = Vec::new();
    let mut decode = Vec::new();
    let mut borrowed = Vec::new();
    let mut errors: Option<Error> = None;
    let mut checks = Vec::new();
    let mut validate = Vec::new();
    let mut value_bounds: Vec<WherePredicate> = Vec::new();
    let mut schema_bounds: Vec<WherePredicate> = Vec::new();
    let mut block_bounds: Vec<WherePredicate> = Vec::new();

    for field in &data.fields {
        let mut parse = || {
            let opts = FieldOptions::parse(field)?;
            let ident = field.ident.as_ref().unwrap();
            let name = opts
                .rename
                .clone()
                .unwrap_or_else(|| LitStr::new(&ident.unraw().to_string(), ident.span()));
            check_name(&name, &names)?;

            let ty = &field.ty;
            let description = description(&opts.description, &field.attrs);
            let mut value = quote!(&self.#ident);
            let mut decoded = quote!(map.next_value::<#ty>()?);
            checks.extend(opts.check_type(field));
            if opts.block {
                opts.check_block(field)?;
                value = quote!(&::tf_provider::__private::BlockRef(&self.#ident));
                decoded = quote!(map.next_value::<::tf_provider::__private::BlockOwned<#ty>>()?.0);
                value_bounds.push(parse_quote!(#ty: ::tf_provider::schema::ValueLike));
                block_bounds.push(parse_quote!(#ty: ::tf_provider::schema::ValueLike));
                schema_bounds.push(parse_quote! {
                    #ty: ::tf_provider::schema::ValueLike<Element: ::tf_provider::schema::BlockLike>
                });
                validate.push(quote! {
                    ::tf_provider::__private::validate_block(
                        &self.#ident, diags, path.clone().attribute(#name),
                    );
                });
                blocks.push(quote! {
                    (#name.into(), ::tf_provider::__private::nested_block::<#ty>(#description))
                });
            } else {
                let constraint = opts.constraint(field)?;
                let (attr_type, description) = match &opts.attr_type {
                    Some(attr_type) => (quote!(#attr_type), description),
                    None => {
                        value_bounds.push(parse_quote!(#ty: ::tf_provider::schema::ValueLike));
                        schema_bounds.push(parse_quote!(#ty: ::tf_provider::schema::AttributeLike));
                        let like = quote!(<#ty as ::tf_provider::schema::ValueLike>);
                        validate.push(quote! {
                            #like::validate(&self.#ident, diags, path.clone().attribute(#name));
                        });
                        (
                            quote!(<#ty as ::tf_provider::schema::AttributeLike>::attribute_type()),
                            quote!(::tf_provider::__private::describe_attribute::<#ty>(#description)),
                        )
                    }
                };
                let (sensitive, deprecated) = (opts.sensitive, opts.deprecated);
                if opts.write_only {
                    // Terraform requires them to be null in all the states
                    value = quote!(&());
                }
                attributes.push(quote! {
                    (#name.into(), ::tf_provider::schema::Attribute {
                        attr_type: #attr_type,
                        description: #description,
                        constraint: #constraint,
                        sensitive: #sensitive,
                        deprecated: #deprecated,
                    })
                });
            }
            for function in &opts.validate {
                validate.push(quote! {
                    (#function)(&self.#ident, diags, path.clone().attribute(#name));
                });
            }
            find_lifetimes(quote!(#ty), opts.borrow, &mut borrowed);
            serialize.push(quote!(state.serialize_field(#name, #value)?;));
            decode.push(decoded);
            idents.push(ident);
            names.push(name);
            Ok(())
        };
        if let Err(err) = parse() {
            // Report the errors of all the fields at once
            match &mut errors {
                Some(errors) => errors.combine(err),
                None => errors = Some(err),
            }
        }
    }
    if let Some(errors) = errors {
        return Err(errors);
    }

    let ident = &input.ident;
    let ident_name = ident.unraw().to_string();
    let version = options
        .version
        .unwrap_or_else(|| LitInt::new("1", Span::call_site()));
    let deprecated = options.deprecated;
    let validate_struct = &options.validate;
    let description = description(&options.description, &input.attrs);

    // `cargo check` only evaluates the constants that are outside of any generic item
    let is_generic = input.generics.type_params().next().is_some()
        || input.generics.const_params().next().is_some();
    // The traits are implemented if the types of the fields allow it.
    // The compiler can check the fields of the other structures immediately.
    let with_bounds = |bounds: &[WherePredicate]| {
        let mut generics = input.generics.clone();
        if is_generic {
            let predicates = &mut generics.make_where_clause().predicates;
            predicates.extend(bounds.iter().cloned());
        }
        generics
    };
    let value_generics = with_bounds(&value_bounds);
    let schema_generics = with_bounds(&schema_bounds);
    let (impl_generics, ty_generics, value_where) = value_generics.split_for_impl();
    let (_, _, schema_where) = schema_generics.split_for_impl();
    let (checks, generic_checks) = if is_generic {
        (quote!(), quote!(#(const { #checks })*))
    } else {
        let checks = static_lifetimes(quote!(#(const _: () = { #checks };)*));
        (checks, quote!())
    };
    let mut output = quote! {
        #checks

        #[automatically_derived]
        impl #impl_generics ::tf_provider::schema::BlockLike for #ident #ty_generics #schema_where {
            fn block() -> ::tf_provider::schema::Block {
                #generic_checks
                ::tf_provider::schema::Block {
                    version: #version,
                    attributes: ::std::collections::HashMap::from([#(#attributes),*]),
                    blocks: ::std::collections::HashMap::from([#(#blocks),*]),
                    description: <Self as ::tf_provider::schema::ValueLike>::description(),
                    deprecated: #deprecated,
                }
            }
        }

        #[automatically_derived]
        impl #impl_generics ::tf_provider::schema::ValueLike for #ident #ty_generics #value_where {
            type Element = Self;

            fn description() -> ::tf_provider::schema::Description {
                #description
            }

            #[allow(unused_variables)]
            fn validate(
                &self,
                diags: &mut ::tf_provider::Diagnostics,
                path: ::tf_provider::AttributePath,
            ) {
                #(#validate)*
                #((#validate_struct)(self, diags, path.clone());)*
            }
        }
    };

    // An attribute cannot contain blocks
    if blocks.is_empty() {
        output.extend(quote! {
            #[automatically_derived]
            impl #impl_generics ::tf_provider::schema::AttributeLike for #ident #ty_generics #schema_where {
                fn attribute_type() -> ::tf_provider::schema::AttributeType {
                    ::tf_provider::schema::AttributeType::AttributeSingle(
                        <Self as ::tf_provider::schema::BlockLike>::block().attributes
                    )
                }
            }
        });
    }

    // The encoding of a block depends on its type
    let mut ser_generics = with_bounds(&block_bounds);
    let mut de_generics = ser_generics.clone();
    let mut de = LifetimeParam::new(Lifetime::new("'__de", Span::call_site()));
    de.bounds.extend(
        input
            .generics
            .lifetimes()
            .map(|def| def.lifetime.clone())
            .filter(|lifetime| borrowed.contains(&lifetime.ident.to_string())),
    );
    for param in input.generics.type_params() {
        let param = &param.ident;
        ser_generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#param: ::tf_provider::__private::serde::Serialize));
        de_generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#param: ::tf_provider::__private::serde::Deserialize<'__de>));
    }
    de_generics.params.insert(0, GenericParam::Lifetime(de));
    let (ser_impl, _, ser_where) = ser_generics.split_for_impl();
    let (de_impl, _, de_where) = de_generics.split_for_impl();
    let count = names.len();
    let indices = 0..count;
    let vars: Vec<_> = (0..count)
        .map(|i| format_ident!("field{i}", span = Span::mixed_site()))
        .collect();

    output.extend(quote! {
        #[automatically_derived]
        impl #ser_impl ::tf_provider::__private::serde::Serialize for #ident #ty_generics #ser_where {
            fn serialize<__S: ::tf_provider::__private::serde::Serializer>(
                &self,
                serializer: __S,
            ) -> ::std::result::Result<__S::Ok, __S::Error> {
                #[allow(unused_imports)]
                use ::tf_provider::__private::serde::ser::SerializeStruct as _;
                #[allow(unused_mut)]
                let mut state = serializer.serialize_struct(#ident_name, #count)?;
                #(#serialize)*
                state.end()
            }
        }

        #[automatically_derived]
        impl #de_impl ::tf_provider::__private::serde::Deserialize<'__de> for #ident #ty_generics #de_where {
            fn deserialize<__D: ::tf_provider::__private::serde::Deserializer<'__de>>(
                deserializer: __D,
            ) -> ::std::result::Result<Self, __D::Error> {
                const NAMES: &[&str] = &[#(#names),*];
                struct __Visitor<T>(::std::marker::PhantomData<T>);
                impl #de_impl ::tf_provider::__private::serde::de::Visitor<'__de>
                    for __Visitor<#ident #ty_generics> #de_where
                {
                    type Value = #ident #ty_generics;

                    fn expecting(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                        f.write_str(concat!("struct ", #ident_name))
                    }

                    fn visit_map<__A: ::tf_provider::__private::serde::de::MapAccess<'__de>>(
                        self,
                        mut map: __A,
                    ) -> ::std::result::Result<Self::Value, __A::Error> {
                        #(let mut #vars = ::std::option::Option::None;)*
                        while let ::std::option::Option::Some(index) =
                            map.next_key_seed(::tf_provider::__private::FieldNames(NAMES))?
                        {
                            match index {
                                #(::std::option::Option::Some(#indices) => {
                                    #vars = ::std::option::Option::Some(#decode);
                                })*
                                _ => {
                                    map.next_value::<::tf_provider::__private::serde::de::IgnoredAny>()?;
                                }
                            }
                        }
                        ::std::result::Result::Ok(#ident {
                            #(#idents: ::tf_provider::__private::required(#vars, #names)?,)*
                        })
                    }
                }
                deserializer.deserialize_struct(
                    #ident_name,
                    NAMES,
                    __Visitor(::std::marker::PhantomData),
                )
            }
        }
    });
    Ok(output)
}

/// Replace all the lifetimes by `'static`
fn static_lifetimes(tokens: TokenStream) -> TokenStream {
    let mut is_lifetime = false;
    tokens
        .into_iter()
        .map(|token| {
            let after_quote = is_lifetime;
            is_lifetime = matches!(&token, TokenTree::Punct(punct) if punct.as_char() == '\'');
            match token {
                TokenTree::Group(group) => {
                    let mut replaced = proc_macro2::Group::new(
                        group.delimiter(),
                        static_lifetimes(group.stream()),
                    );
                    replaced.set_span(group.span());
                    replaced.into()
                }
                TokenTree::Ident(ident) if after_quote => {
                    proc_macro2::Ident::new("static", ident.span()).into()
                }
                token => token,
            }
        })
        .collect()
}

/// Find the lifetimes of the references, or all of them, in a type
fn find_lifetimes(ty: TokenStream, all: bool, lifetimes: &mut Vec<String>) {
    let mut previous = [' ', ' '];
    for token in ty {
        let current = match token {
            TokenTree::Group(group) => {
                find_lifetimes(group.stream(), all, lifetimes);
                ' '
            }
            // A lifetime is a quote followed by an identifier
            TokenTree::Ident(ident) if previous[1] == '\'' => {
                if all || previous[0] == '&' {
                    lifetimes.push(ident.to_string());
                }
                ' '
            }
            TokenTree::Punct(punct) => punct.as_char(),
            _ => ' ',
        };
        previous = [previous[1], current];
    }
}

fn check_name(name: &LitStr, names: &[LitStr]) -> Result<()> {
    let value = name.value();
    if value.is_empty()
        || !value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        return Err(Error::new(
            name.span(),
            "Terraform names can only have lowercase letters, digits, and underscores",
        ));
    }
    if names.iter().any(|other| other.value() == value) {
        return Err(Error::new(name.span(), "this name is already used"));
    }
    Ok(())
}
