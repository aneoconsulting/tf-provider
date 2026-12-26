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
    Attribute, Data, DeriveInput, Error, Expr, ExprLit, Field, Fields, GenericParam, Generics,
    Index, Lifetime, LifetimeParam, Lit, LitInt, LitStr, Result, Token, Type, WherePredicate,
    ext::IdentExt, parse_macro_input, parse_quote, punctuated::Punctuated, spanned::Spanned,
};

/// Derive the schema, and the serialization, from a structure
///
/// See the documentation of `tf_provider::schema::ValueLike`.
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

    /// Check that the type `ty` of the field is supported, and that it can hold all the values that Terraform can send
    fn check_type(&self, ty: &TokenStream) -> Option<TokenStream> {
        if self.attr_type.is_some() {
            return None;
        }
        let check = if self.block {
            quote!(check_block)
        } else {
            quote!(check_attribute)
        };
        let values = self.check_values(ty);
        Some(quote_spanned! {ty.span()=>
            ::tf_provider::__private::#check::<#ty>();
            #values
        })
    }

    /// Check that the type `ty` of the field can hold all the values that Terraform can send
    fn check_values(&self, ty: &TokenStream) -> Option<TokenStream> {
        let (condition, message) = if self.block {
            (
                quote!(::tf_provider::__private::accepts_blocks::<#ty>()),
                "the blocks can be unknown: wrap the type in a `Value`",
            )
        } else if self.required || self.attr_type.is_some() {
            return None;
        } else if self.optional || self.computed {
            (
                quote!(<#ty as ::tf_provider::schema::ValueLike>::NULLABLE),
                "an optional or computed attribute can be null: wrap the type in a `Value`",
            )
        } else {
            (
                quote!(::tf_provider::__private::accepts_unknown::<#ty>()),
                "the attribute and its elements can be unknown: wrap them in a `Value` or a `Required`, or specify the constraint",
            )
        };
        Some(quote_spanned!(ty.span()=> assert!(#condition, #message);))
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
        if self.is_attribute() || self.block || self.rename.is_some() || self.description.is_some()
        {
            return Err(Error::new(
                field.span(),
                "a field without a name only supports the options `borrow`, and `validate`",
            ));
        }
        Ok(())
    }

    fn check_block(&self, field: &Field) -> Result<()> {
        if self.is_attribute() {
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

/// Tuple of the fields, that are grouped if there are too many of them
fn field_list(
    mut fields: Vec<TokenStream>,
    group: impl Fn(TokenStream) -> TokenStream,
) -> TokenStream {
    while fields.len() > MAX_TUPLE {
        fields = fields
            .chunks(MAX_TUPLE)
            .map(|fields| group(quote!((#(#fields,)*))))
            .collect();
    }
    quote!((#(#fields,)*))
}

/// Attributes, or blocks, of the structure
#[derive(Default)]
struct FieldLists {
    types: Vec<TokenStream>,
    refs: Vec<TokenStream>,
    infos: Vec<TokenStream>,
}

impl FieldLists {
    /// Type, references, and information
    fn into_tokens(self) -> (TokenStream, TokenStream, TokenStream) {
        let infos = self.infos;
        (
            field_list(
                self.types,
                |fields| quote!(::tf_provider::schema::shape::Group<#fields>),
            ),
            field_list(self.refs, |fields| fields),
            quote!(&[#(#infos),*]),
        )
    }
}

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

    let mut names: Vec<LitStr> = Vec::new();
    let mut idents = Vec::new();
    let mut attributes = FieldLists::default();
    let mut blocks = FieldLists::default();
    let mut serialize = Vec::new();
    let mut decode = Vec::new();
    let mut borrowed = Vec::new();
    let mut errors: Option<Error> = None;
    let is_generic = is_generic(&input.generics);
    let mut checks = Vec::new();
    let mut generic_checks = Vec::new();
    let mut validate = Vec::new();
    let mut value_bounds: Vec<WherePredicate> = Vec::new();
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
            // The errors are attached to the field
            let span = ty.span();
            if is_generic {
                generic_checks.extend(opts.check_values(&quote!(#ty)));
            } else {
                checks.extend(immediate_check(&input.generics, ty, |ty| {
                    opts.check_type(ty)
                }));
            }
            if opts.block {
                opts.check_block(field)?;
                value = quote_spanned!(span=> &::tf_provider::__private::BlockRef(&self.#ident));
                decoded = quote_spanned!(span=> map.next_value::<::tf_provider::__private::BlockOwned<#ty>>()?.0);
                let bound: WherePredicate = parse_quote! {
                    #ty: ::tf_provider::schema::ValueLike<Shape: ::tf_provider::__private::BlockShape>
                };
                value_bounds.push(bound.clone());
                block_bounds.push(bound);
                blocks.types.push(quote!(#ty));
                blocks.refs.push(quote!(&self.#ident));
                blocks.infos.push(quote! {
                    ::tf_provider::schema::shape::BlockInfo {
                        name: #name,
                        description: #description,
                    }
                });
            } else {
                let constraint = opts.constraint(field)?;
                let attribute_type = match &opts.attr_type {
                    Some(attr_type) => {
                        attributes
                            .types
                            .push(quote!(::tf_provider::schema::shape::Typed<#ty>));
                        quote!(::std::option::Option::Some(|| #attr_type))
                    }
                    None => {
                        value_bounds.push(parse_quote! {
                            #ty: ::tf_provider::schema::AttributeLike
                        });
                        attributes.types.push(quote!(#ty));
                        quote!(::std::option::Option::None)
                    }
                };
                let (sensitive, deprecated) = (opts.sensitive, opts.deprecated);
                if opts.write_only {
                    // Terraform requires them to be null in all the states
                    value = quote!(&());
                }
                attributes.refs.push(quote!(&self.#ident));
                attributes.infos.push(quote! {
                    ::tf_provider::schema::shape::AttributeInfo {
                        name: #name,
                        constraint: #constraint,
                        description: #description,
                        sensitive: #sensitive,
                        deprecated: #deprecated,
                        attribute_type: #attribute_type,
                    }
                });
            }
            for function in &opts.validate {
                validate
                    .push(quote!((#function)(&self.#ident, diags, path.clone().attribute(#name));));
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
    let version = options.version.iter();
    let deprecated = options.deprecated;

    let value_generics = with_bounds(&input.generics, &value_bounds);
    let (impl_generics, ty_generics, value_where) = value_generics.split_for_impl();
    let (attribute_types, attribute_refs, attribute_infos) = attributes.into_tokens();
    let (block_types, block_refs, block_infos) = blocks.into_tokens();
    let value_like = value_like(
        &input,
        &value_generics,
        &options,
        quote! {
            type Shape = ::tf_provider::schema::shape::Struct<Self>;
        },
        quote!(|| ::tf_provider::schema::Description::markdown("")),
        quote!(::tf_provider::schema::shape::StructType::validate_fields(self, diags, &path); #(#validate)*),
    );
    let struct_type = quote! {

        #[automatically_derived]
        impl #impl_generics ::tf_provider::schema::shape::StructType for #ident #ty_generics #value_where {
            type Attributes = #attribute_types;
            type Blocks = #block_types;

            #(const VERSION: i64 = #version;)*
            const DEPRECATED: bool = #deprecated;
            const ATTRIBUTES: &'static [::tf_provider::schema::shape::AttributeInfo] = {
                #(#generic_checks)*
                #attribute_infos
            };
            const BLOCKS: &'static [::tf_provider::schema::shape::BlockInfo] = #block_infos;

            #[allow(clippy::unused_unit)]
            fn attributes(&self) -> ::tf_provider::schema::shape::Refs<'_, Self::Attributes> {
                #attribute_refs
            }
            #[allow(clippy::unused_unit)]
            fn blocks(&self) -> ::tf_provider::schema::shape::Refs<'_, Self::Blocks> {
                #block_refs
            }
        }
    };

    // The encoding of a block depends on its type
    let count = names.len();
    let indices = 0..count;
    let vars: Vec<_> = (0..count)
        .map(|i| format_ident!("field{i}", span = Span::mixed_site()))
        .collect();

    let serialize = quote! {
                #[allow(unused_imports)]
                use ::tf_provider::__private::serde::ser::SerializeStruct as _;
                #[allow(unused_mut)]
                let mut state = serializer.serialize_struct(#ident_name, #count)?;
                #(#serialize)*
                state.end()
    };
    let deserialize = |generics: &Generics| {
        let (de_impl, _, de_where) = generics.split_for_impl();
        quote! {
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
    };
    let serde = serde_impls(&input, &block_bounds, &borrowed, serialize, deserialize);

    Ok(quote! {
        #(#checks)*
        #struct_type
        #value_like
        #serde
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
    let mut borrowed = Vec::new();
    let mut validate = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let opts = FieldOptions::parse(field)?;
        opts.check_member(field)?;
        let member = Index::from(index);
        let path = if is_tuple {
            quote!(path.clone().index(#member))
        } else {
            quote!(path.clone())
        };
        for function in &opts.validate {
            validate.push(quote!((#function)(&self.#member, diags, #path);));
        }
        let ty = &field.ty;
        find_lifetimes(quote!(#ty), opts.borrow, &mut borrowed);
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
        .map(|i| format_ident!("field{i}"))
        .collect();
    let value = content(members.map(|member| quote!(&self.#member)).collect());
    let pattern = content(vars.iter().map(|var| quote!(#var)).collect());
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
            type Shape = #like::Shape;
            const NULLABLE: bool = #like::NULLABLE;
            const UNKNOWN: bool = #like::UNKNOWN;

            fn residual(&self) -> ::std::option::Option<
                ::tf_provider::value::Value<::std::convert::Infallible>
            > {
                ::tf_provider::schema::ValueLike::residual(&#value)
            }
        },
        quote!(#like::description),
        quote! {
            ::tf_provider::schema::ValueLike::validate(&#value, diags, path.clone());
            #(#validate)*
        },
    );
    let serde = serde_impls(
        input,
        &[],
        &borrowed,
        quote!(::tf_provider::__private::serde::Serialize::serialize(&#value, serializer)),
        |_| {
            quote! {
                let #pattern =
                    <#ty as ::tf_provider::__private::serde::Deserialize>::deserialize(deserializer)?;
                ::std::result::Result::Ok(Self(#(#vars),*))
            }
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
    // Everything that depends on the shape
    shape: TokenStream,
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
            #shape

            fn description() -> ::tf_provider::schema::Description {
                ::tf_provider::__private::describe(#description, #default_description)
            }

            fn validate(
                &self,
                diags: &mut ::tf_provider::Diagnostics,
                path: ::tf_provider::AttributePath,
            ) {
                #validate
                #((#validate_struct)(self, diags, path.clone());)*
            }
        }
    }
}

/// Implementations of `Serialize`, and `Deserialize`, from the content of their method
fn serde_impls(
    input: &DeriveInput,
    bounds: &[WherePredicate],
    borrowed: &[String],
    serialize: TokenStream,
    deserialize: impl FnOnce(&Generics) -> TokenStream,
) -> TokenStream {
    let ident = &input.ident;
    let (ser_generics, de_generics) = serde_generics(&input.generics, bounds, borrowed);
    let deserialize = deserialize(&de_generics);
    let (_, ty_generics, _) = input.generics.split_for_impl();
    let (ser_impl, _, ser_where) = ser_generics.split_for_impl();
    let (de_impl, _, de_where) = de_generics.split_for_impl();
    quote! {
        #[automatically_derived]
        impl #ser_impl ::tf_provider::__private::serde::Serialize for #ident #ty_generics #ser_where {
            fn serialize<__S: ::tf_provider::__private::serde::Serializer>(
                &self,
                serializer: __S,
            ) -> ::std::result::Result<__S::Ok, __S::Error> {
                #serialize
            }
        }

        #[automatically_derived]
        impl #de_impl ::tf_provider::__private::serde::Deserialize<'__de> for #ident #ty_generics #de_where {
            fn deserialize<__D: ::tf_provider::__private::serde::Deserializer<'__de>>(
                deserializer: __D,
            ) -> ::std::result::Result<Self, __D::Error> {
                #deserialize
            }
        }
    }
}

/// Check a type as soon as the structure is defined, the lifetimes being replaced by `'static`
///
/// `cargo check` only evaluates the constants that are outside of any generic item.
fn immediate_check(
    generics: &Generics,
    ty: &Type,
    check: impl FnOnce(&TokenStream) -> Option<TokenStream>,
) -> Option<TokenStream> {
    let lifetimes: Vec<_> = generics.lifetimes().map(|def| &def.lifetime).collect();
    let statics = lifetimes.iter().map(|_| quote!('static));
    let check = check(&quote_spanned!(ty.span()=> __Field<#(#statics),*>))?;
    Some(quote! {
        const _: () = {
            type __Field<#(#lifetimes),*> = #ty;
            #check
        };
    })
}

fn is_generic(generics: &Generics) -> bool {
    generics.type_params().next().is_some() || generics.const_params().next().is_some()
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

/// Generics of the implementations of `Serialize`, and `Deserialize`
fn serde_generics(
    generics: &Generics,
    bounds: &[WherePredicate],
    borrowed: &[String],
) -> (Generics, Generics) {
    let mut ser_generics = with_bounds(generics, bounds);
    let mut de_generics = ser_generics.clone();
    let mut de = LifetimeParam::new(Lifetime::new("'__de", Span::call_site()));
    de.bounds.extend(
        generics
            .lifetimes()
            .map(|def| def.lifetime.clone())
            .filter(|lifetime| borrowed.contains(&lifetime.ident.to_string())),
    );
    for param in generics.type_params() {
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
    (ser_generics, de_generics)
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
