//! Structures that cannot be flattened

use tf_provider::{schema::Schema, value::*};

#[derive(Schema)]
struct Network {
    address: Value<String>,
}

#[derive(Schema)]
struct WithBlocks {
    #[tf(block)]
    networks: Vec<Network>,
}

#[derive(Schema)]
struct Pair(i64, String);

#[derive(Schema)]
struct Variadic {
    #[tf(variadic)]
    numbers: Vec<i64>,
}

#[derive(Schema)]
struct Tuple {
    #[tf(flatten)]
    pair: Pair,
}

#[derive(Schema)]
struct SameName {
    address: Value<String>,
    #[tf(flatten)]
    network: Network,
}

#[derive(Schema)]
struct SameNameAfter {
    #[tf(flatten)]
    network: Network,
    address: Value<String>,
}

#[derive(Schema)]
struct Twice {
    #[tf(flatten)]
    first: Network,
    #[tf(flatten)]
    second: Network,
}

#[derive(Schema)]
struct NotLast {
    #[tf(flatten)]
    numbers: Variadic,
    last: i64,
}

#[derive(Schema)]
struct Blocks {
    #[tf(flatten)]
    blocks: WithBlocks,
}

/// The blocks are also refused inside an attribute if they are flattened
#[derive(Schema)]
struct BlocksInAttribute {
    attribute: Value<FlattenedBlocks>,
}

#[derive(Schema)]
struct FlattenedBlocks {
    #[tf(flatten, block)]
    blocks: WithBlocks,
}

fn main() {}
