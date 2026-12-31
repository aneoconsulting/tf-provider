//! Structures that cannot be the arguments of a function, and arguments that can only be used by one

use tf_provider::schema::{FunctionSchema, Schema};

#[derive(Schema)]
struct Args {
    first: i64,
    #[tf(variadic)]
    rest: Vec<i64>,
}

#[derive(Schema)]
struct Nested {
    args: Args,
}

#[derive(Schema)]
struct Blocks {
    #[tf(block)]
    nested: Vec<Inner>,
}

#[derive(Schema)]
struct Inner {
    field: i64,
}

fn main() {
    let _ = FunctionSchema::of::<Args, i64>();
    let _ = FunctionSchema::of::<(i64, String), i64>();
    let _ = FunctionSchema::of::<Blocks, i64>();
    let _ = FunctionSchema::of::<Inner, Blocks>();
    let _ = Schema::of::<Args>();
}
