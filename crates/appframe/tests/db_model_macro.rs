use appframe::db::DbType;
use appframe::db::ForeignKeyAction;
use appframe::db::Meta;
use appframe::db::Model;
use appframe::db::Patch;
use appframe::db::SQLITE_NOW_EXPR;
use appframe::db::SQLITE_UUIDV7_EXPR;
use appframe::db::TriggerEvent;
use appframe::db::TriggerTiming;
use appframe::db::UniqueKey;
use appframe::db::db_model;
use appframe::payload;
use appframe::schema::FilterOperator;
use chrono::DateTime;
use chrono::Utc;
use uuid::Uuid;

#[payload]
#[derive(Copy, PartialOrd, Ord, Hash, sqlx::Type, DbType)]
#[db(pgtype = "numeric(10,2)")]
#[db(sqlite_type = "decimal_text")]
#[db(pgdefault = "0")]
#[db(sqlite_default = "0")]
#[sqlx(transparent)]
pub struct Amount(pub i64);

db_model! {
    pub type ItemId(Uuid) as postgres("uuid" = "uuidv7()") and sqlite("text" = SQLITE_UUIDV7_EXPR);
    pub type CodeId(String) as postgres("text") and sqlite("text");

    pub fragment Dimensions {
        columns: {
            width: i32 as postgres("int4") and sqlite("integer"),
            height: i32 as postgres("int4") and sqlite("integer"),
        }
    }

    pub table Category("category") {
        columns: {
            id: ItemId = inherit,
            tenant_id: Uuid as postgres("uuid") and sqlite("text"),
            name: String as postgres("text") and sqlite("text"),
        }

        primary_key: id,
        write_guards: tenant_id,

        unique: [
            (tenant_id, id),
        ]

        relations: {
            orders: Vec<Order> inverse Order::CATEGORY,
        }

        filters: {
            id: [eq, any],
            tenant_id: [eq, any],
        }
    }

    pub table Order("orders") {
        columns: {
            id: ItemId = inherit,
            tenant_id: Uuid as postgres("uuid") and sqlite("text"),
            code: Option<String> as postgres("text") and sqlite("text"),
            category_id: Option<ItemId>,
            flatten size: Dimensions,
            net: Amount = inherit,
            tax: Amount = inherit,
            total: Amount = virtual(postgres: r#""net" + "tax""#, sqlite: r#""net" + "tax""#),
            created_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            updated_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            version: i64 as postgres("bigint" = "0") and sqlite("integer" = "0"),
        }

        primary_key: id,
        write_guards: tenant_id,

        foreign_keys: {
            tenant_id -> tenant(id),
            category_id -> category(id) [scope = tenant_id, on_delete = set_null, on_update = cascade],
        }

        unique: [
            (code),
            (tenant_id, id),
        ]

        indexes: [
            (category_id),
            orders_tenant_created_idx: (tenant_id, created_at),
        ]

        relations: {
            category: Option<Category> on (tenant_id, category_id) = (tenant_id, id),
            category_hidden: Option<Category> on (tenant_id, category_id) = (tenant_id, id) [includable = false],
        }

        filters: {
            id: [eq, any],
            tenant_id: [eq, any],
            net: [gte, lte],
        }

        order: [created_at, updated_at],

        postgres_triggers: {
            order_totals {
                timing: before,
                events: [insert, update],
                columns: [net, tax],
                body: r#"
                    begin
                        new."net" := 0;
                        new."tax" := 0;
                        return new;
                    end;
                "#,
            }
        }

        sqlite_triggers: {
            order_totals {
                timing: after,
                events: [insert, update],
                update_of: [net, tax],
                condition: "new.net <> 0 or new.tax <> 0",
                body: "update orders set net = 0, tax = 0 where id = new.id;",
            }
        }
    }

    pub table Translation("translation") {
        columns: {
            lang: String as postgres("text") and sqlite("text"),
            key: String as postgres("text") and sqlite("text"),
            value: String as postgres("text") and sqlite("text"),
            rev: i64 as postgres("bigint" = "0") and sqlite("integer" = "0"),
            version: String as postgres("text") and sqlite("text"),
        }

        primary_key: (lang, key),
        version: rev,
        without: [DbDelete],
    }

    #[derive(PartialEq, Eq, appframe::schema::Schema)]
    pub table OptOutVersion("opt_out_version") {
        columns: {
            id: ItemId = inherit,
            version: String as postgres("text") and sqlite("text"),
        }

        primary_key: id,
        version: none,
        without: [PartialEq, Eq, Schema],
    }

    pub subquery OrderSummary {
        sql: {postgres: r#"SELECT tenant_id, category_id, COUNT(*) AS order_count FROM "orders" GROUP BY tenant_id, category_id"#, sqlite: r#"SELECT tenant_id, category_id, COUNT(*) AS order_count FROM "orders" GROUP BY tenant_id, category_id"#},

        columns: {
            tenant_id: Uuid as postgres("uuid") and sqlite("text"),
            category_id: ItemId,
            order_count: i64 as postgres("bigint") and sqlite("integer"),
        }

        write_guards: tenant_id,
        tiebreaker: (tenant_id, category_id),
        permissions: ["orders:read", "category:read"],

        relations: {
            category: Category on (tenant_id, category_id) = (tenant_id, id),
        }

        filters: {
            tenant_id: [eq, any],
            order_count: [gte],
        }

        order: [order_count],
    }
}

#[test]
fn models_support_schema_and_equality_by_default() {
    fn check<T: appframe::schema::Schema + Eq>() {}

    check::<Order>();
    check::<Dimensions>();
    check::<OrderSummary>();
}

#[test]
fn id_newtypes_generate_db_type_and_copy_when_supported() {
    assert_eq!(<ItemId as DbType>::SQL_TYPE.postgres, "uuid");
    assert_eq!(
        <ItemId as DbType>::DEFAULT_SQL.map(|d| d.postgres),
        Some("uuidv7()")
    );
    let copy_id = ItemId(Uuid::nil());
    let copied = copy_id;
    assert_eq!(copy_id, copied);

    assert_eq!(<CodeId as DbType>::SQL_TYPE.postgres, "text");
    assert_eq!(<CodeId as DbType>::DEFAULT_SQL, None);
    let _code = CodeId("abc".to_owned());
}

#[test]
fn table_metadata_and_generated_types_work() {
    let Meta::Table(meta) = Order::meta() else {
        panic!("expected table meta");
    };
    assert_eq!(meta.table, "orders");
    assert_eq!(meta.primary_key, &["id"]);
    assert_eq!(meta.write_guards, &["tenant_id"]);
    assert_eq!(meta.created_at, Some("created_at"));
    assert_eq!(meta.updated_at, Some("updated_at"));
    assert_eq!(meta.version, Some("version"));
    assert_eq!(
        meta.unique_keys,
        &[
            UniqueKey {
                columns: &["tenant_id", "id"]
            },
            UniqueKey { columns: &["code"] },
        ]
    );
    assert_eq!(meta.indexes.len(), 2);
    assert_eq!(meta.indexes[0].name, "orders_category_id_idx");
    assert_eq!(meta.indexes[0].columns, &["category_id"]);
    assert_eq!(meta.indexes[1].name, "orders_tenant_created_idx");
    assert_eq!(meta.indexes[1].columns, &["tenant_id", "created_at"]);

    assert_eq!(meta.foreign_keys.len(), 2);
    assert_eq!(meta.foreign_keys[1].table, "category");
    assert_eq!(meta.foreign_keys[1].columns, &["tenant_id", "category_id"]);
    assert_eq!(
        meta.foreign_keys[1].referenced_columns,
        &["tenant_id", "id"]
    );
    assert_eq!(meta.foreign_keys[1].on_delete, ForeignKeyAction::SetNull);
    assert_eq!(meta.foreign_keys[1].on_update, ForeignKeyAction::Cascade);

    assert_eq!(meta.sqlite_trigger_definitions.len(), 1);
    assert_eq!(
        meta.sqlite_trigger_definitions[0].timing,
        TriggerTiming::After
    );
    assert!(
        meta.sqlite_trigger_definitions[0]
            .body
            .starts_with("update orders")
    );
    assert_eq!(meta.postgres_trigger_definitions.len(), 1);
    assert_eq!(meta.postgres_trigger_definitions[0].name, "order_totals");
    assert_eq!(
        meta.postgres_trigger_definitions[0].timing,
        TriggerTiming::Before
    );
    assert_eq!(
        meta.postgres_trigger_definitions[0].events,
        &[TriggerEvent::Insert, TriggerEvent::Update]
    );
    assert_eq!(
        meta.postgres_trigger_definitions[0].body,
        "begin\n    new.\"net\" := 0;\n    new.\"tax\" := 0;\n    return new;\nend;"
    );

    let net_col = meta.columns.iter().find(|c| c.name == "net").unwrap();
    assert_eq!(net_col.triggers.len(), 1);
    assert_eq!(net_col.triggers[0].name, "order_totals");
    assert_eq!(
        net_col.query_ops,
        &[FilterOperator::Gte, FilterOperator::Lte]
    );

    let total_col = meta.columns.iter().find(|c| c.name == "total").unwrap();
    assert_eq!(
        total_col.generated.map(|sql| sql.postgres),
        Some(r#""net" + "tax""#)
    );

    assert!(meta.columns.iter().any(|c| c.name == "width"));
    assert!(meta.columns.iter().any(|c| c.name == "height"));

    assert_eq!(Order::CATEGORY.name, "category");
    assert_eq!(Order::CATEGORY_HIDDEN.name, "category_hidden");
    assert_eq!(Category::ORDERS.name, "orders");

    let c = Order::columns();
    let _query = Order::query()
        .filters([c.net.gte(Amount(10))])
        .order_by([c.created_at.desc()]);

    let _insert = OrderInsert {
        id: None,
        tenant_id: Uuid::nil(),
        code: None,
        category_id: None,
        size: DimensionsInsert {
            width: 10,
            height: 20,
        },
        created_at: None,
        updated_at: None,
        version: None,
    };

    let _patch = OrderPatch {
        id: ItemId(Uuid::nil()),
        tenant_id: Some(Uuid::nil()),
        version: 0,
        code: Patch::Absent,
        category_id: Patch::Absent,
        size: DimensionsPatch {
            width: Patch::Absent,
            height: Patch::Absent,
        },
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
    };

    let _merge = OrderMerge {
        id: ItemId(Uuid::nil()),
        tenant_id: Uuid::nil(),
        code: None,
        category_id: None,
        size: DimensionsMerge {
            width: 10,
            height: 20,
        },
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: None,
    };

    let _pk = OrderPKV {
        id: ItemId(Uuid::nil()),
        version: 0,
    };
}

#[test]
fn option_fields_omit_none_on_serialize() {
    let now = Utc::now();
    let order = Order {
        id: ItemId(Uuid::nil()),
        tenant_id: Uuid::nil(),
        code: None,
        category_id: None,
        size: Dimensions {
            width: 1,
            height: 2,
        },
        net: Amount(0),
        tax: Amount(0),
        total: Amount(0),
        created_at: now,
        updated_at: now,
        version: 0,
    };
    let json = serde_json::to_value(&order).unwrap();
    assert!(json.get("code").is_none());
    assert!(json.get("category_id").is_none());
}

#[test]
fn composite_pk_role_override_and_opt_out_work() {
    let Meta::Table(trans) = Translation::meta() else {
        panic!("expected table meta");
    };
    assert_eq!(trans.primary_key, &["lang", "key"]);
    assert_eq!(trans.version, Some("rev"));
    assert_eq!(trans.created_at, None);
    assert_eq!(trans.updated_at, None);

    let Meta::Table(opt_out) = OptOutVersion::meta() else {
        panic!("expected table meta");
    };
    assert_eq!(opt_out.version, None);
}

#[test]
fn subquery_metadata_works() {
    let Meta::SubQuery(sub) = OrderSummary::meta() else {
        panic!("expected subquery meta");
    };
    assert_eq!(sub.write_guards, &["tenant_id"]);
    assert_eq!(sub.tiebreaker, &["tenant_id", "category_id"]);
    assert_eq!(sub.query_permissions, &["orders:read", "category:read"]);
    assert_eq!(OrderSummary::CATEGORY.name, "category");
    let c = OrderSummary::columns();
    let _q = OrderSummary::query()
        .filters([c.order_count.gte(1)])
        .order_by([c.order_count.desc()]);
}

db_model! {
    pub table MeasurementPoint("measurement_point") {
        columns: {
            id: i64 as postgres("bigint") and sqlite("integer") = auto_increment(by_default),
            seq: i64 as postgres("bigint") and sqlite("integer") = auto_increment(always),
            point_type: String as postgres("text") and sqlite("text"),
            unit: Option<String> as postgres("text") and sqlite("text"),
        }

        primary_key: id,
    }

    pub table AlwaysPoint("always_point") {
        columns: {
            id: i64 as postgres("bigint") and sqlite("integer") = auto_increment(always),
            point_type: String as postgres("text") and sqlite("text"),
        }

        primary_key: id,
    }
}

#[test]
fn identity_columns_in_db_model_macro_work() {
    let Meta::Table(mp) = MeasurementPoint::meta() else {
        panic!("expected table meta");
    };
    assert_eq!(
        mp.columns[0].auto_increment,
        Some(appframe::db::AutoIncrement::ByDefault)
    );
    assert_eq!(
        mp.columns[1].auto_increment,
        Some(appframe::db::AutoIncrement::Always)
    );
    assert_eq!(mp.columns[2].auto_increment, None);

    let default_insert = MeasurementPointInsert::new("temp");
    assert_eq!(default_insert.id, None);
    let with_id = MeasurementPointInsert::new("temp").set_id(42).set_unit("C");
    assert_eq!(with_id.id, Some(42));
    let json = serde_json::to_value(&default_insert).unwrap();
    assert!(json.get("id").is_none());
    assert!(json.get("seq").is_none());

    let patch = MeasurementPointPatch::new(1).set_point_type("pressure");
    assert_eq!(patch.id, 1);

    let always_insert = AlwaysPointInsert::new("temp");
    let always_json = serde_json::to_value(&always_insert).unwrap();
    assert!(always_json.get("id").is_none());
    let always_patch = AlwaysPointPatch::new(7).set_point_type("humidity");
    assert_eq!(always_patch.id, 7);
}

db_model! {
    pub type EngineLabel(String) as postgres("varchar" = "'pg'") and sqlite("varchar(20)" = "'sq'");

    pub table EngineRecord("engine_record") {
        columns: {
            id: i64 as postgres("bigint") and sqlite("integer"),
            label: EngineLabel = inherit,
            created_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            updated_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            note: Option<String> as postgres("text") and sqlite("varchar(100)"),
        }

        primary_key: id,
    }
}

#[test]
fn explicit_storage_applies_to_columns_and_inherited_defaults() {
    let tables = [EngineRecord::meta().into_table()];
    let label = &tables[0].columns[1];
    assert_eq!(label.sql_type.postgres, "varchar");
    assert_eq!(label.sql_type.sqlite, "varchar(20)");
    assert_eq!(label.default_sql.map(|d| d.postgres), Some("'pg'"));
    assert_eq!(label.default_sql.map(|d| d.sqlite), Some("'sq'"));
    #[cfg(feature = "postgres")]
    {
        let sql = appframe::db::ddl::generate(&appframe::db::Postgres, &tables, &tables).unwrap();
        assert!(sql.contains("varchar not null default 'pg'"), "{sql}");
        assert!(sql.contains("timestamptz not null default now()"), "{sql}");
    }
    #[cfg(feature = "sqlite")]
    {
        let sql = appframe::db::ddl::generate(&appframe::db::Sqlite, &tables, &tables).unwrap();
        assert!(sql.contains("varchar(20) not null default 'sq'"), "{sql}");
        assert!(sql.contains("varchar(100)"), "{sql}");
        assert!(sql.contains(SQLITE_NOW_EXPR), "{sql}");
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_uses_declared_column_types_and_defaults() {
    use appframe::db::Db;
    let db = appframe::db::SqliteDb::connect_memory().await.unwrap();
    let tables = [EngineRecord::meta().into_table()];
    let sql = appframe::db::ddl::generate(&db, &tables, &tables).unwrap();
    db.execute_raw(&sql).await.unwrap();
    let drift = appframe::db::sqlite::schema::check_live_schema_against_models(&db, &tables)
        .await
        .unwrap();
    assert!(drift.is_empty(), "{drift:?}");
    EngineRecord::insert([EngineRecordInsert::new(1)])
        .execute(&db)
        .await
        .unwrap();
    let row = EngineRecord::patch([EngineRecordPatch::new(1).set_note("updated")])
        .execute_one_returning(&db)
        .await
        .unwrap();
    assert_eq!(row.label.0, "sq");
    assert!(row.updated_at >= row.created_at);
}

db_model! {
    pub type DeviceId(Uuid) as postgres("uuid") and sqlite("text");
    pub type SpaceId(Uuid) as postgres("uuid") and sqlite("text");
    pub type EstateId(Uuid) as postgres("uuid") and sqlite("text");
    pub type ServiceId(Uuid) as postgres("uuid") and sqlite("text");
    pub type BuildingId(Uuid) as postgres("uuid") and sqlite("text");
    pub type FloorId(Uuid) as postgres("uuid") and sqlite("text");

    pub table DeviceResource("resources.device") {
        columns: {
            id: DeviceId,
            space_id: Option<SpaceId>,
            estate_id: Option<EstateId>,
            service_id: Option<ServiceId>,
            building_id: Option<BuildingId>,
            floor_id: Option<FloorId>,
            name: String as postgres("varchar") and sqlite("text"),
            state: serde_json::Value as postgres("jsonb" = "'{}'::jsonb") and sqlite("text" = "'{}'"),
            breadcrumb: String as postgres("text") and sqlite("text") = readonly,
        }

        primary_key: id,
        write_guards: (space_id, estate_id, service_id, building_id, floor_id),
    }
}

#[test]
fn nullable_write_guards_in_db_model_macro_work() {
    use appframe::db::WriteGuardRow;

    assert_eq!(
        DeviceResource::meta().write_guards(),
        &[
            "space_id",
            "estate_id",
            "service_id",
            "building_id",
            "floor_id",
        ]
    );

    let dev_id = DeviceId(Uuid::from_u128(1));
    let space = SpaceId(Uuid::from_u128(2));

    let insert = DeviceResourceInsert::new(dev_id, "Sensor").set_space_id(space);
    assert!(insert.write_guard("space_id").is_some());
    assert!(insert.write_guard("estate_id").is_none());
    let insert_json = serde_json::to_value(&insert).unwrap();
    assert!(insert_json.get("space_id").is_some());
    assert!(insert_json.get("estate_id").is_none());

    let model = DeviceResource {
        id: dev_id,
        space_id: Some(space),
        estate_id: None,
        service_id: None,
        building_id: None,
        floor_id: None,
        name: "Sensor".to_owned(),
        state: serde_json::json!({}),
        breadcrumb: "root".to_owned(),
    };

    let patch = model.empty_patch().set_name("Renamed");
    assert_eq!(patch.space_id, Some(space));
    assert_eq!(patch.estate_id, None);
    assert!(patch.write_guard("space_id").is_some());
    assert!(patch.write_guard("estate_id").is_none());
    let patch_json = serde_json::to_value(&patch).unwrap();
    assert!(patch_json.get("estate_id").is_none());

    let merge = model.to_merge();
    assert_eq!(merge.space_id, Some(space));
    assert_eq!(merge.estate_id, None);
    assert!(merge.write_guard("space_id").is_some());
    assert!(merge.write_guard("estate_id").is_none());
    let merge_json = serde_json::to_value(&merge).unwrap();
    assert!(merge_json.get("estate_id").is_none());

    let delete = model.to_delete();
    assert_eq!(delete.space_id, Some(space));
    assert_eq!(delete.estate_id, None);
    assert!(delete.write_guard("space_id").is_some());
    assert!(delete.write_guard("estate_id").is_none());
    let delete_json = serde_json::to_value(&delete).unwrap();
    assert!(delete_json.get("estate_id").is_none());
}
