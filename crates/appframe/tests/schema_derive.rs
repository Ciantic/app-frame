#![allow(dead_code)]

use appframe::schema::Schema;
use appframe::schema::SchemaExpr;
use appframe::schema::SchemaField;
use appframe::schema::SchemaRegistry;
use appframe::sdk::render_ts_type;
use appframe::sdk::zod::EmitOptions;
use appframe::sdk::zod::TimestampTarget;
use appframe::sdk::zod::render as render_zod;
use appframe::validation::Validate;
use indexmap::IndexMap;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;

/// A documented user profile.
#[derive(Serialize, Schema)]
struct UserProfile {
    id: i32,
    display_name: String,
}

#[derive(Serialize, Schema)]
#[schema(inline)]
struct InlinePoint {
    x: f64,
    y: f64,
}

#[derive(Serialize, Schema)]
#[schema(name = "RenamedDto")]
struct OriginalDto {
    ok: bool,
}

#[test]
fn named_doc_inline_and_custom_name() {
    assert_eq!(
        UserProfile::schema(),
        SchemaExpr::named(
            "UserProfile",
            SchemaExpr::obj(
                vec![
                    SchemaField::new("id", SchemaExpr::Int, false),
                    SchemaField::new("display_name", SchemaExpr::String, false),
                ],
                None,
            ),
            Some("A documented user profile.".to_owned()),
        )
    );
    assert_eq!(
        InlinePoint::schema(),
        SchemaExpr::obj(
            vec![
                SchemaField::new("x", SchemaExpr::Number, false),
                SchemaField::new("y", SchemaExpr::Number, false),
            ],
            None,
        )
    );
    assert_eq!(
        OriginalDto::schema(),
        SchemaExpr::named(
            "RenamedDto",
            SchemaExpr::obj(
                vec![SchemaField::new("ok", SchemaExpr::Boolean, false)],
                None,
            ),
            None,
        )
    );
}

#[derive(Serialize, Schema)]
struct OptionVariants {
    #[serde(skip_serializing_if = "Option::is_none")]
    exact_opt: Option<String>,
    nullable_req: Option<String>,
    #[serde(default)]
    nullable_default: Option<String>,
    #[serde(default)]
    default_string: String,
}

#[test]
fn option_handling_avoids_double_exact_optional() {
    assert_eq!(
        OptionVariants::schema(),
        SchemaExpr::named(
            "OptionVariants",
            SchemaExpr::obj(
                vec![
                    SchemaField::new(
                        "exact_opt",
                        SchemaExpr::exact_optional(SchemaExpr::String),
                        false,
                    ),
                    SchemaField::new(
                        "nullable_req",
                        SchemaExpr::nullable(SchemaExpr::String),
                        false
                    ),
                    SchemaField::new(
                        "nullable_default",
                        SchemaExpr::nullable(SchemaExpr::String),
                        true,
                    ),
                    SchemaField::new("default_string", SchemaExpr::String, true),
                ],
                None,
            ),
            None,
        )
    );

    let zod = render_zod(&OptionVariants::schema(), TimestampTarget::default());
    assert!(zod.contains("exact_opt: z.exactOptional(z.string()),"));
    assert!(!zod.contains("z.exactOptional(z.exactOptional("));
    assert!(zod.contains("nullable_req: z.string().nullable(),"));
    assert!(zod.contains("nullable_default: z.exactOptional(z.string().nullable()),"));
    assert!(zod.contains("default_string: z.exactOptional(z.string()),"));
}

#[derive(Serialize, Validate, Schema)]
struct InnerMeta {
    #[validate(skip)]
    trace_id: String,
}

#[derive(Serialize, Schema)]
#[serde(rename_all = "camelCase")]
struct SerdeAttributesDto {
    first_name: String,
    #[serde(rename = "custom_key")]
    last_name: String,
    #[serde(skip)]
    internal_secret: String,
    #[serde(flatten)]
    meta: InnerMeta,
}

