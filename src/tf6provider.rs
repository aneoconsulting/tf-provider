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

//! Implementation of TF gRPC services for the version 6 of the protocol

use std::sync::Arc;

use crate::RawValue;
use crate::diagnostics::Diagnostics;
use crate::resource::MovedResource;
use crate::server::Server;
use crate::tfplugin6 as tf;
use crate::utils::CollectDiagnostics;

type Reply<T> = Result<tonic::Response<T>, tonic::Status>;

/// Response of a request: the default one is the response of a request that failed
trait Response: Default {
    fn report(&mut self, diags: Diagnostics);
}

macro_rules! responses {
    ($($request:ident)*) => {$(
        impl Response for tf::$request::Response {
            fn report(&mut self, diags: Diagnostics) {
                self.diagnostics = diags.into();
            }
        }
    )*};
}
responses!(
    validate_provider_config validate_resource_config validate_data_resource_config
    validate_ephemeral_resource_config upgrade_resource_state configure_provider read_resource
    plan_resource_change apply_resource_change import_resource_state move_resource_state
    read_data_source open_ephemeral_resource renew_ephemeral_resource close_ephemeral_resource
);

impl Response for tf::call_function::Response {
    fn report(&mut self, diags: Diagnostics) {
        self.error = diags.into();
        if self.error.is_some() {
            self.result = None;
        }
    }
}

/// Handle a request: without a response, there is always an error in the diagnostics
async fn handle<Request, T: Response>(
    request: tonic::Request<Request>,
    handler: impl AsyncFnOnce(&mut Diagnostics, Request) -> Option<T>,
) -> Reply<T> {
    let mut diags = Diagnostics::default();
    let response = handler(&mut diags, request.into_inner()).await;
    let mut response = response.collect_diagnostics(&mut diags).unwrap_or_default();
    response.report(diags);
    Ok(tonic::Response::new(response))
}

fn server_capabilities() -> Option<tf::ServerCapabilities> {
    Some(tf::ServerCapabilities {
        plan_destroy: true,
        get_provider_schema_optional: false,
        move_resource_state: true,
        ..Default::default()
    })
}

