use appframe::db::DbInsert;
use appframe::db::DbModel;
use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
use garde::Validate;
use serde_json::json;
use uuid::Uuid;

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    sqlx::Type,
    appframe::db::DbType,
)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[db(pgdefault = "uuidv7()")]
#[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct WidgetId(pub Uuid);

fn id() -> WidgetId {
    WidgetId(Uuid::from_u128(1))
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    sqlx::Type,
    garde::Validate,
    appframe::db::DbCodec,
)]
#[serde(transparent)]
#[sqlx(transparent)]
#[garde(transparent)]
pub struct Label(#[garde(length(min = 3))] pub String);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbInsert)]
#[db(table = "widget")]
pub struct Widget {
    #[db(primary_key)]
    #[db(pgdefault = inherit)]
    pub id: WidgetId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub name: Label,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub note: Option<String>,

    #[db(created_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    pub created_at: DateTime<Utc>,

    #[db(updated_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    pub updated_at: DateTime<Utc>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbInsert)]
#[db(table = "inherited_required")]
pub struct InheritedRequired {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: WidgetId,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbInsert)]
#[db(table = "append_only")]
pub struct AppendOnly {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub note: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbInsert)]
#[db(table = "all_defaults")]
pub struct AllDefaults {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "uuidv7()")]
    #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
    pub id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(default_sql(postgres = "'label'", sqlite = "'label'"))]
    pub label: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbInsert)]
#[db(table = "translation")]
pub struct Translation {
    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub lang: String,

    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(default_sql(postgres = "'hello'", sqlite = "'hello'"))]
    pub key: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub value: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbInsert)]
#[db(fragment)]
pub struct Size {
    #[db(pgtype = "int4")]
    #[db(sqlite_type = "integer")]
    pub width: i32,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbInsert)]
#[db(table = "frame")]
pub struct Frame {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: Uuid,

    #[db(flatten)]
    pub size: Size,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub label: String,
}

#[cfg(feature = "postgres")]
#[test]
fn a_required_only_insert_renders_every_required_column() {
    let insert = AppendOnlyInsert::new(Uuid::from_u128(1), "kept");

    let rendered = AppendOnly::insert([insert])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"append_only\" (\"id\", \"note\") VALUES ($1, $2) RETURNING \"id\""
    );
    assert_eq!(
        rendered[0].values,
        vec![json!(Uuid::from_u128(1)), json!("kept")]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn omitting_pgdefault_makes_an_inherited_type_required() {
    let insert = InheritedRequiredInsert::new(id());

    let rendered = InheritedRequired::insert([insert])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"inherited_required\" (\"id\") VALUES ($1) RETURNING \"id\""
    );
    assert_eq!(rendered[0].values, vec![json!(id())]);
}

#[cfg(feature = "postgres")]
#[test]
fn an_optional_field_left_none_is_omitted() {
    let insert = WidgetInsert::new(Label("abc".to_owned()));

    let rendered = Widget::insert([insert])
        .render(&appframe::db::default_dialect())
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"widget\" (\"name\") VALUES ($1) RETURNING \"id\""
    );
    assert_eq!(rendered[0].values, vec![json!("abc")]);
}

#[cfg(feature = "postgres")]
#[test]
fn an_optional_field_set_adds_a_column() {
    let insert = WidgetInsert::new(Label("abc".to_owned())).set_note("kept");

    let rendered = Widget::insert([insert])
        .render(&appframe::db::default_dialect())
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"widget\" (\"name\", \"note\") VALUES ($1, $2) RETURNING \"id\""
    );
    assert_eq!(rendered[0].values, vec![json!("abc"), json!("kept")]);
}

#[test]
fn an_all_optional_entry_renders_default_values() {
    let rendered = AllDefaults::insert([AllDefaultsInsert::new()])
        .render(&appframe::db::default_dialect())
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"all_defaults\" DEFAULT VALUES RETURNING \"id\""
    );
    assert!(rendered[0].values.is_empty());
}

#[cfg(feature = "postgres")]
#[test]
fn a_composite_key_can_default_one_column() {
    let insert = TranslationInsert::new("en", "hi");

    let rendered = Translation::insert([insert])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"translation\" (\"lang\", \"value\") VALUES ($1, $2) RETURNING \"lang\", \
         \"key\""
    );
    assert_eq!(rendered[0].values, vec![json!("en"), json!("hi")]);
}

