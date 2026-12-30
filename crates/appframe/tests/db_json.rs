//! Integration tests for `#[derive(DbJson)]` and `Json<T>` across SQLite, PostgreSQL, and SDK schema emission.

use appframe::db::Db;
use appframe::db::DbJson;
use appframe::db::DbType;
use appframe::db::Json;
use appframe::db::Model;
use appframe::db::Query;
use appframe::db::QueryGraph;
use appframe::db::Selected;
use appframe::db::SqlDialect;
use appframe::db::db_model;
use appframe::db::query;
use appframe::schema::QueryRouteSpec;
use appframe::schema::Schema;
use appframe::schema::SchemaExpr;
use appframe::schema::SchemaRegistry;
use appframe::sdk::zod;
use appframe::validation::Validate;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Schema, Validate, DbJson,
)]
pub struct Breadcrumb {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estate: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub building: Option<String>,
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Schema, Validate, DbJson,
)]
#[db(default_sql(postgres = "'{}'::jsonb", sqlite = "'{}'"))]
pub struct ResourceState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Schema, DbJson)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceMode {
    Auto,
    Manual { level: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Schema, DbJson)]
pub struct TagItem {
    pub key: String,
    pub value: String,
}

db_model! {
    pub table Resource("resources") {
        columns: {
            id: Uuid as postgres("uuid" = "uuidv7()") and sqlite("text" = appframe::db::SQLITE_UUIDV7_EXPR),
            name: String as postgres("text") and sqlite("text"),
            state: ResourceState = inherit,
            mode: DeviceMode = { postgres: "'{\"kind\":\"auto\"}'::jsonb", sqlite: "'{\"kind\":\"auto\"}'" },
            breadcrumb: Option<Breadcrumb>,
            meta: Json<BTreeMap<String, String>> = { postgres: "'{}'::jsonb", sqlite: "'{}'" },
            tags: Vec<TagItem> as postgres("jsonb[]") and sqlite("text") = { postgres: "'{}'::jsonb[]", sqlite: "'[]'" },
        }
        primary_key: id,
        filters: {
            id: [eq],
            state: [eq, neq, any, not_any],
            mode: [eq, any],
            breadcrumb: [eq, is_null, is_not_null],
        }
    }

    pub subquery ResourceView {
        sql: {
            postgres: "SELECT id, name, COALESCE(breadcrumb, '{}'::jsonb) AS breadcrumb FROM resources",
            sqlite: "SELECT id, name, COALESCE(breadcrumb, '{}') AS breadcrumb FROM resources",
        }
        columns: {
            id: Uuid as postgres("uuid") and sqlite("text"),
            name: String as postgres("text") and sqlite("text"),
            breadcrumb: Breadcrumb,
        }
        tiebreaker: id,
        filters: {
            id: [eq],
        }
    }

    pub table ReadonlyResource("resources") {
        columns: {
            id: Uuid as postgres("uuid") and sqlite("text"),
            name: String as postgres("text") and sqlite("text"),
            breadcrumb: Option<Breadcrumb> = readonly,
        }
        primary_key: id,
        filters: {
            id: [eq],
        }
    }
}

