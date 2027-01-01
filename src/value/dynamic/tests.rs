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

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::de::DeserializeOwned;
use serde_bytes::ByteBuf;
use serde_json::json;

use super::*;
use crate::{
    Diagnostics, RawValue,
    schema::{
        AttributeConstraint, ValueLike,
        types::{AttributeInfo, FieldVisitor, Struct, StructType},
    },
    value::{MaybeUnknown, Value},
};

#[derive(Clone, Debug, PartialEq, crate::schema::Schema)]
struct Tree {
    name: Value<String>,
    #[tf(optional)]
    children: Value<Vec<Tree>>,
}

fn tree(name: &str, children: Value<Vec<Tree>>) -> Tree {
    Tree {
        name: Value::Value(name.into()),
        children,
    }
}

/// Value encoded by Terraform
fn encode(ty: serde_json::Value, value: impl Serialize) -> Vec<u8> {
    raw::to_vec(&(ByteBuf::from(ty.to_string()), value)).unwrap()
}

fn decode<T: DeserializeOwned + AttributeLike>(encoded: &[u8]) -> Result<Dynamic<T>, String> {
    let mut diags = Diagnostics::default();
    let raw = RawValue::MessagePack(encoded.to_vec());
    raw.deserialize(&mut diags)
        .ok_or_else(|| diags.errors[0].summary.to_string())
}

/// Type, and value, after having been encoded
fn encoded<T: Serialize + AttributeLike>(
    value: &Dynamic<T>,
) -> (serde_json::Value, serde_json::Value) {
    let encoded = raw::to_vec(value).unwrap();
    let (ty, value): (ByteBuf, _) = rmp_serde::from_slice(&encoded).unwrap();
    (serde_json::from_slice(&ty).unwrap(), value)
}

#[test]
fn keep_type() {
    let ty = json!(["list", "string"]);
    let mut value: Dynamic<Vec<String>> = decode(&encode(ty.clone(), ["a"])).unwrap();
    assert_eq!(value.value, ["a"]);
    assert_eq!(encoded(&value), (ty.clone(), json!(["a"])));
    value.push("b".into());
    assert_eq!(value.len(), 2);
    assert_eq!(encoded(&value), (ty.clone(), json!(["a", "b"])));

    let null: Dynamic<Value<Vec<String>>> = decode(&encode(ty.clone(), ())).unwrap();
    assert_eq!(null.value, Value::Null);
    assert_eq!(encoded(&null), (ty, json!(null)));
}

/// Two equal values are the same for all the collections, whatever their types
#[test]
fn compare() {
    let typed: Dynamic<Vec<String>> = decode(&encode(json!(["list", "string"]), ["a"])).unwrap();
    let values = [typed, Dynamic::new(vec!["a".into()])];
    assert_eq!(HashSet::from(values.clone()).len(), 1);
    assert_eq!(BTreeSet::from(values).len(), 1);
}

/// The type sent with the value is not one of its elements
#[test]
fn typed_collections() {
    #[derive(crate::schema::Schema)]
    struct State<T: AttributeLike> {
        field: Dynamic<T>,
    }
    fn decode<T: Serialize + DeserializeOwned + AttributeLike>(
        ty: &serde_json::Value,
        value: serde_json::Value,
    ) -> Result<T, String> {
        let mut diags = Diagnostics::default();
        let raw = [&b"\x81\xa5field"[..], &encode(ty.clone(), value)].concat();
        let state: Option<State<T>> = RawValue::MessagePack(raw).deserialize(&mut diags);
        state
            .map(|state| state.field.value)
            .ok_or_else(|| diags.errors[0].summary.to_string())
    }

    let ty = json!(["list", ["object", {"name": "string", "children": "dynamic"}]]);
    let list = json!([{"name": "a", "children": null}]);
    let trees = vec![tree("a", Value::Null)];
    assert_eq!(decode(&ty, list), Ok(Value::Value(trees)));
    assert_eq!(decode(&ty, json!(null)), Ok(Value::<Vec<Tree>>::Null));

    let ty = json!(["map", "number"]);
    let map = BTreeMap::from([("a".to_string(), 1)]);
    assert_eq!(decode(&ty, json!({"a": 1})), Ok(Some(map)));
    assert_eq!(decode(&ty, json!(null)), Ok(None::<BTreeMap<String, u16>>));

    let ty = json!(["tuple", ["number", "bool"]]);
    assert_eq!(decode(&ty, json!([1, true])), Ok(Some((1, true))));
    assert_eq!(decode(&ty, json!(null)), Ok(None::<(u16, bool)>));
}