#[cfg(feature = "postgres")]
#[test]
fn setting_a_defaulted_key_includes_it() {
    let insert = TranslationInsert::new("en", "hi").set_key("greeting");

    let rendered = Translation::insert([insert])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"translation\" (\"lang\", \"key\", \"value\") VALUES ($1, $2, $3) RETURNING \
         \"lang\", \"key\""
    );
    assert_eq!(
        rendered[0].values,
        vec![json!("en"), json!("greeting"), json!("hi")]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn a_flattened_fragment_contributes_columns_in_order() {
    let size = SizeInsert::new(640).set_note("wide");
    let insert = FrameInsert::new(Uuid::from_u128(1), size, "photo");

    let rendered = Frame::insert([insert])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"frame\" (\"id\", \"width\", \"note\", \"label\") VALUES ($1, $2, $3, $4) \
         RETURNING \"id\""
    );
    assert_eq!(
        rendered[0].values,
        vec![
            json!(Uuid::from_u128(1)),
            json!(640),
            json!("wide"),
            json!("photo")
        ]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn a_supplied_created_at_also_supplies_updated_at() {
    let at = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();
    let insert = WidgetInsert::new(Label("abc".to_owned())).set_created_at(at);

    let rendered = Widget::insert([insert])
        .render(&appframe::db::default_dialect())
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"widget\" (\"name\", \"created_at\", \"updated_at\") VALUES ($1, $2, $3) \
         RETURNING \"id\""
    );
    assert_eq!(rendered[0].values, vec![json!("abc"), json!(at), json!(at)]);
}

#[cfg(feature = "postgres")]
#[test]
fn a_synthesized_updated_at_keeps_model_order() {
    let at = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();
    let insert = WidgetInsert::new(Label("abc".to_owned()))
        .set_created_at(at)
        .set_version(2);

    let rendered = Widget::insert([insert])
        .render(&appframe::db::default_dialect())
        .unwrap();

    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"widget\" (\"name\", \"created_at\", \"updated_at\", \"version\") VALUES \
         ($1, $2, $3, $4) RETURNING \"id\""
    );
    assert_eq!(
        rendered[0].values,
        vec![json!("abc"), json!(at), json!(at), json!(2)]
    );
}