#[tonic::async_trait]
impl tf::provider_server::Provider for Arc<Server> {
    async fn get_metadata(
        &self,
        _request: tonic::Request<tf::get_metadata::Request>,
    ) -> Reply<tf::get_metadata::Response> {
        use tf::get_metadata::*;
        Ok(tonic::Response::new(Response {
            server_capabilities: server_capabilities(),
            diagnostics: self.init_diags.clone().into(),
            data_sources: self
                .data_sources
                .names(|type_name| DataSourceMetadata { type_name }),
            resources: self
                .resources
                .names(|type_name| ResourceMetadata { type_name }),
            ephemeral_resources: self
                .ephemeral_resources
                .names(|type_name| EphemeralMetadata { type_name }),
            functions: self.functions.names(|name| FunctionMetadata { name }),
            ..Default::default()
        }))
    }
    async fn get_provider_schema(
        &self,
        _request: tonic::Request<tf::get_provider_schema::Request>,
    ) -> Reply<tf::get_provider_schema::Response> {
        Ok(tonic::Response::new(tf::get_provider_schema::Response {
            provider: self.schema.as_ref().map(Into::into),
            resource_schemas: self.resources.schemas(),
            data_source_schemas: self.data_sources.schemas(),
            ephemeral_resource_schemas: self.ephemeral_resources.schemas(),
            diagnostics: self.init_diags.clone().into(),
            provider_meta: self.meta_schema.as_ref().map(Into::into),
            server_capabilities: server_capabilities(),
            functions: self.functions.schemas(),
            ..Default::default()
        }))
    }
    async fn get_functions(
        &self,
        _request: tonic::Request<tf::get_functions::Request>,
    ) -> Reply<tf::get_functions::Response> {
        Ok(tonic::Response::new(tf::get_functions::Response {
            diagnostics: self.init_diags.clone().into(),
            functions: self.functions.schemas(),
        }))
    }
    async fn validate_provider_config(
        &self,
        request: tonic::Request<tf::validate_provider_config::Request>,
    ) -> Reply<tf::validate_provider_config::Response> {
        handle(request, async |diags, request| {
            let config = request.config?.into();
            self.provider.validate(diags, config).await?;
            Some(Default::default())
        })
        .await
    }
    async fn validate_resource_config(
        &self,
        request: tonic::Request<tf::validate_resource_config::Request>,
    ) -> Reply<tf::validate_resource_config::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.resources.get(diags, &request.type_name)?;
            resource.validate(diags, request.config?.into()).await?;
            Some(Default::default())
        })
        .await
    }
    async fn validate_data_resource_config(
        &self,
        request: tonic::Request<tf::validate_data_resource_config::Request>,
    ) -> Reply<tf::validate_data_resource_config::Response> {
        handle(request, async |diags, request| {
            let (data_source, _) = self.data_sources.get(diags, &request.type_name)?;
            data_source.validate(diags, request.config?.into()).await?;
            Some(Default::default())
        })
        .await
    }
    async fn upgrade_resource_state(
        &self,
        request: tonic::Request<tf::upgrade_resource_state::Request>,
    ) -> Reply<tf::upgrade_resource_state::Response> {
        handle(request, async |diags, request| {
            let (resource, schema) = self.resources.get(diags, &request.type_name)?;
            let json = request.raw_state?.json;
            if json.is_empty() {
                diags.root_error_short("Upgrading from a legacy state is not supported");
                return None;
            }
            let mut state = RawValue::Json(json);
            if request.version != schema.version {
                state = resource.upgrade(diags, request.version, state).await?;
            }
            Some(tf::upgrade_resource_state::Response {
                upgraded_state: Some(state.into()),
                ..Default::default()
            })
        })
        .await
    }
    /// ////// One-time initialization, called before other functions below
    async fn configure_provider(
        &self,
        request: tonic::Request<tf::configure_provider::Request>,
    ) -> Reply<tf::configure_provider::Response> {
        handle(request, async |diags, request| {
            let (version, config) = (request.terraform_version, request.config?.into());
            self.provider.configure(diags, version, config).await?;
            Some(Default::default())
        })
        .await
    }
    /// ////// Managed Resource Lifecycle
    async fn read_resource(
        &self,
        request: tonic::Request<tf::read_resource::Request>,
    ) -> Reply<tf::read_resource::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.resources.get(diags, &request.type_name)?;
            let state = request.current_state?.into();
            let meta = request.provider_meta?.into();
            let read = resource.read(diags, state, request.private, meta).await;
            // Not an error: without a state, the resource has been deleted
            let (new_state, private) = read.unzip();
            Some(tf::read_resource::Response {
                new_state: new_state.map(Into::into),
                private: private.unwrap_or_default(),
                ..Default::default()
            })
        })
        .await
    }
    async fn plan_resource_change(
        &self,
        request: tonic::Request<tf::plan_resource_change::Request>,
    ) -> Reply<tf::plan_resource_change::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.resources.get(diags, &request.type_name)?;
            let prior = RawValue::from(request.prior_state?);
            let proposed = RawValue::from(request.proposed_new_state?);
            let config = RawValue::from(request.config?);
            let private = request.prior_private;
            let meta = request.provider_meta?.into();

            let (state, private, triggers) =
                match (prior.is_null(), proposed.is_null(), config.is_null()) {
                    (false, false, false) => {
                        resource
                            .plan_update(diags, prior, proposed, config, private, meta)
                            .await?
                    }
                    (false, true, true) => {
                        let private = resource.plan_destroy(diags, prior, private, meta).await?;
                        (RawValue::default(), private, vec![])
                    }
                    (true, false, false) => {
                        let (state, private) =
                            resource.plan_create(diags, proposed, config, meta).await?;
                        (state, private, vec![])
                    }
                    _ => {
                        diags
                            .root_error_short("Resource is planned both for creation and deletion");
                        return None;
                    }
                };
            Some(tf::plan_resource_change::Response {
                planned_state: Some(state.into()),
                requires_replace: triggers.into_iter().map(Into::into).collect(),
                planned_private: private,
                ..Default::default()
            })
        })
        .await
    }
    async fn apply_resource_change(
        &self,
        request: tonic::Request<tf::apply_resource_change::Request>,
    ) -> Reply<tf::apply_resource_change::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.resources.get(diags, &request.type_name)?;
            let prior = RawValue::from(request.prior_state?);
            let planned = RawValue::from(request.planned_state?);
            let config = RawValue::from(request.config?);
            let private = request.planned_private;
            let meta = request.provider_meta?.into();

            let (state, private) = match (prior.is_null(), planned.is_null(), config.is_null()) {
                (false, false, false) => {
                    resource
                        .update(diags, prior, planned, config, private, meta)
                        .await?
                }
                (false, true, true) => {
                    resource.destroy(diags, prior, private, meta).await?;
                    Default::default()
                }
                (true, false, false) => {
                    resource
                        .create(diags, planned, config, private, meta)
                        .await?
                }
                _ => {
                    diags.root_error_short("Resource is marked both for creation and deletion");
                    return None;
                }
            };
            Some(tf::apply_resource_change::Response {
                new_state: Some(state.into()),
                private,
                ..Default::default()
            })
        })
        .await
    }
    async fn import_resource_state(
        &self,
        request: tonic::Request<tf::import_resource_state::Request>,
    ) -> Reply<tf::import_resource_state::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.resources.get(diags, &request.type_name)?;
            let (state, private) = resource.import(diags, request.id).await?;
            Some(tf::import_resource_state::Response {
                imported_resources: vec![tf::import_resource_state::ImportedResource {
                    type_name: request.type_name,
                    state: Some(state.into()),
                    private,
                    ..Default::default()
                }],
                ..Default::default()
            })
        })
        .await
    }
    async fn move_resource_state(
        &self,
        request: tonic::Request<tf::move_resource_state::Request>,
    ) -> Reply<tf::move_resource_state::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.resources.get(diags, &request.target_type_name)?;
            let json = request.source_state?.json;
            if json.is_empty() {
                diags.root_error_short("Moving from a legacy state is not supported");
                return None;
            }
            let source = MovedResource {
                provider_address: request.source_provider_address,
                type_name: request.source_type_name,
                schema_version: request.source_schema_version,
                state: RawValue::Json(json),
                private_state: request.source_private,
            };
            let (state, private) = resource.move_from_state(diags, source).await?;
            Some(tf::move_resource_state::Response {
                target_state: Some(state.into()),
                target_private: private,
                ..Default::default()
            })
        })
        .await
    }
    async fn read_data_source(
        &self,
        request: tonic::Request<tf::read_data_source::Request>,
    ) -> Reply<tf::read_data_source::Response> {
        handle(request, async |diags, request| {
            let (data_source, _) = self.data_sources.get(diags, &request.type_name)?;
            let config = request.config?.into();
            let meta = request.provider_meta?.into();
            let state = data_source.read(diags, config, meta).await?;
            Some(tf::read_data_source::Response {
                state: Some(state.into()),
                ..Default::default()
            })
        })
        .await
    }
    async fn validate_ephemeral_resource_config(
        &self,
        request: tonic::Request<tf::validate_ephemeral_resource_config::Request>,
    ) -> Reply<tf::validate_ephemeral_resource_config::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.ephemeral_resources.get(diags, &request.type_name)?;
            resource.validate(diags, request.config?.into()).await?;
            Some(Default::default())
        })
        .await
    }
    async fn open_ephemeral_resource(
        &self,
        request: tonic::Request<tf::open_ephemeral_resource::Request>,
    ) -> Reply<tf::open_ephemeral_resource::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.ephemeral_resources.get(diags, &request.type_name)?;
            let (state, private, renew_at) = resource.open(diags, request.config?.into()).await?;
            Some(tf::open_ephemeral_resource::Response {
                result: Some(state.into()),
                private: Some(private),
                renew_at: renew_at.map(Into::into),
                ..Default::default()
            })
        })
        .await
    }
    async fn renew_ephemeral_resource(
        &self,
        request: tonic::Request<tf::renew_ephemeral_resource::Request>,
    ) -> Reply<tf::renew_ephemeral_resource::Response> {
        handle(request, async |diags, request| {
            let private = request.private.unwrap_or_default();
            let renewed = match self.ephemeral_resources.get(diags, &request.type_name) {
                Some((resource, _)) => resource.renew(diags, private.clone()).await,
                None => None,
            };
            // If the renewal fails, OpenTofu closes the resource with the private state returned here
            let (private, renew_at) = renewed
                .collect_diagnostics(diags)
                .unwrap_or((private, None));
            Some(tf::renew_ephemeral_resource::Response {
                private: Some(private),
                renew_at: renew_at.map(Into::into),
                ..Default::default()
            })
        })
        .await
    }
    async fn close_ephemeral_resource(
        &self,
        request: tonic::Request<tf::close_ephemeral_resource::Request>,
    ) -> Reply<tf::close_ephemeral_resource::Response> {
        handle(request, async |diags, request| {
            let (resource, _) = self.ephemeral_resources.get(diags, &request.type_name)?;
            let private = request.private.unwrap_or_default();
            resource.close(diags, private).await?;
            Some(Default::default())
        })
        .await
    }
    async fn call_function(
        &self,
        request: tonic::Request<tf::call_function::Request>,
    ) -> Reply<tf::call_function::Response> {
        handle(request, async |diags, request| {
            let (function, schema) = self.functions.get(diags, &request.name)?;
            let arguments = request.arguments.into_iter().map(Into::into).collect();
            let result = function.call(diags, arguments).await;
            schema.locate_arguments(diags);
            Some(tf::call_function::Response {
                result: Some(result?.into()),
                error: None,
            })
        })
        .await
    }
    /// ////// Graceful Shutdown
    async fn stop_provider(
        &self,
        _request: tonic::Request<tf::stop_provider::Request>,
    ) -> Reply<tf::stop_provider::Response> {
        self.cancellation_token.cancel();
        Ok(tonic::Response::new(Default::default()))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use async_trait::async_trait;
    use serde::{Deserialize, Serialize};

    use super::{tf::provider_server::Provider as _, *};
    use crate::{
        AttributePath, DynamicFunction, DynamicProvider, DynamicResource, Function, Provider,
        Resource, map,
        schema::{FunctionSchema, Schema, ValueLike, types::Number},
        value::ValueEmpty,
    };

    /// The private state tells what happens when it is read
    struct TestResource;

    #[async_trait]
    impl Resource for TestResource {
        type State<'a> = ValueEmpty;
        type PrivateState<'a> = String;
        type ProviderMetaState<'a> = ValueEmpty;

        fn schema(&self, _diags: &mut Diagnostics) -> Option<Schema> {
            Some(Schema {
                version: 1,
                block: Default::default(),
            })
        }
        async fn read<'a>(
            &self,
            diags: &mut Diagnostics,
            state: ValueEmpty,
            private_state: String,
            _meta: ValueEmpty,
        ) -> Option<(ValueEmpty, String)> {
            match private_state.as_str() {
                "deleted" => None,
                "failed" => {
                    diags.root_error_short("cannot read");
                    None
                }
                _ => Some((state, private_state)),
            }
        }
        async fn plan_create<'a>(
            &self,
            _diags: &mut Diagnostics,
            _proposed_state: ValueEmpty,
            _config_state: ValueEmpty,
            _meta: ValueEmpty,
        ) -> Option<(ValueEmpty, String)> {
            None
        }
        async fn plan_update<'a>(
            &self,
            _diags: &mut Diagnostics,
            _prior_state: ValueEmpty,
            _proposed_state: ValueEmpty,
            _config_state: ValueEmpty,
            _private_state: String,
            _meta: ValueEmpty,
        ) -> Option<(ValueEmpty, String, Vec<AttributePath>)> {
            None
        }
        async fn plan_destroy<'a>(
            &self,
            _diags: &mut Diagnostics,
            _prior_state: ValueEmpty,
            _private_state: String,
            _meta: ValueEmpty,
        ) -> Option<String> {
            None
        }
        async fn create<'a>(
            &self,
            _diags: &mut Diagnostics,
            _planned_state: ValueEmpty,
            _config_state: ValueEmpty,
            _private_state: String,
            _meta: ValueEmpty,
        ) -> Option<(ValueEmpty, String)> {
            None
        }
        async fn update<'a>(
            &self,
            _diags: &mut Diagnostics,
            _prior_state: ValueEmpty,
            _planned_state: ValueEmpty,
            _config_state: ValueEmpty,
            _private_state: String,
            _meta: ValueEmpty,
        ) -> Option<(ValueEmpty, String)> {
            None
        }
        async fn destroy<'a>(
            &self,
            _diags: &mut Diagnostics,
            _prior_state: ValueEmpty,
            _private_state: String,
            _meta: ValueEmpty,
        ) -> Option<()> {
            None
        }
    }

    struct TestProvider;

    #[async_trait]
    impl Provider for TestProvider {
        type Config<'a> = ValueEmpty;
        type MetaState<'a> = ValueEmpty;

        fn schema(&self, diags: &mut Diagnostics) -> Option<Schema> {
            Resource::schema(&TestResource, diags)
        }
        fn get_resources(
            &self,
            _diags: &mut Diagnostics,
        ) -> Option<HashMap<String, Box<dyn DynamicResource>>> {
            Some(map! { "resource" => TestResource })
        }
        fn get_functions(
            &self,
            _diags: &mut Diagnostics,
        ) -> Option<HashMap<String, Box<dyn DynamicFunction>>> {
            Some(map! { "check" => Check })
        }
    }

    /// Validates its arguments
    struct Check;

    #[derive(Schema)]
    struct CheckArgs {
        first: i64,
        #[tf(rename = "other")]
        ports: Vec<Port>,
        #[tf(variadic, validate = not_empty)]
        rest: Vec<Port>,
    }
    #[derive(Serialize, Deserialize)]
    struct Port(u16);

    impl ValueLike for Port {
        type Type = Number;
        fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
            if self.0 == 0 {
                diags.error_short("zero", path);
            }
        }
    }
    fn not_empty(rest: &[Port], diags: &mut Diagnostics, path: AttributePath) {
        if rest.is_empty() {
            diags.error_short("empty", path);
        }
    }

    #[async_trait]
    impl Function for Check {
        type Input<'a> = CheckArgs;
        type Output<'a> = i64;

        fn schema(&self, _diags: &mut Diagnostics) -> Option<FunctionSchema> {
            Some(FunctionSchema::of::<CheckArgs, i64>("Check"))
        }
        async fn call<'a>(&self, diags: &mut Diagnostics, args: CheckArgs) -> Option<i64> {
            args.validate(diags, AttributePath::root());
            Some(args.first)
        }
    }

    fn block_on(test: impl Future<Output = ()>) {
        // Miri does not support the IO driver enabled by `#[tokio::test]` on all the platforms
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        runtime.unwrap().block_on(test);
    }

    fn empty() -> Option<tf::DynamicValue> {
        Some(RawValue::MessagePack(vec![0x80]).into())
    }

    fn errors(diags: Vec<tf::Diagnostic>) -> Vec<String> {
        diags.into_iter().map(|diag| diag.summary).collect()
    }

    /// Without a state nor an error, Terraform considers that the resource is deleted
    #[test]
    fn only_deleted_resources_have_no_state() {
        let provider: Box<dyn DynamicProvider> = TestProvider.into();
        let server = Arc::new(Server::new("test".into(), provider));
        let read = async |name: &str, private: &str, provider_meta| {
            let mut diags = Diagnostics::default();
            let request = tf::read_resource::Request {
                type_name: name.into(),
                current_state: empty(),
                private: RawValue::serialize_private_state(&mut diags, &private).unwrap(),
                provider_meta,
                ..Default::default()
            };
            let response = server.read_resource(tonic::Request::new(request));
            let response = response.await.unwrap().into_inner();
            (response.new_state.is_some(), errors(response.diagnostics))
        };
        block_on(async {
            let name = "test_resource";
            assert_eq!(read(name, "found", empty()).await, (true, vec![]));
            assert_eq!(read(name, "deleted", empty()).await, (false, vec![]));

            let failed = |error: &str| (false, vec![error.to_string()]);
            assert_eq!(read(name, "failed", empty()).await, failed("cannot read"));
            assert_eq!(read(name, "found", None).await, failed("Internal error"));
            let unknown = failed("Could not find resource `other` in provider");
            assert_eq!(read("other", "found", empty()).await, unknown);
        });
    }

    #[test]
    fn silent_failure() {
        let server = Arc::new(Server::new("test".into(), TestProvider.into()));
        block_on(async {
            let request = tf::import_resource_state::Request {
                type_name: "test_resource".into(),
                ..Default::default()
            };
            let imported = server.import_resource_state(tonic::Request::new(request));
            let diags = imported.await.unwrap().into_inner().diagnostics;
            assert_eq!(errors(diags), ["Import is not supported"]);

            let request = tf::plan_resource_change::Request {
                type_name: "test_resource".into(),
                prior_state: Some(RawValue::default().into()),
                proposed_new_state: empty(),
                config: empty(),
                provider_meta: empty(),
                ..Default::default()
            };
            let planned = server.plan_resource_change(tonic::Request::new(request));
            let diags = planned.await.unwrap().into_inner().diagnostics;
            assert_eq!(errors(diags), ["Internal error"]);
        });
    }

    /// Terraform only knows the positions of the arguments, not their names
    #[test]
    fn function_errors() {
        let server = Arc::new(Server::new("test".into(), TestProvider.into()));
        let error = async |arguments: &[&str]| {
            let arguments = arguments.iter().map(|json| RawValue::Json((*json).into()));
            let request = tf::call_function::Request {
                name: "check".into(),
                arguments: arguments.map(Into::into).collect(),
            };
            let response = server.call_function(tonic::Request::new(request));
            let error = response.await.unwrap().into_inner().error;
            error.map(|error| (error.function_argument, error.text))
        };
        let expected = |index, text: &str| Some((index, text.to_string()));
        block_on(async {
            assert_eq!(error(&["1", "[2]", "3"]).await, None);
            let inside = expected(Some(1), "in `[1]`: zero");
            assert_eq!(error(&["1", "[2, 0]", "3"]).await, inside);
            let variadic = expected(Some(3), "zero");
            assert_eq!(error(&["1", "[]", "3", "0"]).await, variadic);
            // Terraform still gives the name of the argument
            assert_eq!(error(&["1", "[]"]).await, expected(Some(2), "empty"));
            let both = "Argument #2: in `[0]`: zero\nArgument #3: zero";
            assert_eq!(error(&["1", "[0]", "0"]).await, expected(None, both));
        });
    }
}
