//! Compile-time auth-middleware checks without spawning nested `cargo` builds.

use appframe::state::Auth;
use appframe::state::FromState;
use appframe::state::HasAuth;
use appframe::state::HasDb;
use appframe::state::Stateful;
use appframe::state::WithCtx;

macro_rules! assert_not_impl {
    ($ty:ty: $($trait:path),+ $(,)?) => {
        $(
            const _: () = {
                trait Ambiguous<A> {
                    fn item() {}
                }
                impl<T: ?Sized> Ambiguous<()> for T {}
                struct Marker;
                impl<T: ?Sized + $trait> Ambiguous<Marker> for T {}
                fn check<T: ?Sized>() {
                    <T as Ambiguous<_>>::item();
                }
                let _ = check::<$ty>;
            };
        )+
    };
}

macro_rules! assert_impl {
    ($ty:ty: $($trait:path),+ $(,)?) => {
        const _: () = {
            fn check<T: ?Sized $(+ $trait)+>() {}
            let _ = check::<$ty>;
        };
    };
}

#[derive(Clone, Stateful)]
struct AppState {
    _db: String,
}

#[derive(Clone)]
struct TestSession;

assert_not_impl!(AppState: HasAuth, HasDb);
assert_impl!(WithCtx<Auth<TestSession>, AppState>: HasAuth);

#[cfg(feature = "postgres")]
#[derive(Clone, Stateful)]
struct PgState {
    #[state(db)]
    _db: appframe::db::PgDb,
}

#[cfg(feature = "postgres")]
assert_impl!(PgState: HasDb, FromState<appframe::db::PgDb, appframe::state::Root>);
#[cfg(feature = "postgres")]
assert_impl!(WithCtx<Auth<TestSession>, PgState>: HasDb);
#[cfg(all(feature = "postgres", feature = "sqlite"))]
assert_not_impl!(PgState: FromState<appframe::db::SqliteDb, appframe::state::Root>);

#[cfg(feature = "sqlite")]
#[derive(Clone, Stateful)]
struct SqliteState {
    #[state(db)]
    _db: appframe::db::SqliteDb,
}

#[cfg(feature = "sqlite")]
assert_impl!(SqliteState: HasDb, FromState<appframe::db::SqliteDb, appframe::state::Root>);
#[cfg(feature = "sqlite")]
assert_impl!(WithCtx<Auth<TestSession>, SqliteState>: HasDb);
#[cfg(all(feature = "postgres", feature = "sqlite"))]
assert_not_impl!(SqliteState: FromState<appframe::db::PgDb, appframe::state::Root>);

#[test]
fn auth_routes_require_authenticated_state() {}
