use super::AnyDb;
use super::AnyDialect;
use super::Db;
use super::Model;
use super::Queryable;
use super::SqlDialect;
use super::TableMeta;
use std::any::TypeId;
use std::marker::PhantomData;

pub trait Backend: SqlDialect + Sized + 'static {
    type Db: Db<Dialect = Self>;
}

#[cfg(feature = "postgres")]
impl Backend for super::Postgres {
    type Db = super::PgDb;
}

#[cfg(feature = "sqlite")]
impl Backend for super::Sqlite {
    type Db = super::SqliteDb;
}

impl Backend for AnyDialect {
    type Db = AnyDb;
}

pub trait ColumnStorage<B: Backend> {
    const SQL_TYPE: &'static str;
    const DEFAULT_SQL: Option<&'static str> = None;
}

#[cfg(feature = "postgres")]
impl<T: super::DbType> ColumnStorage<super::Postgres> for T {
    const DEFAULT_SQL: Option<&'static str> = match T::DEFAULT_SQL {
        Some(sql) => Some(sql.postgres),
        None => None,
    };
    const SQL_TYPE: &'static str = T::SQL_TYPE.postgres;
}

#[cfg(feature = "sqlite")]
impl<T: super::DbType> ColumnStorage<super::Sqlite> for T {
    const DEFAULT_SQL: Option<&'static str> = match T::DEFAULT_SQL {
        Some(sql) => Some(sql.sqlite),
        None => None,
    };
    const SQL_TYPE: &'static str = T::SQL_TYPE.sqlite;
}

pub trait SupportsBackend<B: ?Sized>: Model {}

pub trait SupportsQuery<M: Model> {}
impl<B: ?Sized, M: SupportsBackend<B>> SupportsQuery<M> for B {}

pub trait Table<B: Backend>: SupportsBackend<B> + 'static {}
pub trait Subquery<B: Backend>: SupportsBackend<B> + 'static {}

pub trait ServiceSchema<B: Backend>: 'static {
    fn schema() -> SchemaDefinition;
}

#[derive(Default)]
pub struct SchemaDefinition {
    pub tables: Vec<TableMeta>,
    pub(crate) models: Vec<TypeId>,
    pub subqueries: Vec<SchemaSubquery>,
}

pub struct SchemaSubquery {
    pub name: &'static str,
    pub source: &'static super::SubQuery,
    pub reads: Vec<&'static str>,
}

impl SchemaDefinition {
    pub fn table<B: Backend, M: Table<B>>(&mut self) {
        self.tables.push(M::meta().into_table());
        self.models.push(TypeId::of::<M>());
    }

    pub fn subquery<B: Backend, M: Subquery<B> + Queryable>(&mut self, reads: &[&'static str]) {
        self.models.push(TypeId::of::<M>());
        self.subqueries.push(SchemaSubquery {
            name: M::ENTITY_NAME,
            source: M::meta().subquery().expect("expected subquery model"),
            reads: reads.to_vec(),
        });
    }

    pub fn contains<M: 'static>(&self) -> bool {
        self.models.contains(&TypeId::of::<M>())
    }

    pub fn combine(parts: impl IntoIterator<Item = Self>) -> Result<Self, String> {
        let mut schema = Self::default();
        let mut names = std::collections::BTreeSet::new();
        for part in parts {
            for table in part.tables {
                if !names.insert(table.table) {
                    return Err(format!("duplicate table {}", table.table));
                }
                schema.tables.push(table);
            }
            schema.models.extend(part.models);
            schema.subqueries.extend(part.subqueries);
        }
        for table in &schema.tables {
            for key in table.foreign_keys {
                if !names.contains(key.table) {
                    return Err(format!(
                        "{} references missing table {}",
                        table.table, key.table
                    ));
                }
            }
        }
        for query in &schema.subqueries {
            for table in &query.reads {
                if !names.contains(table) {
                    return Err(format!("{} reads missing table {table}", query.name));
                }
            }
        }
        Ok(schema)
    }
}

#[cfg_attr(all(feature = "postgres", feature = "sqlite"), doc = include_str!("../../../../docs/dbkit/service-schemas.md"))]
pub trait DatabaseSpec: 'static {
    type Backend: Backend;
    fn schema() -> Result<SchemaDefinition, String>;

    fn ddl(dialect: &Self::Backend) -> Result<String, Vec<String>> {
        let schema = Self::schema().map_err(|error| vec![error])?;
        dialect.generate_ddl_body(&schema.tables, &schema.tables)
    }
}

pub trait Contains<S: ServiceSchema<Self::Backend>>: DatabaseSpec {}

pub struct Database<D: DatabaseSpec> {
    db: <D::Backend as Backend>::Db,
}

impl<D, S> crate::state::HasDb<S> for Database<D>
where
    D: DatabaseSpec + Contains<S>,
    S: ServiceSchema<D::Backend>,
{
    type Db = <D::Backend as Backend>::Db;

    fn db(&self) -> &Self::Db {
        &self.db
    }

    fn set_db(&mut self, db: Self::Db) {
        self.db = db;
    }

    fn schema() -> Option<SchemaDefinition> {
        Some(D::schema().expect("invalid database schema"))
    }
}