#[test]
fn deduce_type() {
    let ty = json!(["tuple", ["string"]]);
    let mut value: Dynamic<Vec<String>> = decode(&encode(ty, ["a"])).unwrap();
    value.value.push("b".into());
    assert_eq!(
        encoded(&value),
        (json!(["list", "string"]), json!(["a", "b"]))
    );

    // The siblings can have different types
    let value = Dynamic::new(tree("a", Value::Value(vec![tree("b", Value::Null)])));
    let leaf = json!(["object", {"name": "string", "children": "dynamic"}]);
    let ty = json!(["object", {"name": "string", "children": ["tuple", [leaf]]}]);
    let json = json!({"name": "a", "children": [{"name": "b", "children": null}]});
    assert_eq!(encoded(&value), (ty, json));
}

/// The attributes that are not in the configuration must not be added
#[test]
fn missing_attributes() {
    let leaf = json!(["object", {"name": "string"}]);
    let ty = json!(["object", {"name": "string", "children": ["tuple", [leaf]]}]);
    let json = json!({"name": "a", "children": [{"name": "b"}]});
    let value: Dynamic<Tree> = decode(&encode(ty.clone(), &json)).unwrap();
    let expected = tree("a", Value::Value(vec![tree("b", Value::Null)]));
    assert_eq!(value.value, expected);
    assert_eq!(encoded(&value), (ty, json));
}

#[test]
fn numbers() {
    let number = |value: &str| encode(json!("number"), value);
    assert_eq!(decode::<f64>(&number("0.1")).unwrap().value, 0.1);
    let max = decode::<u64>(&number("18446744073709551615")).unwrap();
    assert_eq!(max.value, u64::MAX);
    assert_eq!(encoded(&max), (json!("number"), json!(u64::MAX)));
    assert_eq!(
        encoded(&Dynamic::new(0.1f32)),
        (json!("number"), json!("0.1"))
    );
    assert!(decode::<String>(&number("0.1")).is_err());
    assert!(decode::<Value<String>>(&number("0.1")).is_err());
    assert_eq!(
        decode::<f64>(&number("0.30000000000000000001")).unwrap_err(),
        "the number 0.30000000000000000001 is too large, or too precise"
    );
    let text: Dynamic<String> = decode(&encode(json!("string"), "0.1")).unwrap();
    assert_eq!(encoded(&text), (json!("string"), json!("0.1")));
    let any: Dynamic = decode(&encode(json!(["tuple", ["number"]]), ["5"])).unwrap();
    assert_eq!(any.value, ValueAny::List(vec![ValueAny::Number(5)]));
}

#[test]
fn null_and_unknown() {
    for (value, encoded) in [
        (ValueAny::Null, &[0xc0][..]),
        (ValueAny::Unknown, &[0xc7, 0, 0]),
    ] {
        assert_eq!(decode::<ValueAny>(encoded).unwrap().value, value);
        assert_eq!(raw::to_vec(&Dynamic::new(value)).unwrap(), encoded);
    }
    assert!(decode::<String>(&[0xc0]).is_err());
    assert_eq!(
        decode::<MaybeUnknown<String>>(&[0xc0]).unwrap_err(),
        "the value is required"
    );
    let ty = json!(["tuple", ["string", "string"]]);
    let list = encode(ty.clone(), (Value::<String>::Unknown, "a"));
    let value: Dynamic<Vec<Value<String>>> = decode(&list).unwrap();
    assert_eq!(value.value, [Value::Unknown, Value::Value("a".into())]);
    assert_eq!(raw::to_vec(&value).unwrap(), list);
}

#[test]
fn errors() {
    let tree = |ty, value| {
        let ty = json!(["tuple", [["object", {"name": "string", "children": ty}]]]);
        let value = json!([{"name": "a", "children": value}]);
        decode::<Vec<Tree>>(&encode(ty, value)).unwrap_err()
    };
    assert_eq!(
        tree(json!("number"), json!(3)),
        "invalid type: integer `3`, expected a sequence, at `[0].children`"
    );
    assert_eq!(
        tree(
            json!(["tuple", [["object", {"nam": "string"}]]]),
            json!([{"nam": "b"}])
        ),
        "unexpected attribute, at `[0].children[0].nam`"
    );
}

#[test]
fn too_many_elements() {
    let sent = encode(
        json!(["tuple", ["string", "string"]]),
        json!(["first", "second"]),
    );

    assert!(decode::<Value<(Value<String>, Value<String>)>>(&sent).is_ok());
    let error = decode::<Value<(Value<String>,)>>(&sent).unwrap_err();
    assert!(error.contains("invalid length 2"), "{error}");
}

#[test]
fn json() {
    let json = r#"{"type": ["set", "number"], "value": [1.5]}"#;
    let value: Dynamic<Vec<f64>> = serde_json::from_str(json).unwrap();
    assert_eq!(value.value, [1.5]);
    assert_eq!(encoded(&value).0, json!(["set", "number"]));
}

