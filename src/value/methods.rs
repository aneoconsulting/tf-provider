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

//! Methods that have the same meaning for [`Value`] and [`MaybeUnknown`]
//!
//! The documentation comes mostly from the one of [`Option`].

use std::{
    fmt::{self, Debug},
    mem,
    ops::{Deref, DerefMut},
};

use super::{IntoIter, Iter, IterMut, MaybeUnknown, Value};

/// Implement the methods for a type, given its variants that have no content, with their article
///
/// The name of the type cannot be replaced inside a comment: the lines that contain it use `concat!`.
macro_rules! common_methods {
    ($Type:ident: $($article:ident $Absent:ident),+) => {
        common_methods! { @impl $Type stringify!($Type); $($article $Absent),+ }
    };
    (@impl $Type:ident $name:expr; $($article:ident $Absent:ident),+) => {
        impl<T> $Type<T> {
            /////////////////////////////////////////////////////////////////////////
            // Querying the contained values
            /////////////////////////////////////////////////////////////////////////

            /// Check if the value is known and present
            #[inline]
            pub const fn is_value(&self) -> bool {
                matches!(self, Self::Value(_))
            }

            /// Check if the value is unknown
            #[inline]
            pub const fn is_unknown(&self) -> bool {
                matches!(self, Self::Unknown)
            }

            /////////////////////////////////////////////////////////////////////////
            // Adapter for working with references
            /////////////////////////////////////////////////////////////////////////

            #[doc = concat!("Converts from `&", $name, "<T>` to `", $name, "<&T>`")]
            ///
            /// # Examples
            ///
            /// Calculates the length of a [`String`] without moving it.
            /// The [`map`] method takes the `self` argument by value,
            /// consuming the original, so this technique uses `as_ref` to first take
            /// a reference to the value inside the original.
            ///
            /// [`map`]: Self::map
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let text = ", $name, "::Value(\"Hello, world!\".to_string());")]
            /// // First, get a reference to the content with `as_ref`,
            /// // then consume *that* with `map`, leaving `text` on the stack.
            /// let text_length = text.as_ref().map(|s| s.len());
            #[doc = concat!("assert_eq!(text_length, ", $name, "::Value(13));")]
            /// println!("still can print text: {text:?}");
            /// ```
            #[inline]
            pub const fn as_ref(&self) -> $Type<&T> {
                match self {
                    Self::Value(x) => $Type::Value(x),
                    $(Self::$Absent => $Type::$Absent,)+
                }
            }

            #[doc = concat!("Converts from `&mut ", $name, "<T>` to `", $name, "<&mut T>`")]
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let mut x = ", $name, "::Value(2);")]
            /// match x.as_mut() {
            #[doc = concat!("    ", $name, "::Value(v) => *v = 42,")]
            ///     _ => {},
            /// }
            #[doc = concat!("assert_eq!(x, ", $name, "::Value(42));")]
            /// ```
            #[inline]
            pub fn as_mut(&mut self) -> $Type<&mut T> {
                match self {
                    Self::Value(x) => $Type::Value(x),
                    $(Self::$Absent => $Type::$Absent,)+
                }
            }

            /////////////////////////////////////////////////////////////////////////
            // Getting to contained values
            /////////////////////////////////////////////////////////////////////////

            /// Returns the content of [`Value`](Self::Value), consuming the `self` value.
            ///
            /// # Panics
            ///
            /// Panics if there is no content, with a custom panic message provided by `msg`.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"value\");")]
            /// assert_eq!(x.expect("message"), "value");
            /// ```
            $(
            ///
            /// ```should_panic
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            /// x.expect("message"); // panics with `message`
            /// ```
            )+
            #[inline]
            pub fn expect(self, msg: &str) -> T {
                match self {
                    Self::Value(x) => x,
                    $(Self::$Absent => panic!("{msg} ({})", stringify!($Absent)),)+
                }
            }

            /// Returns the content of [`Value`](Self::Value), consuming the `self` value.
            ///
            /// Because this function may panic, its use is generally discouraged.
            /// Instead, prefer to use pattern matching and handle the other cases explicitly,
            /// or call [`unwrap_or`], [`unwrap_or_else`], or [`unwrap_or_default`].
            ///
            /// [`unwrap_or`]: Self::unwrap_or
            /// [`unwrap_or_else`]: Self::unwrap_or_else
            /// [`unwrap_or_default`]: Self::unwrap_or_default
            ///
            /// # Panics
            ///
            /// Panics if there is no content.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"value\");")]
            /// assert_eq!(x.unwrap(), "value");
            /// ```
            $(
            ///
            /// ```should_panic
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.unwrap(), "value"); // panics
            /// ```
            )+
            #[inline]
            pub fn unwrap(self) -> T {
                match self {
                    Self::Value(x) => x,
                    $(Self::$Absent => panic!(concat!(
                        "called `", $name, "::unwrap()` on ", stringify!($article), " `", stringify!($Absent), "` value"
                    )),)+
                }
            }

            /// Returns the content of [`Value`](Self::Value), or a provided default.
            ///
            /// Arguments passed to `unwrap_or` are eagerly evaluated; if you are passing
            /// the result of a function call, it is recommended to use [`unwrap_or_else`],
            /// which is lazily evaluated.
            ///
            /// [`unwrap_or_else`]: Self::unwrap_or_else
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("assert_eq!(", $name, "::Value(\"car\").unwrap_or(\"bike\"), \"car\");")]
            $(#[doc = concat!("assert_eq!(", $name, "::", stringify!($Absent), ".unwrap_or(\"bike\"), \"bike\");")])+
            /// ```
            #[inline]
            pub fn unwrap_or(self, default: T) -> T {
                self.as_option().unwrap_or(default)
            }

            /// Returns the content of [`Value`](Self::Value), or computes it from a closure.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            /// let k = 10;
            #[doc = concat!("assert_eq!(", $name, "::Value(4).unwrap_or_else(|| 2 * k), 4);")]
            $(#[doc = concat!("assert_eq!(", $name, "::", stringify!($Absent), ".unwrap_or_else(|| 2 * k), 20);")])+
            /// ```
            #[inline]
            pub fn unwrap_or_else<F>(self, f: F) -> T
            where
                F: FnOnce() -> T,
            {
                self.as_option().unwrap_or_else(f)
            }

            /// Returns the content of [`Value`](Self::Value), or a default.
            ///
            /// Consumes the `self` argument then, if it is a [`Value`](Self::Value), returns its content,
            /// otherwise returns the [default value] for that type.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("assert_eq!(", $name, "::Value(12).unwrap_or_default(), 12);")]
            $(#[doc = concat!("assert_eq!(", $name, "::<u32>::", stringify!($Absent), ".unwrap_or_default(), 0);")])+
            /// ```
            ///
            /// [default value]: Default::default
            #[inline]
            pub fn unwrap_or_default(self) -> T
            where
                T: Default,
            {
                self.as_option().unwrap_or_default()
            }

            /////////////////////////////////////////////////////////////////////////
            // Transforming contained values
            /////////////////////////////////////////////////////////////////////////

            #[doc = concat!("Maps a `", $name, "<T>` to `", $name, "<U>` by applying a function")]
            /// to the content of [`Value`](Self::Value). The other variants are not changed.
            ///
            /// # Examples
            ///
            /// Calculates the length of a [`String`], consuming the original:
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(String::from(\"Hello, World!\"));")]
            /// // `map` takes self *by value*, consuming `x`
            #[doc = concat!("assert_eq!(x.map(|s| s.len()), ", $name, "::Value(13));")]
            $(
            ///
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            #[doc = concat!("assert_eq!(x.map(|s| s.len()), ", $name, "::", stringify!($Absent), ");")]
            )+
            /// ```
            #[inline]
            pub fn map<U, F>(self, f: F) -> $Type<U>
            where
                F: FnOnce(T) -> U,
            {
                match self {
                    Self::Value(x) => $Type::Value(f(x)),
                    $(Self::$Absent => $Type::$Absent,)+
                }
            }

            /// Calls a function with a reference to the content of [`Value`](Self::Value).
            ///
            /// Returns the original value.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(2);")]
            /// // prints "got: 2"
            /// x.inspect(|x| println!("got: {x}"));
            $(
            ///
            #[doc = concat!("let x: ", $name, "<i32> = ", $name, "::", stringify!($Absent), ";")]
            /// // Does not print anything
            /// x.inspect(|x| println!("got: {x}"));
            )+
            /// ```
            #[inline]
            pub fn inspect<F>(self, f: F) -> Self
            where
                F: FnOnce(&T),
            {
                if let Self::Value(x) = &self {
                    f(x);
                }
                self
            }

            /// Returns the provided default result (if there is no content),
            /// or applies a function to the content of [`Value`](Self::Value).
            ///
            /// Arguments passed to `map_or` are eagerly evaluated; if you are passing
            /// the result of a function call, it is recommended to use [`map_or_else`],
            /// which is lazily evaluated.
            ///
            /// [`map_or_else`]: Self::map_or_else
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"foo\");")]
            /// assert_eq!(x.map_or(42, |v| v.len()), 3);
            $(
            ///
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.map_or(42, |v| v.len()), 42);
            )+
            /// ```
            #[inline]
            pub fn map_or<U, F>(self, default: U, f: F) -> U
            where
                F: FnOnce(T) -> U,
            {
                self.as_option().map_or(default, f)
            }

            /// Computes a default function result (if there is no content), or
            /// applies a different function to the content of [`Value`](Self::Value).
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            /// let k = 21;
            ///
            #[doc = concat!("let x = ", $name, "::Value(\"foo\");")]
            /// assert_eq!(x.map_or_else(|| 2 * k, |v| v.len()), 3);
            $(
            ///
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.map_or_else(|| 2 * k, |v| v.len()), 42);
            )+
            /// ```
            #[inline]
            pub fn map_or_else<U, D, F>(self, default: D, f: F) -> U
            where
                F: FnOnce(T) -> U,
                D: FnOnce() -> U,
            {
                self.as_option().map_or_else(default, f)
            }

            #[doc = concat!("Transforms the `", $name, "<T>` into a [`Result<T, E>`], mapping")]
            /// [`Value(v)`](Self::Value) to [`Ok(v)`], and the other variants to [`Err(err)`].
            ///
            /// Arguments passed to `ok_or` are eagerly evaluated; if you are passing the
            /// result of a function call, it is recommended to use [`ok_or_else`], which is
            /// lazily evaluated.
            ///
            /// [`Ok(v)`]: Ok
            /// [`Err(err)`]: Err
            /// [`ok_or_else`]: Self::ok_or_else
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"foo\");")]
            /// assert_eq!(x.ok_or(0), Ok("foo"));
            $(
            ///
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.ok_or(0), Err(0));
            )+
            /// ```
            #[inline]
            pub fn ok_or<E>(self, err: E) -> Result<T, E> {
                self.as_option().ok_or(err)
            }

            #[doc = concat!("Transforms the `", $name, "<T>` into a [`Result<T, E>`], mapping")]
            /// [`Value(v)`](Self::Value) to [`Ok(v)`], and the other variants to [`Err(err())`].
            ///
            /// [`Ok(v)`]: Ok
            /// [`Err(err())`]: Err
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"foo\");")]
            /// assert_eq!(x.ok_or_else(|| 0), Ok("foo"));
            $(
            ///
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.ok_or_else(|| 0), Err(0));
            )+
            /// ```
            #[inline]
            pub fn ok_or_else<E, F>(self, err: F) -> Result<T, E>
            where
                F: FnOnce() -> E,
            {
                self.as_option().ok_or_else(err)
            }

            #[doc = concat!("Converts from `&", $name, "<T>` to `", $name, "<&T::Target>`.")]
            ///
            /// Leaves the original value in-place, creating a new one with a reference
            /// to the original one, additionally coercing the contents via [`Deref`].
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"hey\".to_owned());")]
            #[doc = concat!("assert_eq!(x.as_deref(), ", $name, "::Value(\"hey\"));")]
            $(
            ///
            #[doc = concat!("let x: ", $name, "<String> = ", $name, "::", stringify!($Absent), ";")]
            #[doc = concat!("assert_eq!(x.as_deref(), ", $name, "::", stringify!($Absent), ");")]
            )+
            /// ```
            #[inline]
            pub fn as_deref(&self) -> $Type<&T::Target>
            where
                T: Deref,
            {
                self.as_ref().map(T::deref)
            }

            #[doc = concat!("Converts from `&mut ", $name, "<T>` to `", $name, "<&mut T::Target>`.")]
            ///
            /// Leaves the original value in-place, creating a new one containing a mutable reference to
            /// the inner type's [`Deref::Target`] type.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let mut x = ", $name, "::Value(\"hey\".to_owned());")]
            /// assert_eq!(x.as_deref_mut().map(|x| {
            ///     x.make_ascii_uppercase();
            ///     x
            #[doc = concat!("}), ", $name, "::Value(\"HEY\".to_owned().as_mut_str()));")]
            $(
            ///
            #[doc = concat!("let mut x: ", $name, "<String> = ", $name, "::", stringify!($Absent), ";")]
            #[doc = concat!("assert_eq!(x.as_deref_mut(), ", $name, "::", stringify!($Absent), ");")]
            )+
            /// ```
            #[inline]
            pub fn as_deref_mut(&mut self) -> $Type<&mut T::Target>
            where
                T: DerefMut,
            {
                self.as_mut().map(T::deref_mut)
            }

            #[doc = concat!("Transforms the `", $name, "<T>` into an [`Option<T>`], mapping")]
            /// [`Value(v)`](Self::Value) to [`Some(v)`], and the other variants to [`None`].
            ///
            /// [`Some(v)`]: Some
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"foo\");")]
            /// assert_eq!(x.as_option(), Some("foo"));
            $(
            ///
            #[doc = concat!("let x: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.as_option(), None);
            )+
            /// ```
            #[inline]
            pub fn as_option(self) -> Option<T> {
                match self {
                    Self::Value(x) => Some(x),
                    _ => None,
                }
            }

            #[doc = concat!("Transforms the `&", $name, "<T>` into an [`Option<&T>`], mapping")]
            /// [`Value(v)`](Self::Value) to [`Some(v)`], and the other variants to [`None`].
            ///
            /// [`Some(v)`]: Some
            ///
            /// # Examples
            ///
            /// Calculates the length of a [`String`] without moving it.
            /// The [`map`] method takes the `self` argument by value,
            /// consuming the original, so this technique uses `as_ref_option` to first take
            /// a reference to the value inside the original.
            ///
            /// [`map`]: Option::map
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let text = ", $name, "::Value(\"Hello, world!\".to_string());")]
            /// // First, get a reference to the content with `as_ref_option`
            /// let text_ref: Option<&String> = text.as_ref_option();
            /// // then consume *that* with `map`, leaving `text` on the stack.
            /// let text_length: Option<usize> = text_ref.map(|s| s.len());
            /// println!("still can print text: {text:?}");
            /// ```
            #[inline]
            pub fn as_ref_option(&self) -> Option<&T> {
                self.as_ref().as_option()
            }

            #[doc = concat!("Transforms the `&mut ", $name, "<T>` into an [`Option<&mut T>`], mapping")]
            /// [`Value(v)`](Self::Value) to [`Some(v)`], and the other variants to [`None`].
            ///
            /// [`Some(v)`]: Some
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let mut x = ", $name, "::Value(2);")]
            /// match x.as_mut_option() {
            ///     Some(v) => *v = 42,
            ///     None => {},
            /// }
            #[doc = concat!("assert_eq!(x, ", $name, "::Value(42));")]
            /// ```
            #[inline]
            pub fn as_mut_option(&mut self) -> Option<&mut T> {
                self.as_mut().as_option()
            }

            #[doc = concat!("Converts from `&", $name, "<T>` to `Option<&T::Target>`, mapping")]
            /// [`Value(v)`](Self::Value) to [`Some(v)`], and the other variants to [`None`].
            ///
            /// [`Some(v)`]: Some
            ///
            /// Leaves the original value in-place, creating a new one with a reference
            /// to the original one, additionally coercing the contents via [`Deref`].
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(\"hey\".to_owned());")]
            /// assert_eq!(x.as_deref_option(), Some("hey"));
            $(
            ///
            #[doc = concat!("let x: ", $name, "<String> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.as_deref_option(), None);
            )+
            /// ```
            #[inline]
            pub fn as_deref_option(&self) -> Option<&T::Target>
            where
                T: Deref,
            {
                self.as_deref().as_option()
            }

            #[doc = concat!("Converts from `&mut ", $name, "<T>` to `Option<&mut T::Target>`, mapping")]
            /// [`Value(v)`](Self::Value) to [`Some(v)`], and the other variants to [`None`].
            ///
            /// [`Some(v)`]: Some
            ///
            /// Leaves the original value in-place, creating a new one containing a mutable reference to
            /// the inner type's [`Deref::Target`] type.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let mut x = ", $name, "::Value(\"hey\".to_owned());")]
            /// assert_eq!(x.as_deref_mut_option().map(|x| {
            ///     x.make_ascii_uppercase();
            ///     x
            /// }), Some("HEY".to_owned().as_mut_str()));
            $(
            ///
            #[doc = concat!("let mut x: ", $name, "<String> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.as_deref_mut_option(), None);
            )+
            /// ```
            #[inline]
            pub fn as_deref_mut_option(&mut self) -> Option<&mut T::Target>
            where
                T: DerefMut,
            {
                self.as_deref_mut().as_option()
            }

            /////////////////////////////////////////////////////////////////////////
            // Iterator constructors
            /////////////////////////////////////////////////////////////////////////

            /// Returns an iterator over the possibly contained value.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(4);")]
            /// assert_eq!(x.iter().next(), Some(&4));
            $(
            ///
            #[doc = concat!("let x: ", $name, "<u32> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.iter().next(), None);
            )+
            /// ```
            #[inline]
            pub fn iter(&self) -> Iter<'_, T> {
                Iter {
                    inner: self.as_ref_option().into_iter(),
                }
            }

            /// Returns a mutable iterator over the possibly contained value.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let mut x = ", $name, "::Value(4);")]
            /// match x.iter_mut().next() {
            ///     Some(v) => *v = 42,
            ///     None => {},
            /// }
            #[doc = concat!("assert_eq!(x, ", $name, "::Value(42));")]
            $(
            ///
            #[doc = concat!("let mut x: ", $name, "<u32> = ", $name, "::", stringify!($Absent), ";")]
            /// assert_eq!(x.iter_mut().next(), None);
            )+
            /// ```
            #[inline]
            pub fn iter_mut(&mut self) -> IterMut<'_, T> {
                IterMut {
                    inner: self.as_mut_option().into_iter(),
                }
            }

            /////////////////////////////////////////////////////////////////////////
            // Boolean operations on the values, eager and lazy
            /////////////////////////////////////////////////////////////////////////

            /// Returns `rhs` if it is a [`Value`](Self::Value), otherwise returns the variant of `self`.
            ///
            /// Arguments passed to `and` are eagerly evaluated; if you are passing the
            /// result of a function call, it is recommended to use [`and_then`], which is
            /// lazily evaluated.
            ///
            /// [`and_then`]: Self::and_then
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let x = ", $name, "::Value(2);")]
            #[doc = concat!("let y = ", $name, "::Value(\"foo\");")]
            #[doc = concat!("assert_eq!(x.and(y), ", $name, "::Value(\"foo\"));")]
            $(
            ///
            #[doc = concat!("let x = ", $name, "::Value(2);")]
            #[doc = concat!("let y: ", $name, "<&str> = ", $name, "::", stringify!($Absent), ";")]
            #[doc = concat!("assert_eq!(x.and(y), ", $name, "::", stringify!($Absent), ");")]
            ///
            #[doc = concat!("let x: ", $name, "<u32> = ", $name, "::", stringify!($Absent), ";")]
            #[doc = concat!("let y = ", $name, "::Value(\"foo\");")]
            #[doc = concat!("assert_eq!(x.and(y), ", $name, "::", stringify!($Absent), ");")]
            )+
            /// ```
            #[inline]
            pub fn and<U>(self, rhs: $Type<U>) -> $Type<U> {
                self.and_then(|_| rhs)
            }

            /// Calls `f` with the content of [`Value`](Self::Value) and returns the result,
            /// otherwise returns the variant of `self`.
            ///
            /// Often used to chain operations whose result may have no content.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let array = [", $name, "::Value(10)", $(", ", $name, "::", stringify!($Absent),)+ "];")]
            ///
            #[doc = concat!("let x = ", $name, "::Value(&array);")]
            #[doc = concat!("assert_eq!(x.and_then(|slice| slice[0]), ", $name, "::Value(10));")]
            #[doc = concat!("assert_eq!(x.and_then(|slice| slice[1]), array[1]);")]
            $(
            ///
            #[doc = concat!("let x: ", $name, "<&[", $name, "<i32>]> = ", $name, "::", stringify!($Absent), ";")]
            #[doc = concat!("assert_eq!(x.and_then(|slice| slice[0]), ", $name, "::", stringify!($Absent), ");")]
            )+
            /// ```
            #[inline]
            pub fn and_then<U, F>(self, f: F) -> $Type<U>
            where
                F: FnOnce(T) -> $Type<U>,
            {
                match self {
                    Self::Value(x) => f(x),
                    $(Self::$Absent => $Type::$Absent,)+
                }
            }

            /////////////////////////////////////////////////////////////////////////
            // Misc
            /////////////////////////////////////////////////////////////////////////

            /// Replaces the actual value by the value given in parameter, returning the old one,
            /// and leaving a [`Value`](Self::Value) in its place without deinitializing either one.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("let mut x = ", $name, "::Value(2);")]
            /// let old = x.replace(5);
            #[doc = concat!("assert_eq!(x, ", $name, "::Value(5));")]
            #[doc = concat!("assert_eq!(old, ", $name, "::Value(2));")]
            $(
            ///
            #[doc = concat!("let mut x = ", $name, "::", stringify!($Absent), ";")]
            /// let old = x.replace(3);
            #[doc = concat!("assert_eq!(x, ", $name, "::Value(3));")]
            #[doc = concat!("assert_eq!(old, ", $name, "::", stringify!($Absent), ");")]
            )+
            /// ```
            pub fn replace(&mut self, val: T) -> Self {
                mem::replace(self, Self::Value(val))
            }

            /// Check if the value contains `x`.
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("assert_eq!(", $name, "::Value(3).contains(&3), true);")]
            #[doc = concat!("assert_eq!(", $name, "::Value(2).contains(&3), false);")]
            $(#[doc = concat!("assert_eq!(", $name, "::<i32>::", stringify!($Absent), ".contains(&3), false);")])+
            /// ```
            pub fn contains<U>(&self, x: &U) -> bool
            where
                U: PartialEq<T>,
            {
                self.as_ref_option().is_some_and(|y| x.eq(y))
            }
        }

        common_methods! { @owned $Type $name; "&" [&T]; $($Absent),+ }
        common_methods! { @owned $Type $name; "&mut " [&mut T]; $($Absent),+ }

        impl<T> IntoIterator for $Type<T> {
            type Item = T;
            type IntoIter = IntoIter<T>;

            #[inline]
            fn into_iter(self) -> IntoIter<T> {
                IntoIter {
                    inner: self.as_option().into_iter(),
                }
            }
        }

        impl<'a, T> IntoIterator for &'a $Type<T> {
            type Item = &'a T;
            type IntoIter = Iter<'a, T>;

            fn into_iter(self) -> Iter<'a, T> {
                self.iter()
            }
        }

        impl<'a, T> IntoIterator for &'a mut $Type<T> {
            type Item = &'a mut T;
            type IntoIter = IterMut<'a, T>;

            fn into_iter(self) -> IterMut<'a, T> {
                self.iter_mut()
            }
        }

        impl<T: Debug> Debug for $Type<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    Self::Value(value) => value.fmt(f),
                    $(Self::$Absent => f.write_str(stringify!($Absent)),)+
                }
            }
        }

        impl<T> From<T> for $Type<T> {
            #[inline]
            fn from(value: T) -> Self {
                Self::Value(value)
            }
        }

        impl<'a, T> From<&'a $Type<T>> for $Type<&'a T> {
            #[inline]
            fn from(value: &'a $Type<T>) -> Self {
                value.as_ref()
            }
        }

        impl<'a, T> From<&'a mut $Type<T>> for $Type<&'a mut T> {
            #[inline]
            fn from(value: &'a mut $Type<T>) -> Self {
                value.as_mut()
            }
        }
    };
    // Copy of a content that is a reference
    (@owned $Type:ident $name:expr; $ref:literal [$($Ref:tt)+]; $($Absent:ident),+) => {
        impl<T> $Type<$($Ref)+> {
            #[doc = concat!("Maps a `", $name, "<", $ref, "T>` to a `", $name, "<T>` by copying its content.")]
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("assert_eq!(", $name, "::Value(", $ref, "12).copied(), ", $name, "::Value(12));")]
            $(#[doc = concat!("assert_eq!(", $name, "::<", $ref, "i32>::", stringify!($Absent), ".copied(), ", $name, "::", stringify!($Absent), ");")])+
            /// ```
            pub fn copied(self) -> $Type<T>
            where
                T: Copy,
            {
                self.map(|x| *x)
            }

            #[doc = concat!("Maps a `", $name, "<", $ref, "T>` to a `", $name, "<T>` by cloning its content.")]
            ///
            /// # Examples
            ///
            /// ```
            #[doc = concat!("# use tf_provider::value::", $name, ";")]
            #[doc = concat!("assert_eq!(", $name, "::Value(", $ref, "vec![1, 4]).cloned(), ", $name, "::Value(vec![1, 4]));")]
            $(#[doc = concat!("assert_eq!(", $name, "::<", $ref, "Vec<i32>>::", stringify!($Absent), ".cloned(), ", $name, "::", stringify!($Absent), ");")])+
            /// ```
            pub fn cloned(self) -> $Type<T>
            where
                T: Clone,
            {
                self.map(|x| x.clone())
            }
        }
    };
}

common_methods! { Value: a Null, an Unknown }
common_methods! { MaybeUnknown: an Unknown }