impl<D: DatabaseSpec> Clone for Database<D> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
        }
    }
}

impl<D: DatabaseSpec> Database<D> {
    pub fn new(db: <D::Backend as Backend>::Db) -> Result<Self, String> {
        D::schema()?;
        Ok(Self { db })
    }

    pub fn db(&self) -> &<D::Backend as Backend>::Db {
        &self.db
    }

    pub fn for_schema<S: ServiceSchema<D::Backend>>(&self) -> DbFor<S, D::Backend>
    where
        D: Contains<S>,
    {
        DbFor {
            db: self.db.clone(),
            schema: PhantomData,
        }
    }

    pub async fn transaction<T, F, Fut>(&self, f: F) -> crate::api::ApiResult<T>
    where
        T: Send,
        F: FnOnce(Self) -> Fut + Send,
        Fut: Future<Output = crate::api::ApiResult<T>> + Send,
    {
        self.db.transaction(|db| f(Self { db })).await
    }
}

pub struct DbFor<S: ServiceSchema<B>, B: Backend> {
    db: B::Db,
    schema: PhantomData<fn() -> S>,
}

impl<S: ServiceSchema<B>, B: Backend> Clone for DbFor<S, B> {
    fn clone(&self) -> Self {
        Self {
            db: self.db.clone(),
            schema: PhantomData,
        }
    }
}

impl<S: ServiceSchema<B>, B: Backend> DbFor<S, B> {
    pub fn db(&self) -> &B::Db {
        &self.db
    }
}

#[macro_export]
macro_rules! service_schema {
    ($vis:vis $name:ident<B> { $($body:tt)* }) => {
        $crate::service_schema!(@define $vis $name [<B: $crate::db::Backend>] [B] { $($body)* });
    };
    ($vis:vis $name:ident<$backend:ty> { $($body:tt)* }) => {
        $crate::service_schema!(@define $vis $name [] [$backend] { $($body)* });
    };
    (@define $vis:vis $name:ident [$($generics:tt)*] [$backend:ty] {
        tables: [$($table:ty),* $(,)?] $(, subqueries: [$($query:ty => [$($read:ty),* $(,)?]),* $(,)?])? $(,)?
    }) => {
        $vis struct $name;

        impl $name {
            pub fn tables() -> ::std::vec::Vec<$crate::db::TableMeta> {
                vec![$(<$table as $crate::db::Model>::meta().into_table()),*]
            }
        }

        impl $($generics)* $crate::db::ServiceSchema<$backend> for $name
        where
            $($table: $crate::db::Table<$backend>,)*
            $($($query: $crate::db::Subquery<$backend> + $crate::db::Queryable,
                $($read: $crate::db::Table<$backend>,)*)*)?
        {
            fn schema() -> $crate::db::SchemaDefinition {
                let mut schema = $crate::db::SchemaDefinition::default();
                $(schema.table::<$backend, $table>();)*
                $($(schema.subquery::<$backend, $query>(&[$(<$read as $crate::db::Model>::meta().into_table().table),*]);)*)?
                schema
            }
        }
    };
}

#[macro_export]
macro_rules! database {
    ($vis:vis $name:ident<B> { $($service:ty),+ $(,)? }) => {
        $vis struct $name<B>(::core::marker::PhantomData<B>);
        impl<B: $crate::db::Backend> $crate::db::DatabaseSpec for $name<B>
        where $($service: $crate::db::ServiceSchema<B>,)+ {
            type Backend = B;

            fn schema() -> ::core::result::Result<$crate::db::SchemaDefinition, ::std::string::String> {
                $crate::db::SchemaDefinition::combine([
                    $(<$service as $crate::db::ServiceSchema<B>>::schema()),+
                ])
            }
        }
        $(impl<B: $crate::db::Backend> $crate::db::Contains<$service> for $name<B>
            where $name<B>: $crate::db::DatabaseSpec<Backend = B>, $service: $crate::db::ServiceSchema<B> {})+
    };
    ($vis:vis $name:ident: $backend:ty { $($service:ty),+ $(,)? }) => {
        $vis struct $name;
        impl $crate::db::DatabaseSpec for $name {
            type Backend = $backend;

            fn schema() -> ::core::result::Result<$crate::db::SchemaDefinition, ::std::string::String> {
                $crate::db::SchemaDefinition::combine([
                    $(<$service as $crate::db::ServiceSchema<$backend>>::schema()),+
                ])
            }
        }
        $(impl $crate::db::Contains<$service> for $name {})+
    };
}

pub trait DatabaseBinding<State> {
    const SLOT: &'static str;
    fn extract(state: &State) -> Self;
}

impl<State, S: ServiceSchema<B>, B: Backend> DatabaseBinding<State> for DbFor<S, B>
where
    State: crate::state::HasDb<S>,
    State::Db: Db<Dialect = B>,
    B: Backend<Db = State::Db>,
{
    const SLOT: &'static str = State::SLOT;

    fn extract(state: &State) -> Self {
        Self {
            db: state.db().clone(),
            schema: PhantomData,
        }
    }
}