#[derive(Clone, Debug, PartialEq, crate::schema::Schema)]
struct Outer {
    #[tf(optional)]
    direct: Dynamic<Value<Vec<String>>>,
    #[tf(optional)]
    wrapped: Option<Box<Dynamic<Vec<String>>>>,
    any: Dynamic,
    #[tf(optional)]
    list: Value<Vec<Dynamic<Value<Vec<String>>>>>,
    name: Value<String>,
}

/// Terraform sends a single type, that contains the ones of the nested values
#[test]
fn nested() {
    let list = json!(["list", "string"]);
    let mut types = json!({
        "direct": list, "wrapped": ["set", "string"], "any": ["map", "number"],
        "list": ["tuple", [list, ["tuple", ["string"]], list]], "name": "string",
    });
    let mut json = json!({
        "direct": ["a"], "wrapped": ["b"], "any": {"c": 1}, "list": [["d"], ["e"], null], "name": "f",
    });
    let sent = encode(json!(["object", types]), &json);
    let mut value: Dynamic<Outer> = decode(&sent).unwrap();
    assert_eq!(value.value.direct.value, Value::Value(vec!["a".into()]));
    assert_eq!(encoded(&value), (json!(["object", types]), json.clone()));

    // The other parts keep their type, even if the elements of the tuple do not match anymore
    value.value.name = Value::Null;
    value.value.any = Dynamic::new(ValueAny::List(vec![ValueAny::Bool(true)]));
    types["any"] = json!(["tuple", ["bool"]]);
    json["any"] = json!([true]);
    json["name"] = json!(null);
    let Value::Value(nested) = &mut value.value.list else {
        panic!("no list");
    };
    nested.remove(1);
    types["list"] = json!(["tuple", [list, "dynamic"]]);
    json["list"] = json!([["d"], null]);
    assert_eq!(encoded(&value), (json!(["object", types]), json));
}

#[test]
fn nested_missing_and_unknown() {
    let ty = json!(["object", {"direct": "dynamic", "any": "string"}]);
    let sent = encode(
        ty,
        BTreeMap::from([
            ("direct", Value::<String>::Unknown),
            ("any", Value::Unknown),
        ]),
    );
    let value: Dynamic<Outer> = decode(&sent).unwrap();
    assert_eq!(value.value.direct.value, Value::Unknown);
    assert_eq!(value.value.any.value, ValueAny::Unknown);
    assert_eq!(value.value.wrapped, None);
    assert_eq!(value.value.list, Value::Null);

    let double: Dynamic<Dynamic<Vec<String>>> =
        decode(&encode(json!(["set", "string"]), ["a"])).unwrap();
    assert_eq!(encoded(&double), (json!(["set", "string"]), json!(["a"])));
}

#[test]
fn nested_errors() {
    let ty = json!(["object", {"list": ["tuple", [["tuple", ["number"]]]]}]);
    assert_eq!(
        decode::<Outer>(&encode(ty, json!({"list": [[1]]}))).unwrap_err(),
        "invalid type: integer `1`, expected a string, at `list[0][0]`"
    );
}

#[derive(Debug, PartialEq, crate::schema::Schema)]
struct Generic<T> {
    #[tf(optional)]
    value: Value<Dynamic<T>>,
}

/// Structure that does not use the generated code
#[derive(Debug, PartialEq, Deserialize)]
struct Manual {
    name: Value<String>,
    generic: (Generic<Vec<String>>, BTreeMap<String, Dynamic>),
}
impl ValueLike for Manual {
    type Type = Struct<Self>;
}
impl StructType for Manual {
    fn fields(visitor: FieldVisitor<'_, Self>) {
        visitor
            .attribute(
                AttributeInfo::new("name", AttributeConstraint::Optional),
                |v| &v.name,
            )
            .attribute(
                AttributeInfo::new("generic", AttributeConstraint::Required),
                |v| &v.generic,
            );
    }
}

/// The missing attributes, and the nested types do not depend on the implementation of `Deserialize`
#[test]
fn complete() {
    let (set, list) = (json!(["set", "string"]), json!(["list", "bool"]));
    let ty = json!(["object", {"generic": ["tuple", [
        ["object", {"value": set}], ["object", {"a": list}]
    ]]}]);
    let json = json!({"generic": [{"value": ["b"]}, {"a": [true]}]});
    let value: Dynamic<Manual> = decode(&encode(ty, json)).unwrap();
    assert_eq!(value.name, Value::Null);
    let (generic, map) = &value.generic;
    let Value::Value(nested) = &generic.value else {
        panic!("no value");
    };
    assert_eq!(nested.value, ["b"]);
    assert_eq!(map["a"].value, ValueAny::List(vec![ValueAny::Bool(true)]));
}

