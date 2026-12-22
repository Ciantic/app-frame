//! Typed application state, context layering, and compile-time dependency extraction.

use std::marker::PhantomData;

/// Index marker for a field directly on the root application state.
pub struct Root;

/// Index marker for the application state itself.
pub struct SelfIdx;

/// Index marker for the outermost `WithCtx` layer.
pub struct Here;

/// Index marker for an authenticated session inside `WithCtx<Auth<Sess>, S>`.
pub struct AuthIdx;

/// Index marker for walking into the inner state of a `WithCtx` layer.
pub struct There<N>(PhantomData<N>);

/// Extracts a dependency `D` from state `S` at compile-time index `Idx`.
pub trait FromState<D, Idx = Root> {
    fn from_state(&self) -> &D;
}

/// Replaces a dependency `D` inside state `S` at compile-time index `Idx`.
pub trait SetState<D, Idx = Root> {
    fn set_state(&mut self, value: D);
}

/// Extends an application state `S` with a per-request context value `E`.
#[derive(Debug, Clone)]
pub struct WithCtx<E, S> {
    pub ctx: E,
    pub inner: S,
}

impl<E, S> WithCtx<E, S> {
    pub fn new(ctx: E, inner: S) -> Self {
        Self { ctx, inner }
    }
}

impl<E, S> FromState<E, Here> for WithCtx<E, S> {
    fn from_state(&self) -> &E {
        &self.ctx
    }
}

impl<E, S, D, N> FromState<D, There<N>> for WithCtx<E, S>
where
    S: FromState<D, N>,
{
    fn from_state(&self) -> &D {
        self.inner.from_state()
    }
}

impl<E, S> SetState<E, Here> for WithCtx<E, S> {
    fn set_state(&mut self, value: E) {
        self.ctx = value;
    }
}

impl<E, S, D, N> SetState<D, There<N>> for WithCtx<E, S>
where
    S: SetState<D, N>,
{
    fn set_state(&mut self, value: D) {
        self.inner.set_state(value);
    }
}

/// Wrapper for an authenticated session attached by `authenticate` middleware.
#[derive(Debug, Clone)]
pub struct Auth<Sess>(pub Sess);

impl<Sess, S> FromState<Sess, AuthIdx> for WithCtx<Auth<Sess>, S> {
    fn from_state(&self) -> &Sess {
        &self.ctx.0
    }
}

/// Proof that state `S` carries an authenticated value `Auth<Self::Auth>`.
pub trait HasAuth {
    type Auth;

    fn auth(&self) -> &Self::Auth;
}

impl<Sess, S> HasAuth for WithCtx<Auth<Sess>, S> {
    type Auth = Sess;

    fn auth(&self) -> &Self::Auth {
        &self.ctx.0
    }
}

/// Proof that state `S` carries a database handle `Self::Db`.
pub trait HasDb<K = ()> {
    const SLOT: &'static str = "db";

    fn schema() -> Option<crate::db::SchemaDefinition> {
        None
    }

    type Db: crate::db::Db;

    fn db(&self) -> &Self::Db;

    fn set_db(&mut self, db: Self::Db);
}

impl<E, K, S: HasDb<K>> HasDb<K> for WithCtx<E, S> {
    type Db = S::Db;

    const SLOT: &'static str = S::SLOT;

    fn schema() -> Option<crate::db::SchemaDefinition> {
        S::schema()
    }

    fn db(&self) -> &Self::Db {
        self.inner.db()
    }

    fn set_db(&mut self, db: Self::Db) {
        self.inner.set_db(db);
    }
}

pub use appframe_macros::Stateful;

pub trait DatabaseState: Sized + Send {
    fn transaction<T, F, Fut>(
        self,
        slot: &str,
        f: F,
    ) -> impl Future<Output = crate::api::ApiResult<T>> + Send
    where
        T: Send,
        F: FnOnce(Self) -> Fut + Send,
        Fut: Future<Output = crate::api::ApiResult<T>> + Send;
}

impl<E: Send, S: DatabaseState> DatabaseState for WithCtx<E, S> {
    async fn transaction<T, F, Fut>(self, slot: &str, f: F) -> crate::api::ApiResult<T>
    where
        T: Send,
        F: FnOnce(Self) -> Fut + Send,
        Fut: Future<Output = crate::api::ApiResult<T>> + Send,
    {
        self.inner
            .transaction(slot, |inner| f(Self::new(self.ctx, inner)))
            .await
    }
}
