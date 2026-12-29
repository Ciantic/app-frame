use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::Request;
use appframe::api::Router;
use appframe::api::StatusCode;
use appframe::api::http_route;
use appframe::db::Patch;
use appframe::http::CompiledRouter;
use appframe::http::error_to_response;
use appframe::schema::Schema;
use appframe::sdk::zod::TimestampTarget;
use appframe::sdk::zod::render as render_zod;
use appframe::validation::Validate;
use appframe::validation::ValidateFields;
use appframe::validation::ValidationContext;
use appframe::validation::ValidationError;
use appframe::validation::ValidationErrors;
use serde::Deserialize;
use serde::Serialize;

#[derive(Validate)]
struct RulesDto {
    #[validate(email)]
    email: String,
    #[validate(uuid)]
    id: String,
    #[validate(uuidv7)]
    event_id: String,
    #[validate(non_empty)]
    title: String,
    #[validate(trimmed_non_empty)]
    bio: String,
    #[validate(length(min = 2, max = 4))]
    nick: String,
    #[validate(length(min = 1, max = 2))]
    tags: Vec<String>,
    #[validate(range(min = -5, max = 10))]
    delta: i32,
    #[validate(range(min = 0.0, max = 1.0))]
    ratio: f64,
    #[validate(finite)]
    weight: f64,
    #[validate(pattern("^[a-z]+$"))]
    slug: String,
    #[validate(pattern(
        regex = "^[A-Z]{2}$",
        code = "country_code",
        message = "must be two uppercase letters"
    ))]
    country: String,
}

#[test]
fn built_in_rules_accept_valid_and_reject_invalid_values() {
    let valid_v7 = uuid::Uuid::now_v7().to_string();
    let valid_v4 = uuid::Uuid::from_u128(0x1234).to_string();
    let ok = RulesDto {
        email: "Alice+tag@sub.example.com".to_owned(),
        id: valid_v4.clone(),
        event_id: valid_v7.clone(),
        title: "hello".to_owned(),
        bio: " x ".to_owned(),
        nick: "ää".to_owned(),
        tags: vec!["a".to_owned()],
        delta: -5,
        ratio: 0.5,
        weight: 42.5,
        slug: "abc".to_owned(),
        country: "FI".to_owned(),
    };
    assert!(ok.validate().is_ok());

    let bad = RulesDto {
        email: "a..b@example.com".to_owned(),
        id: "not-a-uuid".to_owned(),
        event_id: valid_v4,
        title: String::new(),
        bio: "   \t\n ".to_owned(),
        nick: "ä".to_owned(),
        tags: vec![],
        delta: -6,
        ratio: f64::NAN,
        weight: f64::INFINITY,
        slug: "ABC123".to_owned(),
        country: "fi".to_owned(),
    };
    let errs = bad.validate().unwrap_err();
    let pairs: Vec<(&str, &str)> = errs
        .iter()
        .map(|e| (e.field.as_deref().unwrap_or(""), e.code.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("email", "invalid_email"),
            ("id", "invalid_uuid"),
            ("event_id", "invalid_uuidv7"),
            ("title", "required"),
            ("bio", "required"),
            ("nick", "min_length"),
            ("tags", "min_length"),
            ("delta", "min"),
            ("ratio", "min"),
            ("ratio", "max"),
            ("weight", "invalid_number"),
            ("slug", "pattern"),
            ("country", "country_code"),
        ]
    );
    assert_eq!(
        errs.as_slice().last().unwrap().message,
        "must be two uppercase letters"
    );
}

