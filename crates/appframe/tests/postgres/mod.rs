use appframe::db::Db;
use appframe::db::PgDb;

pub async fn record_statements(db: &PgDb, table: &str, operation: &str) {
    db.execute_raw(&format!(
        r#"
        create table statements (sql text not null);
        create function record_statement() returns trigger language plpgsql as $$
        begin
            insert into statements values (current_query());
            return null;
        end $$;
        create trigger record_statement after {operation} on "{table}"
            for each statement execute function record_statement();
        "#
    ))
    .await
    .unwrap();
}

pub async fn assert_single_statement(db: &PgDb, expected: String) {
    let statements = sqlx::query_scalar::<_, String>("select sql from statements")
        .fetch_all(db.pool().unwrap())
        .await
        .unwrap();
    assert_eq!(statements, [expected]);
}
