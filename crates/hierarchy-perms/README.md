# hierarchy-perms

Declare a hierarchy of app-frame models with a single primary key named `id`.
Principals are UUIDs supplied by the application. No user table is required.

```rust
use hierarchy_perms::{permissions, Access, Policy};

permissions! {
    pub Projects {
        schema: grants,
        read_role: project_reader,
        crud_role: project_writer,

        resource Project(ProjectId) {
            root,
            insert: [id, name],
            patch: [name],
        }
        resource Task(TaskId) {
            parent: [Project(project_id)],
            reveal_parent,
            insert: [id, project_id, name],
            patch: [name],
        }
    }
}
```

Create the two restricted PostgreSQL roles and the resource tables in
`public` first. Apply `Projects::ddl()?` as the table owner in the same
transaction. It creates a dedicated schema, checks model metadata and
generates grants, functions and row policies. Use `SchemaSource::Render`
to combine SQL fragments. Keep the roles free of other grants, policies,
table ownership and RLS bypass privileges.

- A membership grants reads, optionally management. Both flow down.
- `reveal_parent` exposes the parent for navigation. Other children only
  inherit this extra visibility if they declare `inherit_visible`.
- `optional_one_of: [Project(project_id), Team(team_id)]` accepts zero or
  one nullable foreign key. Administrators also manage detached rows.
- `inherited_only` omits direct membership. Updates require management.
  Omit `insert` or `patch` to disable that operation.
- Root creation requires admin access. Root deletion requires management.
  Creating or deleting a child requires parent management. Override deletion
  with `delete_requires: ManageSelf`, `ManageParent`, `Admin` or `Deny`.
- Memberships cascade when a root is deleted. Revoke child memberships
  before deleting the child.

Use a privileged connection for `Projects::grant::<Task>(db, user, &id, Access::Read)`,
`memberships`, `revoke`, `set_admin` and `revoke_all`. Grant replaces the previous
access level. Each method is asynchronous.

Use `hierarchy_perms::middleware::<Projects, _>` with a function that extracts
the pool and authenticated UUID. For custom queries, set the transaction-local
`grants.user_id` and assume the restricted role in that transaction.
`Projects::can::<Task>(db, &id, Access::Manage)` checks the current principal
under the CRUD role. Only run trusted statements in this context because
a caller able to change session settings can replace the principal.