#[test]
fn serde_rename_skip_and_flatten() {
    assert_eq!(
        SerdeAttributesDto::schema(),
        SchemaExpr::named(
            "SerdeAttributesDto",
            SchemaExpr::obj(
                vec![
                    SchemaField::new("firstName", SchemaExpr::String, false),
                    SchemaField::new("custom_key", SchemaExpr::String, false),
                    SchemaField::new("trace_id", SchemaExpr::String, false),
                ],
                None,
            ),
            None,
        )
    );
}

#[derive(Serialize, Validate, Schema)]
struct ValidateDto {
    #[validate(email)]
    email: String,
    #[validate(length(min = 1, max = 50))]
    name: String,
    #[validate(range(min = 0, max = 100))]
    score: i32,
    #[validate(pattern("^[a-z]+$"))]
    slug: String,
    #[validate(skip)]
    ignored_skip: String,
    #[validate(dive)]
    ignored_dive: InnerMeta,
}

#[test]
fn validate_refinements() {
    assert_eq!(
        ValidateDto::schema(),
        SchemaExpr::named(
            "ValidateDto",
            SchemaExpr::obj(
                vec![
                    SchemaField::new("email", SchemaExpr::Email, false),
                    SchemaField::new(
                        "name",
                        SchemaExpr::max(SchemaExpr::min(SchemaExpr::String, 1), 50),
                        false,
                    ),
                    SchemaField::new(
                        "score",
                        SchemaExpr::max(SchemaExpr::min(SchemaExpr::Int, 0), 100),
                        false,
                    ),
                    SchemaField::new(
                        "slug",
                        SchemaExpr::regex(SchemaExpr::String, "^[a-z]+$", ""),
                        false,
                    ),
                    SchemaField::new("ignored_skip", SchemaExpr::String, false),
                    SchemaField::new("ignored_dive", InnerMeta::schema(), false),
                ],
                None,
            ),
            None,
        )
    );
}

#[derive(Serialize, Schema)]
#[serde(transparent)]
struct TransparentId(String);

#[derive(Serialize, Validate, Schema)]
#[schema(brand)]
struct BrandedEmail(#[validate(email)] String);

#[derive(Serialize, Schema)]
struct Pair(i32, bool);

#[test]
fn optional_tuple_slots_are_nullable_in_both_sdk_targets() {
    #[derive(Serialize, Schema)]
    struct Cue(Option<String>, bool);

    let schema = Cue::schema();
    let tuple = schema.unwrap_nominal();
    assert_eq!(
        render_ts_type(tuple, TimestampTarget::default()),
        "[string | null, boolean]"
    );
    assert_eq!(
        render_zod(tuple, TimestampTarget::default()),
        "z.tuple([z.string().nullable(), z.boolean()])"
    );
}

#[derive(Serialize, Schema)]
struct Marker;

#[test]
fn newtypes_tuples_and_unit_structs() {
    assert_eq!(
        TransparentId::schema(),
        SchemaExpr::named("TransparentId", SchemaExpr::String, None)
    );
    assert_eq!(
        BrandedEmail::schema(),
        SchemaExpr::brand_primitive("BrandedEmail", SchemaExpr::Email)
    );
    assert_eq!(
        Pair::schema(),
        SchemaExpr::named(
            "Pair",
            SchemaExpr::Tuple(vec![SchemaExpr::Int, SchemaExpr::Boolean]),
            None,
        )
    );
    assert_eq!(
        Marker::schema(),
        SchemaExpr::named("Marker", SchemaExpr::Null, None)
    );
}

#[derive(Serialize, Schema)]
#[serde(rename_all = "snake_case")]
enum UnitStatus {
    InProgress,
    Done,
}

#[derive(Serialize, Schema)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum InternalEvent {
    Ping,
    Message { body: String },
    Meta(InnerMeta),
}

#[derive(Serialize, Schema)]
#[serde(tag = "type", content = "payload", rename_all = "camelCase")]
enum AdjacentEvent {
    Empty,
    Count(i32),
    Pair(i32, String),
    Named { ok: bool },
}

