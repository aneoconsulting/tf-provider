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

//! Implementation of all the TF plugin gRPC services

use std::pin::Pin;
use std::sync::Arc;

use futures::{Stream, StreamExt, stream};
use tonic::{Request, Response, Status};

use crate::server::Server;

#[allow(dead_code, clippy::all)] // Generated code
mod proto {
    tonic::include_proto!("plugin");
}
pub use proto::*;

type EmptyStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;

/// Stream without any item, that ends when the server is stopped
fn empty_stream<T: Send + 'static>(server: &Server) -> Response<EmptyStream<T>> {
    let stopped = server.cancellation_token.clone().cancelled_owned();
    Response::new(stream::pending().take_until(stopped).boxed())
}

/// Providers never open other connections
#[tonic::async_trait]
impl grpc_broker_server::GrpcBroker for Arc<Server> {
    type StartStreamStream = EmptyStream<ConnInfo>;
    async fn start_stream(
        &self,
        _request: Request<tonic::Streaming<ConnInfo>>,
    ) -> Result<Response<Self::StartStreamStream>, Status> {
        Ok(empty_stream(self))
    }
}

#[tonic::async_trait]
impl grpc_controller_server::GrpcController for Arc<Server> {
    async fn shutdown(&self, _request: Request<Empty>) -> Result<Response<Empty>, Status> {
        self.cancellation_token.cancel();

        Ok(Response::new(Empty {}))
    }
}

/// The outputs of the provider are not forwarded
#[tonic::async_trait]
impl grpc_stdio_server::GrpcStdio for Arc<Server> {
    type StreamStdioStream = EmptyStream<StdioData>;
    async fn stream_stdio(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::StreamStdioStream>, Status> {
        Ok(empty_stream(self))
    }
}
