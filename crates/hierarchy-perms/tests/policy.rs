use appframe::db::db_model;
use hierarchy_perms::Access;
use hierarchy_perms::Policy;
use hierarchy_perms::permissions;
use sqlx::AssertSqlSafe;
use uuid::Uuid;

db_model! {
    pub type ProjectId(i64) as "bigint";
    pub table Project("project") {
        columns: { id: ProjectId, }
        primary_key: id,
    }
}
db_model! {
    pub type TaskId(i64) as "bigint";
    pub table Task("task") {
        columns: { id: TaskId, project_id: ProjectId, }
        primary_key: id,
        foreign_keys: { project_id -> project(id), }
    }
}

permissions! {
    Projects {
        schema: grants,
        read_role: project_reader,
        crud_role: project_writer,
        resource Task(TaskId) {
            parent: [Project(project_id)],
            reveal_parent,
        }
        resource Project(ProjectId) { root }
    }
}

#[tokio::test]
async fn grants_are_scoped_and_revocable() {
    let pool = pgtest_server::PgtestServer::start().await.database().await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::raw_sql(
        "CREATE ROLE project_reader;
        CREATE ROLE project_writer;
        CREATE TABLE public.project(id bigint PRIMARY KEY);
        CREATE TABLE public.task(id bigint PRIMARY KEY, project_id bigint NOT NULL REFERENCES \
         public.project);
        INSERT INTO public.project VALUES (1);
        INSERT INTO public.task VALUES (2,1),(3,1);",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::raw_sql(AssertSqlSafe(Projects::ddl().unwrap()))
        .execute(&mut *tx)
        .await
        .unwrap();
    let user = Uuid::now_v7();
    Projects::grant::<Task>(&mut tx, user, &TaskId(2), Access::Manage)
        .await
        .unwrap();
    let grants = Projects::memberships::<Task>(&mut tx, user).await.unwrap();
    assert_eq!(grants[0].resource_id, TaskId(2));
    assert!(grants[0].manage);
    let json = serde_json::to_string(&grants).unwrap();
    let _: Vec<hierarchy_perms::Membership<TaskId>> = serde_json::from_str(&json).unwrap();
    assert!(
        !Projects::can::<Task>(&mut tx, &TaskId(2), Access::Read)
            .await
            .unwrap()
    );
    sqlx::query("SELECT set_config('grants.user_id',$1,true)")
        .bind(user.to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE project_writer")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(
        Projects::can::<Project>(&mut tx, &ProjectId(1), Access::Read)
            .await
            .unwrap()
    );
    assert!(
        !Projects::can::<Project>(&mut tx, &ProjectId(1), Access::Manage)
            .await
            .unwrap()
    );
    assert!(
        Projects::can::<Task>(&mut tx, &TaskId(2), Access::Manage)
            .await
            .unwrap()
    );
    let visible: Vec<i64> = sqlx::query_scalar("SELECT id FROM public.task")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(visible, [2]);
    assert_eq!(
        sqlx::query("DELETE FROM public.task")
            .execute(&mut *tx)
            .await
            .unwrap()
            .rows_affected(),
        0
    );
    sqlx::query("RESET ROLE").execute(&mut *tx).await.unwrap();
    Projects::grant::<Task>(&mut tx, user, &TaskId(2), Access::Read)
        .await
        .unwrap();
    assert!(
        !Projects::can::<Task>(&mut tx, &TaskId(2), Access::Manage)
            .await
            .unwrap()
    );
    Projects::revoke::<Task>(&mut tx, user, &TaskId(2))
        .await
        .unwrap();
    assert!(
        !Projects::can::<Project>(&mut tx, &ProjectId(1), Access::Read)
            .await
            .unwrap()
    );
    Projects::grant::<Project>(&mut tx, user, &ProjectId(1), Access::Manage)
        .await
        .unwrap();
    assert!(
        Projects::can::<Task>(&mut tx, &TaskId(3), Access::Manage)
            .await
            .unwrap()
    );
    Projects::set_admin(&mut tx, user, true).await.unwrap();
    Projects::revoke_all(&mut tx, user).await.unwrap();
    assert!(
        !Projects::can::<Project>(&mut tx, &ProjectId(1), Access::Read)
            .await
            .unwrap()
    );
    tx.rollback().await.unwrap();
}

#[test]
fn rejects_cycles_and_reparenting() {
    permissions! {
        Cycle {
            schema: grants, read_role: reader, crud_role: writer,
            resource Project(ProjectId) {root}
            resource Task(TaskId) {parent:[Project(project_id)], reveal_parent, inherit_visible}
        }
    }
    assert!(Cycle::ddl().unwrap_err()[0].contains("cyclic"));
    permissions! {
        Move {
            schema: grants, read_role: reader, crud_role: writer,
            resource Project(ProjectId) {root}
            resource Task(TaskId) {parent:[Project(project_id)], patch:[project_id]}
        }
    }
    assert!(Move::ddl().unwrap_err()[0].contains("writable parent"));
}
