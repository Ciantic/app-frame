use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::Patch;
use appframe::db::PatchError;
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
    appframe::db::DbCodec,
)]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct WidgetId(pub Uuid);

fn id() -> WidgetId {
    WidgetId(Uuid::from_u128(1))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbPatch)]
#[db(table = "widget")]
pub struct Widget {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: WidgetId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: Option<String>,

    #[db(created_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    created_at: chrono::DateTime<chrono::Utc>,

    #[db(updated_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    updated_at: chrono::DateTime<chrono::Utc>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    version: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbPatch)]
#[db(table = "translation")]
pub struct Translation {
    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    lang: String,

    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    key: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    value: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    version: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbPatch)]
#[db(table = "append_only")]
pub struct AppendOnly {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: WidgetId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: String,

    #[db(created_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbPatch)]
#[db(fragment)]
pub struct Size {
    #[db(pgtype = "int4")]
    #[db(sqlite_type = "integer")]
    width: i32,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbPatch)]
#[db(table = "frame")]
pub struct Frame {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: WidgetId,

    #[db(flatten)]
    size: Size,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    label: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    version: i64,
}

#[cfg(feature = "postgres")]
#[test]
fn a_set_and_a_cleared_field_render_one_statement() {
    let patch = WidgetPatch {
        id: id(),
        name: Patch::Set("Thingie".to_owned()),
        note: Patch::Null,
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: 3,
    };

    let rendered = Widget::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"widget\" SET \"name\" = $1, \"note\" = NULL, \"updated_at\" = now(), \
         \"version\" = \"version\" + 1 WHERE \"id\" = $2 AND \"version\" = $3 RETURNING \"id\", \
         \"version\""
    );
    assert_eq!(
        rendered.values,
        vec![json!("Thingie"), json!(id()), json!(3)]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn absent_fields_are_omitted() {
    let patch = WidgetPatch {
        id: id(),
        name: Patch::Set("Thingie".to_owned()),
        note: Patch::Absent,
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: 3,
    };

    let rendered = Widget::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"widget\" SET \"name\" = $1, \"updated_at\" = now(), \"version\" = \"version\" + \
         1 WHERE \"id\" = $2 AND \"version\" = $3 RETURNING \"id\", \"version\""
    );
    assert_eq!(
        rendered.values,
        vec![json!("Thingie"), json!(id()), json!(3)]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn multi_row_batch_renders_unnest_statement() {
    let first = WidgetPatch {
        id: WidgetId(Uuid::from_u128(1)),
        name: Patch::Set("one".to_owned()),
        note: Patch::Absent,
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: 1,
    };
    let second = WidgetPatch {
        id: WidgetId(Uuid::from_u128(2)),
        name: Patch::Absent,
        note: Patch::Null,
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: 2,
    };

    let rendered = Widget::patch([first, second])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"widget\" AS _t SET \"version\" = _t.\"version\" + 1, \"name\" = CASE WHEN \
         _v.\"m_0\" THEN _v.\"v_0\" ELSE _t.\"name\" END, \"note\" = CASE WHEN _v.\"m_1\" THEN \
         _v.\"v_1\" ELSE _t.\"note\" END, \"updated_at\" = now() FROM unnest($1::uuid[], \
         $2::int8[], $3::boolean[], $4::text[], $5::boolean[], $6::text[]) AS _v(\"k_0\", \
         \"ver\", \"m_0\", \"v_0\", \"m_1\", \"v_1\") WHERE _t.\"id\" = _v.\"k_0\" AND \
         _t.\"version\" = _v.\"ver\" RETURNING _t.\"id\", _t.\"version\""
    );
}

#[cfg(feature = "postgres")]
#[test]
fn a_composite_key_keeps_declaration_order() {
    let patch = TranslationPatch::new("en".to_owned(), "greeting".to_owned(), 2).set_value("hi");

    assert_eq!(patch.lang, "en");
    assert_eq!(patch.key, "greeting");

    let rendered = Translation::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"translation\" SET \"value\" = $1, \"version\" = \"version\" + 1 WHERE \"lang\" \
         = $2 AND \"key\" = $3 AND \"version\" = $4 RETURNING \"lang\", \"key\", \"version\""
    );
    assert_eq!(
        rendered.values,
        vec![json!("hi"), json!("en"), json!("greeting"), json!(2)]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn a_model_without_version_has_no_predicate_or_bump() {
    let patch = AppendOnlyPatch {
        id: id(),
        note: Patch::Set("kept".to_owned()),
        created_at: Patch::Absent,
    };

    let rendered = AppendOnly::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"append_only\" SET \"note\" = $1 WHERE \"id\" = $2 RETURNING \"id\""
    );
    assert_eq!(rendered.values, vec![json!("kept"), json!(id())]);
}

#[cfg(feature = "postgres")]
#[test]
fn a_flattened_patch_contributes_its_columns() {
    let patch = FramePatch {
        id: id(),
        size: SizePatch {
            width: Patch::Set(640),
            note: Patch::Null,
        },
        label: Patch::Absent,
        version: 1,
    };

    let rendered = Frame::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"frame\" SET \"width\" = $1, \"note\" = NULL, \"version\" = \"version\" + 1 \
         WHERE \"id\" = $2 AND \"version\" = $3 RETURNING \"id\", \"version\""
    );
    assert_eq!(rendered.values, vec![json!(640), json!(id()), json!(1)]);
}

