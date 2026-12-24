// This file is part of the tf-provider project
//
// Copyright (C) ANEO, 2024-2024. All rights reserved.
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

//! [`EphemeralResource`] module

use std::time::SystemTime;

use crate::diagnostics::Diagnostics;
use crate::raw::RawValue;
use crate::schema::Schema;
use crate::utils::OptionFactor;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[async_trait]
/// Trait for implementing an ephemeral resource with automatic serialization/deserialization
///
/// The state of an ephemeral resource is never stored in the plan, nor in the state.
/// It is meant for temporary secrets, like tokens.
/// Its attributes can be used only where ephemeral values are accepted,
/// like the configuration of a provider, or a write-only attribute
/// (see [`AttributeConstraint`](crate::schema::AttributeConstraint)).
///
/// Ephemeral resources require Terraform 1.10 or later, or OpenTofu 1.11 or later.
///
/// # Lifecycle
///
/// Each time Terraform needs the resource, both when planning and when applying, it calls:
/// 1. [`open`](Self::open) to get its state
/// 2. [`renew`](Self::renew) each time the requested date is reached, while the resource is used
/// 3. [`close`](Self::close) once the resource is not used anymore
///
/// If the configuration has unknown values, the resource is not opened during the plan.
///
/// See also: [`DynamicEphemeralResource`]
pub trait EphemeralResource: Send + Sync {
    /// State of the ephemeral resource
    ///
    /// The state will be automatically serialized/deserialized at the border of the request.
    type State<'a>: Serialize + Deserialize<'a> + Send;

    /// Private state of the ephemeral resource, only available when renewing and closing it
    ///
    /// The state will be automatically serialized/deserialized at the border of the request.
    type PrivateState<'a>: Serialize + Deserialize<'a> + Send;

    /// Get the schema of the ephemeral resource
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured when getting back the schema
    ///
    /// # Remarks
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    fn schema(&self, diags: &mut Diagnostics) -> Option<Schema>;

    /// Validate the configuration of the ephemeral resource
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured during validation
    /// * `config` - State as declared in the Terraform file
    ///
    /// # Remarks
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    async fn validate<'a>(&self, diags: &mut Diagnostics, config: Self::State<'a>) -> Option<()> {
        _ = diags;
        _ = config;
        Some(())
    }

    /// Open the ephemeral resource
    ///
    /// Returns the state, the private state, and the date when the resource must be renewed, if any.
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured when opening the resource
    /// * `config` - State as declared in the Terraform file
    ///
    /// # Remarks
    ///
    /// The attributes that are set in the configuration must be returned unchanged,
    /// and no value can be unknown.
    ///
    /// If there is an error, the resource is not closed.
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    async fn open<'a>(
        &self,
        diags: &mut Diagnostics,
        config: Self::State<'a>,
    ) -> Option<(Self::State<'a>, Self::PrivateState<'a>, Option<SystemTime>)>;

    /// Renew the ephemeral resource (defaults to nothing)
    ///
    /// It is called only if a renewal date has been returned when opening the resource,
    /// or during the previous renewal.
    /// The state cannot be modified: the renewal can only extend its validity.
    ///
    /// Returns the private state for the next renewal, and its date, if any.
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured during the renewal
    /// * `private_state` - Private state returned when opening the resource, or by the previous renewal
    ///
    /// # Remarks
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    async fn renew<'a>(
        &self,
        diags: &mut Diagnostics,
        private_state: Self::PrivateState<'a>,
    ) -> Option<(Self::PrivateState<'a>, Option<SystemTime>)> {
        _ = diags;
        Some((private_state, None))
    }

    /// Close the ephemeral resource (defaults to nothing)
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured when closing the resource
    /// * `private_state` - Private state of the resource.
    ///   Terraform provides the one returned when opening the resource, even after a renewal,
    ///   while OpenTofu provides the one returned by the last successful renewal.
    ///
    /// # Remarks
    ///
    /// Terraform does not close the resource if it is interrupted while the resource is used:
    /// a temporary secret should also expire by itself.
    ///
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    async fn close<'a>(
        &self,
        diags: &mut Diagnostics,
        private_state: Self::PrivateState<'a>,
    ) -> Option<()> {
        _ = diags;
        _ = private_state;
        Some(())
    }
}

#[async_trait]
/// Trait for implementing an ephemeral resource *without* automatic serialization/deserialization
///
/// See also: [`EphemeralResource`]
pub trait DynamicEphemeralResource: Send + Sync {
    /// Get the schema of the ephemeral resource
    ///
    /// See [`EphemeralResource::schema`]
    fn schema(&self, diags: &mut Diagnostics) -> Option<Schema>;

    /// Validate the configuration of the ephemeral resource
    ///
    /// See [`EphemeralResource::validate`]
    async fn validate(&self, diags: &mut Diagnostics, config: RawValue) -> Option<()> {
        _ = diags;
        _ = config;
        Some(())
    }

    /// Open the ephemeral resource
    ///
    /// See [`EphemeralResource::open`]
    async fn open(
        &self,
        diags: &mut Diagnostics,
        config: RawValue,
    ) -> Option<(RawValue, Vec<u8>, Option<SystemTime>)>;

    /// Renew the ephemeral resource (defaults to nothing)
    ///
    /// See [`EphemeralResource::renew`]
    async fn renew(
        &self,
        diags: &mut Diagnostics,
        private_state: Vec<u8>,
    ) -> Option<(Vec<u8>, Option<SystemTime>)> {
        _ = diags;
        Some((private_state, None))
    }