#[test]
fn an_explicit_updated_at_is_not_overwritten() {
    let created = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();
    let updated = Utc.with_ymd_and_hms(2021, 1, 1, 0, 0, 0).unwrap();
    let insert = WidgetInsert::new(Label("abc".to_owned()))
        .set_created_at(created)
        .set_updated_at(updated);

    let rendered = Widget::insert([insert])
        .render(&appframe::db::default_dialect())
        .unwrap();

    assert_eq!(
        rendered[0].values,
        vec![json!("abc"), json!(created), json!(updated)]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn every_entry_is_its_own_statement() {
    let first = WidgetInsert::new(Label("one".to_owned()));
    let second = WidgetInsert::new(Label("two".to_owned())).set_note("kept");

    let rendered = Widget::insert([first, second])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(rendered.len(), 2);
    assert_eq!(
        rendered[0].sql,
        "INSERT INTO \"widget\" (\"name\") VALUES ($1) RETURNING \"id\""
    );
    assert_eq!(
        rendered[1].sql,
        "INSERT INTO \"widget\" (\"name\", \"note\") VALUES ($1, $2) RETURNING \"id\""
    );
    assert_eq!(rendered[0].values, vec![json!("one")]);
    assert_eq!(rendered[1].values, vec![json!("two"), json!("kept")]);
}

#[test]
fn the_key_structs_hold_only_key_and_version_columns() {
    let key = TranslationPK {
        lang: "en".to_owned(),
        key: "greeting".to_owned(),
    };

    assert_eq!(
        serde_json::to_value(&key).unwrap(),
        json!({ "lang": "en", "key": "greeting" })
    );

    let key = WidgetPKV {
        id: id(),
        version: 4,
    };

    assert_eq!(
        serde_json::to_value(&key).unwrap(),
        json!({ "id": id(), "version": 4 })
    );

    let key = AppendOnlyPKV {
        id: Uuid::from_u128(1),
    };

    assert_eq!(
        serde_json::to_value(&key).unwrap(),
        json!({ "id": Uuid::from_u128(1) })
    );
}

#[test]
fn an_empty_batch_renders_nothing() {
    #[cfg(feature = "postgres")]
    assert!(
        Widget::insert(Vec::<WidgetInsert>::new())
            .render(&appframe::db::Postgres)
            .unwrap()
            .is_empty()
    );
    #[cfg(feature = "sqlite")]
    assert!(
        Widget::insert(Vec::<WidgetInsert>::new())
            .render(&appframe::db::Sqlite)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn the_builder_takes_required_fields_and_sets_optional_ones() {
    let insert = WidgetInsert::new(Label("abc".to_owned()))
        .set_id(id())
        .set_note("kept")
        .set_version(4);

    assert_eq!(insert.id, Some(id()));
    assert_eq!(insert.name, Label("abc".to_owned()));
    assert_eq!(insert.note.as_deref(), Some("kept"));
    assert_eq!(insert.version, Some(4));
}

#[test]
fn the_builder_starts_optional_fields_absent() {
    let insert = WidgetInsert::new(Label("abc".to_owned()));

    assert_eq!(insert.id, None);
    assert_eq!(insert.note, None);
    assert_eq!(insert.created_at, None);
    assert_eq!(insert.updated_at, None);
    assert_eq!(insert.version, None);
}

#[test]
fn a_missing_required_field_is_a_deserialization_error() {
    assert!(serde_json::from_str::<WidgetInsert>(r#"{"note":"kept"}"#).is_err());
}

#[test]
fn missing_and_null_optional_fields_deserialize_to_none() {
    let missing: WidgetInsert = serde_json::from_str(r#"{"name":"abc"}"#).unwrap();
    assert_eq!(missing.note, None);
    assert_eq!(missing.id, None);

    let null: WidgetInsert = serde_json::from_str(r#"{"name":"abc","note":null}"#).unwrap();
    assert_eq!(null.note, None);
}

#[test]
fn absent_optional_fields_are_omitted_from_json() {
    let insert = WidgetInsert::new(Label("abc".to_owned()));

    assert_eq!(serde_json::to_string(&insert).unwrap(), r#"{"name":"abc"}"#);
}

#[test]
fn validation_dives_into_required_payloads() {
    assert!(
        WidgetInsert::new(Label("abc".to_owned()))
            .validate()
            .is_ok()
    );
    assert!(
        WidgetInsert::new(Label("ab".to_owned()))
            .validate()
            .is_err()
    );
}

#[cfg(feature = "postgres")]
#[test]
fn to_insert_and_from_model_convert_models_and_fragments() {
    let ts = Utc.with_ymd_and_hms(2026, 4, 1, 12, 0, 0).unwrap();
    let widget = Widget {
        id: id(),
        name: Label("abc".to_owned()),
        note: Some("kept".to_owned()),
        created_at: ts,
        updated_at: ts,
        version: 4,
    };

    let via_ref = widget.to_insert();
    let via_from = WidgetInsert::from(widget.clone());
    assert_eq!(via_ref.id, Some(id()));
    assert_eq!(via_ref.name, Label("abc".to_owned()));
    assert_eq!(via_ref.note.as_deref(), Some("kept"));
    assert_eq!(via_ref.created_at, Some(ts));
    assert_eq!(via_ref.updated_at, Some(ts));
    assert_eq!(via_ref.version, None);
    assert_eq!(via_from.id, via_ref.id);
    assert_eq!(via_from.version, None);

    let rendered = Widget::insert([widget])
        .render(&appframe::db::Postgres)
        .unwrap();
    assert_eq!(
        rendered[0].sql,
        r#"INSERT INTO "widget" ("id", "name", "note", "created_at", "updated_at") VALUES ($1, $2, $3, $4, $5) RETURNING "id""#,
    );

    let frame = Frame {
        id: Uuid::from_u128(1),
        size: Size {
            width: 800,
            note: Some("wide".to_owned()),
        },
        label: "banner".to_owned(),
    };
    let frame_rendered = Frame::insert([frame])
        .render(&appframe::db::Postgres)
        .unwrap();
    assert_eq!(
        frame_rendered[0].sql,
        r#"INSERT INTO "frame" ("id", "width", "note", "label") VALUES ($1, $2, $3, $4) RETURNING "id""#,
    );
}

#[test]
fn insert_uses_the_selected_dialect_for_sql_and_arguments() {
    let query = Widget::insert([WidgetInsert::new(Label("abc".to_owned())).set_note("kept")]);
    let cases: &[(&dyn appframe::db::SqlDialect, &str)] = &[
        #[cfg(feature = "postgres")]
        (&appframe::db::Postgres, "VALUES ($1, $2)"),
        #[cfg(feature = "sqlite")]
        (&appframe::db::Sqlite, "VALUES (?, ?)"),
    ];
    for &(dialect, expected) in cases {
        let rendered = query.render(dialect).unwrap();
        assert!(rendered[0].sql.contains(expected), "{}", rendered[0].sql);
        assert_eq!(rendered[0].arguments.dialect().name(), dialect.name());
    }
}
