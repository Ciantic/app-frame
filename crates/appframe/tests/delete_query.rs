use appframe::db::DbDelete;
use appframe::db::DbModel;
use serde_json::json;
use uuid::Uuid;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbDelete)]
#[db(table = "widget")]
struct Widget {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    version: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbDelete)]
#[db(table = "translation")]
struct Translation {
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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, DbModel, DbDelete)]
#[db(table = "append_only")]
struct AppendOnly {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: String,
}

fn id(number: u128) -> Uuid {
    Uuid::from_u128(number)
}

#[cfg(feature = "postgres")]
#[test]
fn a_versioned_key_renders_key_and_version_predicates() {
    let rendered = Widget::delete([WidgetDelete {
        id: id(1),
        version: 3,
    }])
    .render(&appframe::db::Postgres)
    .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"widget\" WHERE \"id\" = $1 AND \"version\" = $2 RETURNING \"id\""
    );
    assert_eq!(rendered.values, vec![json!(id(1)), json!(3)]);
}

#[cfg(feature = "postgres")]
#[test]
fn a_composite_key_keeps_declaration_order() {
    let key = TranslationDelete {
        lang: "en".to_owned(),
        key: "greeting".to_owned(),
        version: 2,
    };

    let rendered = Translation::delete([key])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"translation\" WHERE \"lang\" = $1 AND \"key\" = $2 AND \"version\" = $3 \
         RETURNING \"lang\", \"key\""
    );
    assert_eq!(
        rendered.values,
        vec![json!("en"), json!("greeting"), json!(2)]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn a_model_without_version_deletes_by_key_only() {
    let rendered = AppendOnly::delete([AppendOnlyDelete { id: id(1) }])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"append_only\" WHERE \"id\" = $1 RETURNING \"id\""
    );
    assert_eq!(rendered.values, vec![json!(id(1))]);

    let key: AppendOnlyPK = AppendOnlyDelete { id: id(1) };
    let rendered = AppendOnly::delete([key])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"append_only\" WHERE \"id\" = $1 RETURNING \"id\""
    );
}

#[cfg(feature = "postgres")]
#[test]
fn multi_row_batch_renders_unnest_statement() {
    let rendered = Widget::delete([
        WidgetDelete {
            id: id(1),
            version: 0,
        },
        WidgetDelete {
            id: id(2),
            version: 4,
        },
    ])
    .render(&appframe::db::Postgres)
    .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"widget\" AS _t USING unnest($1::uuid[], $2::int8[]) AS _v(\"k_0\", \
         \"ver\") WHERE _t.\"id\" = _v.\"k_0\" AND _t.\"version\" = _v.\"ver\" RETURNING _t.\"id\""
    );
}

#[test]
fn an_empty_batch_is_rejected() {
    #[cfg(feature = "postgres")]
    {
        let error = Widget::delete([])
            .render(&appframe::db::Postgres)
            .unwrap_err();
        assert!(
            matches!(error, appframe::db::DeleteError::EmptyBatch),
            "{error}"
        );
    }
    #[cfg(feature = "sqlite")]
    {
        let error = Widget::delete([])
            .render(&appframe::db::Sqlite)
            .unwrap_err();
        assert!(
            matches!(error, appframe::db::DeleteError::EmptyBatch),
            "{error}"
        );
    }
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_plans_one_delete_per_identity() {
    let query = Widget::delete([1, 2].map(|key| WidgetDelete {
        id: id(key),
        version: 3,
    }));
    let steps = query.render_returning(&appframe::db::Sqlite).unwrap();
    assert_eq!(steps.len(), 2);
    assert!(steps[0].sql.contains("\"id\" = ? AND \"version\" = ?"));
    assert_eq!(steps[1].values, vec![json!(id(2)), json!(3)]);
}
