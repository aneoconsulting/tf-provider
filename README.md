# TF-PROVIDER

[![Crates.io License](https://img.shields.io/crates/l/tf-provider)](https://crates.io/crates/tf-provider)
[![Crates.io Version](https://img.shields.io/crates/v/tf-provider)](https://crates.io/crates/tf-provider)
[![docs.rs](https://img.shields.io/docsrs/tf-provider)](https://docs.rs/tf-provider/)
[![Build status](https://img.shields.io/github/check-runs/aneoconsulting/tf-provider/main)](https://github.com/aneoconsulting/tf-provider)


Write Terraform and OpenTofu providers in Rust.

The provider describes its resources, data sources and functions by implementing traits.
The library takes care of the communication with Terraform, and of the conversion between Terraform values and Rust types.

Links:
- [github](https://github.com/aneoconsulting/tf-provider)
- [crates](https://crates.io/crates/tf-provider)
- [docs](https://docs.rs/tf-provider/)

## Getting started

Rust 1.88 or later is required.

Create a new binary, whose name must start with `terraform-provider-`:

```sh
cargo new terraform-provider-hello
cd terraform-provider-hello
cargo add tf-provider anyhow async-trait
cargo add serde --features derive
cargo add tokio --features macros,rt
```

Then, write the provider in `src/main.rs`. This one has a single data source, `hello_greeting`:

```rust,no_run
use std::collections::HashMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tf_provider::schema::{Attribute, AttributeConstraint, AttributeType, Block, Description, Schema};
use tf_provider::value::{Value, ValueEmpty};
use tf_provider::{DataSource, Diagnostics, DynamicDataSource, Provider, map, serve};

/// Content of the data source: there is one field per attribute of the schema
#[derive(Serialize, Deserialize)]
struct GreetingState {
    name: Value<String>,
    message: Value<String>,
}

struct Greeting;

#[async_trait]
impl DataSource for Greeting {
    type State<'a> = GreetingState;
    type ProviderMetaState<'a> = ValueEmpty;

    fn schema(&self, _diags: &mut Diagnostics) -> Option<Schema> {
        Some(Schema {
            version: 1,
            block: Block {
                description: Description::plain("Greet someone"),
                attributes: map! {
                    "name" => Attribute {
                        attr_type: AttributeType::String,
                        description: Description::plain("Who to greet"),
                        constraint: AttributeConstraint::Required,
                        ..Default::default()
                    },
                    "message" => Attribute {
                        attr_type: AttributeType::String,
                        description: Description::plain("The greeting"),
                        constraint: AttributeConstraint::Computed,
                        ..Default::default()
                    },
                },
                ..Default::default()
            },
        })
    }

    async fn read<'a>(
        &self,
        diags: &mut Diagnostics,
        mut state: Self::State<'a>,
        _provider_meta_state: Self::ProviderMetaState<'a>,
    ) -> Option<Self::State<'a>> {
        let Value::Value(name) = &state.name else {
            diags.root_error_short("The name is missing");
            return None;
        };
        state.message = Value::Value(format!("Hello {name}!"));
        Some(state)
    }
}

struct HelloProvider;

#[async_trait]
impl Provider for HelloProvider {
    type Config<'a> = ValueEmpty;
    type MetaState<'a> = ValueEmpty;

    fn schema(&self, _diags: &mut Diagnostics) -> Option<Schema> {
        Some(Schema {
            version: 1,
            block: Block {
                description: Description::plain("Greetings"),
                ..Default::default()
            },
        })
    }

    fn get_data_sources(
        &self,
        _diags: &mut Diagnostics,
    ) -> Option<HashMap<String, Box<dyn DynamicDataSource>>> {
        // Terraform names are prefixed by the name of the provider: `hello_greeting`
        Some(map! {
            "greeting" => Greeting,
        })
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    serve("hello", HelloProvider).await
}
```

The [examples](https://github.com/aneoconsulting/tf-provider/tree/main/examples) directory has a provider with a resource, and another one with a function.

## Running a local provider

After `cargo build`, write a file `dev.tfrc` that tells Terraform where the provider is.
The path must be absolute:

```hcl
provider_installation {
  dev_overrides {
    "localhost/example/hello" = "/path/to/terraform-provider-hello/target/debug"
  }
  direct {}
}
```

Use the provider in a `main.tf`:

```hcl
terraform {
  required_providers {
    hello = {
      source = "localhost/example/hello"
    }
  }
}

data "hello_greeting" "world" {
  name = "world"
}

output "message" {
  value = data.hello_greeting.world.message
}
```

And run Terraform, without `terraform init`:

```sh
TF_CLI_CONFIG_FILE=dev.tfrc terraform apply
```

See the [documentation of Terraform](https://developer.hashicorp.com/terraform/cli/config/config-file#development-overrides-for-provider-developers) for more details.

## Logs

If the environment variable `PLUGIN_LOG_FILE` is set, the logs of the library and of the provider are appended to this file.
The provider can write its own logs with the [tracing](https://docs.rs/tracing) crate.

The variable is ignored if the provider installs its own tracing subscriber.
Such a subscriber must not write to the standard output, which is used to communicate with Terraform.

## Supported features

The library implements the version 6 of the Terraform plugin protocol:
- resources, including import, and upgrade of the state from a previous version of the schema
- moving a state from another resource type, or another provider (Terraform 1.8 or later, OpenTofu 1.10 or later)
- write-only attributes (Terraform 1.11 or later, OpenTofu 1.11 or later).
  For now, the provider must set them to null itself in the states it returns
- data sources
- ephemeral resources (Terraform 1.10 or later, OpenTofu 1.11 or later)
- functions (Terraform 1.8 or later)

The following are not supported yet:
- interrupting a running operation: it always runs until its end
- fractional numbers in `ValueNumber` and `ValueAny` (`Value<f64>` can be used instead)