#[test]
fn declared_type() {
    fn ty<T: Serialize + AttributeLike>(value: T) -> serde_json::Value {
        encoded(&Dynamic::new(value)).0
    }
    #[derive(crate::schema::Schema)]
    struct Leaf {
        name: Value<String>,
        sizes: Value<BTreeMap<String, Value<f64>>>,
    }
    let leaf = |name| Leaf {
        name,
        sizes: Value::Null,
    };
    let object = json!(["object", {"name": "string", "sizes": ["map", "number"]}]);
    assert_eq!(ty(leaf(Value::Null)), object);
    assert_eq!(ty(vec![leaf(Value::Null)]), json!(["list", object]));
    assert_eq!(ty(Vec::<Leaf>::new()), json!(["list", object]));
    assert_eq!(ty(BTreeMap::<String, i64>::new()), json!(["map", "number"]));
    assert_eq!(ty(Vec::<Tree>::new()), json!(["tuple", []]));

    // The nested values have their own type
    let nested = (
        Dynamic::new(vec![true]),
        vec![Dynamic::from(1), Dynamic::from(2)],
        BTreeMap::from([("a".to_string(), Dynamic::new(ValueAny::List(vec![])))]),
        Value::<String>::Null,
    );
    assert_eq!(
        ty(nested),
        json!(["tuple", [
            ["list", "bool"], ["tuple", ["number", "number"]],
            ["object", {"a": ["tuple", []]}], "string",
        ]])
    );
}

/// Number without any limit, that is a string for serde
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Decimal(String);
impl ValueLike for Decimal {
    type Type = crate::schema::types::Number;
}

#[test]
fn written_numbers() {
    let number = json!("number");
    let decimal = Dynamic::new(Decimal("0.1".into()));
    assert_eq!(encoded(&decimal), (number.clone(), json!("0.1")));
    let min = Dynamic::new(i128::MIN);
    assert_eq!(encoded(&min), (number, json!(i128::MIN.to_string())));
    assert_eq!(decode(&raw::to_vec(&min).unwrap()), Ok(min));

    // Even without the generated code
    #[derive(Serialize)]
    struct Manual {
        x: f64,
        keys: BTreeMap<u8, f32>,
    }
    let manual = Manual {
        x: 0.1,
        keys: BTreeMap::from([(1, 0.1)]),
    };
    let value: serde_json::Value = rmp_serde::from_slice(&raw::to_vec(&manual).unwrap()).unwrap();
    assert_eq!(value, json!({"x": "0.1", "keys": {"1": "0.1"}}));
}

/// Text that counts how many times it is serialized
#[derive(Clone, Default)]
struct Counted(std::rc::Rc<std::cell::Cell<usize>>);
impl Serialize for Counted {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.set(self.0.get() + 1);
        serializer.serialize_str("a")
    }
}
impl ValueLike for Counted {
    type Type = crate::schema::types::String;
}

/// The nested values are neither serialized, nor typed on their own
#[test]
fn nested_once() {
    let counted = Counted::default();
    let list = Dynamic::new(vec![counted.clone()]);
    let nested = Dynamic::new((Dynamic::new((list,)), Dynamic::new(Value::<String>::Null)));
    let ty = json!(["tuple", [["tuple", [["list", "string"]]], "dynamic"]]);
    assert_eq!(encoded(&nested), (ty, json!([[["a"]], null])));
    assert_eq!(counted.0.get(), 1);
    let null = Dynamic::new(Dynamic::new(Value::<String>::Null));
    assert_eq!(raw::to_vec(&null).unwrap(), [0xc0]);
}

/// The other serializers do not know the dynamic values
#[test]
fn nested_with_other_serializers() {
    let kept = decode(&encode(json!(["set", "string"]), ["a"])).unwrap();
    let value: Dynamic<(Dynamic<Vec<String>>, Dynamic<f64>)> =
        Dynamic::new((kept, Dynamic::new(0.1)));
    let mut diags = Diagnostics::default();
    let state = RawValue::serialize_private_state(&mut diags, &value).unwrap();
    let decoded: Dynamic<(Dynamic<Vec<String>>, Dynamic<f64>)> =
        RawValue::deserialize_private_state(&mut diags, &state).unwrap();
    assert_eq!(decoded, value);
    assert_eq!(encoded(&decoded), encoded(&value));
    let ty = json!(["tuple", [["set", "string"], "number"]]).to_string();
    assert_eq!(
        serde_json::to_value(&value).unwrap(),
        json!([ty.as_bytes(), [["a"], "0.1"]])
    );
}

#[derive(Clone, Debug, PartialEq, crate::schema::Schema)]
struct Parts {
    #[tf(optional)]
    names: Value<Vec<Value<String>>>,
    #[tf(optional)]
    nested: Dynamic<Value<Vec<Value<String>>>>,
    #[tf(optional)]
    any: Dynamic,
    #[tf(optional)]
    size: Value<f64>,
    #[tf(optional)]
    children: Value<Vec<Value<Parts>>>,
}

type Texts = Vec<Value<String>>;
type Any = serde_json::Value;

fn texts(values: &[&str]) -> Texts {
    values.iter().map(|v| Value::Value(v.to_string())).collect()
}

