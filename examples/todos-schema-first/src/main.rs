use appframe::db::AnyDb;
use appframe::db::Db;
use appframe::db::Postgres;
use appframe::db::Sqlite;
use appframe::db::SqliteDb;

include!(concat!(env!("OUT_DIR"), "/todos.rs"));

appframe::service_schema! {
    pub Todos<B> {
        tables: [TodoList, Todo],
        subqueries: [OpenTodos => [Todo]]
    }
}

appframe::service_schema! {
    pub Audit<Postgres> { tables: [CompletionLog] }
}

appframe::service_schema! {
    pub LocalSync<Sqlite> { tables: [SyncQueue] }
}

async fn todos(db: AnyDb) -> Result<(), Box<dyn std::error::Error>> {
    let mut models = Todos::tables();
    let sql = match &db {
        AnyDb::Pg(_) => {
            models.extend(Audit::tables());
            include_str!("../todos.postgres.sql")
        }
        AnyDb::Sqlite(_) => {
            models.extend(LocalSync::tables());
            include_str!("../todos.sqlite.sql")
        }
    };
    db.execute_raw(sql).await?;
    let problems = db.check_schema(&models).await?;
    assert!(problems.is_empty(), "{problems:?}");
    let list = ListId(1);
    TodoList::insert([TodoListInsert::new(list, "Home".to_owned())])
        .execute(&db)
        .await?;
    Todo::insert([
        TodoInsert::new(TodoId(1), list, "Water the plants".to_owned()),
        TodoInsert::new(TodoId(2), list, "Buy groceries".to_owned()),
    ])
    .execute(&db)
    .await?;
    let open = OpenTodos::query().filters([OpenTodos::columns().list_id.eq(list)]);
    let before = open.fetch_all(&db).await?;
    assert_eq!(
        before,
        [OpenTodos {
            list_id: list,
            remaining: 2
        }]
    );
    let first = Todo::query()
        .filters([Todo::columns().id.eq(TodoId(1))])
        .fetch_one(&db)
        .await?;
    Todo::patch_one(first.empty_patch().set_done(true))
        .execute(&db)
        .await?;
    match &db {
        AnyDb::Pg(server) => {
            CompletionLog::insert([CompletionLogInsert::new(first.id)])
                .execute(server)
                .await?;
            assert_eq!(
                CompletionLog::query().fetch_one(server).await?.todo_id,
                first.id
            );
        }
        AnyDb::Sqlite(local) => {
            SyncQueue::insert([SyncQueueInsert::new(first.id)])
                .execute(local)
                .await?;
            let pending = SyncQueue::query().fetch_one(local).await?;
            assert_eq!(pending.todo_id, first.id);
            assert_eq!(pending.attempts, SyncAttempts(0));
        }
    }
    let after = open.fetch_all(&db).await?;
    assert_eq!(
        after,
        [OpenTodos {
            list_id: list,
            remaining: 1
        }]
    );
    println!(
        "Completed '{}'. {} task left.",
        first.task, after[0].remaining
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    todos(SqliteDb::connect_memory().await?.into()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use appframe::schema::Schema;
    use appframe::schema::SchemaExpr;

    #[test]
    fn generated_newtypes_keep_distinct_brands() {
        assert_eq!(
            ListId::schema(),
            SchemaExpr::brand_primitive("ListId", SchemaExpr::Int)
        );
        assert_eq!(
            SyncAttempts::schema(),
            SchemaExpr::brand_primitive("SyncAttempts", SchemaExpr::Int)
        );
    }

    appframe::db::db_model! {
        pub table DslList("todo_list") {
            columns: {
                id: ListId as postgres("bigint") and sqlite("integer"),
                name: String as postgres("text") and sqlite("text"),
            }
            primary_key: id,
            unique: [(name)]
            filters: { id: [eq, any] }
            without: [DbPatch, DbMerge, DbDelete],
        }
    }

    #[appframe::payload(skip(PartialEq))]
    #[derive(
        sqlx::FromRow, appframe::db::DbModel, appframe::db::DbInsert, appframe::db::DbQuery,
    )]
    #[db(table = "todo_list")]
    pub struct DerivedList {
        #[db(primary_key)]
        #[db(pgtype = "bigint")]
        #[db(sqlite_type = "integer")]
        #[db(query_ops(eq, any))]
        pub id: ListId,

        #[db(unique)]
        #[db(pgtype = "text")]
        #[db(sqlite_type = "text")]
        pub name: String,
    }

    #[test]
    fn model_frontends_agree() {
        use appframe::db::Model;

        assert_eq!(TodoList::meta(), DslList::meta());
        assert_eq!(TodoList::meta(), DerivedList::meta());
        let id = ListId(7);
        let expected = serde_json::to_value(TodoListInsert::new(id, "Home".to_owned())).unwrap();
        assert_eq!(
            expected,
            serde_json::to_value(DslListInsert::new(id, "Home".to_owned())).unwrap()
        );
        assert_eq!(
            expected,
            serde_json::to_value(DerivedListInsert::new(id, "Home".to_owned())).unwrap()
        );
    }

    #[test]
    fn wire_names_and_optional_values() {
        let json = serde_json::json!({"id":1,"list_id":2,"title":"Read","done":false,"created_at":"2026-01-01T00:00:00Z","version":0});
        let row: Todo = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(row.task, "Read");
        assert!(
            serde_json::to_value(row.to_insert())
                .unwrap()
                .get("created_at")
                .is_none()
        );
        assert!(
            serde_json::to_value(row.to_merge())
                .unwrap()
                .get("created_at")
                .is_none()
        );
        assert_eq!(serde_json::to_value(&row).unwrap(), json);
        assert_eq!(
            serde_json::to_value(row.to_insert()).unwrap()["title"],
            "Read"
        );
        assert_eq!(
            serde_json::to_value(row.to_merge()).unwrap()["title"],
            "Read"
        );
    }

    #[tokio::test]
    async fn sqlite() {
        todos(SqliteDb::connect_memory().await.unwrap().into())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn postgres() {
        todos(
            pgtest_server::PgtestServer::start()
                .await
                .database()
                .await
                .into(),
        )
        .await
        .unwrap();
    }
}