    /// Close the ephemeral resource (defaults to nothing)
    ///
    /// See [`EphemeralResource::close`]
    async fn close(&self, diags: &mut Diagnostics, private_state: Vec<u8>) -> Option<()> {
        _ = diags;
        _ = private_state;
        Some(())
    }
}

#[async_trait]
impl<T: EphemeralResource> DynamicEphemeralResource for T {
    fn schema(&self, diags: &mut Diagnostics) -> Option<Schema> {
        <T as EphemeralResource>::schema(self, diags)
    }
    async fn validate(&self, diags: &mut Diagnostics, config: RawValue) -> Option<()> {
        let config = config.deserialize(diags)?;
        <T as EphemeralResource>::validate(self, diags, config).await
    }
    async fn open(
        &self,
        diags: &mut Diagnostics,
        config: RawValue,
    ) -> Option<(RawValue, Vec<u8>, Option<SystemTime>)> {
        let config = config.deserialize(diags)?;
        let (state, private_state, renew_at) =
            <T as EphemeralResource>::open(self, diags, config).await?;
        let (state, private_state) = (
            RawValue::serialize(diags, &state),
            RawValue::serialize_vec(diags, &private_state),
        )
            .factor()?;
        Some((state, private_state, renew_at))
    }
    async fn renew(
        &self,
        diags: &mut Diagnostics,
        private_state: Vec<u8>,
    ) -> Option<(Vec<u8>, Option<SystemTime>)> {
        let private_state = RawValue::MessagePack(private_state);
        let private_state = private_state.deserialize(diags)?;
        let (private_state, renew_at) =
            <T as EphemeralResource>::renew(self, diags, private_state).await?;
        Some((RawValue::serialize_vec(diags, &private_state)?, renew_at))
    }
    async fn close(&self, diags: &mut Diagnostics, private_state: Vec<u8>) -> Option<()> {
        let private_state = RawValue::MessagePack(private_state);
        let private_state = private_state.deserialize(diags)?;
        <T as EphemeralResource>::close(self, diags, private_state).await
    }
}

impl<T: EphemeralResource + 'static> From<T> for Box<dyn DynamicEphemeralResource> {
    fn from(value: T) -> Self {
        Box::new(value)
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Arc, time::Duration};

    use super::*;
    use crate::{
        DynamicProvider, Provider, map,
        server::Server,
        tfplugin6::{self as tf, provider_server::Provider as _},
        value::ValueEmpty,
    };

    /// Can be renewed only once
    struct Lease;

    #[async_trait]
    impl EphemeralResource for Lease {
        type State<'a> = ValueEmpty;
        type PrivateState<'a> = u32;

        fn schema(&self, _diags: &mut Diagnostics) -> Option<Schema> {
            Some(Schema {
                version: 1,
                block: Default::default(),
            })
        }
        async fn open<'a>(
            &self,
            _diags: &mut Diagnostics,
            config: ValueEmpty,
        ) -> Option<(ValueEmpty, u32, Option<SystemTime>)> {
            Some((config, 0, Some(SystemTime::UNIX_EPOCH)))
        }
        async fn renew<'a>(
            &self,
            _diags: &mut Diagnostics,
            renewals: u32,
        ) -> Option<(u32, Option<SystemTime>)> {
            let date = SystemTime::UNIX_EPOCH + Duration::from_millis(1500);
            (renewals == 0).then_some((1, Some(date)))
        }
    }

    struct TestProvider;

    #[async_trait]
    impl Provider for TestProvider {
        type Config<'a> = ValueEmpty;
        type MetaState<'a> = ValueEmpty;

        fn schema(&self, diags: &mut Diagnostics) -> Option<Schema> {
            EphemeralResource::schema(&Lease, diags)
        }
        fn get_ephemeral_resources(
            &self,
            _diags: &mut Diagnostics,
        ) -> Option<HashMap<String, Box<dyn DynamicEphemeralResource>>> {
            Some(map! { "lease" => Lease })
        }
    }

    #[test]
    fn failed_renewal_keeps_private_state() {
        // Miri does not support the IO driver enabled by `#[tokio::test]` on all the platforms
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        runtime.unwrap().block_on(renew_until_failure());
    }

    async fn renew_until_failure() {
        let provider: Box<dyn DynamicProvider> = TestProvider.into();
        let server = Arc::new(Server::new("test".into(), provider));
        let type_name = || "test_lease".to_string();

        let request = tf::open_ephemeral_resource::Request {
            type_name: type_name(),
            config: Some(RawValue::MessagePack(vec![0x80]).into()),
            ..Default::default()
        };
        let opened = server.open_ephemeral_resource(tonic::Request::new(request));
        let opened = opened.await.unwrap().into_inner();
        assert!(opened.diagnostics.is_empty());
        assert_eq!(opened.renew_at, Some(Default::default()));

        let renew = async |private| {
            let request = tf::renew_ephemeral_resource::Request {
                type_name: type_name(),
                private,
            };
            let renewed = server.renew_ephemeral_resource(tonic::Request::new(request));
            renewed.await.unwrap().into_inner()
        };
        let renewed = renew(opened.private).await;
        assert!(renewed.diagnostics.is_empty());
        let date = renewed.renew_at.unwrap();
        assert_eq!((date.seconds, date.nanos), (1, 500_000_000));

        let failed = renew(renewed.private.clone()).await;
        assert_eq!(failed.diagnostics.len(), 1);
        assert_eq!(failed.renew_at, None);
        assert_eq!(failed.private, renewed.private);

        let request = tf::close_ephemeral_resource::Request {
            type_name: type_name(),
            private: failed.private,
        };
        let closed = server.close_ephemeral_resource(tonic::Request::new(request));
        assert!(closed.await.unwrap().into_inner().diagnostics.is_empty());
    }
}
