fn main() {
    appframe_build::Schema::portable("todos.postgres.sql", "todos.sqlite.sql")
        .generate_to("todos.rs")
        .unwrap();
}