/// The type, and the value sent by Terraform are sent back if nothing has changed
fn check_unchanged<T: Serialize + DeserializeOwned + AttributeLike>(sent: &[(Any, Any)]) {
    for (ty, json) in sent {
        let value: Dynamic<T> =
            decode(&encode(ty.clone(), json)).unwrap_or_else(|err| panic!("{ty} {json}: {err}"));
        assert_eq!(encoded(&value), (ty.clone(), json.clone()));
    }
}

#[test]
fn unchanged() {
    let string = json!("string");
    let collections = |element: Any| {
        [
            (json!(["list", element]), json!([])),
            (json!(["set", element]), json!([])),
            (json!(["tuple", []]), json!([])),
            (json!(["list", element]), json!(null)),
            (json!(["list", element]), json!([null])),
            (json!(["set", element]), json!([null])),
            (json!(["tuple", [element, element]]), json!([null, null])),
            (json!(["tuple", ["dynamic"]]), json!([null])),
            (json!(["list", "dynamic"]), json!([])),
        ]
    };
    // `Vec` does not support null
    let not_null = |sent: &[(Any, Any)]| -> Vec<_> {
        sent.iter()
            .filter(|(_, json)| !json.is_null())
            .cloned()
            .collect()
    };
    let texts = [
        (json!(["list", string]), json!(["a", null])),
        (json!(["set", string]), json!(["a"])),
        (json!(["tuple", [string, "dynamic"]]), json!(["a", null])),
    ];
    check_unchanged::<Texts>(&not_null(&collections(string.clone())));
    check_unchanged::<Value<Texts>>(&texts);
    check_unchanged::<Value<Texts>>(&collections(string.clone()));
    check_unchanged::<Dynamic<Value<Texts>>>(&texts);
    check_unchanged::<Dynamic<Dynamic<Value<Texts>>>>(&texts);
    check_unchanged::<Option<Box<Dynamic<Value<Texts>>>>>(&texts);
    for element in [json!(["list", string]), json!(["object", {"a": string}])] {
        check_unchanged::<Vec<Dynamic>>(&not_null(&collections(element.clone())));
        check_unchanged::<Dynamic>(&collections(element));
    }
    // The elements of a list have the same type, contrary to the ones of a tuple
    check_unchanged::<Vec<Dynamic<Value<Texts>>>>(&[
        (json!(["list", ["set", string]]), json!([["a"], null, []])),
        (json!(["set", ["list", string]]), json!([["a"], ["b"]])),
        (
            json!([
                "tuple",
                [["set", string], ["list", string], ["tuple", [string]]]
            ]),
            json!([["a"], null, ["b"]]),
        ),
    ]);
    check_unchanged::<BTreeMap<String, Dynamic<Value<Texts>>>>(&[
        (
            json!(["map", ["set", string]]),
            json!({"a": ["a"], "b": null}),
        ),
        (json!(["map", ["set", string]]), json!({})),
        (json!(["object", {}]), json!({})),
        (
            json!(["object", {"a": ["set", string], "b": ["tuple", []]}]),
            json!({"a": ["a"], "b": []}),
        ),
    ]);
    check_unchanged::<(Dynamic<Value<Texts>>, Dynamic, Value<f64>)>(&[
        (
            json!(["tuple", [["set", string], ["map", "bool"], "number"]]),
            json!([["a"], {"b": true}, "0.1"]),
        ),
        (
            json!(["tuple", ["dynamic", "bool", "number"]]),
            json!([null, null, null]),
        ),
    ]);
}

#[test]
fn unchanged_structures() {
    let child = json!(["object", {"names": ["tuple", ["string"]], "nested": ["set", "string"]}]);
    let object = |types: Any| json!(["object", types]);
    check_unchanged::<Value<Parts>>(&[
        (object(json!({})), json!({})),
        (object(json!({"names": ["list", "string"]})), json!(null)),
        // Null attributes are not the same as missing ones
        (
            object(json!({"names": "dynamic", "nested": "dynamic"})),
            json!({"names": null, "nested": null}),
        ),
        (
            object(json!({"names": ["list", "string"], "nested": ["set", "string"]})),
            json!({"names": null, "nested": null}),
        ),
        (
            object(json!({"size": "number", "any": ["list", "string"]})),
            json!({"size": "0.1", "any": ["1"]}),
        ),
        (
            object(json!({"children": ["list", child]})),
            json!({"children": [{"names": ["a"], "nested": ["b"]}, {"names": ["c"], "nested": []}, null]}),
        ),
        (
            object(json!({"children": ["tuple", [child, object(json!({}))]], "any": child})),
            json!({"children": [{"names": ["a"], "nested": ["b"]}, {}], "any": {"names": ["a"], "nested": null}}),
        ),
        // The attributes of a map have the same type
        (
            json!(["map", ["list", "string"]]),
            json!({"names": ["a"], "nested": ["b"]}),
        ),
        (json!(["map", ["list", "string"]]), json!({})),
        (
            object(json!({"children": ["list", ["map", ["set", "string"]]]})),
            json!({"children": [{"nested": ["a"]}, {}]}),
        ),
    ]);
}