#[test]
fn the_builder_takes_required_fields_and_sets_optional_ones() {
    let patch = WidgetPatch::new(id(), 3).set_name("Thingie").clear_note();

    assert_eq!(patch.id, id());
    assert_eq!(patch.version, 3);
    assert_eq!(patch.name, Patch::Set("Thingie".to_owned()));
    assert_eq!(patch.note, Patch::Null);
}

#[test]
fn the_builder_starts_optional_fields_absent() {
    let patch = TranslationPatch::new("en".to_owned(), "greeting".to_owned(), 2);

    assert_eq!(patch.value, Patch::Absent);
}

#[test]
fn a_model_without_version_takes_only_the_key() {
    let patch = AppendOnlyPatch::new(id()).set_note("kept");

    assert_eq!(patch.id, id());
    assert_eq!(patch.note, Patch::Set("kept".to_owned()));
}

#[test]
fn the_builder_recurses_into_a_flattened_patch() {
    let patch = FramePatch::new(id(), 1)
        .set_size(SizePatch::new().set_width(640).clear_note())
        .set_label("photo");

    assert_eq!(patch.size.width, Patch::Set(640));
    assert_eq!(patch.size.note, Patch::Null);
    assert_eq!(patch.label, Patch::Set("photo".to_owned()));
}

#[test]
fn an_entry_without_changes_is_rejected() {
    let patch = WidgetPatch {
        id: id(),
        name: Patch::Absent,
        note: Patch::Absent,
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: 3,
    };

    #[cfg(feature = "postgres")]
    {
        let error = Widget::patch([patch.clone()])
            .render(&appframe::db::Postgres)
            .unwrap_err();
        assert!(matches!(error, PatchError::EmptyPatch { .. }), "{error}");
    }
    #[cfg(feature = "sqlite")]
    {
        let error = Widget::patch([patch])
            .render(&appframe::db::Sqlite)
            .unwrap_err();
        assert!(matches!(error, PatchError::EmptyPatch { .. }), "{error}");
    }
}

#[test]
fn an_empty_batch_is_rejected() {
    #[cfg(feature = "postgres")]
    {
        let error = Widget::patch([])
            .render(&appframe::db::Postgres)
            .unwrap_err();
        assert!(matches!(error, PatchError::EmptyBatch), "{error}");
    }
    #[cfg(feature = "sqlite")]
    {
        let error = Widget::patch([]).render(&appframe::db::Sqlite).unwrap_err();
        assert!(matches!(error, PatchError::EmptyBatch), "{error}");
    }
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_plans_one_patch_per_identity() {
    let query = Widget::patch(
        [1, 2].map(|key| WidgetPatch::new(WidgetId(Uuid::from_u128(key)), 3).set_name("test")),
    );
    let steps = query.render(&appframe::db::Sqlite).unwrap();
    assert_eq!(steps.len(), 2);
    assert!(steps[0].sql.contains("\"name\" = ?"));
    assert_eq!(
        steps[1].values,
        vec![json!("test"), json!(Uuid::from_u128(2)), json!(3)]
    );
}
