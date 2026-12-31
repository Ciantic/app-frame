//! Modular Rust backend framework: `schema`, `state`, `db`, `api`, `http`, `crud`, and `sdk`; see `docs/architecture.md`.

pub mod api;
pub mod crud;
pub mod db;
pub mod http;
pub mod schema;
pub mod sdk;
pub mod state;
pub mod validation;
#[cfg(feature = "ws")]
pub mod ws;

#[doc = r#"
Place `#[payload]` before other derives. Only Debug, Clone, PartialEq and Eq can be skipped.
Add `#[derive(Default)]` explicitly when needed.
On non-generic single-field tuple structs, `#[derive(DbType)]` supplies the branded schema automatically.

```
use appframe::payload;

#[payload(skip(Eq))]
struct Reading {
    value: f64,
    unit: Option<String>,
}
```

```compile_fail
#[appframe::payload(skip(Serialize))]
struct Message { text: String }
```

```compile_fail
#[appframe::payload]
struct Message { text: String }

let _ = Message::default();
```

```compile_fail
#[appframe::payload(skip(Unknown))]
struct Message { text: String }
```
"#]
pub use appframe_macros::payload;
#[doc(hidden)]
pub use serde;
