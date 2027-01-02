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

mod placeholder;

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::{
    Attribute, Data, DeriveInput, Error, Expr, ExprLit, ExprPath, Field, Fields, GenericParam,
    Generics, Index, Lifetime, LifetimeParam, Lit, LitInt, LitStr, Result, Token, Type,
    WherePredicate, ext::IdentExt, parse_quote, punctuated::Punctuated, spanned::Spanned,
};

/// Derive the schema, and the serialization, from a structure
///
/// See the documentation of `tf_provider::schema::ValueLike`.
///
/// The traits are implemented even if there is an error, so that it is the only one that is reported.
#[proc_macro_derive(Schema, attributes(tf, serde))]
pub fn derive_schema(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = TokenStream::from(input);
    syn::parse2(input.clone())
        .and_then(expand)
        .unwrap_or_else(|err| {
            let error = err.into_compile_error();
            let placeholder = placeholder::expand(input);
            quote!(#error #placeholder)
        })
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
    /// Terraform type, if it cannot be deduced from the one of the field
    attr_type: Option<Type>,
    /// Replaces the documentation comments
    description: Option<Expr>,
    /// Functions called with the whole field
    validate: Vec<Expr>,
    block: bool,
    /// The fields of this structure are at the same level as the others, `block` telling that some are blocks
    flatten: bool,
    /// Contains all the remaining elements when the structure is read from a sequence
    variadic: bool,
    /// Functions that convert the field, from the annotations of serde
    serialize_with: Option<ExprPath>,
    deserialize_with: Option<ExprPath>,
}

impl StructOptions {
    fn parse(attrs: &[Attribute]) -> Result<Self> {
        let mut options = Self::default();
        if let Some(attr) = attrs.iter().find(|attr| attr.path().is_ident("serde")) {
            return Err(Error::new_spanned(
                attr,
                "the annotations of serde are only supported on the fields",
            ));
        }
        for attr in attrs.iter().filter(|attr| attr.path().is_ident("tf")) {
            attr.parse_nested_meta(|meta| {
                match meta.path.require_ident()?.to_string().as_str() {
                    "version" => options.version = Some(meta.value()?.parse()?),
                    "deprecated" => options.deprecated = true,
                    "description" => options.description = Some(meta.value()?.parse()?),
                    "validate" => options.validate.push(meta.value()?.parse()?),
                    _ => {
                        return Err(meta.error(
                            "expected `version`, `deprecated`, `description`, or `validate`",
                        ));
                    }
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
                    "flatten" => options.flatten = true,
                    "variadic" => options.variadic = true,
                    "rename" => options.rename = Some(meta.value()?.parse()?),
                    "type" => options.attr_type = Some(meta.value()?.parse()?),
                    "description" => options.description = Some(meta.value()?.parse()?),
                    "validate" => options.validate.push(meta.value()?.parse()?),
                    _ => return Err(meta.error("unknown option")),
                }
                Ok(())
            })?;
        }
        options.parse_serde(&field.attrs)?;
        Ok(options)
    }

    /// Only the annotations that have no effect on the schema are supported
    fn parse_serde(&mut self, attrs: &[Attribute]) -> Result<()> {
        for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
            attr.parse_nested_meta(|meta| {
                let function = || meta.value()?.parse::<LitStr>()?.parse::<ExprPath>();
                let (serialize, deserialize) = match meta.path.require_ident()?.to_string().as_str() {
                    "with" => {
                        let module = function()?;
                        let member = |name| -> ExprPath { parse_quote!(#module::#name) };
                        (Some(member(quote!(serialize))), Some(member(quote!(deserialize))))
                    }
                    "serialize_with" => (Some(function()?), None),
                    "deserialize_with" => (None, Some(function()?)),
                    "borrow" => return Err(meta.error("use `#[tf(borrow)]` instead")),
                    "flatten" => return Err(meta.error("use `#[tf(flatten)]` instead")),
                    "rename" => return Err(meta.error("use `#[tf(rename = \"...\")]` instead")),
                    _ => {
                        return Err(meta.error(
                            "expected `with`, `serialize_with`, or `deserialize_with`: the others could change the names, or the structure, of what is in the schema",
                        ));
                    }
                };
                if (serialize.is_some() && self.serialize_with.is_some())
                    || (deserialize.is_some() && self.deserialize_with.is_some())
                {
                    return Err(meta.error("the field already has a function for this conversion"));
                }
                self.serialize_with = self.serialize_with.take().or(serialize);
                self.deserialize_with = self.deserialize_with.take().or(deserialize);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Reference to what is serialized for the field
    fn serialized(&self, member: &impl ToTokens, index: usize) -> TokenStream {
        if self.serialize_with.is_some() {
            quote!(&::tf_provider::__private::Converted::<Self, _, #index>::new(&self.#member))
        } else {
            quote!(&self.#member)
        }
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
            (false, false, false, true) => Ok(quote!(#constraint::OptionalWriteOnly)),
            // Deduced from the type of the field
            (false, false, false, false) => {
                let ty = &field.ty;
                Ok(quote!(::tf_provider::__private::default_constraint::<#ty>()))
            }
            (_, _, true, true) => Err("a write-only attribute cannot be computed"),
            (true, true, _, _) => Err("an attribute cannot be both required and optional"),
            (true, _, true, _) => Err("an attribute cannot be both required and computed"),
        }
        .map_err(|message| Error::new(field.span(), message))
    }

    /// Can Terraform send a null value, by the constraint
    fn is_nullable(&self) -> bool {
        self.optional || self.computed || self.write_only
    }

    /// Check the type `ty` of the attribute, which is the one of the option `type` if there is one
    ///
    /// It must be possible to send it, and it can be null if the attribute can.
    fn check_type(&self, ty: &TokenStream) -> TokenStream {
        let mut checks = TokenStream::new();
        let mut check = |condition: TokenStream, message: &str| {
            checks.extend(quote_spanned!(ty.span()=> assert!(#condition, #message);));
        };
        if self.variadic {
            check(
                quote!(::tf_provider::__private::is_list::<#ty>()),
                "a variadic argument must be a list, like `Vec<T>`",
            );
        }
        if self.attr_type.is_some() {
            check(
                quote!(!::tf_provider::__private::has_dynamic::<#ty>()),
                "a dynamic value is sent with its type: use `value::Dynamic` for the field, instead of the option `type`",
            );
        } else if self.is_nullable() {
            check(
                quote!(<#ty as ::tf_provider::schema::ValueLike>::NULLABLE),
                "an optional, computed, or write-only attribute can be null: wrap the type in a `Value`",
            );
        }
        checks
    }

    /// Is there an option that only makes sense for an attribute
    fn is_attribute(&self) -> bool {
        self.required
            || self.optional
            || self.computed
            || self.write_only
            || self.sensitive
            || self.deprecated
            || self.attr_type.is_some()
    }

    /// Terraform knows nothing but the type of the members of a tuple
    fn check_member(&self, field: &Field) -> Result<()> {
        if self.is_attribute()
            || self.block
            || self.flatten
            || self.variadic
            || self.rename.is_some()
            || self.description.is_some()
        {
            return Err(Error::new(
                field.span(),
                "a field without a name only supports the options `borrow`, and `validate`",
            ));
        }
        Ok(())
    }

    fn check_flatten(&self, field: &Field) -> Result<()> {
        if self.is_attribute()
            || self.variadic
            || self.rename.is_some()
            || self.description.is_some()
            || self.is_converted()
        {
            return Err(Error::new(
                field.span(),
                "a flattened structure only supports the options `block`, `borrow`, and `validate`",
            ));
        }
        Ok(())
    }

    fn check_flattened_type(&self, ty: &TokenStream, is_last: bool) -> TokenStream {
        let mut checks = TokenStream::new();
        let mut check = |constant: TokenStream, message: &str| {
            checks.extend(quote_spanned! {ty.span()=>
                assert!(!<#ty as ::tf_provider::__private::Fields>::#constant, #message);
            });
        };
        if !self.block {
            check(
                quote!(HAS_BLOCKS),
                "the flattened structure has nested blocks: use `#[tf(flatten, block)]`",
            );
        }
        if !is_last {
            check(quote!(VARIADIC), "only the last field can be variadic");
        }
        checks
    }

    fn is_converted(&self) -> bool {
        self.serialize_with.is_some() || self.deserialize_with.is_some()
    }

    fn check_block(&self, field: &Field) -> Result<()> {
        if self.is_attribute() || self.variadic || self.is_converted() {
            return Err(Error::new(
                field.span(),
                "a block only supports the options `borrow`, `rename`, `description`, and `validate`",
            ));
        }
        Ok(())
    }
}

/// Constant from the option, or from the documentation comments
fn description(option: &Option<Expr>, attrs: &[Attribute]) -> TokenStream {
    if let Some(description) = option {
        return quote!(#description);
    }
    let lines = attrs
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
                quote!(#line)
            }
            // Like `include_str!`
            other => quote!(#other),
        });
    quote!(::std::concat!(#(#lines, "\n"),*))
}

/// Largest tuple that is supported
const MAX_TUPLE: usize = 16;

fn expand(input: DeriveInput) -> Result<TokenStream> {
    let options = StructOptions::parse(&input.attrs)?;

    let Data::Struct(data) = &input.data else {
        return Err(Error::new(
            input.ident.span(),
            "only structures are supported",
        ));
    };
    if let Fields::Unnamed(fields) = &data.fields {
        return expand_tuple(&input, options, &fields.unnamed);
    }

    let ident = &input.ident;
    let ident_name = ident.unraw().to_string();
    let (_, ty_generics, _) = input.generics.split_for_impl();
    let is_generic = is_generic(&input.generics);

    let mut errors: Option<Error> = None;
    let mut names: Vec<LitStr> = Vec::new();
    // Types of the structures that are flattened
    let mut flattened: Vec<&Type> = Vec::new();
    let mut variadic = quote!(false);
    let mut has_blocks = false;
    let mut checks = Vec::new();
    let mut generic_checks = Vec::new();
    let mut bounds: Vec<WherePredicate> = Vec::new();
    let mut serde = Serde::default();
    // For each field, in the implementation of each trait
    let mut visit = Vec::new();
    let mut validate = Vec::new();
    let mut serialize = Vec::new();
    let mut partial = Vec::new();
    let mut start = Vec::new();
    let mut finish = Vec::new();
    let mut decode = Vec::new();
    let mut arguments = Vec::new();

    for (index, field) in data.fields.iter().enumerate() {
        let mut parse = || {
            let opts = FieldOptions::parse(field)?;
            let ident = field.ident.as_ref().unwrap();
            let ty = &field.ty;
            // The errors are attached to the field
            let span = ty.span().resolved_at(Span::call_site());
            let var = format_ident!("__field{index}");
            let is_last = index + 1 == data.fields.len();
            serde.add_field(index, ty, &opts);
            has_blocks |= opts.block;

            if opts.flatten {
                opts.check_flatten(field)?;
                if is_wrapper(ty) {
                    return Err(Error::new_spanned(
                        ty,
                        "a flattened structure cannot be in a wrapper: nothing would tell that it is null, or unknown",
                    ));
                }
                flattened.push(ty);
                let part = flattened.len();
                let fields = quote_spanned!(span=> <#ty as ::tf_provider::__private::Fields>);
                let check_names = |structure: &TokenStream| {
                    quote_spanned! {ty.span()=>
                        assert!(
                            ::tf_provider::__private::has_new_names::<#structure>(#part),
                            "a field of this structure has the same name as a previous field"
                        );
                    }
                };
                let check_type = |ty: &TokenStream| opts.check_flattened_type(ty, is_last);
                if is_generic {
                    generic_checks.extend([check_names(&quote!(Self)), check_type(&quote!(#ty))]);
                } else {
                    let structure = &input.ident;
                    let structure = parse_quote!(#structure #ty_generics);
                    checks.push(immediate_check(&input.generics, &structure, check_names));
                    checks.push(immediate_check(&input.generics, ty, check_type));
                }
                if is_last {
                    variadic = quote!(#fields::VARIADIC);
                }
                bounds.push(parse_quote!(#ty: ::tf_provider::__private::Fields));

                visit.push(quote_spanned!(span=> let __visitor = __visitor.flatten::<#ty>();));
                validate.push(quote_spanned! {span=>
                    ::tf_provider::schema::ValueLike::validate(&self.#ident, __diags, __path.clone());
                });
                for function in &opts.validate {
                    validate.push(quote!((#function)(&self.#ident, __diags, __path.clone());));
                }
                serialize.push(quote_spanned! {span=>
                    ::tf_provider::__private::SerializeFields::serialize_fields(&self.#ident, __state)?;
                });
                partial.push(quote_spanned!(span=> #var: #fields::Partial));
                start.push(quote_spanned!(span=> #var: #fields::start()));
                finish.push(quote_spanned!(span=> #ident: #fields::finish(__partial.#var)?));
                let fields = quote_spanned!(span=> <#ty as ::tf_provider::__private::DeserializeFields<'__de>>);
                decode.push(quote_spanned! {span=>
                    (#part, __index) => #fields::decode_field(&mut __partial.#var, __index, __map)?
                });
                arguments.push(quote_spanned!(span=> #ident: #fields::decode_arguments(__seq)?));
                return Ok(());
            }

            let name = opts
                .rename
                .clone()
                .unwrap_or_else(|| LitStr::new(&ident.unraw().to_string(), ident.span()));
            check_name(&name, &names)?;
            let description = description(&opts.description, &field.attrs);
            let mut value;
            let decoded;
            let schema_type = opts.attr_type.as_ref().unwrap_or(ty);
            if is_generic {
                generic_checks.push(opts.check_type(&quote!(#schema_type)));
            } else {
                checks.push(immediate_check(&input.generics, schema_type, |ty| {
                    opts.check_type(ty)
                }));
            }
            if opts.variadic {
                if !is_last {
                    return Err(Error::new(
                        field.span(),
                        "only the last field can be variadic",
                    ));
                }
                variadic = quote!(true);
            }
            if opts.block {
                opts.check_block(field)?;
                value = quote_spanned!(span=> &::tf_provider::__private::BlockRef(&self.#ident));
                decoded = quote_spanned!(span=> __map.next_value::<::tf_provider::__private::BlockOwned<#ty>>()?.0);
                bounds.push(parse_quote! {
                    #ty: ::tf_provider::schema::ValueLike<Type: ::tf_provider::__private::AsBlock>
                });
                let info = quote! {{
                    let mut __info = ::tf_provider::schema::types::BlockInfo::new(#name);
                    __info.description = #description;
                    __info
                }};
                visit.push(quote_spanned! {span=>
                    let __visitor = __visitor.block(#info, |__value| &__value.#ident);
                });
            } else {
                value = opts.serialized(ident, index);
                let mut seed = match &opts.attr_type {
                    Some(schema_type) => {
                        let nullable = opts.is_nullable();
                        // Only the trait is imported: the type of the field could have the name of the others
                        quote_spanned!(span=> {
                            use ::tf_provider::__private::NoWrapper as _;
                            ::tf_provider::__private::Wrapper::<#ty>::seed::<#schema_type, #nullable>()
                        })
                    }
                    None => quote_spanned!(span=> ::tf_provider::__private::attribute::<#ty>()),
                };
                let mut converted = TokenStream::new();
                if opts.deserialize_with.is_some() {
                    seed = quote_spanned!(span=> #seed.with::<::tf_provider::__private::Converted<Self, #ty, #index>>());
                    converted = quote!(.value);
                }
                decoded = quote_spanned!(span=> __map.next_value_seed(#seed)? #converted);
                let argument = if opts.variadic {
                    quote_spanned!(span=> ::tf_provider::__private::serde::de::DeserializeSeed::deserialize(
                        #seed,
                        ::tf_provider::__private::serde::de::value::SeqAccessDeserializer::new(__seq),
                    )? #converted)
                } else {
                    quote_spanned!(span=> ::tf_provider::__private::required(__seq.next_element_seed(#seed)?, #name)? #converted)
                };
                arguments.push(quote!(#ident: #argument));
                let constraint = opts.constraint(field)?;
                let (sensitive, deprecated, variadic) =
                    (opts.sensitive, opts.deprecated, opts.variadic);
                if opts.write_only {
                    // Terraform requires them to be null in all the states
                    value = quote!(&());
                }
                let info = quote! {{
                    let mut __info =
                        ::tf_provider::schema::types::AttributeInfo::new(#name, #constraint);
                    __info.description = #description;
                    __info.sensitive = #sensitive;
                    __info.deprecated = #deprecated;
                    __info.variadic = #variadic;
                    __info
                }};
                bounds.push(parse_quote! {
                    #schema_type: ::tf_provider::schema::AttributeLike
                });
                visit.push(match &opts.attr_type {
                    Some(ty) => {
                        let span = ty.span().resolved_at(Span::call_site());
                        quote_spanned!(span=> let __visitor = __visitor.typed::<#ty>(#info);)
                    }
                    None => quote_spanned! {span=>
                        let __visitor = __visitor.attribute(#info, |__value| &__value.#ident);
                    },
                });
            }
            for function in &opts.validate {
                validate.push(
                    quote!((#function)(&self.#ident, __diags, __path.clone().attribute(#name));),
                );
            }
            serialize.push(quote!(__state.serialize_field(#name, #value)?;));
            let position = names.len();
            partial.push(quote!(#var: ::std::option::Option<#ty>));
            start.push(quote!(#var: ::std::option::Option::None));
            finish.push(quote! {
                #ident: ::tf_provider::__private::required(__partial.#var, #name)?
            });
            decode.push(quote! {
                (0, #position) => __partial.#var = ::std::option::Option::Some(#decoded)
            });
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

    generic_checks.retain(|check| !check.is_empty());
    let terraform_type = format_ident!(
        "{}",
        if has_blocks {
            "StructWithBlocks"
        } else {
            "Struct"
        }
    );

    let version = options.version.iter();
    let deprecated = options.deprecated;
    let generics = with_bounds(&input.generics, &bounds);
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let value_like = value_like(
        &input,
        &generics,
        &options,
        quote! {
            type Type = ::tf_provider::schema::types::#terraform_type<Self>;
        },
        quote!(|| ::tf_provider::schema::Description::markdown("")),
        quote! {
            ::tf_provider::schema::types::StructType::validate_fields(self, __diags, &__path);
            #(#validate)*
        },
    );
    let struct_type = quote! {
        #[automatically_derived]
        impl #impl_generics ::tf_provider::schema::types::StructType for #ident #ty_generics #where_clause {
            #(const VERSION: i64 = #version;)*
            const DEPRECATED: bool = #deprecated;

            fn fields(__visitor: ::tf_provider::schema::types::FieldVisitor<'_, Self>) {
                #(const { #generic_checks };)*
                #(#visit)*
                let _ = __visitor;
            }
        }
    };
    // The type is public, as it can contain private types
    let fields = quote! {
        const _: () = {
            #[doc(hidden)]
            pub struct __Partial #impl_generics #where_clause {
                #(#partial,)*
            }

            #[automatically_derived]
            impl #impl_generics ::tf_provider::__private::Fields for #ident #ty_generics #where_clause {
                const PARTS: &'static [&'static [&'static str]] = &[
                    &[#(#names),*],
                    #(<#flattened as ::tf_provider::__private::Fields>::NAMES,)*
                ];
                const HAS_BLOCKS: bool = #has_blocks;
                const VARIADIC: bool = #variadic;
                type Partial = __Partial #ty_generics;

                fn start() -> Self::Partial {
                    __Partial { #(#start,)* }
                }

                fn finish<__E: ::tf_provider::__private::serde::de::Error>(
                    __partial: Self::Partial,
                ) -> ::std::result::Result<Self, __E> {
                    ::std::result::Result::Ok(Self { #(#finish,)* })
                }
            }
        };
    };

    let (ser_generics, de_generics) = serde.generics(&input.generics, &bounds);
    let serde = serde.implementations(
        &input,
        &ser_generics,
        &de_generics,
        quote! {
            let mut __state = ::tf_provider::__private::serde::Serializer::serialize_struct(
                __serializer,
                #ident_name,
                <Self as ::tf_provider::__private::Fields>::NAMES.len(),
            )?;
            ::tf_provider::__private::SerializeFields::serialize_fields(self, &mut __state)?;
            ::tf_provider::__private::serde::ser::SerializeStruct::end(__state)
        },
        quote!(::tf_provider::__private::deserialize_struct(#ident_name, __deserializer)),
    );
    let (ser_impl, _, ser_where) = ser_generics.split_for_impl();
    let (de_impl, _, de_where) = de_generics.split_for_impl();
    // The structures with blocks cannot be read from the arguments of a function
    let decode_arguments = (!has_blocks).then(|| {
        quote! {
            fn decode_arguments<__A: ::tf_provider::__private::serde::de::SeqAccess<'__de>>(
                __seq: &mut __A,
            ) -> ::std::result::Result<Self, __A::Error> {
                ::std::result::Result::Ok(Self { #(#arguments,)* })
            }
        }
    });

    Ok(quote! {
        #(#checks)*
        #struct_type
        #value_like
        #fields
        #serde

        #[automatically_derived]
        impl #ser_impl ::tf_provider::__private::SerializeFields for #ident #ty_generics #ser_where {
            fn serialize_fields<__S: ::tf_provider::__private::serde::ser::SerializeStruct>(
                &self,
                __state: &mut __S,
            ) -> ::std::result::Result<(), __S::Error> {
                #(#serialize)*
                ::std::result::Result::Ok(())
            }
        }

        #[automatically_derived]
        impl #de_impl ::tf_provider::__private::DeserializeFields<'__de> for #ident #ty_generics #de_where {
            fn decode_field<__A: ::tf_provider::__private::serde::de::MapAccess<'__de>>(
                __partial: &mut Self::Partial,
                __index: usize,
                __map: &mut __A,
            ) -> ::std::result::Result<(), __A::Error> {
                match ::tf_provider::__private::locate(
                    <Self as ::tf_provider::__private::Fields>::PARTS,
                    __index,
                ) {
                    #(#decode,)*
                    _ => {}
                }
                ::std::result::Result::Ok(())
            }

            #decode_arguments
        }
    })
}

/// Structure whose fields have no names: a tuple, or a transparent wrapper if there is only one field, like with serde
fn expand_tuple(
    input: &DeriveInput,
    options: StructOptions,
    fields: &Punctuated<Field, Token![,]>,
) -> Result<TokenStream> {
    let ident = &input.ident;
    if fields.is_empty() || fields.len() > MAX_TUPLE {
        return Err(Error::new(
            ident.span(),
            format!("a tuple structure must have between 1 and {MAX_TUPLE} fields"),
        ));
    }
    if options.version.is_some() || options.deprecated {
        return Err(Error::new(
            ident.span(),
            "a tuple structure only supports the options `description`, and `validate`",
        ));
    }
    let is_tuple = fields.len() > 1;
    let types: Vec<_> = fields.iter().map(|field| &field.ty).collect();
    let mut serde = Serde::default();
    let mut serialized = Vec::new();
    let mut decoded_types = Vec::new();
    let mut decoded = Vec::new();
    let mut validate = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let opts = FieldOptions::parse(field)?;
        opts.check_member(field)?;
        let member = Index::from(index);
        let path = if is_tuple {
            quote!(__path.clone().index(#member))
        } else {
            quote!(__path.clone())
        };
        for function in &opts.validate {
            validate.push(quote!((#function)(&self.#member, __diags, #path);));
        }
        let ty = &field.ty;
        serde.add_field(index, ty, &opts);
        serialized.push(opts.serialized(&member, index));
        let var = format_ident!("__field{index}");
        if opts.deserialize_with.is_some() {
            decoded_types.push(quote!(::tf_provider::__private::Converted<Self, #ty, #index>));
            decoded.push(quote!(#var.value));
        } else {
            decoded_types.push(quote!(#ty));
            decoded.push(quote!(#var));
        }
    }

    // The structure is the same as its content
    let content = |items: Vec<TokenStream>| {
        if is_tuple {
            quote!((#(#items,)*))
        } else {
            quote!(#(#items)*)
        }
    };
    let members = (0..fields.len()).map(Index::from);
    let vars: Vec<_> = (0..fields.len())
        .map(|i| format_ident!("__field{i}"))
        .collect();
    let value = content(members.map(|member| quote!(&self.#member)).collect());
    let pattern = content(vars.iter().map(|var| quote!(#var)).collect());
    let serialized = content(serialized);
    let decoded_type = content(decoded_types);
    let ty = content(types.iter().map(|ty| quote!(#ty)).collect());
    let like = quote!(<#ty as ::tf_provider::schema::ValueLike>);

    let bound = if is_tuple {
        quote!(AttributeLike)
    } else {
        quote!(ValueLike)
    };
    let bounds: Vec<WherePredicate> = types
        .iter()
        .map(|ty| parse_quote!(#ty: ::tf_provider::schema::#bound))
        .collect();
    let value_like = value_like(
        input,
        &with_bounds(&input.generics, &bounds),
        &options,
        quote! {
            type Type = #like::Type;
            const NULLABLE: bool = #like::NULLABLE;
            const UNKNOWN: bool = #like::UNKNOWN;

            fn decode_element<
                '__de,
                __S: ::tf_provider::__private::serde::de::DeserializeSeed<'__de>,
                __D: ::tf_provider::__private::serde::Deserializer<'__de>,
            >(
                __index: usize,
                __seed: __S,
                __deserializer: __D,
            ) -> ::std::result::Result<__S::Value, __D::Error> {
                #like::decode_element(__index, __seed, __deserializer)
            }

            fn residual(&self) -> ::std::option::Option<
                ::tf_provider::value::Value<::std::convert::Infallible>
            > {
                ::tf_provider::schema::ValueLike::residual(&#value)
            }
        },
        quote!(#like::description),
        quote! {
            ::tf_provider::schema::ValueLike::validate(&#value, __diags, __path.clone());
            #(#validate)*
        },
    );
    let (ser_generics, de_generics) = serde.generics(&input.generics, &[]);
    let serde = serde.implementations(
        input,
        &ser_generics,
        &de_generics,
        quote!(::tf_provider::__private::serde::Serialize::serialize(&#serialized, __serializer)),
        quote! {
            let #pattern =
                <#decoded_type as ::tf_provider::__private::serde::Deserialize>::deserialize(__deserializer)?;
            ::std::result::Result::Ok(Self(#(#decoded),*))
        },
    );

    Ok(quote! {
        #value_like
        #serde
    })
}

/// Implementation of `ValueLike`
fn value_like(
    input: &DeriveInput,
    generics: &Generics,
    options: &StructOptions,
    // Everything that depends on the Terraform type
    ty: TokenStream,
    default_description: TokenStream,
    validate: TokenStream,
) -> TokenStream {
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    let description = description(&options.description, &input.attrs);
    let validate_struct = &options.validate;
    quote! {
        #[automatically_derived]
        impl #impl_generics ::tf_provider::schema::ValueLike for #ident #ty_generics #where_clause {
            #ty

            fn description() -> ::tf_provider::schema::Description {
                ::tf_provider::__private::describe(#description, #default_description)
            }

            fn validate(
                &self,
                __diags: &mut ::tf_provider::Diagnostics,
                __path: ::tf_provider::AttributePath,
            ) {
                #validate
                #((#validate_struct)(self, __diags, __path.clone());)*
            }
        }
    }
}

/// What the fields require for the implementations of `Serialize`, and `Deserialize`
#[derive(Default)]
struct Serde {
    serialize_bounds: Vec<WherePredicate>,
    deserialize_bounds: Vec<WherePredicate>,
    /// Lifetimes that borrow from the input
    borrowed: Vec<String>,
    serialize_with: Vec<Conversion>,
    deserialize_with: Vec<Conversion>,
}

/// Index and type of a field, and function that converts it
type Conversion = (usize, Type, ExprPath);

impl Serde {
    fn add_field(&mut self, index: usize, ty: &Type, opts: &FieldOptions) {
        // The bounds of a field can be stronger than the ones of the parameters: `Dynamic<T>`
        match &opts.serialize_with {
            Some(function) => self
                .serialize_with
                .push((index, ty.clone(), function.clone())),
            None if opts.flatten => self
                .serialize_bounds
                .push(parse_quote!(#ty: ::tf_provider::__private::SerializeFields)),
            None => self
                .serialize_bounds
                .push(parse_quote!(#ty: ::tf_provider::__private::serde::Serialize)),
        }
        match &opts.deserialize_with {
            Some(function) => self
                .deserialize_with
                .push((index, ty.clone(), function.clone())),
            None if opts.flatten => self
                .deserialize_bounds
                .push(parse_quote!(#ty: ::tf_provider::__private::DeserializeFields<'__de>)),
            None => self
                .deserialize_bounds
                .push(parse_quote!(#ty: ::tf_provider::__private::serde::Deserialize<'__de>)),
        }
        find_lifetimes(quote!(#ty), opts.borrow, &mut self.borrowed);
    }

    /// Generics of the implementations of `Serialize`, and `Deserialize`
    fn generics(&self, generics: &Generics, bounds: &[WherePredicate]) -> (Generics, Generics) {
        let ser_generics = with_bounds(generics, &[bounds, &self.serialize_bounds].concat());
        let mut de_generics = with_bounds(generics, &[bounds, &self.deserialize_bounds].concat());
        let mut de = LifetimeParam::new(Lifetime::new("'__de", Span::call_site()));
        let lifetimes = generics.lifetimes().map(|def| def.lifetime.clone());
        de.bounds.extend(
            lifetimes.filter(|lifetime| self.borrowed.contains(&lifetime.ident.to_string())),
        );
        de_generics.params.insert(0, GenericParam::Lifetime(de));
        (ser_generics, de_generics)
    }

    /// Implementations from the content of their method
    fn implementations(
        &self,
        input: &DeriveInput,
        ser_generics: &Generics,
        de_generics: &Generics,
        serialize: TokenStream,
        deserialize: TokenStream,
    ) -> TokenStream {
        let ident = &input.ident;
        let (_, ty_generics, _) = input.generics.split_for_impl();
        let (ser_impl, _, ser_where) = ser_generics.split_for_impl();
        let (de_impl, _, de_where) = de_generics.split_for_impl();

        let serialize_with = self.serialize_with.iter().map(|(index, ty, function)| {
            quote! {
                #[automatically_derived]
                impl #ser_impl ::tf_provider::__private::SerializeWith<#ty, #index> for #ident #ty_generics #ser_where {
                    fn serialize_with<__S: ::tf_provider::__private::serde::Serializer>(
                        __value: &#ty,
                        __serializer: __S,
                    ) -> ::std::result::Result<__S::Ok, __S::Error> {
                        #function(__value, __serializer)
                    }
                }
            }
        });
        let deserialize_with = self.deserialize_with.iter().map(|(index, ty, function)| {
            quote! {
                #[automatically_derived]
                impl #de_impl ::tf_provider::__private::DeserializeWith<'__de, #ty, #index> for #ident #ty_generics #de_where {
                    fn deserialize_with<__D: ::tf_provider::__private::serde::Deserializer<'__de>>(
                        __deserializer: __D,
                    ) -> ::std::result::Result<#ty, __D::Error> {
                        #function(__deserializer)
                    }
                }
            }
        });
        quote! {
            #[automatically_derived]
            impl #ser_impl ::tf_provider::__private::serde::Serialize for #ident #ty_generics #ser_where {
                fn serialize<__S: ::tf_provider::__private::serde::Serializer>(
                    &self,
                    __serializer: __S,
                ) -> ::std::result::Result<__S::Ok, __S::Error> {
                    #serialize
                }
            }

            #[automatically_derived]
            impl #de_impl ::tf_provider::__private::serde::Deserialize<'__de> for #ident #ty_generics #de_where {
                fn deserialize<__D: ::tf_provider::__private::serde::Deserializer<'__de>>(
                    __deserializer: __D,
                ) -> ::std::result::Result<Self, __D::Error> {
                    #deserialize
                }
            }

            #(#serialize_with)*
            #(#deserialize_with)*
        }
    }
}

/// Check a type as soon as the structure is defined, the lifetimes being replaced by `'static`
///
/// `cargo check` only evaluates the constants that are outside of any generic item.
fn immediate_check(
    generics: &Generics,
    ty: &Type,
    check: impl FnOnce(&TokenStream) -> TokenStream,
) -> TokenStream {
    let lifetimes: Vec<_> = generics.lifetimes().map(|def| &def.lifetime).collect();
    let statics = lifetimes.iter().map(|_| quote!('static));
    let check = check(&quote_spanned!(ty.span()=> __Field<#(#statics),*>));
    if check.is_empty() {
        return check;
    }
    quote! {
        const _: () = {
            type __Field<#(#lifetimes),*> = #ty;
            #check
        };
    }
}

fn is_generic(generics: &Generics) -> bool {
    generics.type_params().next().is_some() || generics.const_params().next().is_some()
}

/// Is the type a wrapper of the library, or an `Option`
///
/// The error of the compiler would not be as clear. The types that are renamed are also refused, but by the compiler.
fn is_wrapper(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    path.path.segments.last().is_some_and(|last| {
        let wrappers = ["Option", "Value", "MaybeUnknown"];
        !last.arguments.is_empty() && wrappers.iter().any(|name| last.ident == name)
    })
}

/// The compiler can check the fields of the structures that are not generic, without any bound
fn with_bounds(generics: &Generics, bounds: &[WherePredicate]) -> Generics {
    let mut generics = generics.clone();
    if is_generic(&generics) {
        let predicates = &mut generics.make_where_clause().predicates;
        predicates.extend(bounds.iter().cloned());
    }
    generics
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