#[test]
fn unchanged_unknown() {
    let ty = json!(["object", {"names": ["tuple", ["string"]], "nested": ["set", "string"], "any": ["list", "bool"], "children": ["list", ["object", {}]]}]);
    let unknown = Value::<String>::Unknown;
    for attribute in ["names", "nested", "any", "children"] {
        let ty = json!(["object", {attribute: ty[1][attribute]}]);
        let sent = encode(ty, BTreeMap::from([(attribute, unknown.clone())]));
        let value: Dynamic<Value<Parts>> = decode(&sent).unwrap();
        assert_eq!(raw::to_vec(&value).unwrap(), sent, "{attribute}");
    }
    for ty in [
        json!("string"),
        json!(["set", "string"]),
        json!(["object", {}]),
    ] {
        let sent = encode(ty, &unknown);
        let value: Dynamic<Dynamic> = decode(&sent).unwrap();
        assert_eq!(raw::to_vec(&value).unwrap(), sent);
    }
}

/// The parts that have not changed keep the type that was received
#[test]
fn partial_change() {
    let child = json!(["object", {"names": ["tuple", ["string"]], "nested": ["set", "string"]}]);
    let types = json!({
        "names": ["tuple", ["string"]], "nested": ["set", "string"], "children": ["tuple", [child]],
    });
    let sent = encode(
        json!(["object", types]),
        json!({"names": ["a"], "nested": ["b"], "children": [{"names": ["c"], "nested": ["d"]}]}),
    );
    let original: Dynamic<Parts> = decode(&sent).unwrap();
    let check = |change: fn(&mut Parts), expected: &[(&str, Any)]| {
        let mut value = original.clone();
        change(&mut value);
        let mut types = types.clone();
        for (name, ty) in expected {
            types[name] = ty.clone();
        }
        // The unknown values cannot be represented in JSON
        let raw = raw::to_vec(&value).unwrap();
        let Plain::Dynamic(ty, _) = rmp_serde::from_slice(&raw).unwrap() else {
            panic!("no type");
        };
        let ty: Any = serde_json::from_str(&ty.to_string()).unwrap();
        assert_eq!(ty, json!(["object", types]));
    };
    let list = json!(["list", "string"]);
    check(|_| {}, &[]);
    // A new value takes the type that was received there if it has none
    check(|v| v.nested = Value::Value(texts(&["x", "y"])).into(), &[]);
    check(|v| v.nested = Value::Null.into(), &[]);
    check(|v| v.names = Value::Null, &[]);
    check(|v| v.names = Value::Unknown, &[]);
    check(|v| v.names = Value::Value(texts(&["x"])), &[]);
    check(
        |v| v.names = Value::Value(texts(&["x", "y"])),
        &[("names", list.clone())],
    );
    check(
        |v| v.names = Value::Value(vec![]),
        &[("names", list.clone())],
    );
    // The missing attributes are only added with a value
    check(|v| v.size = Value::Value(0.1), &[("size", json!("number"))]);
    check(
        |v| v.any = ValueAny::List(vec![ValueAny::Bool(true)]).into(),
        &[("any", json!(["tuple", ["bool"]]))],
    );
    check(
        |v| {
            let child = Parts {
                names: Value::Value(vec![]),
                ..parts()
            };
            v.children = Value::Value(vec![Value::Value(child)]);
        },
        &[(
            "children",
            json!(["tuple", [["object", {"names": list, "nested": ["set", "string"]}]]]),
        )],
    );
}

fn parts() -> Parts {
    Parts {
        names: Value::Null,
        nested: Value::Null.into(),
        any: ValueAny::Null.into(),
        size: Value::Null,
        children: Value::Null,
    }
}