#[derive(Serialize, Schema)]
#[serde(untagged)]
enum UntaggedValue {
    Empty,
    Text(String),
    Coords(f64, f64),
    Obj { flag: bool },
}

#[derive(Serialize, Schema)]
enum ExternalEnum {
    Unit,
    Single(i32),
    Multi(i32, bool),
    Struct { label: String },
}

#[test]
fn enum_representations() {
    assert_eq!(
        UnitStatus::schema(),
        SchemaExpr::named(
            "UnitStatus",
            SchemaExpr::Enum(vec!["in_progress".to_owned(), "done".to_owned()]),
            None,
        )
    );

    assert_eq!(
        InternalEvent::schema(),
        SchemaExpr::named(
            "InternalEvent",
            SchemaExpr::DiscriminatedUnion {
                discriminator: "kind".to_owned(),
                members: vec![
                    SchemaExpr::obj(
                        vec![SchemaField::new(
                            "kind",
                            SchemaExpr::Literal("ping".to_owned()),
                            false,
                        )],
                        None,
                    ),
                    SchemaExpr::obj(
                        vec![
                            SchemaField::new(
                                "kind",
                                SchemaExpr::Literal("message".to_owned()),
                                false,
                            ),
                            SchemaField::new("body", SchemaExpr::String, false),
                        ],
                        None,
                    ),
                    SchemaExpr::obj(
                        vec![
                            SchemaField::new("kind", SchemaExpr::Literal("meta".to_owned()), false,),
                            SchemaField::new("trace_id", SchemaExpr::String, false),
                        ],
                        None,
                    ),
                ],
            },
            None,
        )
    );

    assert_eq!(
        AdjacentEvent::schema(),
        SchemaExpr::named(
            "AdjacentEvent",
            SchemaExpr::DiscriminatedUnion {
                discriminator: "type".to_owned(),
                members: vec![
                    SchemaExpr::obj(
                        vec![SchemaField::new(
                            "type",
                            SchemaExpr::Literal("empty".to_owned()),
                            false,
                        )],
                        None,
                    ),
                    SchemaExpr::obj(
                        vec![
                            SchemaField::new(
                                "type",
                                SchemaExpr::Literal("count".to_owned()),
                                false,
                            ),
                            SchemaField::new("payload", SchemaExpr::Int, false),
                        ],
                        None,
                    ),
                    SchemaExpr::obj(
                        vec![
                            SchemaField::new("type", SchemaExpr::Literal("pair".to_owned()), false,),
                            SchemaField::new(
                                "payload",
                                SchemaExpr::Tuple(vec![SchemaExpr::Int, SchemaExpr::String]),
                                false,
                            ),
                        ],
                        None,
                    ),
                    SchemaExpr::obj(
                        vec![
                            SchemaField::new(
                                "type",
                                SchemaExpr::Literal("named".to_owned()),
                                false,
                            ),
                            SchemaField::new(
                                "payload",
                                SchemaExpr::obj(
                                    vec![SchemaField::new("ok", SchemaExpr::Boolean, false)],
                                    None,
                                ),
                                false,
                            ),
                        ],
                        None,
                    ),
                ],
            },
            None,
        )
    );

    assert_eq!(
        UntaggedValue::schema(),
        SchemaExpr::named(
            "UntaggedValue",
            SchemaExpr::Union(vec![
                SchemaExpr::Null,
                SchemaExpr::String,
                SchemaExpr::Tuple(vec![SchemaExpr::Number, SchemaExpr::Number]),
                SchemaExpr::obj(
                    vec![SchemaField::new("flag", SchemaExpr::Boolean, false)],
                    None,
                ),
            ]),
            None,
        )
    );

    assert_eq!(
        ExternalEnum::schema(),
        SchemaExpr::named(
            "ExternalEnum",
            SchemaExpr::Union(vec![
                SchemaExpr::Literal("Unit".to_owned()),
                SchemaExpr::obj(
                    vec![SchemaField::new("Single", SchemaExpr::Int, false)],
                    None,
                ),
                SchemaExpr::obj(
                    vec![SchemaField::new(
                        "Multi",
                        SchemaExpr::Tuple(vec![SchemaExpr::Int, SchemaExpr::Boolean]),
                        false,
                    )],
                    None,
                ),
                SchemaExpr::obj(
                    vec![SchemaField::new(
                        "Struct",
                        SchemaExpr::obj(
                            vec![SchemaField::new("label", SchemaExpr::String, false)],
                            None,
                        ),
                        false,
                    )],
                    None,
                ),
            ]),
            None,
        )
    );
}