async fn run_crud_and_query_suite<D>(db: &D, dialect: &D::Dialect)
where
    D: Db,
    D::Dialect: appframe::db::Backend<Db = D>,
    Resource: appframe::db::Table<D::Dialect>,
    ResourceView: appframe::db::Subquery<D::Dialect>,
    ReadonlyResource: appframe::db::Table<D::Dialect>,
    D: appframe::db::InsertExecutor<ResourceInsert>
        + appframe::db::PatchExecutor<ResourcePatch>
        + appframe::db::MergeExecutor<ResourceMerge>
        + appframe::db::QueryExecutor,
{
    let tables = [Resource::meta().into_table()];
    let ddl = dialect
        .generate_ddl_body(&tables, &tables)
        .expect("DDL generates cleanly");
    db.execute_raw(&ddl).await.expect("DDL applies");

    let state_a = ResourceState {
        enabled: true,
        note: Some("primary".into()),
    };
    let crumb_a = Breadcrumb {
        estate: Some("North".into()),
        building: Some("A".into()),
    };
    let meta_a = BTreeMap::from([("env".to_owned(), "prod".to_owned())]);
    let tags_a = vec![
        TagItem {
            key: "zone".into(),
            value: "1".into(),
        },
        TagItem {
            key: "tier".into(),
            value: "gold".into(),
        },
    ];

    // Batch insert with mixed presence so PostgreSQL exercises unnest($N::jsonb[]) and DB defaults.
    let id_a = Uuid::now_v7();
    let id_b = Uuid::now_v7();
    let inserted_pks = Resource::insert([
        ResourceInsert::new("alpha".to_owned())
            .set_id(id_a)
            .set_state(state_a.clone())
            .set_mode(DeviceMode::Manual { level: 3 })
            .set_breadcrumb(crumb_a.clone())
            .set_meta(meta_a.clone())
            .set_tags(tags_a.clone()),
        ResourceInsert::new("beta".to_owned()).set_id(id_b),
    ])
    .execute(db)
    .await
    .expect("batch insert succeeds");
    assert_eq!(inserted_pks.len(), 2);

    let c = Resource::columns();
    let row_a = Resource::query()
        .filters([c.id.eq(id_a)])
        .fetch_one(db)
        .await
        .expect("fetch row_a succeeds");
    assert_eq!(row_a.state, state_a);
    assert_eq!(row_a.mode, DeviceMode::Manual { level: 3 });
    assert_eq!(row_a.breadcrumb, Some(crumb_a.clone()));
    assert_eq!(row_a.meta, Json(meta_a.clone()));
    assert_eq!(row_a.tags, tags_a);

    let row_b = Resource::query()
        .filters([c.id.eq(id_b)])
        .fetch_one(db)
        .await
        .expect("fetch row_b succeeds");
    assert_eq!(row_b.state, ResourceState::default());
    assert_eq!(row_b.mode, DeviceMode::Auto);
    assert_eq!(row_b.breadcrumb, None);
    assert_eq!(row_b.meta, Json(BTreeMap::new()));
    assert_eq!(row_b.tags, Vec::<TagItem>::new());

    // Query with typed filters (`eq`, `any`, `is_null`, `is_not_null`) and partial `Select`.
    let matched = Resource::query()
        .filters([c.state.eq(state_a.clone())])
        .select([c.id.column(), c.state.column(), c.meta.column()])
        .fetch_selected(db)
        .await
        .expect("eq filter succeeds");
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, Selected::Set(id_a));
    assert_eq!(matched[0].state, Selected::Set(state_a.clone()));
    assert_eq!(matched[0].meta, Selected::Set(Json(meta_a.clone())));
    assert_eq!(matched[0].breadcrumb, Selected::Absent);

    let mode_any = Resource::query()
        .filters([c
            .mode
            .any([DeviceMode::Auto, DeviceMode::Manual { level: 3 }])])
        .fetch_all(db)
        .await
        .expect("any filter succeeds");
    assert_eq!(mode_any.len(), 2);

    let null_crumbs = Resource::query()
        .filters([c.breadcrumb.is_null()])
        .fetch_all(db)
        .await
        .expect("is_null filter succeeds");
    assert_eq!(null_crumbs.len(), 1);
    assert_eq!(null_crumbs[0].id, id_b);

    // Subquery view and `= readonly` table column with typed JSON struct.
    let vc = ResourceView::columns();
    let view_rows = ResourceView::query()
        .filters([vc.id.eq(id_a)])
        .fetch_all(db)
        .await
        .expect("subquery view decode succeeds");
    assert_eq!(view_rows.len(), 1);
    assert_eq!(view_rows[0].breadcrumb, crumb_a);

    let rc = ReadonlyResource::columns();
    let ro_rows = ReadonlyResource::query()
        .filters([rc.id.eq(id_a)])
        .fetch_all(db)
        .await
        .expect("readonly table column decode succeeds");
    assert_eq!(ro_rows.len(), 1);
    assert_eq!(ro_rows[0].breadcrumb, Some(crumb_a));

    // Batch patch: set, clear nullable to NULL, and leave absent.
    let state_b_updated = ResourceState {
        enabled: true,
        note: None,
    };
    let patched = Resource::patch([
        ResourcePatch::new(id_a).clear_breadcrumb(),
        ResourcePatch::new(id_b)
            .set_state(state_b_updated.clone())
            .set_meta(BTreeMap::from([("env".to_owned(), "stage".to_owned())])),
    ])
    .execute_returning(db)
    .await
    .expect("batch patch succeeds");
    assert_eq!(patched[0].breadcrumb, None);
    assert_eq!(patched[0].state, state_a);
    assert_eq!(patched[1].state, state_b_updated);
    assert_eq!(
        patched[1].meta,
        Json(BTreeMap::from([("env".to_owned(), "stage".to_owned())]))
    );

    // Batch merge: update existing row and insert a new row.
    let id_c = Uuid::now_v7();
    let mut merge_a = patched[0].to_merge();
    merge_a.mode = appframe::db::Patch::Set(DeviceMode::Auto);
    let mut merge_c = patched[1].to_merge();
    merge_c.id = id_c;
    merge_c.name = "gamma".to_owned();
    merge_c.breadcrumb = Some(Breadcrumb {
        estate: Some("South".into()),
        building: None,
    });
    let merged = Resource::merge([merge_a, merge_c])
        .execute_returning(db)
        .await
        .expect("batch merge succeeds");
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].value.mode, DeviceMode::Auto);
    assert_eq!(
        merged[1].value.breadcrumb,
        Some(Breadcrumb {
            estate: Some("South".into()),
            building: None,
        })
    );

    // Corrupted JSON in DB returns ColumnDecode referencing the column.
    let bad_id = Uuid::now_v7();
    let sql = if dialect.name() == "postgres" {
        format!(
            "INSERT INTO resources (id, name, state, mode) VALUES ('{bad_id}', 'bad', \
             '{{\"enabled\":\"not_a_bool\"}}'::jsonb, '{{\"kind\":\"auto\"}}'::jsonb)"
        )
    } else {
        format!(
            "INSERT INTO resources (id, name, state, mode) VALUES ('{bad_id}', 'bad', \
             '{{\"enabled\":\"not_a_bool\"}}', '{{\"kind\":\"auto\"}}')"
        )
    };
    db.execute_raw(&sql).await.expect("insert malformed row");

    let err = Resource::query()
        .filters([c.id.eq(bad_id)])
        .fetch_all(db)
        .await
        .expect_err("malformed JSON must fail to decode");
    match err {
        query::Error::Encode(sqlx::Error::ColumnDecode { index, .. }) => {
            assert!(
                index.contains("state"),
                "expected column `state` in ColumnDecode, got {index:?}"
            );
        }
        other => panic!("expected ColumnDecode error, got {other:?}"),
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn db_json_roundtrip_sqlite() {
    let db = appframe::db::SqliteDb::connect("sqlite::memory:")
        .await
        .expect("sqlite connects");
    run_crud_and_query_suite(&db, &appframe::db::Sqlite).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn db_json_roundtrip_postgres() {
    let db = appframe::db::PgDb::from(pgtest_server::PgtestServer::start().await.database().await);
    run_crud_and_query_suite(&db, &appframe::db::Postgres).await;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Schema, DbJson)]
#[db(pgtype = "json")]
#[db(default_sql(postgres = "'{}'::json", sqlite = "'{}'"))]
pub struct PlainJsonDoc {
    #[serde(default)]
    pub title: String,
}

db_model! {
    pub table PlainJsonRecord("plain_json_records") {
        columns: {
            id: Uuid as postgres("uuid" = "uuidv7()") and sqlite("text" = appframe::db::SQLITE_UUIDV7_EXPR),
            doc: PlainJsonDoc = inherit,
        }
        primary_key: id,
        filters: {
            id: [eq],
        }
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn db_json_pgtype_json_batch_mutations_postgres() {
    let db = appframe::db::PgDb::from(pgtest_server::PgtestServer::start().await.database().await);
    let tables = [PlainJsonRecord::meta().into_table()];
    let ddl = appframe::db::Postgres
        .generate_ddl_body(&tables, &tables)
        .expect("DDL generates cleanly");
    db.execute_raw(&ddl).await.expect("DDL applies");

    let id_a = Uuid::now_v7();
    let id_b = Uuid::now_v7();
    let doc_a = PlainJsonDoc {
        title: "first".into(),
    };
    let doc_b = PlainJsonDoc {
        title: "second".into(),
    };

    // Multi-row batch insert exercising `unnest($N::json[])` with mixed presence.
    PlainJsonRecord::insert([
        PlainJsonRecordInsert::new()
            .set_id(id_a)
            .set_doc(doc_a.clone()),
        PlainJsonRecordInsert::new().set_id(id_b),
    ])
    .execute(&db)
    .await
    .expect("batch insert into json column succeeds");

    let c = PlainJsonRecord::columns();
    let row_a = PlainJsonRecord::query()
        .filters([c.id.eq(id_a)])
        .fetch_one(&db)
        .await
        .expect("fetch row_a");
    let row_b = PlainJsonRecord::query()
        .filters([c.id.eq(id_b)])
        .fetch_one(&db)
        .await
        .expect("fetch row_b");
    assert_eq!(row_a.doc, doc_a);
    assert_eq!(row_b.doc, PlainJsonDoc::default());

    // Multi-row batch patch into `json` column.
    let patched = PlainJsonRecord::patch([
        PlainJsonRecordPatch::new(id_a).set_doc(doc_b.clone()),
        PlainJsonRecordPatch::new(id_b).set_doc(doc_a.clone()),
    ])
    .execute_returning(&db)
    .await
    .expect("batch patch into json column succeeds");
    assert_eq!(patched[0].doc, doc_b);
    assert_eq!(patched[1].doc, doc_a);

    // Multi-row batch merge into `json` column.
    let id_c = Uuid::now_v7();
    let mut merge_a = patched[0].to_merge();
    merge_a.doc = appframe::db::Patch::Set(doc_a.clone());
    let mut merge_c = patched[1].to_merge();
    merge_c.id = id_c;
    merge_c.doc = appframe::db::Patch::Set(doc_b.clone());
    let merged = PlainJsonRecord::merge([merge_a, merge_c])
        .execute_returning(&db)
        .await
        .expect("batch merge into json column succeeds");
    assert_eq!(merged[0].value.doc, doc_a);
    assert_eq!(merged[1].value.doc, doc_b);
}

#[test]
fn db_json_filter_deserialization_and_error_reporting() {
    let valid_json = serde_json::json!({
        "filters": {
            "state": { "enabled": true, "note": "ok" },
            "mode": { "kind": "manual", "level": 5 }
        }
    });
    let parsed: Query<Resource> =
        serde_json::from_value(valid_json).expect("valid JSON filter parses");
    assert_eq!(parsed.filter_nodes().len(), 2);

    let invalid_json = serde_json::json!({
        "filters": {
            "mode": { "kind": "unknown_variant" }
        }
    });
    let err = serde_json::from_value::<Query<Resource>>(invalid_json).unwrap_err();
    assert!(
        err.to_string().contains("mode"),
        "expected error to blame column `mode`, got: {err}"
    );
}

#[test]
fn db_json_wire_schema_and_zod_emission() {
    assert_eq!(ResourceState::SQL_TYPE.postgres, "jsonb");
    assert_eq!(ResourceState::SQL_TYPE.sqlite, "text");

    let graph = QueryGraph::new().add_model::<Resource>();
    let spec = QueryRouteSpec::build::<Resource>(&graph);
    let entity = spec.find_entity("Resource").expect("Resource entity");

    let state_field = entity
        .fields
        .iter()
        .find(|f| f.name == "state")
        .expect("state field");
    assert!(
        matches!(&state_field.scalar_schema, SchemaExpr::Named { name, .. } if name == "ResourceState"),
        "expected named ResourceState schema, got {:?}",
        state_field.scalar_schema
    );

    let meta_field = entity
        .fields
        .iter()
        .find(|f| f.name == "meta")
        .expect("meta field");
    assert!(
        matches!(&meta_field.scalar_schema, SchemaExpr::Record { .. }),
        "expected Record schema for Json<BTreeMap<..>>, got {:?}",
        meta_field.scalar_schema
    );

    let mut registry = SchemaRegistry::empty();
    for expr in spec.all_schema_exprs() {
        registry.register(&expr).expect("register query schema");
    }
    registry
        .register(&ResourceInsert::schema())
        .expect("register insert schema");
    registry
        .register(&ResourcePatch::schema())
        .expect("register patch schema");
    registry
        .register(&ResourceMerge::schema())
        .expect("register merge schema");

    let ts = zod::emit_schemas_module(&zod::EmitOptions::default(), "./types", &registry, &[]);
    assert!(
        ts.contains("ResourceStateSchema"),
        "missing ResourceStateSchema:\n{ts}"
    );
    assert!(
        ts.contains("BreadcrumbSchema"),
        "missing BreadcrumbSchema:\n{ts}"
    );
    assert!(
        ts.contains("DeviceModeSchema"),
        "missing DeviceModeSchema:\n{ts}"
    );
    assert!(ts.contains("TagItemSchema"), "missing TagItemSchema:\n{ts}");
    assert!(
        ts.contains("z.record("),
        "missing z.record for Json<BTreeMap>:\n{ts}"
    );
}