/// The type received with a value is stronger than the one of the place where it is moved
#[test]
fn moved() {
    let set = json!(["set", "string"]);
    let list = json!(["list", "string"]);
    let tuple = json!(["tuple", ["string"]]);
    let receive = |ty: &Any| decode::<Value<Texts>>(&encode(ty.clone(), ["x"])).unwrap();
    for (outer, inner) in [(&set, &list), (&list, &tuple), (&tuple, &set), (&set, &set)] {
        let ty = |nested: &Any| json!(["object", {"names": tuple, "nested": nested}]);
        let sent = encode(ty(outer), json!({"names": ["a"], "nested": ["b"]}));
        let mut value: Dynamic<Parts> = decode(&sent).unwrap();
        value.nested = receive(inner);
        assert_eq!(encoded(&value).0, ty(inner));

        // The same type is sent for a new value, and when it is read again
        let new = Dynamic::new(Parts {
            nested: receive(inner),
            ..parts()
        });
        assert_eq!(&encoded(&new).0[1]["nested"], inner);
        let again: Dynamic<Parts> = decode(&raw::to_vec(&value).unwrap()).unwrap();
        assert_eq!(encoded(&again), encoded(&value));

        // It is also used if the value has been modified since then
        value.nested.value = Value::Null;
        assert_eq!(encoded(&value).0, ty(inner));
    }

    // All the elements of a collection must have the same type
    let sent = encode(json!(["list", set]), [["a"], ["b"]]);
    let mut value: Dynamic<Vec<Dynamic<Value<Texts>>>> = decode(&sent).unwrap();
    value[1] = receive(&set);
    assert_eq!(encoded(&value).0, json!(["list", set]));
    value[1] = receive(&tuple);
    assert_eq!(encoded(&value).0, json!(["tuple", [set, tuple]]));
    value[0] = receive(&tuple);
    assert_eq!(encoded(&value).0, json!(["list", tuple]));

    let sent = encode(json!(["map", set]), json!({"a": ["a"]}));
    let mut value: Dynamic<BTreeMap<String, Dynamic<Value<Texts>>>> = decode(&sent).unwrap();
    value.insert("b".into(), receive(&list));
    assert_eq!(encoded(&value).0, json!(["object", {"a": set, "b": list}]));
    value.insert("a".into(), receive(&list));
    assert_eq!(encoded(&value).0, json!(["map", list]));
    value.clear();
    assert_eq!(encoded(&value).0, json!(["map", set]));

    // The elements of a tuple cannot be matched after a removal
    let sent = encode(json!(["tuple", [set, tuple, set]]), [["a"], ["b"], ["c"]]);
    let mut value: Dynamic<Vec<Dynamic<Value<Texts>>>> = decode(&sent).unwrap();
    value.remove(0);
    value.push(receive(&tuple));
    value.push(receive(&set));
    assert_eq!(
        encoded(&value).0,
        json!(["tuple", [list, list, tuple, set]])
    );

    // A nested value does not know its type without the outer one
    let nested = decode::<Parts>(&encode(
        json!(["object", {"nested": set}]),
        json!({"nested": ["a"]}),
    ));
    assert_eq!(encoded(&nested.unwrap().value.nested).0, list);
    let double: Dynamic<Dynamic<Value<Texts>>> = Dynamic::new(receive(&set));
    assert_eq!(encoded(&double).0, set);
}

/// A list keeps its kind if all its elements change in the same way
#[test]
fn changed_elements() {
    let object = |types: Any| json!(["object", types]);
    let ty = json!(["list", object(json!({"names": ["list", "string"]}))]);
    let sent = encode(ty, json!([{"names": ["a"]}, {"names": ["b"]}]));
    let mut value: Dynamic<Vec<Parts>> = decode(&sent).unwrap();
    value[0].size = Value::Value(1.);
    let old = object(json!({"names": ["list", "string"]}));
    let new = object(json!({"names": ["list", "string"], "size": "number"}));
    assert_eq!(encoded(&value).0, json!(["tuple", [new, old]]));
    value[1].size = Value::Unknown;
    value[1].size = Value::Value(2.);
    assert_eq!(encoded(&value).0, json!(["list", new]));

    // The declared type is used if the elements can only have this one
    #[derive(Debug, PartialEq, crate::schema::Schema)]
    struct Simple {
        name: Value<String>,
        #[tf(optional)]
        size: Value<i64>,
    }
    let ty = json!(["list", object(json!({"name": "string"}))]);
    let sent = encode(ty, json!([{"name": "a"}, {"name": "b"}]));
    let mut value: Dynamic<Vec<Simple>> = decode(&sent).unwrap();
    value[0].size = Value::Value(1);
    let full = object(json!({"name": "string", "size": "number"}));
    let json = json!([{"name": "a", "size": 1}, {"name": "b", "size": null}]);
    assert_eq!(encoded(&value), (json!(["list", full]), json));
}

