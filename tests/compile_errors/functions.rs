//! Types that cannot be the arguments, or the result, of a function

use tf_provider::schema::{FunctionSchema, Schema};

#[derive(Schema)]
struct Blocks {
    #[tf(block)]
    nested: Vec<Inner>,
    #[tf(variadic)]
    rest: Vec<i64>,
}

#[derive(Schema)]
struct Inner {
    field: i64,
}

fn main() {
    let _ = FunctionSchema::of::<(i64, String), i64>("");
    let _ = FunctionSchema::of::<Blocks, i64>("");
    let _ = FunctionSchema::of::<Inner, Blocks>("");
}