#[derive(Serialize, Schema)]
struct ItemA {
    a: String,
}

#[derive(Serialize, Schema)]
struct ItemB {
    b: i32,
}

#[derive(Serialize, Schema)]
struct Page<T> {
    items: Vec<T>,
    total: u64,
}

#[test]
fn generic_struct_registers_without_conflict() {
    let mut reg = SchemaRegistry::empty();
    reg.register_type::<Page<ItemA>>().unwrap();
    reg.register_type::<Page<ItemB>>().unwrap();
    assert!(reg.find("PageItemA").is_some());
    assert!(reg.find("PageItemB").is_some());
}

#[derive(Serialize, Schema)]
struct TreeNode {
    value: String,
    #[schema(recursive)]
    children: Vec<TreeNode>,
    #[schema(recursive)]
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Box<TreeNode>>,
}

#[test]
fn recursive_struct_validates_and_renders() {
    let mut reg = SchemaRegistry::empty();
    reg.register_type::<TreeNode>().unwrap();
    reg.validate_refs().unwrap();

    let ts = appframe::sdk::emit_ts_types_module(&EmitOptions::default(), &reg);
    assert!(ts.contains("export type TreeNode = {"));
    assert!(ts.contains("children: TreeNode[];"));
    assert!(ts.contains("next?: TreeNode;"));

    let zod = render_zod(&TreeNode::schema(), TimestampTarget::default());
    assert!(zod.contains("get children()"));
    assert!(zod.contains("get next()"));
}

#[derive(Schema)]
struct StdCollectionsDto {
    hash_map: HashMap<String, i32>,
    btree_map: BTreeMap<String, bool>,
    index_map: IndexMap<String, f64>,
    hash_set: HashSet<String>,
    btree_set: BTreeSet<i32>,
    boxed: Box<String>,
    arced: Arc<i32>,
    cowed: Cow<'static, str>,
    pair: (String, i32),
}

#[test]
fn std_collections_and_wrappers_schema() {
    let SchemaExpr::Named { definition, .. } = StdCollectionsDto::schema() else {
        panic!("expected named schema");
    };
    let SchemaExpr::Object { fields, .. } = *definition else {
        panic!("expected object schema");
    };
    assert_eq!(fields.len(), 9);
    assert_eq!(
        fields[0].schema,
        SchemaExpr::Record {
            key: Box::new(SchemaExpr::String),
            value: Box::new(SchemaExpr::Int),
        }
    );
    assert_eq!(
        fields[1].schema,
        SchemaExpr::Record {
            key: Box::new(SchemaExpr::String),
            value: Box::new(SchemaExpr::Boolean),
        }
    );
    assert_eq!(
        fields[2].schema,
        SchemaExpr::Record {
            key: Box::new(SchemaExpr::String),
            value: Box::new(SchemaExpr::Number),
        }
    );
    assert_eq!(fields[3].schema, SchemaExpr::array(SchemaExpr::String));
    assert_eq!(fields[4].schema, SchemaExpr::array(SchemaExpr::Int));
    assert_eq!(fields[5].schema, SchemaExpr::String);
    assert_eq!(fields[6].schema, SchemaExpr::Int);
    assert_eq!(fields[7].schema, SchemaExpr::String);
    assert_eq!(
        fields[8].schema,
        SchemaExpr::Tuple(vec![SchemaExpr::String, SchemaExpr::Int])
    );
}
