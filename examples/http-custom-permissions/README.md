# HTTP custom permissions

Demonstrates plugging a custom, asynchronous permission system into `httpkit`
CRUD routes via `Crud<A>`, `QueryAuthorizer`, `RowAuthorizer`, and `AllowAll`.

`MembershipPolicy` implements `QueryAuthorizer` and `RowAuthorizer` for `Estate`
and `Building` using `FromState` to extract `Db` and `UserSession` without
implementing `httpkit::Session` or declaring fake `#[db(tenant)]` columns:

- `estate` insert uses `.authorizer(AllowAll)` so any authenticated user can create an estate.
- Unfiltered `GET /api/estates` and `GET /api/buildings` scope the `Query` to
  estates or buildings the user can access (`estate_member` or `building_member`).
- Explicit `id` filters on `/api/estates` and `estate_id` filters on
  `/api/buildings` require `estate_member` for every named ID (`403` otherwise).
- Estate patch and delete require `estate_member` for every named estate.
- Building insert and estate moves require `estate_member`.
- Building patch and delete allow `building_member` or membership in the building's estate.

`HeaderAuthenticator` authenticates `x-user-id: <uuid>` into a plain `UserSession`
struct (no `httpkit::Session` impl).

Run the live tests:

```bash
cargo nextest run -p http-custom-permissions
```
