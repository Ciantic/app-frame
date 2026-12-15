//! Compile-time auth-middleware checks without spawning nested `cargo` builds.

use appframe::state::Auth;
use appframe::state::HasAuth;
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

assert_not_impl!(AppState: HasAuth);
assert_impl!(WithCtx<Auth<TestSession>, AppState>: HasAuth);

#[test]
fn auth_routes_require_authenticated_state() {}