/// A value whose type is dynamic can be sent with its own type inside another one
#[test]
fn nested_types() {
    let list = json!(["list", "string"]);
    let set = json!(["set", "string"]);
    let any = json!("dynamic");
    let pair = |ty: &Any, value: Any| (ByteBuf::from(ty.to_string()), value);

    let sent = encode(
        json!(["tuple", [any, any, set]]),
        (pair(&set, json!(["a"])), (), ["b"]),
    );
    let mut value: Dynamic<Vec<Dynamic<Value<Texts>>>> = decode(&sent).unwrap();
    assert_eq!(
        encoded(&value),
        (
            json!(["tuple", [set, any, set]]),
            json!([["a"], null, ["b"]])
        )
    );
    // It becomes a part of the outer type, as if it was sent by Terraform
    assert_eq!(encoded(&value[0]).0, list);
    assert_eq!(
        encoded(&decode::<Vec<Value<Texts>>>(&sent).unwrap()),
        encoded(&value)
    );
    value.swap(0, 1);
    assert_eq!(encoded(&value).0, json!(["tuple", [set, list, set]]));

    for (first, second, expected) in [
        (&set, &set, json!(["list", set])),
        (&set, &list, json!(["tuple", [set, list]])),
    ] {
        let pairs = [pair(first, json!(["a"])), pair(second, json!([]))];
        let sent = encode(json!(["list", any]), pairs);
        let value: Dynamic<Vec<Dynamic<Value<Texts>>>> = decode(&sent).unwrap();
        assert_eq!(encoded(&value), (expected, json!([["a"], []])));
    }

    let object = json!(["object", {"nested": set, "size": "number"}]);
    let sent = encode(
        json!(["object", {"nested": any, "any": any, "children": ["tuple", [any]]}]),
        BTreeMap::from([
            ("nested", raw_plain(pair(&set, json!(["a"])))),
            (
                "any",
                raw_plain(pair(&json!(["tuple", [any]]), json!([null]))),
            ),
            (
                "children",
                raw_plain([pair(&object, json!({"nested": ["b"], "size": "0.1"}))]),
            ),
        ]),
    );
    let value: Dynamic<Value<Parts>> = decode(&sent).unwrap();
    let Value::Value(parts) = &value.value else {
        panic!("no value");
    };
    assert_eq!(parts.any.value, ValueAny::List(vec![ValueAny::Null]));
    let types = json!({"nested": set, "any": ["tuple", [any]], "children": ["tuple", [object]]});
    let json =
        json!({"nested": ["a"], "any": [null], "children": [{"nested": ["b"], "size": "0.1"}]});
    assert_eq!(encoded(&value), (json!(["object", types]), json));

    // The other types also accept it
    let sent = encode(
        json!(["tuple", [any]]),
        [pair(&json!("string"), json!("a"))],
    );
    assert_eq!(decode::<Texts>(&sent).unwrap().value, texts(&["a"]));
    let nested = encode(
        json!(["tuple", [["tuple", [any]]]]),
        [[pair(&json!("string"), json!("a"))]],
    );
    let expected = ValueAny::List(vec![ValueAny::List(vec![ValueAny::String("a".into())])]);
    assert_eq!(decode::<ValueAny>(&nested).unwrap().value, expected);

    // The type can be given several times, but it cannot be missing, nor wrong
    let double = encode(any.clone(), pair(&set, json!(["a"])));
    assert_eq!(
        encoded(&decode::<Texts>(&double).unwrap()),
        (set.clone(), json!(["a"]))
    );
    let null = decode::<Value<Texts>>(&encode(any.clone(), ())).unwrap();
    assert_eq!(raw::to_vec(&null).unwrap(), [0xc0]);
    let json = json!({"type": any, "value": ["a"]});
    let json = serde_json::from_value::<Dynamic<Texts>>(json).unwrap_err();
    assert_eq!(json.to_string(), "expected a value with its type");
    let missing = encode(json!(["tuple", [any]]), [["a"]]);
    assert_eq!(
        decode::<Vec<Dynamic>>(&missing).unwrap_err(),
        "expected a value with its type"
    );
    let wrong = encode(json!(["tuple", [any]]), [pair(&set, json!([true]))]);
    assert_eq!(
        decode::<Vec<Dynamic>>(&wrong).unwrap_err(),
        "the value does not have the type \"string\""
    );
    let refused = encode(
        json!(["tuple", [any]]),
        [pair(&json!(["set", "bool"]), json!([true]))],
    );
    assert_eq!(
        decode::<Vec<Dynamic<Texts>>>(&refused).unwrap_err(),
        "invalid type: boolean `true`, expected a string, at `[0][0]`"
    );
}

/// Values of different types in the same collection
fn raw_plain(value: impl Serialize) -> Plain<'static> {
    crate::encoding::ser::to_plain(&value).unwrap()
}

/// A type that contains a dynamic value can be implemented by hand
#[test]
fn wrapper() {
    #[derive(Serialize, serde::Deserialize)]
    struct Wrapper(Dynamic<Value<String>>);
    impl ValueLike for Wrapper {
        type Type = crate::schema::types::Dynamic<Value<String>>;
    }
    #[derive(crate::schema::Schema)]
    struct State {
        value: Wrapper,
    }

    let sent = [&b"\x81\xa5value"[..], &encode(json!("string"), "a")].concat();
    let raw = RawValue::MessagePack(sent);
    let mut diags = Diagnostics::default();
    let state: State = raw.deserialize(&mut diags).unwrap();
    assert_eq!(state.value.0.value, Value::Value("a".into()));
    assert_eq!(RawValue::serialize(&mut diags, &state), Some(raw));
}