#[test]
fn email_edge_cases_match_strict_rules() {
    #[derive(Validate)]
    struct Addr(#[validate(email)] String);

    for good in [
        "user@example.com",
        "first.last@example.co.uk",
        "a_b'c+d-e@sub-1.example.io",
        "UPPER@EXAMPLE.COM",
    ] {
        assert!(Addr(good.to_owned()).validate().is_ok(), "{good}");
    }
    for bad in [
        "",
        "no-at-sign",
        "a@b@c.com",
        ".leading@example.com",
        "trailing.@example.com",
        "double..dot@example.com",
        "user@localhost",
        "user@.example.com",
        "user@-example.com",
        "user@example.c",
        "user@example.12",
    ] {
        assert!(Addr(bad.to_owned()).validate().is_err(), "{bad}");
    }
}

#[derive(Serialize, Deserialize, Validate)]
struct EmailNewtype(#[validate(email)] String);

#[derive(Validate)]
struct OptionAndPatchDto {
    #[validate(email)]
    opt_email: Option<String>,
    #[validate(length(min = 3))]
    patch_name: Patch<String>,
    opt_wrapped: Option<EmailNewtype>,
    patch_wrapped: Patch<EmailNewtype>,
    untouched: String,
    ignored: u64,
}

#[test]
fn option_patch_and_probe_skipping() {
    let ok = OptionAndPatchDto {
        opt_email: None,
        patch_name: Patch::Absent,
        opt_wrapped: None,
        patch_wrapped: Patch::Null,
        untouched: "anything".to_owned(),
        ignored: 99,
    };
    assert!(ok.validate().is_ok());

    let bad = OptionAndPatchDto {
        opt_email: Some("nope".to_owned()),
        patch_name: Patch::Set("ab".to_owned()),
        opt_wrapped: Some(EmailNewtype("bad".to_owned())),
        patch_wrapped: Patch::Set(EmailNewtype("also-bad".to_owned())),
        untouched: String::new(),
        ignored: 0,
    };
    let errs = bad.validate().unwrap_err();
    let fields: Vec<Option<&str>> = errs.iter().map(|e| e.field.as_deref()).collect();
    assert_eq!(
        fields,
        vec![
            Some("opt_email"),
            Some("patch_name"),
            Some("opt_wrapped"),
            Some("patch_wrapped"),
        ]
    );
}

#[derive(Serialize, Deserialize, Validate)]
struct InnerItem {
    #[validate(non_empty)]
    name: String,
    #[validate(email)]
    email: String,
}

#[derive(Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
struct OuterDto {
    #[serde(rename = "customKey")]
    renamed_field: EmailNewtype,
    #[serde(flatten)]
    flat: InnerItem,
    line_items: Vec<InnerItem>,
}

#[test]
fn serde_attributes_and_vec_paths_match_wire_format() {
    let dto = OuterDto {
        renamed_field: EmailNewtype("bad".to_owned()),
        flat: InnerItem {
            name: String::new(),
            email: "bad".to_owned(),
        },
        line_items: vec![
            InnerItem {
                name: "ok".to_owned(),
                email: "ok@example.com".to_owned(),
            },
            InnerItem {
                name: String::new(),
                email: "bad".to_owned(),
            },
        ],
    };
    let errs = dto.validate().unwrap_err();
    let fields: Vec<&str> = errs.iter().map(|e| e.field.as_deref().unwrap()).collect();
    assert_eq!(
        fields,
        vec![
            "customKey",
            "name",
            "email",
            "lineItems[1].name",
            "lineItems[1].email",
        ]
    );
}

#[test]
fn batch_vec_validation_prefixes_indices() {
    let batch = vec![
        InnerItem {
            name: "ok".to_owned(),
            email: "ok@example.com".to_owned(),
        },
        InnerItem {
            name: String::new(),
            email: "bad".to_owned(),
        },
    ];
    let errs = batch.validate().unwrap_err();
    let fields: Vec<&str> = errs.iter().map(|e| e.field.as_deref().unwrap()).collect();
    assert_eq!(fields, vec!["[1].name", "[1].email"]);
}

#[derive(Validate)]
struct Pair(
    #[validate(non_empty)] String,
    #[validate(range(min = 1))] i32,
);

#[derive(Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
enum Payload {
    Empty,
    Single(EmailNewtype),
    Tuple(
        #[validate(non_empty)] String,
        #[validate(range(min = 0))] i32,
    ),
    Struct {
        #[validate(non_empty)]
        first_name: String,
    },
}

#[derive(Validate)]
struct GenericPage<T> {
    items: Vec<T>,
    total: usize,
}

#[test]
fn tuples_enums_and_generics_validate() {
    let pair_errs = Pair(String::new(), 0).validate().unwrap_err();
    assert_eq!(
        pair_errs
            .iter()
            .map(|e| e.field.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("[0]"), Some("[1]")]
    );

    assert!(Payload::Empty.validate().is_ok());
    assert_eq!(
        Payload::Single(EmailNewtype("x".to_owned()))
            .validate()
            .unwrap_err()
            .as_slice()[0]
            .field,
        None
    );
    assert_eq!(
        Payload::Tuple(String::new(), -1)
            .validate()
            .unwrap_err()
            .iter()
            .map(|e| e.field.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("[0]"), Some("[1]")]
    );
    assert_eq!(
        Payload::Struct {
            first_name: String::new()
        }
        .validate()
        .unwrap_err()
        .as_slice()[0]
            .field
            .as_deref(),
        Some("firstName")
    );

    let page = GenericPage {
        items: vec![EmailNewtype("bad".to_owned())],
        total: 1,
    };
    assert_eq!(
        page.validate().unwrap_err().as_slice()[0].field.as_deref(),
        Some("items[0]")
    );
}

fn check_even(value: &i32, ctx: &mut ValidationContext<'_>) {
    ctx.check(value % 2 == 0, "even", "must be even");
}

fn check_date_order(range: &DateRange, ctx: &mut ValidationContext<'_>) {
    ctx.check(
        range.start <= range.end,
        "date_order",
        "start must precede end",
    );
}

#[derive(Validate)]
#[validate(custom = check_date_order)]
struct DateRange {
    #[validate(custom = check_even)]
    start: i32,
    end: i32,
}

#[derive(ValidateFields)]
struct PasswordChange {
    #[validate(length(min = 4))]
    password: String,
    confirm: String,
}

impl Validate for PasswordChange {
    fn validate_into(&self, ctx: &mut ValidationContext<'_>) {
        self.validate_fields_into(ctx);
        ctx.check(
            self.password == self.confirm,
            "password_mismatch",
            "passwords must match",
        );
    }
}

#[test]
fn custom_field_container_and_validate_fields_work() {
    let errs = DateRange { start: 5, end: 3 }.validate().unwrap_err();
    let pairs: Vec<(Option<&str>, &str)> = errs
        .iter()
        .map(|e| (e.field.as_deref(), e.code.as_str()))
        .collect();
    assert_eq!(pairs, vec![(Some("start"), "even"), (None, "date_order")]);

    let errs = PasswordChange {
        password: "ab".to_owned(),
        confirm: "cd".to_owned(),
    }
    .validate()
    .unwrap_err();
    let pairs: Vec<(Option<&str>, &str)> = errs
        .iter()
        .map(|e| (e.field.as_deref(), e.code.as_str()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            (Some("password"), "min_length"),
            (None, "password_mismatch"),
        ]
    );
}

#[test]
fn validation_error_json_omits_none_field_and_exposes_schema() {
    let root = ValidationError::new("bad", "root failure");
    let json = serde_json::to_value(&root).unwrap();
    assert_eq!(
        json,
        serde_json::json!({ "code": "bad", "message": "root failure" })
    );
    let roundtrip: ValidationError = serde_json::from_value(json).unwrap();
    assert_eq!(roundtrip, root);

    let zod = render_zod(&ValidationErrors::schema(), TimestampTarget::default());
    assert!(zod.contains("z.array("), "{zod}");
    assert!(zod.contains("field: z.exactOptional(z.string())"), "{zod}");
}

#[derive(Debug, Clone, Deserialize, Serialize, Validate)]
struct CreateAccount {
    #[validate(email)]
    email: String,
    #[validate(length(min = 3))]
    username: String,
}

#[derive(Debug, Deserialize, Validate)]
struct SearchFilter {
    #[validate(non_empty)]
    term: String,
}

#[http_route(post, "/accounts")]
async fn create_account(body: CreateAccount) -> ApiResult<CreateAccount> {
    Ok(body)
}

#[http_route(get, "/accounts/search")]
async fn search_accounts(#[query] filter: SearchFilter) -> ApiResult<String> {
    Ok(filter.term)
}

#[tokio::test]
async fn http_routes_auto_validate_and_return_structured_422() {
    let router = Router::<()>::new()
        .add_route(create_account::route())
        .add_route(search_accounts::route());
    let compiled = CompiledRouter::from_router(&router);

    let res = compiled
        .call(
            &(),
            Request::post("/accounts").with_json(&serde_json::json!({
                "email": "bad",
                "username": "x",
            })),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let body: serde_json::Value = serde_json::from_slice(&res.body).unwrap();
    assert_eq!(body["status"], 422);
    assert_eq!(body["title"], "Unprocessable Entity");
    assert!(body["detail"].as_str().unwrap().contains("email"));
    assert_eq!(
        body["errors"],
        serde_json::json!([
            {
                "field": "email",
                "code": "invalid_email",
                "message": "must be a valid email address"
            },
            {
                "field": "username",
                "code": "min_length",
                "message": "must be at least 3 characters"
            }
        ])
    );

    let q_res = compiled
        .call(&(), Request::get("/accounts/search").with_query("term="))
        .await;
    assert_eq!(q_res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let q_body: serde_json::Value = serde_json::from_slice(&q_res.body).unwrap();
    assert_eq!(q_body["errors"][0]["field"], "term");
    assert_eq!(q_body["errors"][0]["code"], "required");

    let direct = error_to_response(ApiError::from(ValidationErrors::from_vec(vec![
        ValidationError::new("custom", "nope"),
    ])));
    assert_eq!(direct.status, StatusCode::UNPROCESSABLE_ENTITY);
    let direct_body: serde_json::Value = serde_json::from_slice(&direct.body).unwrap();
    assert!(direct_body["errors"][0].get("field").is_none());
}
