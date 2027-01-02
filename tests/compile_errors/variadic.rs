//! Wrong usages of the option `variadic`

use tf_provider::schema::Schema;

#[derive(Schema)]
struct NotLast {
    #[tf(variadic)]
    rest: Vec<i64>,
    last: i64,
}

#[derive(Schema)]
struct VariadicBlock {
    #[tf(block, variadic)]
    nested: Vec<Inner>,
}

#[derive(Schema)]
struct Inner {
    field: i64,
}

#[derive(Schema)]
struct NotAList {
    #[tf(variadic)]
    rest: i64,
}

#[derive(Schema)]
struct Member(i64, #[tf(variadic)] Vec<i64>);

fn main() {}
