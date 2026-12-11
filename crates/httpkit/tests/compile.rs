//! Compile-time session-middleware checks without spawning nested `cargo` builds.

use httpkit::Auth;
use httpkit::HasSession;
use httpkit::Permission;
use httpkit::Session;
use httpkit::Stateful;
use httpkit::WithCtx;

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

impl Session for TestSession {
    type TenantId = ();

    fn has_permission(&self, _permission: &Permission<()>) -> bool {
        true
    }
}

assert_not_impl!(AppState: HasSession);
assert_impl!(WithCtx<Auth<TestSession>, AppState>: HasSession);

#[test]
fn permission_routes_require_authenticated_session_state() {}
